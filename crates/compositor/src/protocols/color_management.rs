// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - Every resource class is built with `make_shared_cyclic` because its handlers capture the object; `self_` holds that `Wp`.
// - The `destroy_resource_*` methods (`manager`, `output`, `surface`, `feedback_surface`, `icc_creator`, `parametric_creator`, `image_description`) remove one kind of resource each.
// - Client handles are `Option<Client>` and `client()` returns it; `error(-1, ...)` posts the error code `u32::MAX` (the same bits).
// - `from_reference` and `set_image_description` read the generated wrapper through its checked `from_resource` (interface and user data), so a `wp_image_description_reference_v1` (which HyperWM never creates) is a null reference instead of a misread object. No image description stores its owner as the wrapper's data, so `from_reference` finds none.
// - `IccFile::fd` keeps the raw descriptor number (the request's `OwnedFd` is closed at the end of the handler; nothing reads through the number).
// - Primaries are stored as `f64` (`Xy`); the protocol divides by the `f32` PRIMARIES_SCALE and converts the `f32` back for `to_proto`, so the computation goes through `f32` at the same places.
// - `hdr_output_metadata` is hyperwm-drm's `HdrOutputMetadata`.
// - A surface's image description and render intent are double-buffered: wl_surface.commit queues the pending state with its content update (`commit_pending`) and `WlSurfaceResource::commit_state` makes it current with that update's buffer (`apply_for_state`), so a client switching between SDR and HDR never shows a buffer with the other description.
// - An image description is ready once ready (or ready2) was sent; one that failed carries no settings and every use of it is a protocol error (not_ready, or image_description in set_image_description).
// - A colour management output belongs to the wl_output global (its monitor and protocol object), not to the client's wl_output object; image_description_changed is followed by wl_output.done.

use hyperwm_drm::uapi::HdrOutputMetadata;
use hyperwm_protocols::color_management_v1 as cm;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::desktop_types::MonitorWp;
use hyperwm_graphics::color::{PcPrimaries, Xy};

use crate::helpers::cm::color_management::{
    ImageDescription, ImageDescriptionData, PImageDescription, PcLuminances, PcMasteringLuminances,
    Primaries, TransferFunction, bt2100_image_description, convert_primaries_from_wp,
    convert_primaries_to_wp, convert_transfer_function_from_wp, convert_transfer_function_to_wp,
    get_default_image_description, get_primaries, scrgb_image_description,
};
use crate::log;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::output::{WlOutputProtocol, WlOutputResource};
use crate::protocols::types::surface_state::{SurfaceState, SurfaceStateRef};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

const PRIMARIES_SCALE: f32 = 1000000.0;

/// Converts a protocol primaries value (scaled by `PRIMARIES_SCALE`) to a coordinate.
fn from_proto(v: i32) -> f64 {
    (v as f32 / PRIMARIES_SCALE) as f64
}

/// The `SPCPRimaries` of eight protocol values.
#[allow(clippy::too_many_arguments)]
fn primaries_from_proto(
    r_x: i32,
    r_y: i32,
    g_x: i32,
    g_y: i32,
    b_x: i32,
    b_y: i32,
    w_x: i32,
    w_y: i32,
) -> PcPrimaries {
    PcPrimaries {
        red: Xy {
            x: from_proto(r_x),
            y: from_proto(r_y),
        },
        green: Xy {
            x: from_proto(g_x),
            y: from_proto(g_y),
        },
        blue: Xy {
            x: from_proto(b_x),
            y: from_proto(b_y),
        },
        white: Xy {
            x: from_proto(w_x),
            y: from_proto(w_y),
        },
    }
}

/// The named transfer functions in the order the manager announces them.
const ANNOUNCED_TFS: [cm::WpColorManagerV1TransferFunction; 14] = [
    cm::WpColorManagerV1TransferFunction::SRGB,
    cm::WpColorManagerV1TransferFunction::EXT_SRGB,
    cm::WpColorManagerV1TransferFunction::COMPOUND_POWER_2_4,
    cm::WpColorManagerV1TransferFunction::GAMMA22,
    cm::WpColorManagerV1TransferFunction::GAMMA28,
    cm::WpColorManagerV1TransferFunction::EXT_LINEAR,
    cm::WpColorManagerV1TransferFunction::ST2084_PQ,
    cm::WpColorManagerV1TransferFunction::HLG,
    cm::WpColorManagerV1TransferFunction::BT1886,
    cm::WpColorManagerV1TransferFunction::ST240,
    cm::WpColorManagerV1TransferFunction::LOG_100,
    cm::WpColorManagerV1TransferFunction::LOG_316,
    cm::WpColorManagerV1TransferFunction::XVYCC,
    cm::WpColorManagerV1TransferFunction::ST428,
];

/// Whether a manager of `version` announces the named transfer function: the
/// deprecated `srgb` and `ext_srgb` only in version 1, `compound_power_2_4`
/// (which replaces them) from version 2.
fn is_tf_supported(tf: cm::WpColorManagerV1TransferFunction, version: u32) -> bool {
    use cm::WpColorManagerV1TransferFunction as Tf;
    match tf {
        Tf::SRGB | Tf::EXT_SRGB => version == 1,
        Tf::COMPOUND_POWER_2_4 => version >= 2,
        _ => ANNOUNCED_TFS.contains(&tf),
    }
}

/// The named primaries the manager announces, in that order.
const ANNOUNCED_PRIMARIES: [cm::WpColorManagerV1Primaries; 10] = [
    cm::WpColorManagerV1Primaries::SRGB,
    cm::WpColorManagerV1Primaries::BT2020,
    cm::WpColorManagerV1Primaries::PAL_M,
    cm::WpColorManagerV1Primaries::PAL,
    cm::WpColorManagerV1Primaries::NTSC,
    cm::WpColorManagerV1Primaries::GENERIC_FILM,
    cm::WpColorManagerV1Primaries::DCI_P3,
    cm::WpColorManagerV1Primaries::DISPLAY_P3,
    cm::WpColorManagerV1Primaries::ADOBE_RGB,
    cm::WpColorManagerV1Primaries::CIE1931_XYZ,
];

/// The render intents a debug manager announces besides `perceptual`.
const DEBUG_INTENTS: [cm::WpColorManagerV1RenderIntent; 5] = [
    cm::WpColorManagerV1RenderIntent::RELATIVE,
    cm::WpColorManagerV1RenderIntent::SATURATION,
    cm::WpColorManagerV1RenderIntent::ABSOLUTE,
    cm::WpColorManagerV1RenderIntent::RELATIVE_BPC,
    cm::WpColorManagerV1RenderIntent::ABSOLUTE_NO_ADAPTATION,
];

/// Whether a manager of `version` announces the render intent: `perceptual`
/// always, the others only with debug output (`absolute_no_adaptation` from
/// version 2).
fn is_intent_supported(
    intent: cm::WpColorManagerV1RenderIntent,
    version: u32,
    debug: bool,
) -> bool {
    use cm::WpColorManagerV1RenderIntent as Intent;
    match intent {
        Intent::PERCEPTUAL => true,
        Intent::ABSOLUTE_NO_ADAPTATION => debug && version > 1,
        _ => debug && DEBUG_INTENTS.contains(&intent),
    }
}

/// Creates a new image description resource, shared by every request that makes one: pushes it into the manager's image descriptions, pops it again and answers with an out-of-memory error when it is not good. Returns the new description or null.
fn new_image_description(
    client: &Client,
    version: u32,
    id: u32,
    allow_get_information: bool,
    no_memory: impl FnOnce(),
) -> Sp<ColorManagementImageDescription> {
    let resource = make_shared_cyclic(|this| {
        ColorManagementImageDescription::new(
            this,
            cm::WpImageDescriptionV1::new(client, version, id),
            allow_get_information,
        )
    });
    let proto = PROTO_COLOR_MANAGEMENT.pin();
    proto.image_descriptions.push(resource.clone());

    if !resource.good() {
        no_memory();
        let removed = proto.image_descriptions.pop();
        drop(removed);
        return Sp::null();
    }

    resource
}

