// The client bindings that build.rs generates with hyperwm-scanner. Generated
// types are always written with their module, never glob-imported.

/// `hyperwm-global-shortcuts-v1.xml`, HyperWM's own protocol.
#[rustfmt::skip]
#[allow(clippy::too_many_arguments, clippy::type_complexity, clippy::module_inception, dead_code, missing_docs)]
pub mod hyperwm_global_shortcuts_v1 {
    include!(concat!(env!("OUT_DIR"), "/hyperwm_global_shortcuts_v1.rs"));
}

/// `hyperwm-toplevel-mapping-v1.xml`, HyperWM's own protocol.
#[rustfmt::skip]
#[allow(clippy::too_many_arguments, clippy::type_complexity, clippy::module_inception, dead_code, missing_docs)]
pub mod hyperwm_toplevel_mapping_v1 {
    include!(concat!(env!("OUT_DIR"), "/hyperwm_toplevel_mapping_v1.rs"));
}

/// `hyperwm-input-capture-v1.xml`, HyperWM's own protocol.
#[rustfmt::skip]
#[allow(clippy::too_many_arguments, clippy::type_complexity, clippy::module_inception, dead_code, missing_docs)]
pub mod hyperwm_input_capture_v1 {
    include!(concat!(env!("OUT_DIR"), "/hyperwm_input_capture_v1.rs"));
}

/// `hyperwm-toplevel-export-v1.xml`, HyperWM's own protocol.
#[rustfmt::skip]
#[allow(clippy::too_many_arguments, clippy::type_complexity, clippy::module_inception, dead_code, missing_docs)]
pub mod hyperwm_toplevel_export_v1 {
    include!(concat!(env!("OUT_DIR"), "/hyperwm_toplevel_export_v1.rs"));
}

/// `staging/ext-workspace/ext-workspace-v1.xml` from wayland-protocols.
#[rustfmt::skip]
#[allow(clippy::too_many_arguments, clippy::type_complexity, clippy::module_inception, dead_code, missing_docs)]
pub mod ext_workspace_v1 {
    include!(concat!(env!("OUT_DIR"), "/ext_workspace_v1.rs"));
}

/// `hyperwm-workspace-image-capture-source-v1.xml`, HyperWM's own protocol.
#[rustfmt::skip]
#[allow(clippy::too_many_arguments, clippy::type_complexity, clippy::module_inception, dead_code, missing_docs)]
pub mod hyperwm_workspace_image_capture_source_v1 {
    include!(concat!(env!("OUT_DIR"), "/hyperwm_workspace_image_capture_source_v1.rs"));
}
