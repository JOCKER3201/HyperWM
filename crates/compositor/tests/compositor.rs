// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Dispatch real surface requests on an isolated server, without a renderer
// or GPU: a display in the test process, a raw client over a socketpair
// whose requests are written by hand, and server-side surfaces,
// subsurfaces and buffers created with client ids.
//
// Test names are `<suite>_<name>`; parameterized cases run every parameter in one test, each on a fresh fixture.
// A failure in the test texture and buffer is a panic.
// The subsurface image description tests use a configuration manager that is never loaded for their defaults-only configuration.

mod common;

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_backend::buffer::buffer::{BUFFER_CAPABILITY_NONE, BufferBase, BufferType, IBuffer};
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::core::subcompositor::{
    PROTO_SUBCOMPOSITOR, SubsurfaceRole, WlSubsurfaceResource,
};
use hyperwm_compositor::protocols::types::buffer::{
    CompositorBufferBase, ICompositorBuffer, compositor_buffer_lock_base,
    compositor_buffer_locked_base, compositor_buffer_send_release_base,
    compositor_buffer_unlock_base,
};
use hyperwm_compositor::protocols::types::surface_role::{ISurfaceRole, SurfaceRole};
use hyperwm_compositor::protocols::types::wl_buffer::WlBufferResource;
use hyperwm_compositor::protocols::wayland_protocol::IWaylandProtocol;
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_protocols::wayland;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, make_shared, make_shared_cyclic};
use hyperwm_utils::upcast;

use common::{Fixture, Globals, RawClient};

/// `CommitTestTexture`.
struct CommitTestTexture {
    base: TextureBase,
}

impl Object for CommitTestTexture {}
hyperwm_utils::impl_castable!(CommitTestTexture: dyn ITexture);

impl ITexture for CommitTestTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }

    fn update(&self, _drm_format: u32, _pixels: *mut u8, _stride: u32, _damage: &Region) {
        panic!("unexpected texture update");
    }
}

/// `CommitTestBuffer`.
struct CommitTestBuffer {
    buffer_base: BufferBase,
    compositor_base: CompositorBufferBase,
    releases: Cell<i32>,
}

impl Object for CommitTestBuffer {}
hyperwm_utils::impl_castable!(CommitTestBuffer: dyn IBuffer, dyn ICompositorBuffer);

impl IBuffer for CommitTestBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.buffer_base
    }

    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_NONE
    }

    fn type_(&self) -> BufferType {
        BufferType::Misc
    }

    fn update(&self, _damage: &Region) {
        panic!("unexpected buffer update");
    }

    fn is_synchronous(&self) -> bool {
        false
    }

    fn good(&self) -> bool {
        true
    }

    fn send_release(&self) {
        self.releases.set(self.releases.get() + 1);
        compositor_buffer_send_release_base(self);
    }

    fn lock(&self) {
        compositor_buffer_lock_base(self)
    }

    fn unlock(&self) {
        compositor_buffer_unlock_base(self)
    }

    fn locked(&self) -> bool {
        compositor_buffer_locked_base(self)
    }
}

impl ICompositorBuffer for CommitTestBuffer {
    fn compositor_buffer_base(&self) -> &CompositorBufferBase {
        &self.compositor_base
    }
}

/// `SurfaceCommitTest`.
struct SurfaceCommitTest {
    raw: RawClient,
    next_id: Cell<u32>,
    // Dropped last: the display outlives the raw client.
    _fixture: Fixture,
}

impl SurfaceCommitTest {
    fn set_up() -> SurfaceCommitTest {
        let fixture = Fixture::new(Globals::surface());
        let raw = fixture.raw_client();
        SurfaceCommitTest {
            raw,
            next_id: Cell::new(2),
            _fixture: fixture,
        }
    }

    fn next_id(&self) -> u32 {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        id
    }

    fn surface(&self) -> Sp<WlSurfaceResource> {
        let id = self.next_id();
        let surface = make_shared_cyclic(|this| {
            WlSurfaceResource::new(this, wayland::WlSurface::new(&self.raw.client(), 6, id))
        });
        surface.self_.set(surface.downgrade());
        surface.set_state_queue_surface(surface.downgrade());
        surface
    }