/// The color manager.
pub struct ColorManager {
    pub(crate) resource: Sp<cm::WpColorManagerV1>,
}

impl Object for ColorManager {}
hyperwm_utils::impl_castable!(ColorManager);

impl ColorManager {
    /// Creates the color manager; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(this: &Wp<ColorManager>, resource: Sp<cm::WpColorManagerV1>) -> ColorManager {
        let s = ColorManager { resource };

        if !s.good() {
            return s;
        }

        let debug = PROTO_COLOR_MANAGEMENT.pin().debug;
        let r = &s.resource;

        r.send_supported_feature(cm::WpColorManagerV1Feature::PARAMETRIC);
        r.send_supported_feature(cm::WpColorManagerV1Feature::SET_PRIMARIES);
        r.send_supported_feature(cm::WpColorManagerV1Feature::SET_LUMINANCES);
        r.send_supported_feature(cm::WpColorManagerV1Feature::WINDOWS_SCRGB);
        r.send_supported_feature(cm::WpColorManagerV1Feature::SET_MASTERING_DISPLAY_PRIMARIES);
        r.send_supported_feature(cm::WpColorManagerV1Feature::EXTENDED_TARGET_VOLUME);

        if r.version() >= 3 {
            r.send_supported_feature(cm::WpColorManagerV1Feature::WINDOWS_BT2100);
        }

        if debug {
            r.send_supported_feature(cm::WpColorManagerV1Feature::ICC_V2_V4);
            r.send_supported_feature(cm::WpColorManagerV1Feature::SET_TF_POWER);
        }

        for primaries in ANNOUNCED_PRIMARIES {
            r.send_supported_primaries_named(primaries);
        }

        for tf in ANNOUNCED_TFS {
            if is_tf_supported(tf, r.version()) {
                r.send_supported_tf_named(tf);
            }
        }

        r.send_supported_intent(cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
        for intent in DEBUG_INTENTS {
            if is_intent_supported(intent, r.version(), debug) {
                r.send_supported_intent(intent);
            }
        }

        r.set_destroy(|r| {
            log!(
                Trace,
                "Destroy WP_color_manager at {:x} (generated default)",
                r as *const _ as usize
            );
        });
        r.set_get_output(|r, id, output| {
            log!(Trace, "Get output for id={}, output={}", id, output.addr());

            // The object follows the wl_output global (its monitor), not the client's wl_output object.
            let (monitor, global) = WlOutputResource::from_resource(output)
                .try_deref()
                .map(|o| (o.monitor.get(), o.owner.get()))
                .unwrap_or_default();

            let resource = make_shared_cyclic(|this| {
                ColorManagementOutput::new(
                    this,
                    cm::WpColorManagementOutputV1::new(&r.client(), r.version(), id),
                    monitor,
                    global,
                )
            });
            let proto = PROTO_COLOR_MANAGEMENT.pin();
            proto.outputs.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let removed = proto.outputs.pop();
                drop(removed);
                return;
            }

            resource.self_.set(resource.downgrade());
        });
        r.set_get_surface(|r, id, surface| {
            log!(
                Trace,
                "Get surface for id={}, surface={}",
                id,
                surface.addr()
            );
            let surf = WlSurfaceResource::from_resource(surface);

            if !surf.valid() {
                log!(Err, "No surface for resource {}", surface.addr());
                r.error(u32::MAX, "Invalid surface (2)");
                return;
            }

            // a retired object (destroyed, its unset not yet committed) is taken over
            let existing = surf.color_management.get();
            if existing.try_pin().is_some_and(|cm| !cm.is_retired()) {
                r.error(
                    cm::WpColorManagerV1Error::SURFACE_EXISTS,
                    "CM Surface already exists",
                );
                return;
            }

            let resource = make_shared_cyclic(|this| {
                ColorManagementSurface::new(
                    this,
                    cm::WpColorManagementSurfaceV1::new(&r.client(), r.version(), id),
                    surf.clone(),
                )
            });
            let proto = PROTO_COLOR_MANAGEMENT.pin();
            proto.surfaces.push(resource.clone());
            if !resource.good() {
                r.no_memory();
                let removed = proto.surfaces.pop();
                drop(removed);
                return;
            }
            drop(proto);

            resource.self_.set(resource.downgrade());

            if let Some(old) = existing.try_pin() {
                resource.take_over(&old);
            }
            surf.retired_color_management.set(Sp::null());
            surf.color_management.set(resource.downgrade());
        });
        r.set_get_surface_feedback(|r, id, surface| {
            log!(
                Trace,
                "Get feedback surface for id={}, surface={}",
                id,
                surface.addr()
            );
            let surf = WlSurfaceResource::from_resource(surface);

            if !surf.valid() {
                log!(Err, "No surface for resource {}", surface.addr());
                r.error(u32::MAX, "Invalid surface (2)");
                return;
            }

            let resource = make_shared_cyclic(|this| {
                ColorManagementFeedbackSurface::new(
                    this,
                    cm::WpColorManagementSurfaceFeedbackV1::new(&r.client(), r.version(), id),
                    surf.clone(),
                )
            });
            let proto = PROTO_COLOR_MANAGEMENT.pin();
            proto.feedback_surfaces.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let removed = proto.feedback_surfaces.pop();
                drop(removed);
                return;
            }

            resource.self_.set(resource.downgrade());
        });
        r.set_create_icc_creator(|r, id| {
            log!(Warn, "New ICC creator for id={} (unsupported)", id);
            if !PROTO_COLOR_MANAGEMENT.pin().debug {
                r.error(
                    cm::WpColorManagerV1Error::UNSUPPORTED_FEATURE,
                    "ICC profiles are not supported",
                );
                return;
            }

            let resource = make_shared_cyclic(|this| {
                ColorManagementIccCreator::new(
                    this,
                    cm::WpImageDescriptionCreatorIccV1::new(&r.client(), r.version(), id),
                )
            });
            let proto = PROTO_COLOR_MANAGEMENT.pin();
            proto.icc_creators.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let removed = proto.icc_creators.pop();
                drop(removed);
                return;
            }

            resource.self_.set(resource.downgrade());
        });
        r.set_create_parametric_creator(|r, id| {
            log!(Trace, "New parametric creator for id={}", id);

            let resource = make_shared_cyclic(|this| {
                ColorManagementParametricCreator::new(
                    this,
                    cm::WpImageDescriptionCreatorParamsV1::new(&r.client(), r.version(), id),
                )
            });
            let proto = PROTO_COLOR_MANAGEMENT.pin();
            proto.parametric_creators.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let removed = proto.parametric_creators.pop();
                drop(removed);
                return;
            }

            resource.self_.set(resource.downgrade());
        });

        r.set_create_windows_scrgb(|r, id| {
            log!(Warn, "New Windows scRGB description id={}", id);

            let resource =
                new_image_description(&r.client(), r.version(), id, false, || r.no_memory());
            if !resource.valid() {
                return;
            }

            resource.self_.set(resource.downgrade());
            resource.settings.set(scrgb_image_description());

            resource.send_maybe_ready();
        });

        r.set_create_windows_bt2100(|r, id| {
            log!(Warn, "New Windows BT2100 description id={}", id);

            let resource =
                new_image_description(&r.client(), r.version(), id, false, || r.no_memory());
            if !resource.valid() {
                return;
            }

            resource.self_.set(resource.downgrade());
            resource.settings.set(bt2100_image_description());

            resource.send_maybe_ready();
        });

        r.set_get_image_description(|r, id, ref_| {
            log!(
                Trace,
                "Get image description for reference={}, id={}",
                ref_.addr(),
                id
            );

            let resource =
                new_image_description(&r.client(), r.version(), id, false, || r.no_memory());
            if !resource.valid() {
                return;
            }

            resource.self_.set(resource.downgrade());

            let old_res = ColorManagementImageDescription::from_reference(ref_);
            if !old_res.valid() || !old_res.is_ready() {
                resource.resource().send_failed(
                    cm::WpImageDescriptionV1Cause::UNSUPPORTED,
                    "Reference image description was not found",
                );
                return;
            }

            resource
                .allow_get_information
                .set(old_res.allow_get_information.get());
            resource.settings.set(old_res.settings.get());

            resource.send_maybe_ready();
        });

        let t = this.clone();
        r.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_COLOR_MANAGEMENT.pin().destroy_resource_manager(&this);
            }
        });

        r.send_done();

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Client {
        self.resource.client()
    }
}

