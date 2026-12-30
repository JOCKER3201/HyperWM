// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// The player creates `bell::impl_::shell::ShellImpl`: the sound goes to the embedded shell as hyperwm-embed's `Event::BellSound`; without a shell the bell is silent.
// The global player is a thread-local `Sp` made on the first call.

use hyperwm_utils::memory::{Object, Sp, Up, make_shared, make_unique};
use hyperwm_utils::upcast;

use crate::bell::impl_::impl_::IBellImpl;
use crate::bell::impl_::shell::ShellImpl;

/// The bell player: plays the bell sound through its implementation.
pub struct BellPlayer {
    /// The implementation that plays the sound.
    impl_: Up<dyn IBellImpl>,
}

impl Object for BellPlayer {}
hyperwm_utils::impl_castable!(BellPlayer);

impl Default for BellPlayer {
    fn default() -> Self {
        BellPlayer::new()
    }
}

impl BellPlayer {
    /// Creates a player that plays through the embedded shell.
    pub fn new() -> BellPlayer {
        BellPlayer {
            impl_: upcast!(make_unique(ShellImpl::new()), dyn IBellImpl),
        }
    }

    /// Plays the bell sound.
    pub fn play(&self) {
        self.impl_.play();
    }
}

thread_local! {
    static PLAYER: Sp<BellPlayer> = make_shared(BellPlayer::new());
}

/// The global bell player.
pub fn player() -> Sp<BellPlayer> {
    PLAYER.with(|p| p.clone())
}