    fn buffer(&self) -> Sp<CommitTestBuffer> {
        let buffer = make_shared(CommitTestBuffer {
            buffer_base: BufferBase::default(),
            compositor_base: CompositorBufferBase::default(),
            releases: Cell::new(0),
        });
        let wire = wayland::WlBuffer::new(&self.raw.client(), 1, self.next_id());
        buffer
            .compositor_base
            .resource
            .set(WlBufferResource::create(wire.downgrade()));
        buffer
            .compositor_base
            .resource
            .pin()
            .buffer
            .set(upcast!(buffer.downgrade(), dyn ICompositorBuffer));
        buffer.buffer_base.size.set(Vector2D::new(16.0, 16.0));
        buffer.compositor_base.texture.set(upcast!(
            make_shared(CommitTestTexture {
                base: TextureBase::default()
            }),
            dyn ITexture
        ));
        buffer
    }

    fn subsurface(
        &self,
        child: &Sp<WlSurfaceResource>,
        parent: &Sp<WlSurfaceResource>,
    ) -> (Sp<WlSubsurfaceResource>, u32) {
        let id = self.next_id();
        let subsurface = make_shared_cyclic(|this| {
            WlSubsurfaceResource::new(
                this,
                wayland::WlSubsurface::new(&self.raw.client(), 1, id),
                child.clone(),
                parent.clone(),
            )
        });
        subsurface.self_.set(subsurface.downgrade());
        child.role.set(upcast!(
            make_shared(SubsurfaceRole::new(subsurface.clone())),
            dyn ISurfaceRole
        ));
        parent.subsurfaces.push(subsurface.downgrade());
        self.request(id, 4, &[]); // wl_subsurface.set_sync
        (subsurface, id)
    }

    fn request(&self, id: u32, opcode: u32, args: &[u32]) {
        self.raw.request(id, opcode, args);
    }

    fn commit(&self, surface: &Sp<WlSurfaceResource>) {
        self.request(surface.id(), 6, &[]); // wl_surface.commit
    }

    fn expect_protocol_error(&self, object_id: u32, code: u32) {
        self.raw.expect_protocol_error(object_id, code);
    }

    fn attach(&self, surface: &Sp<WlSurfaceResource>, buffer: Option<&Sp<CommitTestBuffer>>) {
        let buffer_id = match buffer {
            Some(b) => b
                .compositor_base
                .resource
                .pin()
                .get_resource()
                .expect("wl_buffer resource")
                .id(),
            None => 0,
        };
        self.request(surface.id(), 1, &[buffer_id, 0, 0]); // wl_surface.attach
        self.commit(surface);
    }
}

fn counter() -> Rc<Cell<i32>> {
    Rc::new(Cell::new(0))
}

#[test]
fn surface_commit_test_null_buffer_after_role_removal_allows_empty_initial_commit() {
    let t = SurfaceCommitTest::set_up();
    let surf = t.surface();
    t.attach(&surf, Some(&t.buffer()));
    surf.map(); // The previous role left its wl_surface mapped.

    let commits = counter();
    let c = commits.clone();
    let _listener = surf.events.commit.listen(move |_| c.set(c.get() + 1));
    t.attach(&surf, None);
    assert!(!surf.mapped.get());
    assert_eq!(commits.get(), 1);

    // A recreated role must receive its initial commit even with no new surface state.
    t.commit(&surf);
    assert_eq!(commits.get(), 2);
}

#[test]
fn surface_commit_test_synchronized_null_buffer_unmaps_only_on_parent_commit() {
    let t = SurfaceCommitTest::set_up();
    let parent = t.surface();
    let child = t.surface();
    let (_sub, _id) = t.subsurface(&child, &parent);
    t.attach(&parent, Some(&t.buffer()));
    parent.map();
    t.attach(&child, Some(&t.buffer()));
    t.commit(&parent);
    assert!(child.mapped.get());

    let unmaps = counter();
    let u = unmaps.clone();
    let _listener = child.events.unmap.listen(move |_| u.set(u.get() + 1));
    t.attach(&child, None);
    assert!(child.mapped.get());
    assert_eq!(unmaps.get(), 0);

    t.commit(&parent);
    assert!(!child.mapped.get());
    assert_eq!(unmaps.get(), 1);
    t.commit(&parent);
    assert_eq!(unmaps.get(), 1);
}

#[test]
fn surface_commit_test_subsurface_ancestry_traverses_every_parent() {
    let t = SurfaceCommitTest::set_up();
    let root = t.surface();
    let ancestor = t.surface();
    let parent = t.surface();
    let child = t.surface();
    let (_ancestor_sub, ancestor_id) = t.subsurface(&ancestor, &root);
    let (_parent_sub, parent_id) = t.subsurface(&parent, &ancestor);
    let (child_sub, child_id) = t.subsurface(&child, &parent);
    t.request(ancestor_id, 1, &[100, 200]); // wl_subsurface.set_position
    t.request(parent_id, 1, &[10, 20]);
    t.request(child_id, 1, &[1, 2]);

    assert_eq!(
        child_sub.pos_relative_to_parent(),
        Vector2D::new(111.0, 222.0)
    );
    assert!(child_sub.t1_parent() == root);
}