/// The color management output. It belongs to the wl_output global (the
/// monitor and its `WlOutputProtocol`) and is inert once the global is gone.
pub struct ColorManagementOutput {
    pub self_: Mut<Wp<ColorManagementOutput>>,
    pub image_description: Mut<Wp<ColorManagementImageDescription>>,

    pub(crate) resource: Sp<cm::WpColorManagementOutputV1>,
    pub(crate) client: Mut<Option<Client>>,
    pub(crate) monitor: MonitorWp,
    pub(crate) global: Wp<WlOutputProtocol>,
}

impl Object for ColorManagementOutput {}
hyperwm_utils::impl_castable!(ColorManagementOutput);

impl ColorManagementOutput {
    /// Creates the color management output resource; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<ColorManagementOutput>,
        resource: Sp<cm::WpColorManagementOutputV1>,
        monitor: MonitorWp,
        global: Wp<WlOutputProtocol>,
    ) -> ColorManagementOutput {
        let s = ColorManagementOutput {
            self_: Mut::new(Wp::null()),
            image_description: Mut::new(Wp::null()),
            resource,
            client: Mut::new(None),
            monitor,
            global,
        };

        if !s.good() {
            return s;
        }

        s.client.set(Some(s.resource.client()));

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_COLOR_MANAGEMENT.pin().destroy_resource_output(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_COLOR_MANAGEMENT.pin().destroy_resource_output(&this);
            }
        });

        let t = this.clone();
        s.resource.set_get_image_description(move |r, id| {
            let this = t.pin();
            log!(
                Trace,
                "Get image description for output={:x}, id={}",
                r as *const _ as usize,
                id
            );

            if let Some(old) = this.image_description.get().try_pin() {
                PROTO_COLOR_MANAGEMENT
                    .pin()
                    .destroy_resource_image_description(&old);
            }

            let resource =
                new_image_description(&r.client(), r.version(), id, true, || r.no_memory());
            if !resource.valid() {
                return;
            }

            resource.self_.set(resource.downgrade());
            if this.is_inert() {
                resource
                    .resource
                    .send_failed(cm::WpImageDescriptionV1Cause::NO_OUTPUT, "No output");
            } else {
                resource
                    .settings
                    .set(this.monitor.pin().image_description.get());

                resource.send_maybe_ready();
            }
        });

        s
    }

    /// Whether the wl_output global is gone (its monitor or protocol object
    /// destroyed, or the global removed).
    pub fn is_inert(&self) -> bool {
        !self.monitor.valid()
            || self
                .global
                .try_pin()
                .is_none_or(|global| global.is_defunct())
    }

    /// Sends image_description_changed and then wl_output.done on the
    /// client's wl_output objects of the same global (version 2 has done).
    fn send_image_description_changed(&self) {
        if self.is_inert() {
            return;
        }
        self.resource.send_image_description_changed();
        let Some(client) = self.client() else {
            return;
        };
        for output in self.global.pin().output_resources_from(&client) {
            let resource = output.get_resource();
            if resource.valid() && resource.resource().is_some() && resource.version() >= 2 {
                resource.send_done();
            }
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }
}

/// The double-buffered state of a colour-managed surface
/// (`set_image_description`, `unset_image_description`).
#[derive(Clone)]
pub(crate) struct ColorManagementSurfaceState {
    description: PImageDescription,
    has_description: bool,
    render_intent: cm::WpColorManagerV1RenderIntent,
}

impl ColorManagementSurfaceState {
    /// No image description (the surface is shown as sRGB).
    fn unset() -> ColorManagementSurfaceState {
        ColorManagementSurfaceState {
            description: get_default_image_description(),
            has_description: false,
            render_intent: cm::WpColorManagerV1RenderIntent::PERCEPTUAL,
        }
    }
}

/// The color management surface. The image description and the render
/// intent are double-buffered: the requests write the pending state,
/// wl_surface.commit queues it with the content update, and it becomes
/// current when that update is applied (together with its buffer).
pub struct ColorManagementSurface {
    pub self_: Mut<Wp<ColorManagementSurface>>,
    pub surface: Wp<WlSurfaceResource>,

    pub(crate) resource: Sp<cm::WpColorManagementSurfaceV1>,
    pub(crate) client: Mut<Option<Client>>,
    pub(crate) image_description: Mut<PImageDescription>,
    pub(crate) last_image_description: Mut<PImageDescription>,
    pub(crate) has_image_description: Mut<bool>,
    pub(crate) render_intent: Mut<cm::WpColorManagerV1RenderIntent>,
    pub(crate) needs_new_metadata: Mut<bool>,
    pub(crate) hdr_metadata: Mut<HdrOutputMetadata>,
    /// The state the requests write, and whether they wrote it since the last commit.
    pub(crate) pending: Mut<ColorManagementSurfaceState>,
    pub(crate) pending_changed: Mut<bool>,
    /// Committed states waiting for their content update, oldest first.
    pub(crate) queued: Mut<Vec<(SurfaceStateRef, ColorManagementSurfaceState)>>,
    /// Set by the destroy request: the object is gone for the client, but
    /// the wl_surface keeps it until a commit applies the unset that destroy
    /// implies (or a new colour management surface takes its state over).
    pub(crate) retired: Mut<bool>,
}

impl Object for ColorManagementSurface {}
hyperwm_utils::impl_castable!(ColorManagementSurface);

