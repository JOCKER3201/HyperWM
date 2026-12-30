// Crate root of HyperWM's X11 layer, the replacement for the xcb libraries
// the window manager of XWayland needs (xcb, xcb-icccm, xcb-composite, xcb-res,
// xcb-xfixes, xcb-render and xcb-errors; docs/MAP.md section 3). It is written on
// x11rb's RustConnection and the X protocol specifications; no code of the xcb
// libraries is used.
//
// Owner (fleet Picture and tools): unit xwayland; docs/PICTURE.md.

//! HyperWM's X11 layer for the window manager of Xwayland.
//!
//! The compositor's `xwayland` module talks X through this crate only:
//!
//! - [`connection`]: [`XcbConnection`], the X connection of the window
//!   manager over its socketpair with the requests the window manager sends,
//!   in libxcb's style (void requests are sent unchecked, so their errors
//!   arrive as events; requests with a reply return `None` on an error);
//! - [`atoms`]: the names of the atoms the window manager interns
//!   and their interning in one round of requests;
//! - [`icccm`]: the ICCCM property layouts the window manager reads
//!   (`WM_HINTS`, `WM_NORMAL_HINTS`, `WM_STATE`);
//! - [`errors`]: the names of requests and errors in place of xcb-errors;
//! - [`fake_server`] (feature `fake-server`, for tests): an in-process X
//!   server on a socketpair that answers the window manager's requests.
//!
//! x11rb is re-exported for the protocol types the window manager uses
//! directly.

pub mod atoms;
pub mod connection;
pub mod errors;
#[cfg(feature = "fake-server")]
pub mod fake_server;
pub mod icccm;

pub use connection::XcbConnection;
pub use x11rb;