#[test]
fn surface_commit_test_subsurface_ancestry_stops_at_cycle() {
    let t = SurfaceCommitTest::set_up();
    let first = t.surface();
    let second = t.surface();
    let child = t.surface();
    let (_first_sub, first_id) = t.subsurface(&first, &second);
    let (_second_sub, second_id) = t.subsurface(&second, &first);
    let (child_sub, child_id) = t.subsurface(&child, &first);
    t.request(first_id, 1, &[100, 200]); // wl_subsurface.set_position
    t.request(second_id, 1, &[10, 20]);
    t.request(child_id, 1, &[1, 2]);

    assert_eq!(
        child_sub.pos_relative_to_parent(),
        Vector2D::new(111.0, 222.0)
    );
    assert!(child_sub.t1_parent() == first);
}

#[test]
fn surface_commit_test_subsurface_ancestry_handles_expired_parent_during_child_destruction() {
    let t = SurfaceCommitTest::set_up();
    let mut parent = t.surface();
    let mut child = t.surface();
    let (sub, id) = t.subsurface(&child, &parent);
    t.request(id, 1, &[7, 13]); // wl_subsurface.set_position
    parent.reset();
    assert!(sub.parent.expired());

    let destroys = counter();
    let d = destroys.clone();
    let s = sub.clone();
    let _listener = child.events.destroy.listen(move |_| {
        d.set(d.get() + 1);
        assert_eq!(s.pos_relative_to_parent(), Vector2D::new(7.0, 13.0));
        assert!(!s.t1_parent().valid());
    });
    child.reset();
    assert_eq!(destroys.get(), 1);
}

#[test]
fn surface_commit_test_subsurface_ancestry_handles_expired_intermediate_ancestor() {
    let t = SurfaceCommitTest::set_up();
    let root = t.surface();
    let mut ancestor = t.surface();
    let parent = t.surface();
    let child = t.surface();
    let (_ancestor_sub, ancestor_id) = t.subsurface(&ancestor, &root);
    let (parent_sub, parent_id) = t.subsurface(&parent, &ancestor);
    let (child_sub, child_id) = t.subsurface(&child, &parent);
    t.request(ancestor_id, 1, &[100, 200]); // wl_subsurface.set_position
    t.request(parent_id, 1, &[10, 20]);
    t.request(child_id, 1, &[1, 2]);
    ancestor.reset();
    assert!(child_sub.parent.lock().valid());
    assert!(parent_sub.parent.expired());

    assert_eq!(
        child_sub.pos_relative_to_parent(),
        Vector2D::new(11.0, 22.0)
    );
    assert!(!child_sub.t1_parent().valid());
}

#[test]
fn surface_commit_test_subsurface_ancestry_handles_destroying_parent_role() {
    let t = SurfaceCommitTest::set_up();
    let root = t.surface();
    let parent = t.surface();
    let child = t.surface();
    let (mut parent_sub, parent_id) = t.subsurface(&parent, &root);
    let (child_sub, child_id) = t.subsurface(&child, &parent);
    t.request(parent_id, 1, &[10, 20]); // wl_subsurface.set_position
    t.request(child_id, 1, &[1, 2]);

    let destroys = counter();
    let d = destroys.clone();
    let p = parent.downgrade();
    let c = child_sub.clone();
    let _listener = parent_sub.events.destroy.listen(move |_| {
        d.set(d.get() + 1);
        let parent = p.pin();
        assert_eq!(parent.role.pin().role(), SurfaceRole::Subsurface);
        let role =
            hyperwm_utils::memory::dynamic_pointer_cast::<SubsurfaceRole, _>(&parent.role.get());
        assert!(role.subsurface.expired());
        assert_eq!(c.pos_relative_to_parent(), Vector2D::new(1.0, 2.0));
        assert!(!c.t1_parent().valid());
    });
    parent_sub.reset();
    assert_eq!(destroys.get(), 1);
}

#[test]
fn surface_commit_test_get_subsurface_rejects_expired_parent_role() {
    let t = SurfaceCommitTest::set_up();
    let parent = t.surface();
    let child = t.surface();
    // Model the expired role reference visible during subsurface destruction.
    parent.role.set(upcast!(
        make_shared(SubsurfaceRole::new(Sp::null())),
        dyn ISurfaceRole
    ));
    let manager_id = t.next_id();
    PROTO_SUBCOMPOSITOR
        .pin()
        .bind_manager(&t.raw.client(), 1, manager_id);
    assert!(t.raw.client().get_object(manager_id).is_some());

    let new_id = t.next_id();
    t.request(manager_id, 1, &[new_id, child.id(), parent.id()]); // wl_subcompositor.get_subsurface
    t.expect_protocol_error(manager_id, wayland::WlSubcompositorError::BAD_PARENT.0);
    assert_eq!(child.role.pin().role(), SurfaceRole::Unassigned);
}