impl ColorManagementSurface {
    /// Creates the color management surface resource; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<ColorManagementSurface>,
        resource: Sp<cm::WpColorManagementSurfaceV1>,
        surface: Sp<WlSurfaceResource>,
    ) -> ColorManagementSurface {
        let s = ColorManagementSurface {
            self_: Mut::new(Wp::null()),
            surface: surface.downgrade(),
            resource,
            client: Mut::new(None),
            image_description: Mut::new(Wp::null()),
            last_image_description: Mut::new(Wp::null()),
            has_image_description: Mut::new(false),
            render_intent: Mut::new(cm::WpColorManagerV1RenderIntent::PERCEPTUAL),
            needs_new_metadata: Mut::new(false),
            hdr_metadata: Mut::new(HdrOutputMetadata::default()),
            pending: Mut::new(ColorManagementSurfaceState::unset()),
            pending_changed: Mut::new(false),
            queued: Mut::new(Vec::new()),
            retired: Mut::new(false),
        };

        if !s.good() {
            return s;
        }

        s.client.set(Some(s.resource.client()));
        s.image_description.set(get_default_image_description());

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            log!(Trace, "Destroy wp cm surface {}", this.surface.addr());
            this.retire();
            PROTO_COLOR_MANAGEMENT.pin().destroy_resource_surface(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            log!(Trace, "Destroy wp cm surface {}", this.surface.addr());
            PROTO_COLOR_MANAGEMENT.pin().destroy_resource_surface(&this);
        });

        let t = this.clone();
        s.resource
            .set_set_image_description(move |r, image_description, render_intent| {
                let this = t.pin();
                log!(
                    Trace,
                    "Set image description for surface={:x}, desc={}, intent={}",
                    r as *const _ as usize,
                    image_description.addr(),
                    render_intent.0
                );

                if this.surface.expired() {
                    r.error(
                        cm::WpColorManagementSurfaceV1Error::INERT,
                        "Surface is inert",
                    );
                    return;
                }

                let po = cm::WpImageDescriptionV1::from_resource(image_description);
                if !po.valid() {
                    r.error(
                        cm::WpColorManagementSurfaceV1Error::IMAGE_DESCRIPTION,
                        "Image description creation failed",
                    );
                    return;
                }
                let debug = PROTO_COLOR_MANAGEMENT.pin().debug;
                if !is_intent_supported(render_intent, r.version(), debug) {
                    r.error(
                        cm::WpColorManagementSurfaceV1Error::RENDER_INTENT,
                        "Unsupported render intent",
                    );
                    return;
                }

                let found = PROTO_COLOR_MANAGEMENT
                    .pin()
                    .image_descriptions
                    .find(|other| other.resource().resource().as_ref() == Some(image_description));
                let Some(found) = found else {
                    r.error(
                        cm::WpColorManagementSurfaceV1Error::IMAGE_DESCRIPTION,
                        "Image description not found",
                    );
                    return;
                };
                // A description that failed (or never became ready) carries no settings.
                if !found.is_ready() {
                    r.error(
                        cm::WpColorManagementSurfaceV1Error::IMAGE_DESCRIPTION,
                        "Image description is not ready",
                    );
                    return;
                }

                this.pending.set(ColorManagementSurfaceState {
                    description: found.settings.get(),
                    has_description: true,
                    render_intent,
                });
                this.pending_changed.set(true);
            });
        let t = this.clone();
        s.resource.set_unset_image_description(move |r| {
            let this = t.pin();
            log!(
                Trace,
                "Unset image description for surface={:x}",
                r as *const _ as usize
            );
            if this.surface.expired() {
                r.error(
                    cm::WpColorManagementSurfaceV1Error::INERT,
                    "Surface is inert",
                );
                return;
            }
            this.pending.set(ColorManagementSurfaceState::unset());
            this.pending_changed.set(true);
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.valid() && self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }

    /// The current image description: the surface's, or the default one
    /// when it has none.
    pub fn description(&self) -> PImageDescription {
        let description = self.image_description.get();
        if !self.has_image_description() || !description.valid() {
            return get_default_image_description();
        }
        description
    }

    /// Returns the image description.
    pub fn image_description(&self) -> ImageDescriptionData {
        match self.description().try_pin() {
            Some(description) => description.value().clone(),
            None => ImageDescriptionData::default(),
        }
    }

    /// Returns whether it has image description.
    pub fn has_image_description(&self) -> bool {
        self.has_image_description.get()
    }

    /// The current render intent.
    pub fn render_intent(&self) -> cm::WpColorManagerV1RenderIntent {
        self.render_intent.get()
    }

    /// The destroy request does the same as unset_image_description, which
    /// is double-buffered: the wl_surface keeps the object (and its current
    /// description) until a commit applies the unset.
    fn retire(&self) {
        let Some(surface) = self.surface.try_pin() else {
            return;
        };
        let this = self.self_.get().lock();
        if !this.valid() || !surface.color_management.get().points_to(self) {
            return;
        }
        self.pending.set(ColorManagementSurfaceState::unset());
        self.pending_changed.set(true);
        self.retired.set(true);
        surface.retired_color_management.set(this);
    }

    /// Whether the object was destroyed by the client.
    pub fn is_retired(&self) -> bool {
        self.retired.get()
    }

    /// Whether a retired object has applied everything it was given: the
    /// wl_surface can let it go.
    pub(crate) fn is_settled(&self) -> bool {
        self.retired.get() && !self.pending_changed.get() && self.queued.borrow().is_empty()
    }

    /// Takes over the state of the retired object `old` of the same
    /// wl_surface (get_surface after destroy, before the commit): the current
    /// description stays until the commits already made or still pending
    /// apply.
    pub(crate) fn take_over(&self, old: &ColorManagementSurface) {
        self.image_description.set(old.image_description.get());
        self.last_image_description
            .set(old.last_image_description.get());
        self.has_image_description
            .set(old.has_image_description.get());
        self.render_intent.set(old.render_intent.get());
        self.needs_new_metadata.set(old.needs_new_metadata.get());
        self.hdr_metadata.set(old.hdr_metadata.get());
        self.pending.set(old.pending.get());
        self.pending_changed.set(old.pending_changed.replace(false));
        self.queued.set(old.queued.take());
    }

    /// Queues the pending state with the content update `state`
    /// (wl_surface.commit); `apply_for_state` makes it current when that
    /// update is applied. Nothing is queued when no request changed it.
    pub(crate) fn commit_pending(&self, state: &SurfaceStateRef) {
        if !self.pending_changed.replace(false) {
            return;
        }
        let pending = self.pending.get();
        self.queued.push((state.clone(), pending));
    }

    /// Makes the queued states up to the content update `state` current: the
    /// ones of updates merged into it (whose queue entries are gone) and its
    /// own. Returns whether the current state changed.
    pub(crate) fn apply_for_state(&self, state: &Mut<SurfaceState>) -> bool {
        let mut latest = None;
        loop {
            let entry = {
                let mut queued = self.queued.borrow_mut();
                match queued.first() {
                    Some((owner, _)) if owner.expired() || owner.points_to(state) => {
                        Some(queued.remove(0))
                    }
                    _ => None,
                }
            };
            let Some((_, entry)) = entry else {
                break;
            };
            latest = Some(entry);
        }
        latest.is_some_and(|latest| self.apply(latest))
    }

    /// Makes every queued state and the pending one current (a commit that
    /// is applied at once). Returns whether the current state changed.
    pub(crate) fn apply_all_pending(&self) -> bool {
        let mut latest = self
            .queued
            .take()
            .into_iter()
            .last()
            .map(|(_, entry)| entry);
        if self.pending_changed.replace(false) {
            latest = Some(self.pending.get());
        }
        latest.is_some_and(|latest| self.apply(latest))
    }

    /// Makes `state` current; returns whether that changed the description.
    fn apply(&self, state: ColorManagementSurfaceState) -> bool {
        let changed = state.has_description != self.has_image_description.get()
            || state.description != self.image_description.get();
        self.image_description.set(state.description);
        self.has_image_description.set(state.has_description);
        self.render_intent.set(state.render_intent);
        if changed {
            self.needs_new_metadata.set(true);
        }
        changed
    }

    /// Returns the hdr metadata.
    pub fn hdr_metadata(&self) -> HdrOutputMetadata {
        self.hdr_metadata.get()
    }

    /// Sets the hdr metadata.
    pub fn set_hdr_metadata(&self, metadata: &HdrOutputMetadata) {
        self.hdr_metadata.set(*metadata);
        self.last_image_description
            .set(self.image_description.get());
        self.needs_new_metadata.set(false);
    }

    /// Returns whether needs hdr metadata update.
    pub fn needs_hdr_metadata_update(&self) -> bool {
        if !self.needs_new_metadata.get() {
            return false;
        }
        if self.image_description.get() == self.last_image_description.get() {
            self.needs_new_metadata.set(false);
        }
        self.needs_new_metadata.get()
    }

    /// Returns whether it is hdr.
    pub fn is_hdr(&self) -> bool {
        let tf = self.image_description().transfer_function;
        tf == TransferFunction::St2084Pq || tf == TransferFunction::Hlg || self.is_windows_sc_rgb()
    }

    /// Returns whether it is windows sc rgb.
    pub fn is_windows_sc_rgb(&self) -> bool {
        let desc = self.image_description();
        desc.primaries_named == Primaries::Srgb
            && desc.transfer_function == TransferFunction::ExtLinear
    }
}

/// The signal listeners of the color management feedback surface.
#[derive(Default)]
pub struct ColorManagementFeedbackSurfaceListeners {
    pub enter: ListenerHandle,
    pub leave: ListenerHandle,
}

/// The color management feedback surface.
pub struct ColorManagementFeedbackSurface {
    pub self_: Mut<Wp<ColorManagementFeedbackSurface>>,
    pub surface: Wp<WlSurfaceResource>,

