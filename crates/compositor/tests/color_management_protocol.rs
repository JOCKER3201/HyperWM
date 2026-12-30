// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Exercise real requests on a private display and socketpair, without
// starting a compositor session. Version 1 supplies the description identity
// in ready.
//
// The test target is `color_management_protocol` because `color_management` is the target of the helpers' colour management tests (docs/DESKTOP.md, section 7).
// Test names are `<suite>_<name>`; parameterized cases run every parameter in one test, each on a fresh fixture.
// Float comparisons are within 4 ULPs of `f32`.
//
// Further tests of the protocol (unit protocols-output) follow: every
// request, event, error and lifetime path of the colour management protocol
// (src/protocols/color_management.rs), with expected values from
// color-management-v1.xml.

mod common;
mod desktop_state_support;
mod surface_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::{Fixture, Globals, RawClient};
use hyperwm_compositor::helpers::cm::color_management::{
    ImageDescription, PImageDescription, Primaries, TransferFunction,
    convert_transfer_function_from_wp,
};
use hyperwm_compositor::protocols::color_management::{
    ColorManagementProtocol, PROTO_COLOR_MANAGEMENT,
};
use hyperwm_compositor::protocols::wayland_protocol::IWaylandProtocol;
use hyperwm_protocols as server;
use hyperwm_protocols::color_management_v1::WpColorManagerV1TransferFunction;
use hyperwm_test_client::client::{color_management_v1 as cm, wayland};
use hyperwm_utils::memory::{Sp, make_unique_cyclic};
use surface_support::{Client, Env, create_surface};

/// Float equality within 4 ULPs.
fn float_eq(a: f32, b: f32) -> bool {
    if a == b {
        return true;
    }
    let (ia, ib) = (a.to_bits() as i32, b.to_bits() as i32);
    (ia - ib).unsigned_abs() <= 4
}

/// `ColorManagementTest`.
struct ColorManagementTest {
    raw: RawClient,
    next_id: Cell<u32>,
    // Dropped last: the display outlives the client.
    fixture: Fixture,
}

impl ColorManagementTest {
    /// `SetUp`.
    fn set_up() -> ColorManagementTest {
        let fixture = Fixture::new(Globals::default());
        let raw = fixture.raw_client();
        PROTO_COLOR_MANAGEMENT.set(make_unique_cyclic(|this| {
            ColorManagementProtocol::new(
                this,
                &server::color_management_v1::WP_COLOR_MANAGER_V1_INTERFACE,
                1,
                "color-management-test",
            )
        }));
        assert!(PROTO_COLOR_MANAGEMENT.pin().get_global().is_some());
        PROTO_COLOR_MANAGEMENT
            .pin()
            .bind_manager(&raw.client(), 1, 2);
        assert!(raw.client().get_object(2).is_some());
        ColorManagementTest {
            raw,
            next_id: Cell::new(3),
            fixture,
        }
    }

    /// `send_request`: `[object, size << 16 | opcode, args...]`.
    fn send_request(&self, request: &[u32]) {
        let opcode = request[1] & 0xFFFF;
        assert_eq!((request[1] >> 16) as usize, request.len() * 4);
        self.raw.request(request[0], opcode, &request[2..]);
    }

    /// `read_description`: manager advertisements and wl_display.delete_id can
    /// precede ready. Every expected event has either no payload or one
    /// uint32_t.
    fn read_description(&self, id: u32) -> PImageDescription {
        for event in self.raw.read_events() {
            assert!(
                !(event.object_id == 1 && event.opcode == 0),
                "Wayland protocol error"
            );
            assert!(event.payload.len() <= 1);
            if event.object_id != id {
                continue;
            }

            assert_eq!(event.opcode, 1, "Expected image description ready");
            assert_eq!(event.payload.len(), 1);
            assert_ne!(event.payload[0], 0);
            let description = ImageDescription::from_id(event.payload[0] as u64);
            assert!(description.valid());
            return description;
        }

        panic!("No ready event for image description {id}");
    }

    /// `create_parametric`.
    fn create_parametric(
        &self,
        tf: WpColorManagerV1TransferFunction,
        luminances: Option<[u32; 3]>,
        luminances_first: bool,
    ) -> PImageDescription {
        let creator_id = self.next_id.get();
        let description_id = creator_id + 1;
        self.next_id.set(creator_id + 2);
        // Manager opcode 5 creates params; params opcodes 3/1/5 set primaries/TF/luminances.
        self.send_request(&[2, (12 << 16) | 5, creator_id]);
        self.send_request(&[
            creator_id,
            (12 << 16) | 3,
            server::color_management_v1::WpColorManagerV1Primaries::SRGB.0,
        ]);
        if let Some(l) = luminances
            && luminances_first
        {
            self.send_request(&[creator_id, (20 << 16) | 5, l[0], l[1], l[2]]);
        }
        self.send_request(&[creator_id, (12 << 16) | 1, tf.0]);
        if let Some(l) = luminances
            && !luminances_first
        {
            self.send_request(&[creator_id, (20 << 16) | 5, l[0], l[1], l[2]]);
        }
        // Params opcode 0 consumes the creator and creates the image description.
        self.send_request(&[creator_id, 12 << 16, description_id]);
        let description = self.read_description(description_id);
        assert_eq!(
            description.pin().value().transfer_function,
            convert_transfer_function_from_wp(tf)
        );
        assert!(!description.pin().value().is_windows);
        description
    }
}

impl Drop for ColorManagementTest {
    /// `TearDown`: resource destruction callbacks must still see the test
    /// protocol.
    fn drop(&mut self) {
        self.fixture.display.destroy_clients();
        PROTO_COLOR_MANAGEMENT.reset();
    }
}

/// `expect_luminances`.
fn expect_luminances(description: &PImageDescription, min: f32, max: u32, reference: u32) {
    assert!(description.valid());
    let d = description.pin();
    let settings = d.value();
    assert!(
        float_eq(settings.luminances.min, min),
        "{} != {min}",
        settings.luminances.min
    );
    assert_eq!(settings.luminances.max, max);
    assert_eq!(settings.luminances.reference, reference);
    assert!(float_eq(settings.get_tf_min_luminance(-1.0), min));
    assert!(float_eq(settings.get_tf_max_luminance(-1), max as f32));
    assert!(float_eq(
        settings.get_tf_ref_luminance(-1),
        reference as f32
    ));
}

#[test]
fn color_management_test_omitted_linear_luminances_use_sdr_defaults() {
    let t = ColorManagementTest::set_up();
    let description =
        t.create_parametric(WpColorManagerV1TransferFunction::EXT_LINEAR, None, false);
    expect_luminances(&description, 0.2, 80, 80);
}

// Parameterized over the request order.
#[test]
fn color_management_order_test_explicit_linear_luminances() {
    for luminances_first in [false, true] {
        let t = ColorManagementTest::set_up();
        let description = t.create_parametric(
            WpColorManagerV1TransferFunction::EXT_LINEAR,
            Some([0, 10000, 203]),
            luminances_first,
        );
        expect_luminances(&description, 0.0, 10000, 203);
    }
}

#[test]
fn color_management_order_test_explicit_linear_nonzero_minimum() {
    for luminances_first in [false, true] {
        let t = ColorManagementTest::set_up();
        let description = t.create_parametric(
            WpColorManagerV1TransferFunction::EXT_LINEAR,
            Some([2500, 400, 120]),
            luminances_first,
        );
        expect_luminances(&description, 0.25, 400, 120);
    }
}

#[test]
fn color_management_order_test_explicit_linear_defaults_match_omitted_description() {
    for luminances_first in [false, true] {
        let t = ColorManagementTest::set_up();
        let omitted =
            t.create_parametric(WpColorManagerV1TransferFunction::EXT_LINEAR, None, false);
        let explicit_defaults = t.create_parametric(
            WpColorManagerV1TransferFunction::EXT_LINEAR,
            Some([2000, 80, 80]),
            luminances_first,
        );
        expect_luminances(&explicit_defaults, 0.2, 80, 80);
        assert_eq!(omitted.pin().id(), explicit_defaults.pin().id());
    }
}

#[test]
fn color_management_test_windows_sc_rgb_keeps_fixed_encoding() {
    let t = ColorManagementTest::set_up();
    t.send_request(&[2, (12 << 16) | 6, 3]);
    let description = t.read_description(3);
    let d = description.pin();
    let settings = d.value();
    assert!(settings.is_windows);
    assert_eq!(settings.transfer_function, TransferFunction::ExtLinear);
    assert!(settings.primaries_name_set);
    assert_eq!(settings.primaries_named, Primaries::Srgb);
    // Stored metadata retains its default minimum, but Windows encoding starts at zero.
    assert!(float_eq(settings.luminances.min, 0.2));
    assert_eq!(settings.luminances.max, 80);
    assert_eq!(settings.luminances.reference, 203);
    assert!(float_eq(settings.get_tf_min_luminance(-1.0), 0.0));
    assert!(float_eq(settings.get_tf_max_luminance(-1), 80.0));
    assert!(float_eq(settings.get_tf_ref_luminance(-1), 203.0));
}

