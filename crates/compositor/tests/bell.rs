// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM's tests of the bell (docs/DESKTOP.md section 4.11) with HyperWM's
// ShellImpl as the sound player (libcanberra is LGPL). The decision which
// sound plays: "" and "none" play nothing, "default" the
// sound theme's `bell-window-system`, anything else a file resolved
// against the main configuration's path, or the theme's bell
// when that file does not exist. The sound reaches the embedded shell as
// hyperwm-embed's `Event::BellSound`; without a shell nothing plays.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

mod desktop_state_support;
mod embed_desktop_support;
mod embed_support;
mod surface_support;

use std::path::{Path, PathBuf};

use embed_desktop_support::Desk;
use embed_support::{Hooks, SharedLog, default_policy, factory, new_log};
use hyperwm_compositor::bell::bell_player::{BellPlayer, player};
use hyperwm_compositor::bell::impl_::impl_::IBellImpl;
use hyperwm_compositor::bell::impl_::shell::{ShellImpl, bell_sound_for};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::embed::registration::start_shell;
use hyperwm_embed::Event;
use hyperwm_embed::bell::BellSound;

/// A directory of this test under the target directory.
fn test_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("bell")
        .join(name);
    std::fs::create_dir_all(&dir).expect("test directory");
    dir
}

/// A test shell logging into a new log.
fn shell() -> SharedLog {
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    log
}

/// The bell sounds the shell received since `from`.
fn bell_sounds_since(log: &SharedLog, from: usize) -> Vec<BellSound> {
    log.borrow()
        .events
        .iter()
        .skip(from)
        .filter_map(|(_, e)| match e {
            Event::BellSound(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn none_and_empty_play_nothing() {
    assert_eq!(bell_sound_for("", "/etc/hyperwm/hyperwm.conf"), None);
    assert_eq!(bell_sound_for("none", "/etc/hyperwm/hyperwm.conf"), None);
}

#[test]
fn default_is_the_sound_themes_bell() {
    assert_eq!(
        bell_sound_for("default", "/etc/hyperwm/hyperwm.conf"),
        Some(BellSound::Default)
    );
    assert_eq!(bell_sound_for("default", ""), Some(BellSound::Default));
}

#[test]
fn a_file_that_exists_is_played() {
    let dir = test_dir("absolute");
    let sound = dir.join("ding.oga");
    std::fs::write(&sound, b"OggS").expect("sound file");
    let setting = sound.to_string_lossy().into_owned();
    assert_eq!(
        bell_sound_for(&setting, ""),
        Some(BellSound::File(sound.clone()))
    );
}

#[test]
fn a_relative_file_is_resolved_against_the_configurations_directory() {
    let dir = test_dir("relative");
    std::fs::create_dir_all(dir.join("sounds")).expect("sounds directory");
    let sound = dir.join("sounds").join("ding.wav");
    std::fs::write(&sound, b"RIFF").expect("sound file");
    let config = dir.join("hyperwm.conf").to_string_lossy().into_owned();

    // absolute_path: "x" and "./x" are next to the main configuration
    let expected = Some(BellSound::File(PathBuf::from(format!(
        "{}/sounds/ding.wav",
        dir.to_string_lossy()
    ))));
    assert_eq!(bell_sound_for("sounds/ding.wav", &config), expected);
    assert_eq!(bell_sound_for("./sounds/ding.wav", &config), expected);
    // "../x" is next to the configuration's directory
    let nested = dir
        .join("conf.d")
        .join("hyperwm.conf")
        .to_string_lossy()
        .into_owned();
    assert_eq!(bell_sound_for("../sounds/ding.wav", &nested), expected);
}

#[test]
fn a_missing_file_falls_back_to_the_themes_bell() {
    let dir = test_dir("missing");
    let missing = dir
        .join("does-not-exist.oga")
        .to_string_lossy()
        .into_owned();
    assert_eq!(bell_sound_for(&missing, ""), Some(BellSound::Default));
    let config = dir.join("hyperwm.conf").to_string_lossy().into_owned();
    assert_eq!(
        bell_sound_for("nope.wav", &config),
        Some(BellSound::Default)
    );
}

#[test]
fn the_player_sends_the_sound_to_the_shell() {
    let dir = test_dir("player");
    let sound = dir.join("bell.wav");
    std::fs::write(&sound, b"RIFF").expect("sound file");

    let desk = Desk::with_options(&[(
        "misc:bell_sound",
        ConfigData::String(sound.to_string_lossy().into_owned()),
    )]);
    let log = shell();

    // the bell player's play, as the xdg-bell ring does
    player().play();
    assert_eq!(
        bell_sounds_since(&log, 0),
        vec![BellSound::File(sound.clone())]
    );
    // the player is made once
    assert!(player() == player());
    // a player of its own does the same
    BellPlayer::new().play();
    assert_eq!(bell_sounds_since(&log, 0).len(), 2);
    drop(desk);
}

#[test]
fn a_muted_bell_sends_nothing() {
    let desk = Desk::with_options(&[("misc:bell_sound", ConfigData::String("none".into()))]);
    let log = shell();
    ShellImpl::new().play();
    assert!(bell_sounds_since(&log, 0).is_empty());

    // an empty string mutes it too
    drop(desk);
    let desk = Desk::with_options(&[("misc:bell_sound", ConfigData::String(String::new()))]);
    let log = shell();
    ShellImpl::new().play();
    assert!(bell_sounds_since(&log, 0).is_empty());

    // the option's default ("default") rings the theme's bell
    drop(desk);
    let desk = Desk::new();
    let log = shell();
    ShellImpl::new().play();
    assert_eq!(bell_sounds_since(&log, 0), vec![BellSound::Default]);
    drop(desk);
}

#[test]
fn without_a_shell_the_bell_is_silent() {
    let desk = Desk::with_options(&[("misc:bell_sound", ConfigData::String("default".into()))]);
    // no shell registered: nothing to send to, nothing fails
    ShellImpl::new().play();
    player().play();
    drop(desk);
}