/// Subsurface image description tests: need `quirks:prefer_hdr` from the
/// config manager and the compositor's preferred image description.
mod subsurface_image_description {
    use super::*;
    use hyperwm_compositor::compositor::G_COMPOSITOR;
    use hyperwm_compositor::config::config_manager::{IConfigManager, set_mgr};
    use hyperwm_compositor::config::manager::LuaConfigManager;
    use hyperwm_utils::memory::{Up, make_unique_cyclic};

    #[test]
    fn subsurface_image_description_test_orphaned_subsurface_uses_fallback() {
        let t = SurfaceCommitTest::set_up();
        let _config = config_defaults();
        let mut parent = t.surface();
        let child = t.surface();
        let (sub, _id) = t.subsurface(&child, &parent);
        parent.reset();
        assert!(sub.parent.expired());

        assert!(
            child.get_preferred_image_description()
                == G_COMPOSITOR.pin().get_preferred_image_description()
        );
    }

    #[test]
    fn subsurface_image_description_test_destroying_subsurface_role_uses_fallback() {
        let t = SurfaceCommitTest::set_up();
        let _config = config_defaults();
        let parent = t.surface();
        let child = t.surface();
        let (mut sub, _id) = t.subsurface(&child, &parent);

        let destroys = counter();
        let d = destroys.clone();
        let c = child.downgrade();
        let _listener = sub.events.destroy.listen(move |_| {
            d.set(d.get() + 1);
            let child = c.pin();
            assert_eq!(child.role.pin().role(), SurfaceRole::Subsurface);
            let role =
                hyperwm_utils::memory::dynamic_pointer_cast::<SubsurfaceRole, _>(&child.role.get());
            assert!(role.subsurface.expired());
            assert!(
                child.get_preferred_image_description()
                    == G_COMPOSITOR.pin().get_preferred_image_description()
            );
        });
        sub.reset();
        assert_eq!(destroys.get(), 1);
    }

    /// Removes the config manager again.
    struct ConfigGuard;

    impl Drop for ConfigGuard {
        fn drop(&mut self) {
            set_mgr(Up::null());
        }
    }

    /// The configuration with defaults only: a configuration manager that is
    /// never loaded, so it reads no file and every option has its default.
    fn config_defaults() -> ConfigGuard {
        set_mgr(upcast!(
            make_unique_cyclic(LuaConfigManager::new),
            dyn IConfigManager
        ));
        ConfigGuard
    }
}

#[test]
fn surface_commit_test_cursor_reused_after_null_buffer_releases_on_deselection() {
    use hyperwm_compositor::desktop::view::wl_surface::WlSurface as DesktopWlSurface;
    use hyperwm_compositor::pointer::pointer_manager::PointerManager;
    use hyperwm_compositor::protocols::core::seat::CursorSurfaceRole;

    let t = SurfaceCommitTest::set_up();
    let surf = t.surface();
    surf.role.set(upcast!(
        make_shared(CursorSurfaceRole::default()),
        dyn ISurfaceRole
    ));
    let wl_surface = DesktopWlSurface::create();
    wl_surface.assign(surf.clone());
    // The pointer manager is built with `make_unique_cyclic` (its hooks need a shared `this`).
    let pointer = hyperwm_utils::memory::make_unique_cyclic(PointerManager::new);
    pointer.set_cursor_surface(wl_surface.clone(), Vector2D::default());
    t.attach(&surf, Some(&t.buffer()));

    t.attach(&surf, None);
    assert!(surf.mapped.get());
    let replacement = t.buffer();
    t.attach(&surf, Some(&replacement));
    pointer.set_cursor_surface(wl_surface.clone(), Vector2D::default());
    assert!(surf.mapped.get());
    assert!(replacement.locked());

    pointer.set_cursor_surface(Sp::null(), Vector2D::default());
    assert!(!surf.mapped.get());
    assert!(!replacement.locked());
    assert_eq!(replacement.releases.get(), 1);
}

