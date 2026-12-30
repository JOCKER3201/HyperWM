// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM (fleet Desktop, docs/DESKTOP.md section 4.11): the bell player.
// `play()` reads `misc:bell_sound` ("" and "none": nothing; "default": the
// sound theme's `bell-window-system`; else a file resolved against the
// configuration's directory, the theme's bell when that file does not exist)
// and sends hyperwm-embed's `Event::BellSound` to the embedded shell, whose
// HyperTK side plays it. Without a shell nothing plays (the standalone
// compositor has no sound player). libcanberra is LGPL and is not used.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// The event is sent at once on the compositor's thread, so no
// rotating player thread is needed (the shell plays asynchronously).

use std::path::PathBuf;

use hyperwm_embed::Event;
use hyperwm_embed::bell::BellSound;
use hyperwm_utils::memory::Object;

use crate::bell::impl_::impl_::IBellImpl;
use crate::config::config_manager;
use crate::config::config_value::ConfigValue;
use crate::helpers::misc_functions::absolute_path;
use crate::log;

/// The sound `misc:bell_sound` asks for (`None`: muted); `main_config_path` is the
/// configuration's main path (relative files are resolved against its
/// directory).
pub fn bell_sound_for(setting: &str, main_config_path: &str) -> Option<BellSound> {
    if setting.is_empty() || setting == "none" {
        return None;
    }

    if setting == "default" {
        return Some(BellSound::Default);
    }

    let resolvedpath = absolute_path(setting, main_config_path);

    if std::path::Path::new(&resolvedpath).exists() {
        log!(
            Warn,
            "ShellImpl::play: resolved custom sound path '{}'",
            resolvedpath
        );
        Some(BellSound::File(PathBuf::from(resolvedpath)))
    } else {
        log!(
            Warn,
            "ShellImpl::play: resolved custom sound path '{}' doesn't exist, falling back to default",
            resolvedpath
        );
        Some(BellSound::Default)
    }
}

/// The bell player that asks the embedded shell to play.
#[derive(Default)]
pub struct ShellImpl {}

impl Object for ShellImpl {}
hyperwm_utils::impl_castable!(ShellImpl: dyn IBellImpl);

impl ShellImpl {
    /// The player.
    pub fn new() -> ShellImpl {
        ShellImpl {}
    }
}

impl IBellImpl for ShellImpl {
    fn play(&self) {
        let bellsound = ConfigValue::<String>::new("misc:bell_sound");
        let setting = if bellsound.good() {
            bellsound.get()
        } else {
            String::new()
        };

        let main_config_path = config_manager::mgr()
            .map(|mgr| mgr.get_main_config_path())
            .unwrap_or_default();

        let Some(sound) = bell_sound_for(&setting, &main_config_path) else {
            return;
        };

        crate::embed::events::forward(Event::BellSound(sound));
    }
}