    pub(crate) resource: Sp<cm::WpColorManagementSurfaceFeedbackV1>,
    pub(crate) client: Mut<Option<Client>>,
    pub(crate) current_preferred_id: Mut<u64>,
    pub(crate) listeners: Mut<ColorManagementFeedbackSurfaceListeners>,
}

impl Object for ColorManagementFeedbackSurface {}
hyperwm_utils::impl_castable!(ColorManagementFeedbackSurface);

impl ColorManagementFeedbackSurface {
    /// Creates the color management feedback surface resource; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<ColorManagementFeedbackSurface>,
        resource: Sp<cm::WpColorManagementSurfaceFeedbackV1>,
        surface: Sp<WlSurfaceResource>,
    ) -> ColorManagementFeedbackSurface {
        let s = ColorManagementFeedbackSurface {
            self_: Mut::new(Wp::null()),
            surface: surface.downgrade(),
            resource,
            client: Mut::new(None),
            current_preferred_id: Mut::new(0),
            listeners: Mut::new(ColorManagementFeedbackSurfaceListeners::default()),
        };

        if !s.good() {
            return s;
        }

        s.client.set(Some(s.resource.client()));

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            log!(
                Trace,
                "Destroy wp cm feedback surface {}",
                this.surface.addr()
            );
            PROTO_COLOR_MANAGEMENT
                .pin()
                .destroy_resource_feedback_surface(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            log!(
                Trace,
                "Destroy wp cm feedback surface {}",
                this.surface.addr()
            );
            PROTO_COLOR_MANAGEMENT
                .pin()
                .destroy_resource_feedback_surface(&this);
        });

        let t = this.clone();
        s.resource.set_get_preferred(move |r, id| {
            let this = t.pin();
            log!(Trace, "Get preferred for id {}", id);

            if this.surface.expired() {
                r.error(
                    cm::WpColorManagementSurfaceFeedbackV1Error::INERT,
                    "Surface is inert",
                );
                return;
            }

            let resource =
                new_image_description(&r.client(), r.version(), id, true, || r.no_memory());
            if !resource.valid() {
                return;
            }

            resource.self_.set(resource.downgrade());
            resource
                .settings
                .set(this.surface.pin().get_preferred_image_description());
            if let Some(settings) = resource.settings.get().try_pin() {
                this.current_preferred_id.set(settings.id());
            }

            resource.send_maybe_ready();
        });

        let t = this.clone();
        s.resource.set_get_preferred_parametric(move |r, id| {
            let this = t.pin();
            log!(Trace, "Get preferred for id {}", id);

            if this.surface.expired() {
                r.error(
                    cm::WpColorManagementSurfaceFeedbackV1Error::INERT,
                    "Surface is inert",
                );
                return;
            }

            let resource =
                new_image_description(&r.client(), r.version(), id, true, || r.no_memory());
            if !resource.valid() {
                return;
            }

            resource.self_.set(resource.downgrade());
            resource
                .settings
                .set(this.surface.pin().get_preferred_image_description());
            let Some(settings) = resource.settings.get().try_pin() else {
                resource.send_maybe_ready();
                return;
            };
            this.current_preferred_id.set(settings.id());

            if !PROTO_COLOR_MANAGEMENT.pin().debug && settings.value().icc.present {
                log!(Err, "FIXME: send ICC profile data");
                // Rejecting the request with `UNSUPPORTED_FEATURE` ("ICC profiles are not supported") is disabled for now.
            }

            resource.send_maybe_ready();
        });

        let t = this.clone();
        let enter = surface.events.enter.listen(move |_monitor| {
            t.pin().on_preferred_changed();
        });
        let t = this.clone();
        let leave = surface.events.leave.listen(move |_monitor| {
            t.pin().on_preferred_changed();
        });
        {
            let mut listeners = s.listeners.borrow_mut();
            listeners.enter = enter;
            listeners.leave = leave;
        }

        s
    }

    /// Handles preferred changed.
    fn on_preferred_changed(&self) {
        let Some(surface) = self.surface.try_pin() else {
            return;
        };
        if self.surface.expired() {
            return;
        }

        if surface.entered_outputs.len() == 1 {
            let Some(preferred) = surface.get_preferred_image_description().try_pin() else {
                return;
            };
            self.send_preferred_changed(preferred.id());
        }
    }

    /// Sends preferred_changed (version 1, ids that fit 32 bits) or
    /// preferred_changed2 for `id` unless the client already has it; the
    /// reserved identity 0 is never sent.
    fn send_preferred_changed(&self, id: u64) {
        if id == 0 || self.current_preferred_id.get() == id {
            return;
        }
        let lo = (id & 0xFFFFFFFF) as u32;
        let hi = (id >> 32) as u32;
        if self.resource.version() > 1 {
            self.resource.send_preferred_changed2(hi, lo);
        } else if hi == 0 {
            self.resource.send_preferred_changed(lo);
        } else {
            return;
        }
        self.current_preferred_id.set(id);
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }
}

/// The icc file.
#[derive(Clone, Copy, Debug)]
pub struct IccFile {
    pub fd: i32,
    pub length: u32,
    pub offset: u32,
}

impl Default for IccFile {
    fn default() -> Self {
        IccFile {
            fd: -1,
            length: 0,
            offset: 0,
        }
    }
}

impl PartialEq for IccFile {
    fn eq(&self, i2: &Self) -> bool {
        self.fd == i2.fd
    }
}

/// The color management icc creator.
pub struct ColorManagementIccCreator {
    pub self_: Mut<Wp<ColorManagementIccCreator>>,

    pub settings: Mut<ImageDescriptionData>,
    pub icc: Mut<IccFile>,

    pub(crate) resource: Sp<cm::WpImageDescriptionCreatorIccV1>,
    pub(crate) client: Mut<Option<Client>>,
}

impl Object for ColorManagementIccCreator {}
hyperwm_utils::impl_castable!(ColorManagementIccCreator);

impl ColorManagementIccCreator {
    /// Creates the color management ICC creator resource; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<ColorManagementIccCreator>,
        resource: Sp<cm::WpImageDescriptionCreatorIccV1>,
    ) -> ColorManagementIccCreator {
        let s = ColorManagementIccCreator {
            self_: Mut::new(Wp::null()),
            settings: Mut::new(ImageDescriptionData::default()),
            icc: Mut::new(IccFile::default()),
            resource,
            client: Mut::new(None),
        };

        if !s.good() {
            return s;
        }
        //
        s.client.set(Some(s.resource.client()));

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_COLOR_MANAGEMENT
                    .pin()
                    .destroy_resource_icc_creator(&this);
            }
        });

        let t = this.clone();
        s.resource.set_create(move |r, id| {
            let this = t.pin();
            log!(Trace, "Create image description from icc for id {}", id);

            // FIXME actually check completeness
            let icc = this.icc.get();
            if icc.fd < 0 || icc.length == 0 {
                r.error(
                    cm::WpImageDescriptionCreatorParamsV1Error::INCOMPLETE_SET,
                    "Missing required settings",
                );
                return;
            }

            let resource =
                new_image_description(&r.client(), r.version(), id, false, || r.no_memory());
            if !resource.valid() {
                return;
            }

            log!(
                Err,
                "FIXME: Parse icc file {}({},{}) for id {}",
                icc.fd,
                icc.offset,
                icc.length,
                id
            );

            // FIXME actually check support
            if icc.fd < 0 || icc.length == 0 {
                resource
                    .resource()
                    .send_failed(cm::WpImageDescriptionV1Cause::UNSUPPORTED, "unsupported");
                return;
            }

            resource.self_.set(resource.downgrade());
            resource
                .settings
                .set(ImageDescription::from_data(&this.settings.borrow()));

            resource.send_maybe_ready();

            PROTO_COLOR_MANAGEMENT
                .pin()
                .destroy_resource_icc_creator(&this);
        });

        let t = this.clone();
        s.resource.set_set_icc_file(move |_r, fd, offset, length| {
            let this = t.pin();
            this.icc.set(IccFile {
                fd: std::os::fd::AsRawFd::as_raw_fd(&fd),
                offset,
                length,
            });
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }
}