/// A parent-only commit notifies placement observers
/// for one parameter (1: set_position, 2: place_above, 3: place_below).
fn parent_only_commit_notifies_placement_observers(param: u32) {
    let t = SurfaceCommitTest::set_up();
    let parent = t.surface();
    let child = t.surface();
    let (_sub, id) = t.subsurface(&child, &parent);
    t.attach(&parent, Some(&t.buffer()));
    parent.map();
    if param == 2 {
        t.request(id, 3, &[parent.id()]); // Start below the parent for place_above.
    }
    t.attach(&child, Some(&t.buffer()));
    t.commit(&parent);
    assert!(child.mapped.get());

    let parent_commits = counter();
    let child_commits = counter();
    let pc = parent_commits.clone();
    let cc = child_commits.clone();
    let _parent_listener = parent.events.commit.listen(move |_| pc.set(pc.get() + 1));
    let _child_listener = child.events.commit.listen(move |_| cc.set(cc.get() + 1));
    t.commit(&parent);
    assert_eq!(parent_commits.get(), 0);
    assert_eq!(child_commits.get(), 0);

    if param == 1 {
        t.request(id, 1, &[12, 24]); // set_position
    } else {
        t.request(id, param, &[parent.id()]); // place_above / place_below
    }
    assert_eq!(parent_commits.get(), 0);
    assert_eq!(child_commits.get(), 0);

    // Placement is parent-buffered; no child commit should be necessary.
    t.commit(&parent);
    assert_eq!(parent_commits.get(), 1);
    assert_eq!(child_commits.get(), 1);
    t.commit(&parent);
    assert_eq!(parent_commits.get(), 1);
    assert_eq!(child_commits.get(), 1);
}

#[test]
fn subsurface_placement_test_parent_only_commit_notifies_placement_observers() {
    // every placement request kind (1, 2 and 3)
    for param in [1, 2, 3] {
        parent_only_commit_notifies_placement_observers(param);
    }
}

#[test]
fn surface_commit_test_placement_on_synchronized_parent_propagates_after_parent_commit() {
    let t = SurfaceCommitTest::set_up();
    let root = t.surface();
    let parent = t.surface();
    let child = t.surface();
    let (_parent_sub, _parent_id) = t.subsurface(&parent, &root);
    let (_child_sub, child_id) = t.subsurface(&child, &parent);
    t.attach(&root, Some(&t.buffer()));
    root.map();
    t.attach(&parent, Some(&t.buffer()));
    t.attach(&child, Some(&t.buffer()));
    t.commit(&root);
    assert!(parent.mapped.get());
    assert!(child.mapped.get());

    let parent_commits = counter();
    let child_commits = counter();
    let pc = parent_commits.clone();
    let cc = child_commits.clone();
    let _parent_listener = parent.events.commit.listen(move |_| pc.set(pc.get() + 1));
    let _child_listener = child.events.commit.listen(move |_| cc.set(cc.get() + 1));
    t.request(child_id, 1, &[12, 24]);
    t.commit(&root);
    assert_eq!(parent_commits.get(), 0);
    assert_eq!(child_commits.get(), 0);

    t.commit(&parent);
    assert_eq!(parent_commits.get(), 0);
    assert_eq!(child_commits.get(), 0);
    t.commit(&root);
    assert_eq!(parent_commits.get(), 1);
    assert_eq!(child_commits.get(), 1);
}

#[test]
fn surface_commit_test_input_rectangle_does_not_rearm_empty_popup_commits() {
    use hyperwm_compositor::protocols::input_method_v2::InputMethodPopupV2;
    use hyperwm_utils::math::CBox;

    let t = SurfaceCommitTest::set_up();
    let surf = t.surface();
    let id = t.next_id();
    let popup = make_shared_cyclic(|this| {
        InputMethodPopupV2::new(
            this,
            hyperwm_protocols::input_method_unstable_v2::ZwpInputPopupSurfaceV2::new(
                &t.raw.client(),
                1,
                id,
            ),
            Sp::null(),
            surf.clone(),
        )
    });
    t.attach(&surf, Some(&t.buffer()));
    assert!(popup.mapped.get());

    let commits = counter();
    let c = commits.clone();
    let p = popup.downgrade();
    let _listener = popup.events.commit.listen(move |_| {
        c.set(c.get() + 1);
        // the input popup's commit sends the current rectangle back to the client.
        p.pin()
            .send_input_rectangle(CBox::new(0.0, 0.0, 16.0, 16.0));
    });

    popup.send_input_rectangle(CBox::new(0.0, 0.0, 16.0, 16.0));
    t.commit(&surf);
    t.commit(&surf);
    assert_eq!(commits.get(), 0);

    t.request(surf.id(), 2, &[0, 0, 16, 16]); // wl_surface.damage
    t.commit(&surf);
    assert_eq!(commits.get(), 1);
    t.commit(&surf);
    assert_eq!(commits.get(), 1);
}