#[test]
fn color_management_test_omitted_pq_luminances_keep_hdr_defaults() {
    let t = ColorManagementTest::set_up();
    let description = t.create_parametric(WpColorManagerV1TransferFunction::ST2084_PQ, None, false);
    expect_luminances(&description, 0.005, 10000, 203);
}

#[test]
fn color_management_test_omitted_hlg_luminances_keep_hdr_defaults() {
    let t = ColorManagementTest::set_up();
    let description = t.create_parametric(WpColorManagerV1TransferFunction::HLG, None, false);
    expect_luminances(&description, 0.005, 1000, 203);
}

// ---------------------------------------------------------------------------
// HyperWM's own tests (unit protocols-output)
// ---------------------------------------------------------------------------

/// The surface environment plus `PROTO::color_management` at `version`
/// (debug as asked); clients first on drop.
struct Cm {
    env: Env,
    client: Client,
    _options:
        std::collections::HashMap<String, hyperwm_compositor::config::config_value::ConfigSlotRef>,
}

struct CmTeardown(hyperwm_wayland_server::Display);

impl Drop for CmTeardown {
    fn drop(&mut self) {
        self.0.destroy_clients();
        PROTO_COLOR_MANAGEMENT.reset();
    }
}

fn cm_env(version: u32, debug: bool) -> (Cm, CmTeardown) {
    let env = Env::new();
    // the default image description and the preferred one read options
    let options = desktop_state_support::serve_options(&[]);
    PROTO_COLOR_MANAGEMENT.set(make_unique_cyclic(|this| {
        ColorManagementProtocol::new_debug(
            this,
            &server::color_management_v1::WP_COLOR_MANAGER_V1_INTERFACE,
            version,
            "ColorManagement",
            debug,
        )
    }));
    let display = env.display.clone();
    let client = env.connect();
    (
        Cm {
            env,
            client,
            _options: options,
        },
        CmTeardown(display),
    )
}

/// What a manager announced.
#[derive(Default)]
struct Announced {
    features: RefCell<Vec<u32>>,
    primaries: RefCell<Vec<u32>>,
    tfs: RefCell<Vec<u32>>,
    intents: RefCell<Vec<u32>>,
    done: Cell<u32>,
}

impl Cm {
    fn roundtrip(&self) {
        self.env.roundtrip(&self.client);
    }

    fn manager(&self, version: u32) -> (Sp<cm::CcWpColorManagerV1>, Rc<Announced>) {
        let manager = cm::CcWpColorManagerV1::new(
            self.client
                .bind(&cm::WP_COLOR_MANAGER_V1_INTERFACE, version),
        );
        let a = Rc::new(Announced::default());
        let x = a.clone();
        manager.set_supported_feature(move |_, f| x.features.borrow_mut().push(f.0));
        let x = a.clone();
        manager.set_supported_primaries_named(move |_, p| x.primaries.borrow_mut().push(p.0));
        let x = a.clone();
        manager.set_supported_tf_named(move |_, t| x.tfs.borrow_mut().push(t.0));
        let x = a.clone();
        manager.set_supported_intent(move |_, i| x.intents.borrow_mut().push(i.0));
        let x = a.clone();
        manager.set_done(move |_| x.done.set(x.done.get() + 1));
        self.roundtrip();
        (manager, a)
    }

    fn expect_error(&self) -> (u32, u32, String) {
        self.env.expect_error(&self.client)
    }
}

/// The ready/failed state of a client image description.
#[derive(Default)]
struct DescriptionEvents {
    ready: Cell<Option<u64>>,
    failed: RefCell<Option<(u32, String)>>,
}

fn watch(description: &cm::CcWpImageDescriptionV1) -> Rc<DescriptionEvents> {
    let e = Rc::new(DescriptionEvents::default());
    let x = e.clone();
    description.set_ready(move |_, id| x.ready.set(Some(id as u64)));
    let x = e.clone();
    description.set_ready2(move |_, hi, lo| x.ready.set(Some(((hi as u64) << 32) | lo as u64)));
    let x = e.clone();
    description
        .set_failed(move |_, cause, msg| *x.failed.borrow_mut() = Some((cause.0, msg.to_owned())));
    e
}

use server::color_management_v1::{
    WpColorManagerV1Feature as F, WpColorManagerV1Primaries as P,
    WpColorManagerV1RenderIntent as I, WpColorManagerV1TransferFunction as T,
};

#[test]
fn color_management_manager_v1_announces_the_supported_features() {
    let (c, _t) = cm_env(1, false);
    let (_m, a) = c.manager(1);
    assert_eq!(
        *a.features.borrow(),
        vec![
            F::PARAMETRIC.0,
            F::SET_PRIMARIES.0,
            F::SET_LUMINANCES.0,
            F::WINDOWS_SCRGB.0,
            F::SET_MASTERING_DISPLAY_PRIMARIES.0,
            F::EXTENDED_TARGET_VOLUME.0,
        ]
    );
    assert_eq!(
        *a.primaries.borrow(),
        vec![
            P::SRGB.0,
            P::BT2020.0,
            P::PAL_M.0,
            P::PAL.0,
            P::NTSC.0,
            P::GENERIC_FILM.0,
            P::DCI_P3.0,
            P::DISPLAY_P3.0,
            P::ADOBE_RGB.0,
            P::CIE1931_XYZ.0,
        ]
    );
    assert_eq!(
        *a.tfs.borrow(),
        vec![
            T::SRGB.0,
            T::EXT_SRGB.0,
            T::GAMMA22.0,
            T::GAMMA28.0,
            T::EXT_LINEAR.0,
            T::ST2084_PQ.0,
            T::HLG.0,
            T::BT1886.0,
            T::ST240.0,
            T::LOG_100.0,
            T::LOG_316.0,
            T::XVYCC.0,
            T::ST428.0,
        ]
    );
    assert_eq!(*a.intents.borrow(), vec![I::PERCEPTUAL.0]);
    assert_eq!(a.done.get(), 1);
}

#[test]
fn color_management_manager_v3_debug_announces_more() {
    let (c, _t) = cm_env(3, true);
    let (_m, a) = c.manager(3);
    let features = a.features.borrow().clone();
    assert!(features.contains(&F::WINDOWS_BT2100.0));
    assert!(features.contains(&F::ICC_V2_V4.0));
    assert!(features.contains(&F::SET_TF_POWER.0));
    let tfs = a.tfs.borrow().clone();
    assert_eq!(tfs[0], T::COMPOUND_POWER_2_4.0);
    assert!(!tfs.contains(&T::SRGB.0));
    assert!(!tfs.contains(&T::EXT_SRGB.0));
    assert_eq!(
        *a.intents.borrow(),
        vec![
            I::PERCEPTUAL.0,
            I::RELATIVE.0,
            I::SATURATION.0,
            I::ABSOLUTE.0,
            I::RELATIVE_BPC.0,
            I::ABSOLUTE_NO_ADAPTATION.0,
        ]
    );
    assert_eq!(a.done.get(), 1);
}

#[test]
fn color_management_is_client_cm_aware_follows_managers() {
    let (c, _t) = cm_env(1, false);
    let server_client = c.client.tc.server_client.clone();
    assert!(
        !PROTO_COLOR_MANAGEMENT
            .pin()
            .is_client_cm_aware(&server_client)
    );
    let (m, _a) = c.manager(1);
    assert!(
        PROTO_COLOR_MANAGEMENT
            .pin()
            .is_client_cm_aware(&server_client)
    );
    m.send_destroy();
    c.roundtrip();
    // destroy is the generated default: the manager stays until the client goes
    assert!(
        PROTO_COLOR_MANAGEMENT
            .pin()
            .is_client_cm_aware(&server_client)
    );
}