/// The pc tf constant.
const PC_TF: u32 = 1 << 0;
/// The pc tf power constant.
const PC_TF_POWER: u32 = 1 << 1;
/// The pc primaries constant.
const PC_PRIMARIES: u32 = 1 << 2;
/// The pc luminances constant.
const PC_LUMINANCES: u32 = 1 << 3;
/// The pc mastering primaries constant.
const PC_MASTERING_PRIMARIES: u32 = 1 << 4;
/// The pc mastering luminances constant.
const PC_MASTERING_LUMINANCES: u32 = 1 << 5;
/// The pc cll constant.
const PC_CLL: u32 = 1 << 6;
/// The pc fall constant.
const PC_FALL: u32 = 1 << 7;

/// The color management parametric creator.
pub struct ColorManagementParametricCreator {
    pub self_: Mut<Wp<ColorManagementParametricCreator>>,

    pub settings: Mut<ImageDescriptionData>,

    pub(crate) resource: Sp<cm::WpImageDescriptionCreatorParamsV1>,
    pub(crate) client: Mut<Option<Client>>,
    /// enum eValuesSet
    pub(crate) values_set: Mut<u32>,
}

impl Object for ColorManagementParametricCreator {}
hyperwm_utils::impl_castable!(ColorManagementParametricCreator);

impl ColorManagementParametricCreator {
    /// Creates the color management parametric creator resource; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<ColorManagementParametricCreator>,
        resource: Sp<cm::WpImageDescriptionCreatorParamsV1>,
    ) -> ColorManagementParametricCreator {
        let s = ColorManagementParametricCreator {
            self_: Mut::new(Wp::null()),
            settings: Mut::new(ImageDescriptionData::default()),
            resource,
            client: Mut::new(None),
            values_set: Mut::new(0),
        };

        if !s.good() {
            return s;
        }
        //
        s.client.set(Some(s.resource.client()));

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_COLOR_MANAGEMENT
                    .pin()
                    .destroy_resource_parametric_creator(&this);
            }
        });

        let t = this.clone();
        s.resource.set_create(move |r, id| {
            let this = t.pin();
            log!(Trace, "Create image description from params for id {}", id);

            // The transfer function and the primaries are required.
            let values_set = this.values_set.get();
            if values_set & (PC_TF | PC_TF_POWER) == 0 || values_set & PC_PRIMARIES == 0 {
                r.error(
                    cm::WpImageDescriptionCreatorParamsV1Error::INCOMPLETE_SET,
                    "Missing required settings",
                );
                return;
            }
            {
                let settings = this.settings.borrow();
                if values_set & PC_CLL != 0
                    && values_set & PC_FALL != 0
                    && settings.max_fall > settings.max_cll
                {
                    drop(settings);
                    r.error(
                        cm::WpImageDescriptionCreatorParamsV1Error::INVALID_LUMINANCE,
                        "max_fall is greater than max_cll",
                    );
                    return;
                }
            }

            let resource =
                new_image_description(&r.client(), r.version(), id, false, || r.no_memory());
            if !resource.valid() {
                return;
            }

            // Primaries that span no colour space cannot be converted.
            if !this.settings.borrow().get_primaries().is_valid() {
                resource.resource().send_failed(
                    cm::WpImageDescriptionV1Cause::UNSUPPORTED,
                    "unsupported primaries",
                );
                PROTO_COLOR_MANAGEMENT
                    .pin()
                    .destroy_resource_parametric_creator(&this);
                return;
            }

            if values_set & (PC_TF | PC_TF_POWER) != 0 && values_set & PC_LUMINANCES == 0 {
                let mut settings = this.settings.borrow_mut();
                settings.luminances = PcLuminances {
                    min: settings.get_tf_min_luminance(-1.0),
                    max: settings.get_tf_max_luminance(-1) as u32,
                    reference: settings.get_tf_ref_luminance(-1) as u32,
                };
            }

            resource.self_.set(resource.downgrade());
            resource
                .settings
                .set(ImageDescription::from_data(&this.settings.borrow()));

            resource.send_maybe_ready();

            PROTO_COLOR_MANAGEMENT
                .pin()
                .destroy_resource_parametric_creator(&this);
        });
        let t = this.clone();
        s.resource.set_set_tf_named(move |r, tf| {
            let this = t.pin();
            log!(Trace, "Set image description transfer function to {}", tf.0);
            // set_tf_named and set_tf_power set the same property.
            if this.values_set.get() & (PC_TF | PC_TF_POWER) != 0 {
                r.error(
                    cm::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET,
                    "Transfer function already set",
                );
                return;
            }

            // Only the names this version announces.
            if !is_tf_supported(tf, r.version()) {
                r.error(
                    cm::WpImageDescriptionCreatorParamsV1Error::INVALID_TF,
                    "Unsupported transfer function",
                );
                return;
            }

            this.settings.borrow_mut().transfer_function = convert_transfer_function_from_wp(tf);
            this.values_set.set(this.values_set.get() | PC_TF);
        });
        let t = this.clone();
        s.resource.set_set_tf_power(move |r, eexp| {
            let this = t.pin();
            log!(Trace, "Set image description tf power to {}", eexp);
            if !PROTO_COLOR_MANAGEMENT.pin().debug {
                r.error(
                    cm::WpImageDescriptionCreatorParamsV1Error::UNSUPPORTED_FEATURE,
                    "TF power is not supported",
                );
                return;
            }
            if this.values_set.get() & (PC_TF | PC_TF_POWER) != 0 {
                r.error(
                    cm::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET,
                    "Transfer function already set",
                );
                return;
            }
            let power = eexp as f32 / 10000.0;
            if !(1.0..=10.0).contains(&power) {
                r.error(
                    cm::WpImageDescriptionCreatorParamsV1Error::INVALID_TF,
                    "Power should be between 1.0 and 10.0",
                );
                return;
            }
            this.settings.borrow_mut().transfer_function_power = power;
            this.values_set.set(this.values_set.get() | PC_TF_POWER);
        });
        let t = this.clone();
        s.resource.set_set_primaries_named(move |r, primaries| {
            let this = t.pin();
            log!(
                Trace,
                "Set image description primaries by name {}",
                primaries.0
            );
            if this.values_set.get() & PC_PRIMARIES != 0 {
                r.error(
                    cm::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET,
                    "Primaries already set",
                );
                return;
            }

            let named = if ANNOUNCED_PRIMARIES.contains(&primaries) {
                convert_primaries_from_wp(primaries)
            } else if PROTO_COLOR_MANAGEMENT.pin().debug {
                // Debug output lets unknown names through as sRGB (BT.709).
                log!(
                    Warn,
                    "Unknown primaries {}, using sRGB primaries",
                    primaries.0
                );
                Primaries::Srgb
            } else {
                r.error(
                    cm::WpImageDescriptionCreatorParamsV1Error::INVALID_PRIMARIES_NAMED,
                    "Unsupported primaries",
                );
                return;
            };

            {
                let mut settings = this.settings.borrow_mut();
                settings.primaries_name_set = true;
                settings.primaries_named = named;
                settings.primaries = *get_primaries(named);
            }
            this.values_set.set(this.values_set.get() | PC_PRIMARIES);
        });
        let t = this.clone();
        s.resource
            .set_set_primaries(move |r, r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y| {
                let this = t.pin();
                log!(
                    Trace,
                    "Set image description primaries by values r:{},{} g:{},{} b:{},{} w:{},{}",
                    r_x,
                    r_y,
                    g_x,
                    g_y,
                    b_x,
                    b_y,
                    w_x,
                    w_y
                );
                if this.values_set.get() & PC_PRIMARIES != 0 {
                    r.error(
                        cm::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET,
                        "Primaries already set",
                    );
                    return;
                }
                {
                    let mut settings = this.settings.borrow_mut();
                    settings.primaries_name_set = false;
                    settings.primaries =
                        primaries_from_proto(r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y);
                }
                this.values_set.set(this.values_set.get() | PC_PRIMARIES);
            });
        let t = this.clone();
        s.resource
            .set_set_luminances(move |r, min_lum, max_lum, reference_lum| {
                let this = t.pin();
                let min = min_lum as f32 / 10000.0;
                log!(
                    Trace,
                    "Set image description luminances to {} - {} ({})",
                    min,
                    max_lum,
                    reference_lum
                );
                if this.values_set.get() & PC_LUMINANCES != 0 {
                    r.error(
                        cm::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET,
                        "Luminances already set",
                    );
                    return;
                }
                if max_lum as f32 <= min || reference_lum as f32 <= min {
                    r.error(
                        cm::WpImageDescriptionCreatorParamsV1Error::INVALID_LUMINANCE,
                        "Invalid luminances",
                    );
                    return;
                }
                this.settings.borrow_mut().luminances = PcLuminances {
                    min,
                    max: max_lum,
                    reference: reference_lum,
                };
                this.values_set.set(this.values_set.get() | PC_LUMINANCES);
            });
        let t = this.clone();
        s.resource.set_set_mastering_display_primaries(
            move |r, r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y| {
                let this = t.pin();
                log!(
                    Trace,
                    "Set image description mastering primaries by values r:{},{} g:{},{} b:{},{} w:{},{}",
                    r_x,
                    r_y,
                    g_x,
                    g_y,
                    b_x,
                    b_y,
                    w_x,
                    w_y
                );
                if this.values_set.get() & PC_MASTERING_PRIMARIES != 0 {
                    r.error(
                        cm::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET,
                        "Mastering primaries already set",
                    );
                    return;
                }

                this.settings.borrow_mut().mastering_primaries =
                    primaries_from_proto(r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y);
                this.values_set
                    .set(this.values_set.get() | PC_MASTERING_PRIMARIES);

                // FIXME:
                // If a compositor additionally supports target color volume exceeding the primary color volume, it must advertise wp_color_manager_v1.feature.extended_target_volume.
                // If a client uses target color volume exceeding the primary color volume and the compositor does not support it, the result is implementation defined.
                // Compositors are recommended to detect this case and fail the image description gracefully, but it may as well result in color artifacts.
            },
        );
        let t = this.clone();
        s.resource
            .set_set_mastering_luminance(move |r, min_lum, max_lum| {
                let this = t.pin();
                let min = min_lum as f32 / 10000.0;
                log!(
                    Trace,
                    "Set image description mastering luminances to {} - {}",
                    min,
                    max_lum
                );
                if this.values_set.get() & PC_MASTERING_LUMINANCES != 0 {
                    r.error(
                        cm::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET,
                        "Mastering luminances already set",
                    );
                    return;
                }
                if max_lum as f32 <= min {
                    r.error(
                        cm::WpImageDescriptionCreatorParamsV1Error::INVALID_LUMINANCE,
                        "Invalid luminances",
                    );
                    return;
                }

                this.settings.borrow_mut().mastering_luminances =
                    PcMasteringLuminances { min, max: max_lum };
                this.values_set
                    .set(this.values_set.get() | PC_MASTERING_LUMINANCES);
            });
        let t = this.clone();
        s.resource.set_set_max_cll(move |r, max_cll| {
            let this = t.pin();
            log!(
                Trace,
                "Set image description max content light level to {}",
                max_cll
            );
            if this.values_set.get() & PC_CLL != 0 {
                r.error(
                    cm::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET,
                    "Max CLL already set",
                );
                return;
            }
            this.settings.borrow_mut().max_cll = max_cll;
            this.values_set.set(this.values_set.get() | PC_CLL);
        });
        let t = this.clone();
        s.resource.set_set_max_fall(move |r, max_fall| {
            let this = t.pin();
            log!(
                Trace,
                "Set image description max frame-average light level to {}",
                max_fall
            );
            if this.values_set.get() & PC_FALL != 0 {
                r.error(
                    cm::WpImageDescriptionCreatorParamsV1Error::ALREADY_SET,
                    "Max FALL already set",
                );
                return;
            }
            this.settings.borrow_mut().max_fall = max_fall;
            this.values_set.set(this.values_set.get() | PC_FALL);
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }
}

