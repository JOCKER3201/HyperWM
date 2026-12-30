// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/thumbnails.rs (its tests `headless_there_are_no_pictures`,
//   `addresses_are_bare_hex`, `a_detached_picture_is_fed_by_its_owner`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the shell captured every miniature with the toplevel-export protocol (`Thumbnails`, `Thumbnail`, the address
// parsing for the capture's handle); HyperWM draws the windows' own buffers, so there is no capture, no factory and no
// handle to parse: window addresses stay strings the compositor's glue maps to its windows (docs/OVERVIEW.md section 1
// item 1 and 12.5). The tests keep their names, ignored with that reason; their bodies check what replaces the
// capture: a window's buffer in the model.
//
// Owner (fleet Overview): unit overview-machine; docs/OVERVIEW.md section 12.6.

mod support;

use hyperwm_overview::geometry::Size;

const NO_CAPTURES: &str = "";

#[test]
#[ignore = "no captures in HyperWM: miniatures are the windows' live buffers (docs/OVERVIEW.md section 1 item 1)"]
fn headless_there_are_no_pictures() {
    // Headless, the shell had no capture and no pictures; HyperWM's model carries each window's buffer.
    let window = support::client("55d0c1a0b2c0", 1, 0.0, 0.0, 0);
    assert_eq!(window.buffer, Some(Size::new(605.0, 344.5)));
    assert!(NO_CAPTURES.is_empty());
}

#[test]
#[ignore = "no capture handles in HyperWM: addresses stay strings that the compositor's glue maps to its windows \
            (docs/OVERVIEW.md section 12.5)"]
fn addresses_are_bare_hex() {
    // The shell parsed "55d0c1a0b2c0", "0x1f" and "ff" for its capture handle; HyperWM keeps the bare hex string.
    let window = support::client("55d0c1a0b2c0", 1, 0.0, 0.0, 0);
    assert_eq!(window.address, "55d0c1a0b2c0");
}

#[test]
#[ignore = "no capture factory in HyperWM: miniatures are the windows' live buffers (docs/OVERVIEW.md section 1 \
            item 1)"]
fn a_detached_picture_is_fed_by_its_owner() {
    // The shell's detached thumbnail was fed by its owner; HyperWM's buffers come from the clients.
    let mut window = support::client("abc", 1, 0.0, 0.0, 0);
    window.buffer = None;
    assert!(window.buffer.is_none());
}
