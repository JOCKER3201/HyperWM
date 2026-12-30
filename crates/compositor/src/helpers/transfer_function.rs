// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The name table is a slice of pairs. `to_string` returns the first key whose value matches, so with several keys per value ("default" and "0") the first one is returned, while `from_string(to_string(tf)) == tf` holds.
// The config value, the cached transfer function and the reload listener of `from_config` are one thread-local state created on first use (docs/CONVENTIONS.md, section 5). The value is a snapshot, so the reload listener binds a fresh `ConfigValue` before it parses the value again.

use std::cell::RefCell;

use hyperwm_utils::signal::ListenerHandle;

use crate::config::config_value::ConfigValue;
use crate::event::event_bus;

/// A transfer function selected by name in the options.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tf {
    #[default]
    Default = 0,
    Auto = 1,
    Srgb = 2,
    Gamma22 = 3,
    ForcedGamma22 = 4,
}

const TABLE: [(&str, Tf); 9] = [
    ("default", Tf::Default),
    ("0", Tf::Default),
    ("auto", Tf::Auto),
    ("srgb", Tf::Srgb),
    ("3", Tf::Srgb),
    ("gamma22", Tf::Gamma22),
    ("1", Tf::Gamma22),
    ("gamma22force", Tf::ForcedGamma22),
    ("2", Tf::ForcedGamma22),
];

/// Creates a value from string.
pub fn from_string(tf_name: &str) -> Tf {
    match TABLE.iter().find(|(key, _)| *key == tf_name) {
        Some((_, value)) => *value,
        None => Tf::Default,
    }
}

/// Converts to string.
pub fn to_string(tf: Tf) -> String {
    for (key, value) in TABLE {
        if value == tf {
            return key.to_string();
        }
    }
    String::new()
}

const CM_SDR_EOTF: &str = "render:cm_sdr_eotf";

/// The state of `from_config`: the config value, the cached transfer function and the reload listener.
struct FromConfigState {
    sdr_eotf: Tf,
    _listener: ListenerHandle,
}

thread_local! {
    static FROM_CONFIG: RefCell<Option<FromConfigState>> = const { RefCell::new(None) };
}

/// The current value of `render:cm_sdr_eotf`, parsed.
fn read_sdr_eotf() -> Tf {
    let psdreotf = ConfigValue::<String>::new(CM_SDR_EOTF);
    from_string(&psdreotf.get())
}

/// The transfer function of the `render:cm_sdr_eotf` option; with `use_icc`
/// it is always sRGB.
pub fn from_config(use_icc: bool) -> Tf {
    if use_icc {
        return Tf::Srgb;
    }

    let cached = FROM_CONFIG.with(|s| s.borrow().as_ref().map(|s| s.sdr_eotf));
    if let Some(tf) = cached {
        return tf;
    }

    let sdr_eotf = read_sdr_eotf();
    let listener = event_bus::bus().events.config.reloaded.listen(|_| {
        let tf = read_sdr_eotf();
        FROM_CONFIG.with(|s| {
            if let Some(state) = s.borrow_mut().as_mut() {
                state.sdr_eotf = tf;
            }
        });
    });
    FROM_CONFIG.with(|s| {
        *s.borrow_mut() = Some(FromConfigState {
            sdr_eotf,
            _listener: listener,
        })
    });

    sdr_eotf
}