/// The color management image description.
pub struct ColorManagementImageDescription {
    pub self_: Mut<Wp<ColorManagementImageDescription>>,

    pub settings: Mut<PImageDescription>,

    pub(crate) resource: Sp<cm::WpImageDescriptionV1>,
    pub(crate) client: Mut<Option<Client>>,
    pub(crate) allow_get_information: Mut<bool>,
    /// Set when ready was sent; a description that failed stays not ready.
    pub(crate) ready: Mut<bool>,
}

impl Object for ColorManagementImageDescription {}
hyperwm_utils::impl_castable!(ColorManagementImageDescription);

impl ColorManagementImageDescription {
    /// Creates the color management image description resource; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<ColorManagementImageDescription>,
        resource: Sp<cm::WpImageDescriptionV1>,
        allow_get_information: bool,
    ) -> ColorManagementImageDescription {
        let s = ColorManagementImageDescription {
            self_: Mut::new(Wp::null()),
            settings: Mut::new(Wp::null()),
            resource,
            client: Mut::new(None),
            allow_get_information: Mut::new(allow_get_information),
            ready: Mut::new(false),
        };

        if !s.good() {
            return s;
        }

        s.client.set(Some(s.resource.client()));

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_COLOR_MANAGEMENT
                    .pin()
                    .destroy_resource_image_description(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_COLOR_MANAGEMENT
                    .pin()
                    .destroy_resource_image_description(&this);
            }
        });

        let t = this.clone();
        s.resource.set_get_information(move |r, id| {
            let this = t.pin();
            log!(
                Trace,
                "Get image information for image={:x}, id={}",
                r as *const _ as usize,
                id
            );
            let Some(settings) = this.settings.get().try_pin().filter(|_| this.is_ready()) else {
                r.error(
                    cm::WpImageDescriptionV1Error::NOT_READY,
                    "Image description is not ready",
                );
                return;
            };
            if !this.allow_get_information.get() {
                r.error(
                    cm::WpImageDescriptionV1Error::NO_INFORMATION,
                    "Image descriptions doesn't allow get_information request",
                );
                return;
            }

            let settings = settings.value().clone();
            let resource = ColorManagementImageDescriptionInfo::new(
                cm::WpImageDescriptionInfoV1::new(&r.client(), r.version(), id),
                &settings,
            );

            if !resource.good() {
                r.no_memory();
            }

            // The image description info sends everything in the constructor and is ready to be destroyed at this point.
            drop(resource);
        });

        s
    }

    /// Builds the object from the reference.
    pub fn from_reference(res: &Resource) -> Sp<ColorManagementImageDescription> {
        let data = cm::WpImageDescriptionV1::from_resource(res)
            .try_deref()
            .and_then(|r| r.data::<Wp<ColorManagementImageDescription>>());
        match data.and_then(|d| d.try_pin()) {
            Some(data) => data.self_.lock(),
            None => Sp::null(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }

    /// Returns the resource.
    pub fn resource(&self) -> Sp<cm::WpImageDescriptionV1> {
        self.resource.clone()
    }

    /// Whether ready was sent (the object may be used).
    pub fn is_ready(&self) -> bool {
        self.ready.get()
    }

    /// Sends ready (or ready2), or failed when the description has no settings or its identity does not fit version 1.
    pub fn send_maybe_ready(&self) -> bool {
        let Some(id) = self.settings.get().try_pin().map(|settings| settings.id()) else {
            self.resource.send_failed(
                cm::WpImageDescriptionV1Cause::OPERATING_SYSTEM,
                "No image description",
            );
            return false;
        };
        let lo = (id & 0xFFFFFFFF) as u32;
        let hi = (id >> 32) as u32;

        if self.resource.version() > 1 {
            self.resource.send_ready2(hi, lo);
        } else if hi == 0 {
            self.resource.send_ready(lo);
        } else {
            self.resource.send_failed(
                cm::WpImageDescriptionV1Cause::LOW_VERSION,
                "id is too large",
            );
            return false;
        }

        self.ready.set(true);
        true
    }
}

/// The color management image description info.
pub struct ColorManagementImageDescriptionInfo {
    pub(crate) resource: Sp<cm::WpImageDescriptionInfoV1>,
    pub(crate) client: Option<Client>,
    pub(crate) settings: ImageDescriptionData,
}

impl ColorManagementImageDescriptionInfo {
    /// Creates a new instance.
    pub fn new(
        resource: Sp<cm::WpImageDescriptionInfoV1>,
        settings: &ImageDescriptionData,
    ) -> ColorManagementImageDescriptionInfo {
        let mut s = ColorManagementImageDescriptionInfo {
            resource,
            client: None,
            settings: settings.clone(),
        };

        if !s.good() {
            return s;
        }

        s.client = Some(s.resource.client());

        let to_proto = |value: f64| -> i32 { ((value as f32) * PRIMARIES_SCALE).round() as i32 };
        let settings = &s.settings;
        let r = &s.resource;

        // FIXME: send the ICC file (`send_icc_file(icc.fd, icc.length)`) when `icc.fd >= 0`.

        // send preferred client paramateres
        r.send_primaries(
            to_proto(settings.primaries.red.x),
            to_proto(settings.primaries.red.y),
            to_proto(settings.primaries.green.x),
            to_proto(settings.primaries.green.y),
            to_proto(settings.primaries.blue.x),
            to_proto(settings.primaries.blue.y),
            to_proto(settings.primaries.white.x),
            to_proto(settings.primaries.white.y),
        );

        if settings.primaries_name_set {
            r.send_primaries_named(convert_primaries_to_wp(settings.primaries_named));
        }

        // A power curve replaces the named transfer function (set_tf_power keeps the default name).
        if settings.transfer_function_power != 1.0 {
            r.send_tf_power((settings.transfer_function_power * 10000.0).round() as u32);
        } else {
            r.send_tf_named(convert_transfer_function_to_wp(
                settings.transfer_function,
                r.version() == 1,
            ));
        }

        r.send_luminances(
            (settings.luminances.min * 10000.0).round() as u32,
            settings.luminances.max,
            settings.luminances.reference,
        );

        let mp = &settings.mastering_primaries;
        let target_primaries = if mp.red.x != 0.0
            || mp.red.y != 0.0
            || mp.green.x != 0.0
            || mp.green.y != 0.0
            || mp.blue.x != 0.0
            || mp.blue.y != 0.0
        {
            &settings.mastering_primaries
        } else {
            &settings.primaries
        };
        r.send_target_primaries(
            to_proto(target_primaries.red.x),
            to_proto(target_primaries.red.y),
            to_proto(target_primaries.green.x),
            to_proto(target_primaries.green.y),
            to_proto(target_primaries.blue.x),
            to_proto(target_primaries.blue.y),
            to_proto(target_primaries.white.x),
            to_proto(target_primaries.white.y),
        );
        if settings.mastering_luminances.max > 0 {
            r.send_target_luminance(
                (settings.mastering_luminances.min * 10000.0).round() as u32,
                settings.mastering_luminances.max,
            );
        } else {
            r.send_target_luminance(
                (settings.luminances.min * 10000.0).round() as u32,
                settings.luminances.max,
            );
        }

        if settings.max_cll > 0 || settings.max_fall > 0 {
            r.send_target_max_cll(settings.max_cll);
            r.send_target_max_fall(settings.max_fall);
        }

        r.send_done();

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.clone()
    }
}

/// The color management protocol: its global and bound objects.
pub struct ColorManagementProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<ColorManager>>>,
    pub(crate) outputs: Mut<Vec<Sp<ColorManagementOutput>>>,
    pub(crate) surfaces: Mut<Vec<Sp<ColorManagementSurface>>>,
    pub(crate) feedback_surfaces: Mut<Vec<Sp<ColorManagementFeedbackSurface>>>,
    pub(crate) icc_creators: Mut<Vec<Sp<ColorManagementIccCreator>>>,
    pub(crate) parametric_creators: Mut<Vec<Sp<ColorManagementParametricCreator>>>,
    pub(crate) image_descriptions: Mut<Vec<Sp<ColorManagementImageDescription>>>,
    pub(crate) debug: bool,
}

