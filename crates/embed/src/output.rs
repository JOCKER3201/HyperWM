// HyperWM: outputs as the shell sees them. The
// fields follow what the compositor keeps about a monitor and what hyperctl
// prints about monitors.

//! Outputs.

use crate::color::{ColorDescription, HdrMetadata};
use crate::geometry::{Edges, Point, Size, Transform};
use crate::ids::{OutputId, WorkspaceId};

/// A display mode.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mode {
    /// Width in pixels.
    pub width: i32,
    /// Height in pixels.
    pub height: i32,
    /// Refresh rate in mHz (0 when unknown).
    pub refresh_mhz: u32,
    /// The display's preferred mode.
    pub preferred: bool,
}

/// Everything the shell knows about an output.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutputInfo {
    /// The output.
    pub id: OutputId,
    /// Connector name (`DP-1`, `HEADLESS-2`).
    pub name: String,
    /// Description as hyperctl prints it (make, model and serial).
    pub description: String,
    /// Manufacturer.
    pub make: String,
    /// Model.
    pub model: String,
    /// Serial number.
    pub serial: String,
    /// Whether the output is enabled (part of the layout).
    pub enabled: bool,
    /// The current mode, when enabled.
    pub mode: Option<Mode>,
    /// Every mode the display offers.
    pub modes: Vec<Mode>,
    /// Position in the global layout.
    pub position: Point,
    /// Size in logical coordinates (after scale and transform).
    pub logical_size: Size,
    /// Fractional scale.
    pub scale: f64,
    /// Transform.
    pub transform: Transform,
    /// Physical size in millimetres (0 when unknown).
    pub physical_size_mm: (i32, i32),
    /// Whether variable refresh is active.
    pub vrr: bool,
    /// Whether the display is powered (DPMS on).
    pub power_on: bool,
    /// The colour description the compositor renders for.
    pub color: ColorDescription,
    /// HDR metadata the output is driven with, when HDR is active.
    pub hdr: Option<HdrMetadata>,
    /// Whether the display reports wide colour gamut support.
    pub wide_color_capable: bool,
    /// Whether the display reports HDR support.
    pub hdr_capable: bool,
    /// Entries of the gamma ramp (0: gamma is not supported).
    pub gamma_size: u32,
    /// Whether a colour transform matrix can be set.
    pub ctm_supported: bool,
    /// The exclusive zones of layer-shell clients on this output.
    pub layer_reserved: Edges,
    /// The reserved area the shell set (`Host::set_reserved_area`).
    pub shell_reserved: Edges,
    /// The workspace shown on this output.
    pub active_workspace: Option<WorkspaceId>,
    /// The special workspace shown on this output, if any.
    pub active_special_workspace: Option<WorkspaceId>,
    /// Whether this output has the focus.
    pub focused: bool,
    /// The output this one mirrors, if any.
    pub mirror_of: Option<OutputId>,
    /// Whether this output is home: the windows of its workspace are under
    /// the desktop (contract 1.4, [`crate::home`]).
    pub home: bool,
}

/// What the shell overrides on an output's workspaces for as long as it runs
/// ([`crate::Host::set_output_overrides`], contract 1.6): a phone-sized
/// screen, say, switches to the `monocle` layout without gaps.
///
/// The overrides are transient: HyperWM never writes them to a file, and they
/// go away when the shell object goes (a restarted shell sets them again)
/// and when the output goes. For the workspaces on the output, a field that
/// is set wins over the workspace rules and the options of the configuration; a field
/// left `None` keeps what the rules and options say.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutputOverrides {
    /// The tiled layout by name (`dwindle`, `master`, `monocle`,
    /// `scrolling`, as the option `general:layout` and the workspace rules'
    /// `layout` name it).
    pub layout: Option<String>,
    /// The gaps between windows (the option `general:gaps_in`).
    pub gaps_in: Option<crate::options::Gaps>,
    /// The gaps between the windows and the output's edges (the option
    /// `general:gaps_out`).
    pub gaps_out: Option<crate::options::Gaps>,
}

impl OutputOverrides {
    /// Overrides that override nothing; the shell assigns the fields it
    /// wants (`let mut o = OutputOverrides::new(); o.layout = Some(..);`).
    pub fn new() -> OutputOverrides {
        OutputOverrides::default()
    }

    /// Whether no field is set.
    pub fn is_empty(&self) -> bool {
        self.layout.is_none() && self.gaps_in.is_none() && self.gaps_out.is_none()
    }
}