#[test]
fn color_management_surface_set_and_unset_image_description() {
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let (surface, surf) = create_surface(&c.env, &c.client, &compositor);
    let cm_surface =
        cm::CcWpColorManagementSurfaceV1::new(m.send_get_surface(&surface).expect("get_surface"));
    c.roundtrip();
    assert!(surf.color_management.valid());
    let server_cm = surf.color_management.get().lock();
    assert!(!server_cm.has_image_description());
    assert!(!server_cm.is_hdr());

    // a PQ description
    let creator = cm::CcWpImageDescriptionCreatorParamsV1::new(
        m.send_create_parametric_creator().expect("creator"),
    );
    creator.send_set_tf_named(cm::WpColorManagerV1TransferFunction::ST2084_PQ);
    creator.send_set_primaries_named(cm::WpColorManagerV1Primaries::BT2020);
    let description = cm::CcWpImageDescriptionV1::new(creator.send_create().expect("create"));
    let events = watch(&description);
    c.roundtrip();
    assert!(events.ready.get().is_some());

    cm_surface
        .send_set_image_description(&description, cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
    c.roundtrip();
    // double-buffered state: wl_surface.commit applies it
    assert!(!server_cm.has_image_description());
    surface.send_commit();
    c.roundtrip();
    assert!(server_cm.has_image_description());
    assert!(server_cm.is_hdr());
    assert_eq!(
        server_cm.image_description().transfer_function,
        TransferFunction::St2084Pq
    );
    assert!(server_cm.needs_hdr_metadata_update());
    server_cm.set_hdr_metadata(&Default::default());
    assert!(!server_cm.needs_hdr_metadata_update());

    cm_surface.send_unset_image_description();
    c.roundtrip();
    assert!(server_cm.has_image_description());
    surface.send_commit();
    c.roundtrip();
    assert!(!server_cm.has_image_description());
    assert!(!server_cm.is_hdr());

    drop(server_cm);
    cm_surface.send_destroy();
    c.roundtrip();
    // destroy is an unset, applied by the next commit
    assert!(surf.color_management.valid());
    surface.send_commit();
    c.roundtrip();
    assert!(!surf.color_management.valid());
}

#[test]
fn color_management_second_surface_exists() {
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let (surface, _surf) = create_surface(&c.env, &c.client, &compositor);
    let _first = m.send_get_surface(&surface);
    let _second = m.send_get_surface(&surface);
    let (id, code, message) = c.expect_error();
    assert_eq!(id, m.proxy().unwrap().id());
    assert_eq!(
        code,
        server::color_management_v1::WpColorManagerV1Error::SURFACE_EXISTS.0
    );
    assert_eq!(message, "CM Surface already exists");
}

#[test]
fn color_management_set_image_description_render_intent_and_unknown() {
    // an unsupported render intent
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let (surface, _surf) = create_surface(&c.env, &c.client, &compositor);
    let cm_surface =
        cm::CcWpColorManagementSurfaceV1::new(m.send_get_surface(&surface).expect("get_surface"));
    let description =
        cm::CcWpImageDescriptionV1::new(m.send_create_windows_scrgb().expect("scrgb"));
    cm_surface.send_set_image_description(&description, cm::WpColorManagerV1RenderIntent::RELATIVE);
    let (id, code, message) = c.expect_error();
    assert_eq!(id, cm_surface.proxy().unwrap().id());
    assert_eq!(
        code,
        server::color_management_v1::WpColorManagementSurfaceV1Error::RENDER_INTENT.0
    );
    assert_eq!(message, "Unsupported render intent");
}

#[test]
fn color_management_scrgb_and_windows_bt2100_descriptions() {
    let (c, _t) = cm_env(3, false);
    let (m, _a) = c.manager(3);
    let scrgb = cm::CcWpImageDescriptionV1::new(m.send_create_windows_scrgb().expect("scrgb"));
    let s_events = watch(&scrgb);
    let bt2100 = cm::CcWpImageDescriptionV1::new(m.send_create_windows_bt2100().expect("bt2100"));
    let b_events = watch(&bt2100);
    c.roundtrip();
    let s = ImageDescription::from_id(s_events.ready.get().expect("ready2"));
    assert!(s.pin().value().is_windows);
    assert_eq!(
        s.pin().value().transfer_function,
        TransferFunction::ExtLinear
    );
    let b = ImageDescription::from_id(b_events.ready.get().expect("ready2"));
    assert_eq!(
        b.pin().value().transfer_function,
        TransferFunction::St2084Pq
    );
    assert_ne!(s.pin().id(), b.pin().id());
}

#[test]
fn color_management_get_information_only_where_allowed() {
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let description =
        cm::CcWpImageDescriptionV1::new(m.send_create_windows_scrgb().expect("scrgb"));
    c.roundtrip();
    let _info = description.send_get_information();
    let (id, code, message) = c.expect_error();
    assert_eq!(id, description.proxy().unwrap().id());
    assert_eq!(
        code,
        server::color_management_v1::WpImageDescriptionV1Error::NO_INFORMATION.0
    );
    assert_eq!(
        message,
        "Image descriptions doesn't allow get_information request"
    );
}

/// The information events of one get_information.
#[derive(Default)]
struct Info {
    primaries: RefCell<Option<[i32; 8]>>,
    primaries_named: Cell<Option<u32>>,
    tf_named: Cell<Option<u32>>,
    tf_power: Cell<Option<u32>>,
    luminances: Cell<Option<(u32, u32, u32)>>,
    target_primaries: RefCell<Option<[i32; 8]>>,
    target_luminance: Cell<Option<(u32, u32)>>,
    max_cll: Cell<Option<u32>>,
    max_fall: Cell<Option<u32>>,
    done: Cell<bool>,
}

fn watch_info(info: &cm::CcWpImageDescriptionInfoV1) -> Rc<Info> {
    let i = Rc::new(Info::default());
    let x = i.clone();
    info.set_primaries(move |_, a, b, c, d, e, f, g, h| {
        *x.primaries.borrow_mut() = Some([a, b, c, d, e, f, g, h])
    });
    let x = i.clone();
    info.set_primaries_named(move |_, p| x.primaries_named.set(Some(p.0)));
    let x = i.clone();
    info.set_tf_named(move |_, t| x.tf_named.set(Some(t.0)));
    let x = i.clone();
    info.set_tf_power(move |_, p| x.tf_power.set(Some(p)));
    let x = i.clone();
    info.set_luminances(move |_, a, b, c| x.luminances.set(Some((a, b, c))));
    let x = i.clone();
    info.set_target_primaries(move |_, a, b, c, d, e, f, g, h| {
        *x.target_primaries.borrow_mut() = Some([a, b, c, d, e, f, g, h])
    });
    let x = i.clone();
    info.set_target_luminance(move |_, a, b| x.target_luminance.set(Some((a, b))));
    let x = i.clone();
    info.set_target_max_cll(move |_, v| x.max_cll.set(Some(v)));
    let x = i.clone();
    info.set_target_max_fall(move |_, v| x.max_fall.set(Some(v)));
    let x = i.clone();
    info.set_done(move |_| x.done.set(true));
    i
}

#[test]
fn color_management_feedback_preferred_and_information() {
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let (surface, _surf) = create_surface(&c.env, &c.client, &compositor);
    let feedback = cm::CcWpColorManagementSurfaceFeedbackV1::new(
        m.send_get_surface_feedback(&surface).expect("feedback"),
    );
    let preferred =
        cm::CcWpImageDescriptionV1::new(feedback.send_get_preferred().expect("preferred"));
    let events = watch(&preferred);
    c.roundtrip();
    let id = events.ready.get().expect("ready");
    // no monitor: the compositor's preferred description (BT.709 primaries)
    let d = ImageDescription::from_id(id);
    assert_eq!(
        d.pin().value().primaries,
        hyperwm_compositor::helpers::cm::color_management::color_primaries::BT709
    );

    let info = cm::CcWpImageDescriptionInfoV1::new(preferred.send_get_information().expect("info"));
    let i = watch_info(&info);
    c.roundtrip();
    assert!(i.done.get());
    // BT.709 primaries * 1000000
    assert_eq!(
        *i.primaries.borrow(),
        Some([
            640000, 330000, 300000, 600000, 150000, 60000, 312700, 329000
        ])
    );
    // the default description (gamma 2.2) has no named primaries set
    assert_eq!(i.primaries_named.get(), None);
    assert_eq!(i.tf_named.get(), Some(T::GAMMA22.0));
    assert_eq!(i.tf_power.get(), None);
    assert_eq!(i.luminances.get(), Some((2000, 80, 80)));
    // no mastering primaries: the target is the primaries
    assert_eq!(*i.target_primaries.borrow(), *i.primaries.borrow());
    assert_eq!(i.target_luminance.get(), Some((2000, 80)));
    assert_eq!(i.max_cll.get(), None);
    assert_eq!(i.max_fall.get(), None);

    // the parametric variant answers too
    let parametric = cm::CcWpImageDescriptionV1::new(
        feedback
            .send_get_preferred_parametric()
            .expect("preferred parametric"),
    );
    let pevents = watch(&parametric);
    c.roundtrip();
    assert_eq!(pevents.ready.get(), Some(id));
}

#[test]
fn color_management_feedback_after_surface_destroyed_is_inert() {
    for parametric in [false, true] {
        let (c, _t) = cm_env(1, false);
        let (m, _a) = c.manager(1);
        let compositor = c.client.compositor();
        let (surface, surf) = create_surface(&c.env, &c.client, &compositor);
        let feedback = cm::CcWpColorManagementSurfaceFeedbackV1::new(
            m.send_get_surface_feedback(&surface).expect("feedback"),
        );
        c.roundtrip();
        drop(surf);
        surface.send_destroy();
        let _d = if parametric {
            feedback.send_get_preferred_parametric()
        } else {
            feedback.send_get_preferred()
        };
        let (id, code, message) = c.expect_error();
        assert_eq!(id, feedback.proxy().unwrap().id());
        assert_eq!(
            code,
            server::color_management_v1::WpColorManagementSurfaceFeedbackV1Error::INERT.0
        );
        assert_eq!(message, "Surface is inert");
    }
}

#[test]
fn color_management_preferred_changed_events() {
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let (surface, _surf) = create_surface(&c.env, &c.client, &compositor);
    let feedback = cm::CcWpColorManagementSurfaceFeedbackV1::new(
        m.send_get_surface_feedback(&surface).expect("feedback"),
    );
    let changed = Rc::new(RefCell::new(Vec::new()));
    let x = changed.clone();
    feedback.set_preferred_changed(move |_, id| x.borrow_mut().push(id));
    c.roundtrip();

    PROTO_COLOR_MANAGEMENT.pin().on_image_preferred_changed(7);
    c.roundtrip();
    assert_eq!(*changed.borrow(), vec![7]);

    // recheck_feedbacks sends only for a surface on exactly one output
    PROTO_COLOR_MANAGEMENT.pin().recheck_feedbacks();
    c.roundtrip();
    assert_eq!(*changed.borrow(), vec![7]);
}

#[test]
fn color_management_parametric_creator_errors() {
    type Step = fn(&cm::CcWpImageDescriptionCreatorParamsV1);
    let cases: Vec<(Step, u32, &str)> = vec![
        (
            |p| {
                p.send_set_tf_named(cm::WpColorManagerV1TransferFunction::GAMMA22);
                p.send_set_tf_named(cm::WpColorManagerV1TransferFunction::GAMMA22);
            },
            server::color_management_v1::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET.0,
            "Transfer function already set",
        ),
        (
            |p| p.send_set_tf_named(cm::WpColorManagerV1TransferFunction(99)),
            server::color_management_v1::WpImageDescriptionCreatorParamsV1Error::INVALID_TF.0,
            "Unsupported transfer function",
        ),
        (
            // the params interface's own unsupported_feature, not the manager's
            |p| p.send_set_tf_power(22000),
            server::color_management_v1::WpImageDescriptionCreatorParamsV1Error::UNSUPPORTED_FEATURE.0,
            "TF power is not supported",
        ),
        (
            |p| p.send_set_primaries_named(cm::WpColorManagerV1Primaries(42)),
            server::color_management_v1::WpImageDescriptionCreatorParamsV1Error::INVALID_PRIMARIES_NAMED.0,
            "Unsupported primaries",
        ),
        (
            |p| {
                p.send_set_primaries_named(cm::WpColorManagerV1Primaries::SRGB);
                p.send_set_primaries(1, 2, 3, 4, 5, 6, 7, 8);
            },
            server::color_management_v1::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET.0,
            "Primaries already set",
        ),
        (
            |p| p.send_set_luminances(5000, 0, 80),
            server::color_management_v1::WpImageDescriptionCreatorParamsV1Error::INVALID_LUMINANCE.0,
            "Invalid luminances",
        ),
        (
            |p| {
                p.send_set_luminances(0, 100, 80);
                p.send_set_luminances(0, 100, 80);
            },
            server::color_management_v1::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET.0,
            "Luminances already set",
        ),
        (
            |p| {
                p.send_set_mastering_display_primaries(1, 2, 3, 4, 5, 6, 7, 8);
                p.send_set_mastering_display_primaries(1, 2, 3, 4, 5, 6, 7, 8);
            },
            server::color_management_v1::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET.0,
            "Mastering primaries already set",
        ),
        (
            |p| p.send_set_mastering_luminance(20000, 1),
            server::color_management_v1::WpImageDescriptionCreatorParamsV1Error::INVALID_LUMINANCE.0,
            "Invalid luminances",
        ),
        (
            |p| {
                let _ = p.send_create();
            },
            server::color_management_v1::WpImageDescriptionCreatorParamsV1Error::INCOMPLETE_SET.0,
            "Missing required settings",
        ),
    ];
    for (step, code, message) in cases {
        let (c, _t) = cm_env(1, false);
        let (m, _a) = c.manager(1);
        let creator = cm::CcWpImageDescriptionCreatorParamsV1::new(
            m.send_create_parametric_creator().expect("creator"),
        );
        step(&creator);
        let (id, got_code, got_message) = c.expect_error();
        assert_eq!(id, creator.proxy().unwrap().id(), "{message}");
        assert_eq!(got_code, code, "{message}");
        assert_eq!(got_message, message);
    }
}

#[test]
fn color_management_parametric_creator_full_description_and_tf_power_in_debug() {
    let (c, _t) = cm_env(1, true);
    let (m, _a) = c.manager(1);
    let creator = cm::CcWpImageDescriptionCreatorParamsV1::new(
        m.send_create_parametric_creator().expect("creator"),
    );
    // set_tf_power sets the transfer function (set_tf_named as well would be already_set)
    creator.send_set_tf_power(24000);
    creator.send_set_primaries(
        680000, 320000, 265000, 690000, 150000, 60000, 312700, 329000,
    );
    creator.send_set_luminances(500, 400, 100);
    creator.send_set_mastering_display_primaries(
        700000, 300000, 200000, 700000, 100000, 50000, 312700, 329000,
    );
    creator.send_set_mastering_luminance(100, 1000);
    creator.send_set_max_cll(800);
    creator.send_set_max_fall(300);
    let description = cm::CcWpImageDescriptionV1::new(creator.send_create().expect("create"));
    let events = watch(&description);
    c.roundtrip();
    let d = ImageDescription::from_id(events.ready.get().expect("ready"));
    let v = d.pin().value().clone();
    assert_eq!(v.transfer_function, TransferFunction::Gamma22);
    assert!(float_eq(v.transfer_function_power, 2.4));
    assert!(!v.primaries_name_set);
    assert!((v.primaries.red.x - 0.68).abs() < 1e-6);
    assert!((v.primaries.white.y - 0.329).abs() < 1e-6);
    assert!(float_eq(v.luminances.min, 0.05));
    assert_eq!(v.luminances.max, 400);
    assert_eq!(v.luminances.reference, 100);
    assert!((v.mastering_primaries.red.x - 0.7).abs() < 1e-6);
    assert!(float_eq(v.mastering_luminances.min, 0.01));
    assert_eq!(v.mastering_luminances.max, 1000);
    assert_eq!(v.max_cll, 800);
    assert_eq!(v.max_fall, 300);
    // the creator is consumed
    assert!(c.client.tc.conn.protocol_error().is_none());
}

#[test]
fn color_management_tf_power_out_of_range_in_debug() {
    let (c, _t) = cm_env(1, true);
    let (m, _a) = c.manager(1);
    let creator = cm::CcWpImageDescriptionCreatorParamsV1::new(
        m.send_create_parametric_creator().expect("creator"),
    );
    creator.send_set_tf_power(5000);
    let (id, code, message) = c.expect_error();
    assert_eq!(id, creator.proxy().unwrap().id());
    assert_eq!(
        code,
        server::color_management_v1::WpImageDescriptionCreatorParamsV1Error::INVALID_TF.0
    );
    assert_eq!(message, "Power should be between 1.0 and 10.0");
}

#[test]
fn color_management_icc_creator_needs_debug() {
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let _creator = m.send_create_icc_creator();
    let (id, code, message) = c.expect_error();
    assert_eq!(id, m.proxy().unwrap().id());
    assert_eq!(
        code,
        server::color_management_v1::WpColorManagerV1Error::UNSUPPORTED_FEATURE.0
    );
    assert_eq!(message, "ICC profiles are not supported");
}

#[test]
fn color_management_icc_creator_in_debug() {
    // incomplete without a file
    let (c, _t) = cm_env(1, true);
    let (m, _a) = c.manager(1);
    let creator = cm::CcWpImageDescriptionCreatorIccV1::new(
        m.send_create_icc_creator().expect("icc creator"),
    );
    let _d = creator.send_create();
    let (id, code, message) = c.expect_error();
    assert_eq!(id, creator.proxy().unwrap().id());
    assert_eq!(
        code,
        server::color_management_v1::WpImageDescriptionCreatorParamsV1Error::INCOMPLETE_SET.0
    );
    assert_eq!(message, "Missing required settings");
    drop(c);

    // with a file: a description of the creator's (default) settings
    let (c, _t2) = cm_env(1, true);
    let (m, _a) = c.manager(1);
    let creator = cm::CcWpImageDescriptionCreatorIccV1::new(
        m.send_create_icc_creator().expect("icc creator"),
    );
    let (reader, _writer) = surface_support::pipe();
    creator.send_set_icc_file(std::os::fd::AsFd::as_fd(&reader), 0, 128);
    let description = cm::CcWpImageDescriptionV1::new(creator.send_create().expect("create"));
    let events = watch(&description);
    c.roundtrip();
    assert!(events.ready.get().is_some());
    assert!(events.failed.borrow().is_none());
}

#[test]
fn color_management_from_reference_finds_no_description() {
    // HyperWM never creates wp_image_description_reference_v1 objects and
    // no image description stores itself as its wrapper's data, so
    // from_reference finds nothing (get_image_description then fails with
    // "Reference image description was not found").
    use hyperwm_compositor::protocols::color_management::ColorManagementImageDescription;

    let (c, _t) = cm_env(3, false);
    let (m, _a) = c.manager(3);
    let description =
        cm::CcWpImageDescriptionV1::new(m.send_create_windows_scrgb().expect("scrgb"));
    c.roundtrip();
    let resource = c.client.server_object(description.proxy().unwrap().id());
    assert!(!ColorManagementImageDescription::from_reference(&resource).valid());
    assert_eq!(PROTO_COLOR_MANAGEMENT.pin().image_descriptions().len(), 1);
}

#[test]
fn color_management_output_image_description_without_monitor_fails() {
    use hyperwm_compositor::protocols::core::output::WlOutputResource;

    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    // an object id that is no wl_output resource of ours: bind a wl_output
    // through a monitor-less protocol global
    let monitor = desktop_monitor();
    let protocol = hyperwm_utils::memory::make_shared_cyclic(|this| {
        hyperwm_compositor::protocols::core::output::WlOutputProtocol::new(
            this,
            &server::wayland::WL_OUTPUT_INTERFACE,
            4,
            "wl_output",
            monitor.clone(),
        )
    });
    protocol.self_.set(protocol.downgrade());
    c.roundtrip();
    let globals = c.client.tc.globals(&c.env.display).1;
    let output = wayland::CcWlOutput::new(hyperwm_test_client::harness::TestClient::bind(
        &c.client.registry,
        &globals,
        &wayland::WL_OUTPUT_INTERFACE,
        4,
    ));
    c.roundtrip();
    let server_output =
        WlOutputResource::from_resource(&c.client.server_object(output.proxy().unwrap().id()));
    assert!(server_output.valid());

    let cm_output =
        cm::CcWpColorManagementOutputV1::new(m.send_get_output(&output).expect("output"));
    let changed = Rc::new(Cell::new(0));
    let x = changed.clone();
    cm_output.set_image_description_changed(move |_| x.set(x.get() + 1));
    let first = cm::CcWpImageDescriptionV1::new(cm_output.send_get_image_description().expect("d"));
    let e1 = watch(&first);
    c.roundtrip();
    // the monitor exists: its image description
    assert!(e1.ready.get().is_some() || e1.failed.borrow().is_some());

    PROTO_COLOR_MANAGEMENT
        .pin()
        .on_monitor_image_description_changed(monitor.downgrade());
    c.roundtrip();
    assert_eq!(changed.get(), 1);

    // the global goes: the cm output is inert
    protocol.remove();
    let second =
        cm::CcWpImageDescriptionV1::new(cm_output.send_get_image_description().expect("d"));
    let e2 = watch(&second);
    c.roundtrip();
    assert_eq!(
        e2.failed.borrow().clone(),
        Some((
            server::color_management_v1::WpImageDescriptionV1Cause::NO_OUTPUT.0,
            "No output".to_owned()
        ))
    );
    drop(protocol);
}

/// A monitor without an output whose image description is the default.
fn desktop_monitor() -> hyperwm_compositor::desktop::desktop_types::MonitorSp {
    use hyperwm_compositor::helpers::cm::color_management::get_default_image_description;
    use hyperwm_compositor::output::monitor::Monitor;
    let m = hyperwm_utils::memory::make_shared(Monitor::new(Sp::null()));
    m.self_.set(m.downgrade());
    m.name.set("CM-1".to_owned());
    m.image_description.set(get_default_image_description());
    m
}

// ---------------------------------------------------------------------------
// Conformance: readiness, double-buffered state, creator validation, output
// and feedback events, the preferred HDR description per monitor
// ---------------------------------------------------------------------------

/// `cm_env` with option overrides and, when asked, wl_subcompositor 1.
fn cm_env_with(
    version: u32,
    debug: bool,
    options: &[(
        &'static str,
        hyperwm_compositor::config::config_value::ConfigData,
    )],
    subcompositor: bool,
) -> (Cm, CmTeardown, SubcompositorTeardown) {
    use hyperwm_compositor::protocols::core::subcompositor::{
        PROTO_SUBCOMPOSITOR, WlSubcompositorProtocol,
    };

    let env = Env::new();
    let options = desktop_state_support::serve_options(options);
    PROTO_COLOR_MANAGEMENT.set(make_unique_cyclic(|this| {
        ColorManagementProtocol::new_debug(
            this,
            &server::color_management_v1::WP_COLOR_MANAGER_V1_INTERFACE,
            version,
            "ColorManagement",
            debug,
        )
    }));
    if subcompositor {
        PROTO_SUBCOMPOSITOR.set(make_unique_cyclic(|this| {
            WlSubcompositorProtocol::new(
                this,
                &server::wayland::WL_SUBCOMPOSITOR_INTERFACE,
                1,
                "WLSubcompositor",
            )
        }));
    }
    let display = env.display.clone();
    let client = env.connect();
    (
        Cm {
            env,
            client,
            _options: options,
        },
        CmTeardown(display),
        SubcompositorTeardown,
    )
}

struct SubcompositorTeardown;

impl Drop for SubcompositorTeardown {
    fn drop(&mut self) {
        hyperwm_compositor::protocols::core::subcompositor::PROTO_SUBCOMPOSITOR.reset();
    }
}

/// A ready parametric description (named primaries and transfer function).
fn parametric(
    c: &Cm,
    m: &cm::CcWpColorManagerV1,
    tf: cm::WpColorManagerV1TransferFunction,
    primaries: cm::WpColorManagerV1Primaries,
) -> (Sp<cm::CcWpImageDescriptionV1>, PImageDescription) {
    let creator = cm::CcWpImageDescriptionCreatorParamsV1::new(
        m.send_create_parametric_creator().expect("creator"),
    );
    creator.send_set_tf_named(tf);
    creator.send_set_primaries_named(primaries);
    let description = cm::CcWpImageDescriptionV1::new(creator.send_create().expect("create"));
    let events = watch(&description);
    c.roundtrip();
    let id = events.ready.get().expect("ready");
    (description, ImageDescription::from_id(id))
}

/// A wl_output global for a monitor without an output, bound by the client
/// at `version`; returns the monitor, the global and the client object.
fn bind_output(
    c: &Cm,
    version: u32,
) -> (
    hyperwm_compositor::desktop::desktop_types::MonitorSp,
    Sp<hyperwm_compositor::protocols::core::output::WlOutputProtocol>,
    Sp<wayland::CcWlOutput>,
) {
    let monitor = desktop_monitor();
    let protocol = hyperwm_utils::memory::make_shared_cyclic(|this| {
        hyperwm_compositor::protocols::core::output::WlOutputProtocol::new(
            this,
            &server::wayland::WL_OUTPUT_INTERFACE,
            4,
            "wl_output",
            monitor.clone(),
        )
    });
    protocol.self_.set(protocol.downgrade());
    c.roundtrip();
    let globals = c.client.tc.globals(&c.env.display).1;
    let output = wayland::CcWlOutput::new(hyperwm_test_client::harness::TestClient::bind(
        &c.client.registry,
        &globals,
        &wayland::WL_OUTPUT_INTERFACE,
        version,
    ));
    c.roundtrip();
    (monitor, protocol, output)
}

#[test]
fn color_management_failed_description_is_not_ready() {
    // A description that failed (an inert output) must not be used: before,
    // set_image_description stored its null settings and the next read
    // panicked, and get_information panicked at once.
    for get_information in [false, true] {
        let (c, _t) = cm_env(1, false);
        let (m, _a) = c.manager(1);
        let (_monitor, protocol, output) = bind_output(&c, 4);
        let cm_output =
            cm::CcWpColorManagementOutputV1::new(m.send_get_output(&output).expect("output"));
        c.roundtrip();
        protocol.remove();
        let failed =
            cm::CcWpImageDescriptionV1::new(cm_output.send_get_image_description().expect("d"));
        let events = watch(&failed);
        c.roundtrip();
        assert_eq!(
            events.failed.borrow().as_ref().map(|f| f.0),
            Some(server::color_management_v1::WpImageDescriptionV1Cause::NO_OUTPUT.0)
        );

        if get_information {
            let _info = failed.send_get_information();
            let (id, code, message) = c.expect_error();
            assert_eq!(id, failed.proxy().unwrap().id());
            assert_eq!(
                code,
                server::color_management_v1::WpImageDescriptionV1Error::NOT_READY.0
            );
            assert_eq!(message, "Image description is not ready");
        } else {
            let compositor = c.client.compositor();
            let (surface, _surf) = create_surface(&c.env, &c.client, &compositor);
            let cm_surface = cm::CcWpColorManagementSurfaceV1::new(
                m.send_get_surface(&surface).expect("get_surface"),
            );
            cm_surface
                .send_set_image_description(&failed, cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
            let (id, code, message) = c.expect_error();
            assert_eq!(id, cm_surface.proxy().unwrap().id());
            assert_eq!(
                code,
                server::color_management_v1::WpColorManagementSurfaceV1Error::IMAGE_DESCRIPTION.0
            );
            assert_eq!(message, "Image description is not ready");
        }
        drop(protocol);
    }
}

#[test]
fn color_management_surface_description_is_double_buffered() {
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let (surface, surf) = create_surface(&c.env, &c.client, &compositor);
    let cm_surface =
        cm::CcWpColorManagementSurfaceV1::new(m.send_get_surface(&surface).expect("get_surface"));
    let (pq, pq_server) = parametric(
        &c,
        &m,
        cm::WpColorManagerV1TransferFunction::ST2084_PQ,
        cm::WpColorManagerV1Primaries::BT2020,
    );
    let server_cm = surf.color_management.get().lock();

    cm_surface.send_set_image_description(&pq, cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
    // copy semantics: the description object may go before the commit
    pq.send_destroy();
    c.roundtrip();
    assert!(!server_cm.has_image_description());
    assert!(!server_cm.is_hdr());

    surface.send_commit();
    c.roundtrip();
    assert!(server_cm.has_image_description());
    assert!(server_cm.description() == pq_server);
    assert!(server_cm.is_hdr());
    // the fullscreen HDR metadata follows the new description
    assert!(server_cm.needs_hdr_metadata_update());

    // a commit without a new request keeps the description
    surface.send_commit();
    c.roundtrip();
    assert!(server_cm.description() == pq_server);

    // destroying the cm surface does the same as unset_image_description:
    // the description stays until the next commit, then the wl_surface has
    // no colour management surface
    cm_surface.send_destroy();
    c.roundtrip();
    assert!(server_cm.has_image_description());
    assert!(server_cm.is_hdr());
    assert!(surf.color_management.get().points_to(&server_cm));
    surface.send_commit();
    c.roundtrip();
    assert!(!server_cm.has_image_description());
    assert!(!surf.color_management.valid());
    drop(server_cm);
    assert!(!surf.retired_color_management.get().valid());
}

#[test]
fn color_management_get_surface_after_destroy_takes_over_the_state() {
    // destroy and get_surface before the commit: no surface_exists error,
    // and the description changes only with the commit
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let (surface, surf) = create_surface(&c.env, &c.client, &compositor);
    let first =
        cm::CcWpColorManagementSurfaceV1::new(m.send_get_surface(&surface).expect("get_surface"));
    let (pq, pq_server) = parametric(
        &c,
        &m,
        cm::WpColorManagerV1TransferFunction::ST2084_PQ,
        cm::WpColorManagerV1Primaries::BT2020,
    );
    let (hlg, hlg_server) = parametric(
        &c,
        &m,
        cm::WpColorManagerV1TransferFunction::HLG,
        cm::WpColorManagerV1Primaries::BT2020,
    );
    first.send_set_image_description(&pq, cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
    surface.send_commit();
    first.send_destroy();
    let second =
        cm::CcWpColorManagementSurfaceV1::new(m.send_get_surface(&surface).expect("get_surface"));
    c.roundtrip();
    assert!(c.client.tc.conn.protocol_error().is_none());
    let server_cm = surf.color_management.get().lock();
    assert!(!server_cm.is_retired());
    assert!(server_cm.description() == pq_server);

    // the destroy's unset is still pending: a commit applies it
    surface.send_commit();
    c.roundtrip();
    assert!(!server_cm.has_image_description());

    second.send_set_image_description(&hlg, cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
    surface.send_commit();
    c.roundtrip();
    assert!(server_cm.description() == hlg_server);
    assert!(surf.color_management.get().points_to(&server_cm));
}

#[test]
fn color_management_description_change_damages_the_surface() {
    // every pixel looks different under a new description, even when the
    // commit brings no buffer and no damage of its own
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let (surface, surf) = create_surface(&c.env, &c.client, &compositor);
    let cm_surface =
        cm::CcWpColorManagementSurfaceV1::new(m.send_get_surface(&surface).expect("get_surface"));
    let (pq, _) = parametric(
        &c,
        &m,
        cm::WpColorManagerV1TransferFunction::ST2084_PQ,
        cm::WpColorManagerV1Primaries::BT2020,
    );
    surf.current.borrow_mut().size = hyperwm_utils::math::Vector2D::new(10.0, 20.0);

    surface.send_commit();
    c.roundtrip();
    assert!(surf.current.borrow().damage.empty());

    cm_surface.send_set_image_description(&pq, cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
    surface.send_commit();
    c.roundtrip();
    assert_eq!(
        surface_support::rects(&surf.current.borrow().damage),
        vec![(0, 0, 10, 20)]
    );
}

#[test]
fn color_management_queued_updates_apply_with_their_content() {
    // Two commits wait behind a locked content update; the description
    // becomes current only when they are applied, and the later one wins.
    use hyperwm_compositor::protocols::types::surface_state::{LockReason, SurfaceState};
    use hyperwm_utils::memory::{Mut, make_unique};

    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let (surface, surf) = create_surface(&c.env, &c.client, &compositor);
    let cm_surface =
        cm::CcWpColorManagementSurfaceV1::new(m.send_get_surface(&surface).expect("get_surface"));
    let (pq, _) = parametric(
        &c,
        &m,
        cm::WpColorManagerV1TransferFunction::ST2084_PQ,
        cm::WpColorManagerV1Primaries::BT2020,
    );
    let (hlg, hlg_server) = parametric(
        &c,
        &m,
        cm::WpColorManagerV1TransferFunction::HLG,
        cm::WpColorManagerV1Primaries::BT2020,
    );
    let server_cm = surf.color_management.get().lock();

    let blocker = surf
        .state_queue
        .enqueue(make_unique(Mut::new(SurfaceState::default())));
    surf.state_queue.lock(&blocker, LockReason::FENCE);

    cm_surface.send_set_image_description(&pq, cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
    surface.send_commit();
    cm_surface.send_set_image_description(&hlg, cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
    surface.send_commit();
    c.roundtrip();
    assert!(!server_cm.has_image_description());

    surf.state_queue.unlock(&blocker, LockReason::FENCE);
    assert!(server_cm.has_image_description());
    assert!(server_cm.description() == hlg_server);
}

#[test]
fn color_management_synchronized_subsurface_latches_with_its_commit() {
    use hyperwm_test_client::client::wayland::{
        CcWlSubcompositor, CcWlSubsurface, WL_SUBCOMPOSITOR_INTERFACE,
    };

    let (c, _t, _s) = cm_env_with(1, false, &[], true);
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let subcompositor = CcWlSubcompositor::new(c.client.bind(&WL_SUBCOMPOSITOR_INTERFACE, 1));
    let (parent, _parent_surf) = create_surface(&c.env, &c.client, &compositor);
    let (child, child_surf) = create_surface(&c.env, &c.client, &compositor);
    let sub = CcWlSubsurface::new(
        subcompositor
            .send_get_subsurface(&child, &parent)
            .expect("subsurface"),
    );
    sub.send_set_sync();
    let cm_child =
        cm::CcWpColorManagementSurfaceV1::new(m.send_get_surface(&child).expect("get_surface"));
    let (pq, pq_server) = parametric(
        &c,
        &m,
        cm::WpColorManagerV1TransferFunction::ST2084_PQ,
        cm::WpColorManagerV1Primaries::BT2020,
    );
    let server_cm = child_surf.color_management.get().lock();

    cm_child.send_set_image_description(&pq, cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
    // the parent's commit does not apply the child's pending state
    parent.send_commit();
    c.roundtrip();
    assert!(!server_cm.has_image_description());

    // the child's content update carries it, like its buffer
    child.send_commit();
    parent.send_commit();
    c.roundtrip();
    assert!(server_cm.has_image_description());
    assert!(server_cm.description() == pq_server);
}

#[test]
fn color_management_requests_on_an_inert_surface_raise_inert() {
    for unset in [false, true] {
        let (c, _t) = cm_env(1, false);
        let (m, _a) = c.manager(1);
        let compositor = c.client.compositor();
        let (surface, surf) = create_surface(&c.env, &c.client, &compositor);
        let cm_surface = cm::CcWpColorManagementSurfaceV1::new(
            m.send_get_surface(&surface).expect("get_surface"),
        );
        let description =
            cm::CcWpImageDescriptionV1::new(m.send_create_windows_scrgb().expect("scrgb"));
        c.roundtrip();
        drop(surf);
        surface.send_destroy();
        if unset {
            cm_surface.send_unset_image_description();
        } else {
            cm_surface.send_set_image_description(
                &description,
                cm::WpColorManagerV1RenderIntent::PERCEPTUAL,
            );
        }
        let (id, code, message) = c.expect_error();
        assert_eq!(id, cm_surface.proxy().unwrap().id());
        assert_eq!(
            code,
            server::color_management_v1::WpColorManagementSurfaceV1Error::INERT.0
        );
        assert_eq!(message, "Surface is inert");
    }
}

#[test]
fn color_management_debug_accepts_the_announced_render_intents() {
    // version 1 with debug output announces relative; absolute_no_adaptation needs version 2
    let (c, _t) = cm_env(1, true);
    let (m, a) = c.manager(1);
    assert!(a.intents.borrow().contains(&I::RELATIVE.0));
    let compositor = c.client.compositor();
    let (surface, surf) = create_surface(&c.env, &c.client, &compositor);
    let cm_surface =
        cm::CcWpColorManagementSurfaceV1::new(m.send_get_surface(&surface).expect("get_surface"));
    let description =
        cm::CcWpImageDescriptionV1::new(m.send_create_windows_scrgb().expect("scrgb"));
    cm_surface.send_set_image_description(&description, cm::WpColorManagerV1RenderIntent::RELATIVE);
    surface.send_commit();
    c.roundtrip();
    let server_cm = surf.color_management.get().lock();
    assert!(server_cm.has_image_description());
    assert_eq!(
        server_cm.render_intent(),
        server::color_management_v1::WpColorManagerV1RenderIntent::RELATIVE
    );
    drop(server_cm);

    cm_surface.send_set_image_description(
        &description,
        cm::WpColorManagerV1RenderIntent::ABSOLUTE_NO_ADAPTATION,
    );
    let (_id, code, message) = c.expect_error();
    assert_eq!(
        code,
        server::color_management_v1::WpColorManagementSurfaceV1Error::RENDER_INTENT.0
    );
    assert_eq!(message, "Unsupported render intent");
}

#[test]
fn color_management_debug_maps_unknown_primaries_to_srgb() {
    // before, the unknown value reached a conversion that panics
    let (c, _t) = cm_env(1, true);
    let (m, _a) = c.manager(1);
    let creator = cm::CcWpImageDescriptionCreatorParamsV1::new(
        m.send_create_parametric_creator().expect("creator"),
    );
    creator.send_set_primaries_named(cm::WpColorManagerV1Primaries(42));
    creator.send_set_tf_named(cm::WpColorManagerV1TransferFunction::GAMMA22);
    let description = cm::CcWpImageDescriptionV1::new(creator.send_create().expect("create"));
    let events = watch(&description);
    c.roundtrip();
    let d = ImageDescription::from_id(events.ready.get().expect("ready"));
    assert_eq!(d.pin().value().primaries_named, Primaries::Srgb);
    assert_eq!(
        d.pin().value().primaries,
        hyperwm_compositor::helpers::cm::color_management::color_primaries::BT709
    );
}

#[test]
fn color_management_parametric_creator_conformance_errors() {
    type Step = fn(&cm::CcWpImageDescriptionCreatorParamsV1);
    use server::color_management_v1::WpImageDescriptionCreatorParamsV1Error as E;
    // (manager version, debug, steps, error, message)
    let cases: Vec<(u32, bool, Step, u32, &str)> = vec![
        // a complete set needs the transfer function and the primaries
        (
            1,
            false,
            |p| {
                p.send_set_primaries_named(cm::WpColorManagerV1Primaries::SRGB);
                let _ = p.send_create();
            },
            E::INCOMPLETE_SET.0,
            "Missing required settings",
        ),
        (
            1,
            false,
            |p| {
                p.send_set_tf_named(cm::WpColorManagerV1TransferFunction::GAMMA22);
                p.send_set_luminances(2000, 80, 80);
                let _ = p.send_create();
            },
            E::INCOMPLETE_SET.0,
            "Missing required settings",
        ),
        // only the names the version announces
        (
            2,
            false,
            |p| p.send_set_tf_named(cm::WpColorManagerV1TransferFunction::SRGB),
            E::INVALID_TF.0,
            "Unsupported transfer function",
        ),
        (
            2,
            false,
            |p| p.send_set_tf_named(cm::WpColorManagerV1TransferFunction::EXT_SRGB),
            E::INVALID_TF.0,
            "Unsupported transfer function",
        ),
        (
            1,
            false,
            |p| p.send_set_tf_named(cm::WpColorManagerV1TransferFunction::COMPOUND_POWER_2_4),
            E::INVALID_TF.0,
            "Unsupported transfer function",
        ),
        // set_tf_named and set_tf_power set one property
        (
            1,
            true,
            |p| {
                p.send_set_tf_named(cm::WpColorManagerV1TransferFunction::GAMMA22);
                p.send_set_tf_power(24000);
            },
            E::ALREADY_SET.0,
            "Transfer function already set",
        ),
        (
            1,
            true,
            |p| {
                p.send_set_tf_power(24000);
                p.send_set_tf_named(cm::WpColorManagerV1TransferFunction::GAMMA22);
            },
            E::ALREADY_SET.0,
            "Transfer function already set",
        ),
        // max_fall must not exceed max_cll
        (
            1,
            false,
            |p| {
                p.send_set_tf_named(cm::WpColorManagerV1TransferFunction::ST2084_PQ);
                p.send_set_primaries_named(cm::WpColorManagerV1Primaries::BT2020);
                p.send_set_max_cll(400);
                p.send_set_max_fall(500);
                let _ = p.send_create();
            },
            E::INVALID_LUMINANCE.0,
            "max_fall is greater than max_cll",
        ),
        // any max <= min of the mastering luminance
        (
            1,
            false,
            |p| p.send_set_mastering_luminance(0, 0),
            E::INVALID_LUMINANCE.0,
            "Invalid luminances",
        ),
        // each property once
        (
            1,
            false,
            |p| {
                p.send_set_mastering_luminance(50, 1000);
                p.send_set_mastering_luminance(50, 1000);
            },
            E::ALREADY_SET.0,
            "Mastering luminances already set",
        ),
        (
            1,
            false,
            |p| {
                p.send_set_max_cll(1000);
                p.send_set_max_cll(1000);
            },
            E::ALREADY_SET.0,
            "Max CLL already set",
        ),
        (
            1,
            false,
            |p| {
                p.send_set_max_fall(400);
                p.send_set_max_fall(400);
            },
            E::ALREADY_SET.0,
            "Max FALL already set",
        ),
    ];
    for (version, debug, step, code, message) in cases {
        let (c, _t) = cm_env(version, debug);
        let (m, _a) = c.manager(version);
        let creator = cm::CcWpImageDescriptionCreatorParamsV1::new(
            m.send_create_parametric_creator().expect("creator"),
        );
        step(&creator);
        let (id, got_code, got_message) = c.expect_error();
        assert_eq!(id, creator.proxy().unwrap().id(), "{message}");
        assert_eq!(got_code, code, "{message}");
        assert_eq!(got_message, message);
    }
}

#[test]
fn color_management_parametric_creator_accepts_valid_sets() {
    // the names each version announces, max_fall == max_cll
    for (version, tf) in [
        (1, cm::WpColorManagerV1TransferFunction::SRGB),
        (2, cm::WpColorManagerV1TransferFunction::COMPOUND_POWER_2_4),
        (2, cm::WpColorManagerV1TransferFunction::ST2084_PQ),
    ] {
        let (c, _t) = cm_env(version, false);
        let (m, _a) = c.manager(version);
        let creator = cm::CcWpImageDescriptionCreatorParamsV1::new(
            m.send_create_parametric_creator().expect("creator"),
        );
        creator.send_set_tf_named(tf);
        creator.send_set_primaries_named(cm::WpColorManagerV1Primaries::BT2020);
        creator.send_set_mastering_luminance(50, 1000);
        creator.send_set_max_cll(600);
        creator.send_set_max_fall(600);
        let description = cm::CcWpImageDescriptionV1::new(creator.send_create().expect("create"));
        let events = watch(&description);
        c.roundtrip();
        assert!(events.ready.get().is_some(), "{}", tf.0);
        assert!(c.client.tc.conn.protocol_error().is_none());
    }
}

#[test]
fn color_management_singular_primaries_fail_as_unsupported() {
    // collinear primaries span no colour space
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let creator = cm::CcWpImageDescriptionCreatorParamsV1::new(
        m.send_create_parametric_creator().expect("creator"),
    );
    creator.send_set_tf_named(cm::WpColorManagerV1TransferFunction::GAMMA22);
    creator.send_set_primaries(
        100000, 100000, 200000, 200000, 300000, 300000, 312700, 329000,
    );
    let description = cm::CcWpImageDescriptionV1::new(creator.send_create().expect("create"));
    let events = watch(&description);
    c.roundtrip();
    assert!(events.ready.get().is_none());
    assert_eq!(
        events.failed.borrow().as_ref().map(|f| f.0),
        Some(server::color_management_v1::WpImageDescriptionV1Cause::UNSUPPORTED.0)
    );
}

#[test]
fn color_management_cie_xyz_primaries_are_usable() {
    // before, cie1931_xyz gave a singular matrix (NaN conversions)
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let (_d, server) = parametric(
        &c,
        &m,
        cm::WpColorManagerV1TransferFunction::ST428,
        cm::WpColorManagerV1Primaries::CIE1931_XYZ,
    );
    let primaries = server.pin().get_primaries();
    let to_xyz = *primaries.pin().to_xyz();
    for (r, row) in to_xyz.mat().iter().enumerate() {
        for (col, v) in row.iter().enumerate() {
            assert!(
                (v - if r == col { 1.0 } else { 0.0 }).abs() < 1e-9,
                "{to_xyz:?}"
            );
        }
    }
    let bt709 = hyperwm_compositor::helpers::cm::color_management::PrimariesInfo::from_name(
        Primaries::Srgb,
    );
    assert!(primaries.pin().convert_matrix(&bt709).is_finite());
}

#[test]
fn color_management_power_curve_information_names_no_transfer_function() {
    // tf_power replaces tf_named (before, both came, tf_named with the default gamma 2.2)
    use hyperwm_compositor::helpers::cm::color_management::ImageDescriptionData;

    let (c, _t) = cm_env(1, true);
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let (surface, surf) = create_surface(&c.env, &c.client, &compositor);
    let monitor = desktop_monitor();
    monitor
        .image_description
        .set(ImageDescription::from_data(&ImageDescriptionData {
            transfer_function_power: 2.4,
            primaries_name_set: true,
            primaries_named: Primaries::Srgb,
            primaries: hyperwm_compositor::helpers::cm::color_management::color_primaries::BT709,
            ..Default::default()
        }));
    surf.entered_outputs.push(monitor.downgrade());

    let feedback = cm::CcWpColorManagementSurfaceFeedbackV1::new(
        m.send_get_surface_feedback(&surface).expect("feedback"),
    );
    let preferred =
        cm::CcWpImageDescriptionV1::new(feedback.send_get_preferred().expect("preferred"));
    c.roundtrip();
    let info = cm::CcWpImageDescriptionInfoV1::new(preferred.send_get_information().expect("info"));
    let i = watch_info(&info);
    c.roundtrip();
    assert!(i.done.get());
    assert_eq!(i.tf_power.get(), Some(24000));
    assert_eq!(i.tf_named.get(), None);
}

#[test]
fn color_management_preferred_changed_only_for_a_new_description() {
    // get_preferred records the id the client has: a recheck on the same
    // single output sends nothing (before, every recheck sent it again)
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let (surface, surf) = create_surface(&c.env, &c.client, &compositor);
    let monitor = desktop_monitor();
    surf.entered_outputs.push(monitor.downgrade());
    let feedback = cm::CcWpColorManagementSurfaceFeedbackV1::new(
        m.send_get_surface_feedback(&surface).expect("feedback"),
    );
    let changed = Rc::new(RefCell::new(Vec::new()));
    let x = changed.clone();
    feedback.set_preferred_changed(move |_, id| x.borrow_mut().push(id));
    let preferred =
        cm::CcWpImageDescriptionV1::new(feedback.send_get_preferred().expect("preferred"));
    let events = watch(&preferred);
    c.roundtrip();
    assert!(events.ready.get().is_some());

    PROTO_COLOR_MANAGEMENT.pin().recheck_feedbacks();
    c.roundtrip();
    assert!(changed.borrow().is_empty());

    // a new monitor description is announced once
    let (_d, pq) = {
        let (pq, pq_server) = parametric(
            &c,
            &m,
            cm::WpColorManagerV1TransferFunction::ST2084_PQ,
            cm::WpColorManagerV1Primaries::BT2020,
        );
        (pq, pq_server)
    };
    monitor.image_description.set(pq.clone());
    PROTO_COLOR_MANAGEMENT.pin().recheck_feedbacks();
    PROTO_COLOR_MANAGEMENT.pin().recheck_feedbacks();
    c.roundtrip();
    assert_eq!(*changed.borrow(), vec![pq.pin().id() as u32]);
}

#[test]
fn color_management_output_change_is_followed_by_wl_output_done() {
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let (monitor, protocol, output) = bind_output(&c, 4);
    let order = Rc::new(RefCell::new(Vec::new()));
    let x = order.clone();
    output.set_done(move |_| x.borrow_mut().push("done"));
    let cm_output =
        cm::CcWpColorManagementOutputV1::new(m.send_get_output(&output).expect("output"));
    let x = order.clone();
    cm_output.set_image_description_changed(move |_| x.borrow_mut().push("changed"));
    c.roundtrip();
    order.borrow_mut().clear();

    PROTO_COLOR_MANAGEMENT
        .pin()
        .on_monitor_image_description_changed(monitor.downgrade());
    c.roundtrip();
    assert_eq!(*order.borrow(), vec!["changed", "done"]);
    drop(protocol);
}

#[test]
fn color_management_output_outlives_the_clients_wl_output_object() {
    // the cm output belongs to the global: releasing wl_output changes nothing
    let (c, _t) = cm_env(1, false);
    let (m, _a) = c.manager(1);
    let (_monitor, protocol, output) = bind_output(&c, 4);
    let cm_output =
        cm::CcWpColorManagementOutputV1::new(m.send_get_output(&output).expect("output"));
    c.roundtrip();
    output.send_release();
    c.roundtrip();
    let description =
        cm::CcWpImageDescriptionV1::new(cm_output.send_get_image_description().expect("d"));
    let events = watch(&description);
    c.roundtrip();
    assert!(events.failed.borrow().is_none());
    assert!(events.ready.get().is_some());
    drop(protocol);
}

#[test]
fn color_management_prefer_hdr_offers_the_surfaces_monitor() {
    // quirks:prefer_hdr: the HDR description of the monitor the surface is
    // on (before: the compositor-wide default HDR description, 10000 nits)
    use hyperwm_compositor::compositor::G_COMPOSITOR;
    use hyperwm_compositor::config::config_value::ConfigData;
    use hyperwm_compositor::helpers::cm::color_management::{
        ImageDescriptionData, PcLuminances, default_hdr_image_description, get_primaries,
    };
    use hyperwm_compositor::helpers::cm_type::CmType;

    let (c, _t, _s) = cm_env_with(
        1,
        false,
        &[("quirks:prefer_hdr", ConfigData::Int(1))],
        false,
    );
    let (m, _a) = c.manager(1);
    let compositor = c.client.compositor();
    let (surface, surf) = create_surface(&c.env, &c.client, &compositor);

    let monitor = desktop_monitor();
    let monitor_hdr = ImageDescription::from_data(&ImageDescriptionData {
        transfer_function: TransferFunction::St2084Pq,
        primaries_name_set: true,
        primaries_named: Primaries::Bt2020,
        primaries: *get_primaries(Primaries::Bt2020),
        luminances: PcLuminances {
            min: 0.0001,
            max: 600,
            reference: 203,
        },
        max_cll: 600,
        ..Default::default()
    });
    monitor.cm_type.set(CmType::Hdr);
    monitor.image_description.set(monitor_hdr.clone());

    // no monitor yet: the compositor-wide HDR description
    assert!(
        surf.get_preferred_image_description() == G_COMPOSITOR.pin().get_hdr_image_description()
    );
    assert!(surf.get_preferred_image_description() == default_hdr_image_description());

    surf.entered_outputs.push(monitor.downgrade());
    assert!(surf.get_preferred_image_description() == monitor_hdr);

    let feedback = cm::CcWpColorManagementSurfaceFeedbackV1::new(
        m.send_get_surface_feedback(&surface).expect("feedback"),
    );
    let preferred =
        cm::CcWpImageDescriptionV1::new(feedback.send_get_preferred().expect("preferred"));
    let events = watch(&preferred);
    c.roundtrip();
    assert_eq!(events.ready.get(), Some(monitor_hdr.pin().id()));

    // an SDR monitor without HDR support: the compositor-wide one
    monitor.cm_type.set(CmType::Srgb);
    assert!(surf.get_preferred_image_description() == default_hdr_image_description());
}