impl Object for ColorManagementProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ColorManagementProtocol: dyn IWaylandProtocol);

impl ColorManagementProtocol {
    /// Creates the color management protocol (debug output off); built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<ColorManagementProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ColorManagementProtocol {
        Self::new_debug(this, iface, ver, name, false)
    }

    /// Returns the new debug.
    pub fn new_debug(
        this: &Wp<ColorManagementProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
        debug: bool,
    ) -> ColorManagementProtocol {
        ColorManagementProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            outputs: Mut::new(Vec::new()),
            surfaces: Mut::new(Vec::new()),
            feedback_surfaces: Mut::new(Vec::new()),
            icc_creators: Mut::new(Vec::new()),
            parametric_creators: Mut::new(Vec::new()),
            image_descriptions: Mut::new(Vec::new()),
            debug,
        }
    }

    /// Handles image preferred changed.
    pub fn on_image_preferred_changed(&self, preferred_id: u32) {
        for feedback in self.feedback_surfaces.snapshot() {
            feedback.send_preferred_changed(u64::from(preferred_id));
        }
    }

    /// Rechecks the feedbacks.
    pub fn recheck_feedbacks(&self) {
        for feedback in self.feedback_surfaces.snapshot() {
            feedback.on_preferred_changed();
        }
    }

    /// Handles monitor image description changed.
    pub fn on_monitor_image_description_changed(&self, monitor: MonitorWp) {
        for output in self.outputs.snapshot() {
            if output.monitor == monitor {
                output.send_image_description_changed();
            }
        }
        self.recheck_feedbacks();
    }

    /// Returns whether it is client color management aware.
    pub fn is_client_cm_aware(&self, client: &Client) -> bool {
        self.managers.any(|m| m.client() == *client)
    }

    /// Destroys the resource manager.
    fn destroy_resource_manager(&self, resource: &ColorManager) {
        self.managers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource output.
    fn destroy_resource_output(&self, resource: &ColorManagementOutput) {
        self.outputs.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource surface.
    fn destroy_resource_surface(&self, resource: &ColorManagementSurface) {
        self.surfaces.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource feedback surface.
    fn destroy_resource_feedback_surface(&self, resource: &ColorManagementFeedbackSurface) {
        self.feedback_surfaces
            .erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource icc creator.
    fn destroy_resource_icc_creator(&self, resource: &ColorManagementIccCreator) {
        self.icc_creators
            .erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource parametric creator.
    fn destroy_resource_parametric_creator(&self, resource: &ColorManagementParametricCreator) {
        self.parametric_creators
            .erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource image description.
    fn destroy_resource_image_description(&self, resource: &ColorManagementImageDescription) {
        self.image_descriptions
            .erase_if(|other| other.points_to(resource));
    }

    /// Prints debug output for the object state.
    pub fn debug(&self) -> bool {
        self.debug
    }

    /// The image descriptions (tests read them).
    pub fn image_descriptions(&self) -> Vec<Sp<ColorManagementImageDescription>> {
        self.image_descriptions.snapshot()
    }
}

impl IWaylandProtocol for ColorManagementProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            ColorManager::new(this, cm::WpColorManagerV1::new(client, ver, id))
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let removed = self.managers.pop();
            drop(removed);
            return;
        }

        log!(Trace, "New WP_color_manager at {:x}", resource.addr());
    }
}

global!(
    /// The process-wide `ColorManagementProtocol` instance.
    pub static PROTO_COLOR_MANAGEMENT: ColorManagementProtocol
);
