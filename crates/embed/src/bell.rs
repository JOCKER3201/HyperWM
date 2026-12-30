// HyperWM: the bell sound the compositor asks the
// shell to play. It is played without libcanberra
// (LGPL, not used).

//! The bell sound ([`crate::Event::BellSound`], contract 1.2).

use std::path::PathBuf;

/// What to play for the bell (`misc:bell_sound`: "default", or a sound file
/// resolved relative to the configuration's directory; "none" and an empty value play nothing and send no event).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BellSound {
    /// The sound theme's bell (the XDG sound theme event id
    /// `bell-window-system`).
    Default,
    /// A sound file (WAV or Ogg).
    File(PathBuf),
}
