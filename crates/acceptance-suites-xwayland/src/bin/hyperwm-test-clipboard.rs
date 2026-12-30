// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `hyperwm-test-clipboard`: a Wayland window that sets and reads the
//! clipboard (`wl_data_device`) and the primary selection
//! (`zwp_primary_selection_device_v1`).
//!
//! Options: `--class <app_id>` (default `hyperwm-test-clipboard`).
//!
//! Events on standard output, one per line: `ready`, `keyboard-enter`,
//! `keyboard-leave` (and the other seat events of `hyperwm-test-window`),
//! `offer <kind> <mime,mime,...|->` (a new selection offer, `-` when the
//! selection was cleared), `cancelled <kind>` (the source this client set
//! was replaced), `sent <kind> <mime>` (the compositor read the source).
//!
//! Commands on standard input, one per line, each answered by one line:
//! `set <kind> <text>` (`set <kind>`: a source offering the text as
//! `text/plain;charset=utf-8`, `text/plain`, `UTF8_STRING`, `STRING` and
//! `TEXT`, set with the serial of the last input event), `get <kind>`
//! (`selection <kind> <text>`, `selection-none <kind>` when there is no
//! offer within 5 s, or `selection-failed <kind> <reason>`), `quit`. Kinds
//! are `clipboard` and `primary`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write as _;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::rc::Rc;
use std::time::{Duration, Instant};

use hyperwm_acceptance_wl::client::primary_selection_unstable_v1::{
    CcZwpPrimarySelectionDeviceManagerV1, CcZwpPrimarySelectionDeviceV1,
    CcZwpPrimarySelectionOfferV1, CcZwpPrimarySelectionSourceV1,
};
use hyperwm_acceptance_wl::client::wayland::{
    CcWlDataDevice, CcWlDataDeviceManager, CcWlDataOffer, CcWlDataSource,
};
use hyperwm_acceptance_wl::{
    Seat, Sp, StdinLines, Toplevel, ToplevelOptions, Wl, bind, emit, stdout_sink, wait_ready,
};

const NAME: &str = "hyperwm-test-clipboard";
const USAGE: &str = "usage: hyperwm-test-clipboard [--class APP_ID]";
/// The mime types a source offers, the preferred one first.
const MIMES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "STRING",
    "TEXT",
];
/// How long a transfer or the wait for an offer may take.
const STEP: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Kind {
    Clipboard,
    Primary,
}

impl Kind {
    fn parse(text: &str) -> Option<Kind> {
        match text {
            "clipboard" => Some(Kind::Clipboard),
            "primary" => Some(Kind::Primary),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Clipboard => "clipboard",
            Kind::Primary => "primary",
        }
    }
}

#[derive(Clone)]
enum Offer {
    Data(Sp<CcWlDataOffer>),
    Primary(Sp<CcZwpPrimarySelectionOfferV1>),
}

impl Offer {
    fn receive(&self, mime: &str, fd: BorrowedFd<'_>) {
        match self {
            Offer::Data(o) => o.send_receive(mime, fd),
            Offer::Primary(o) => o.send_receive(mime, fd),
        }
    }
}

type Mimes = Rc<RefCell<Vec<String>>>;

#[derive(Default)]
struct State {
    /// Offers announced by `data_offer` and not yet made the selection.
    announced: HashMap<(Kind, u32), (Offer, Mimes)>,
    /// The current selection offer of each kind.
    current: HashMap<Kind, (Offer, Mimes)>,
    /// The sources this client set, only kept alive while they are the
    /// selection (dropping one destroys it).
    sources: HashMap<Kind, Box<dyn std::any::Any>>,
}

type Shared = Rc<RefCell<State>>;

fn announce(state: &Shared, kind: Kind, id: u32, offer: Offer, mimes: Mimes) {
    state
        .borrow_mut()
        .announced
        .insert((kind, id), (offer, mimes));
}

fn select(state: &Shared, kind: Kind, id: Option<u32>) {
    let mut s = state.borrow_mut();
    match id.and_then(|id| s.announced.remove(&(kind, id))) {
        Some((offer, mimes)) => {
            let list = mimes.borrow().join(",");
            s.current.insert(kind, (offer, mimes));
            emit(&format!(
                "offer {} {}",
                kind.name(),
                if list.is_empty() { "-" } else { &list }
            ));
        }
        None => {
            s.current.remove(&kind);
            emit(&format!("offer {} -", kind.name()));
        }
    }
    // offers that never became the selection are dropped (destroyed)
    s.announced.retain(|(k, _), _| *k != kind);
}

/// Writes the text into the descriptor the compositor gave and closes it.
fn write_text(fd: OwnedFd, text: &str) {
    let mut file = std::fs::File::from(fd);
    let _ = file.write_all(text.as_bytes());
}

struct Devices {
    data_manager: Sp<CcWlDataDeviceManager>,
    data_device: Sp<CcWlDataDevice>,
    primary_manager: Sp<CcZwpPrimarySelectionDeviceManagerV1>,
    primary_device: Sp<CcZwpPrimarySelectionDeviceV1>,
}

fn devices(wl: &Wl, seat: &Seat, state: &Shared) -> std::io::Result<Devices> {
    let missing = |what: &str| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{what} is not announced"),
        )
    };
    let data_manager =
        bind!(wl, CcWlDataDeviceManager, 3).ok_or_else(|| missing("wl_data_device_manager"))?;
    let primary_manager = bind!(wl, CcZwpPrimarySelectionDeviceManagerV1, 1)
        .ok_or_else(|| missing("zwp_primary_selection_device_manager_v1"))?;
    let data_device = CcWlDataDevice::new(
        data_manager
            .send_get_data_device(seat.seat())
            .ok_or_else(|| missing("wl_data_device"))?,
    );
    let primary_device = CcZwpPrimarySelectionDeviceV1::new(
        primary_manager
            .send_get_device(seat.seat())
            .ok_or_else(|| missing("zwp_primary_selection_device_v1"))?,
    );

    let s = state.clone();
    data_device.set_data_offer(move |_, proxy| {
        let offer = CcWlDataOffer::new(proxy.clone());
        let mimes: Mimes = Rc::default();
        let m = mimes.clone();
        offer.set_offer(move |_, mime| m.borrow_mut().push(mime.to_owned()));
        announce(&s, Kind::Clipboard, proxy.id(), Offer::Data(offer), mimes);
    });
    let s = state.clone();
    data_device.set_selection(move |_, proxy| select(&s, Kind::Clipboard, proxy.map(|p| p.id())));

    let s = state.clone();
    primary_device.set_data_offer(move |_, proxy| {
        let offer = CcZwpPrimarySelectionOfferV1::new(proxy.clone());
        let mimes: Mimes = Rc::default();
        let m = mimes.clone();
        offer.set_offer(move |_, mime| m.borrow_mut().push(mime.to_owned()));
        announce(&s, Kind::Primary, proxy.id(), Offer::Primary(offer), mimes);
    });
    let s = state.clone();
    primary_device.set_selection(move |_, proxy| select(&s, Kind::Primary, proxy.map(|p| p.id())));

    Ok(Devices {
        data_manager,
        data_device,
        primary_manager,
        primary_device,
    })
}

fn set_selection(devices: &Devices, seat: &Seat, state: &Shared, kind: Kind, text: &str) -> bool {
    let serial = seat.last_serial();
    let text = text.to_owned();
    match kind {
        Kind::Clipboard => {
            let Some(proxy) = devices.data_manager.send_create_data_source() else {
                return false;
            };
            let source = CcWlDataSource::new(proxy);
            for mime in MIMES {
                source.send_offer(mime);
            }
            source.set_send(move |_, mime, fd| {
                emit(&format!("sent clipboard {mime}"));
                write_text(fd, &text);
            });
            source.set_cancelled(|_| emit("cancelled clipboard"));
            devices
                .data_device
                .send_set_selection(Some(&source), serial);
            state.borrow_mut().sources.insert(kind, Box::new(source));
        }
        Kind::Primary => {
            let Some(proxy) = devices.primary_manager.send_create_source() else {
                return false;
            };
            let source = CcZwpPrimarySelectionSourceV1::new(proxy);
            for mime in MIMES {
                source.send_offer(mime);
            }
            source.set_send(move |_, mime, fd| {
                emit(&format!("sent primary {mime}"));
                write_text(fd, &text);
            });
            source.set_cancelled(|_| emit("cancelled primary"));
            devices
                .primary_device
                .send_set_selection(Some(&source), serial);
            state.borrow_mut().sources.insert(kind, Box::new(source));
        }
    }
    true
}

/// Reads the current selection of `kind` as text, dispatching Wayland
/// events while waiting (the source may be this client itself).
fn get_selection(
    wl: &Wl,
    state: &Shared,
    kind: Kind,
) -> std::io::Result<Result<Option<String>, String>> {
    let deadline = Instant::now() + STEP;
    while !state.borrow().current.contains_key(&kind) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(Ok(None));
        }
        wl.dispatch(left)?;
    }
    let (offer, mimes) = state
        .borrow()
        .current
        .get(&kind)
        .cloned()
        .expect("checked above");
    let mimes = mimes.borrow().clone();
    let Some(mime) = MIMES
        .iter()
        .find(|m| mimes.iter().any(|o| o == *m))
        .map(|m| m.to_string())
    else {
        return Ok(Err(format!("no text type among {}", mimes.join(","))));
    };

    let mut fds = [0; 2];
    // SAFETY: pipe2 with a valid array of two descriptors.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: pipe2 just created both descriptors; each is owned once.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    offer.receive(&mime, write.as_fd());
    // the request with the descriptor is sent: the source holds the only
    // write end from now on
    drop(write);

    let mut data = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(Err("timeout".into()));
        }
        let mut pfd = [
            libc::pollfd {
                fd: read.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wl.fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let ms = left.as_millis().min(250) as libc::c_int;
        // SAFETY: two valid pollfd structures.
        let n = unsafe { libc::poll(pfd.as_mut_ptr(), 2, ms) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if pfd[1].revents != 0 {
            wl.pump()?;
        }
        if pfd[0].revents != 0 {
            let mut buf = [0u8; 4096];
            // SAFETY: a valid writable buffer of the given length.
            let r = unsafe { libc::read(read.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if r == 0 {
                break;
            }
            if r > 0 {
                data.extend_from_slice(&buf[..r as usize]);
            } else {
                let err = std::io::Error::last_os_error();
                if err.kind() != std::io::ErrorKind::WouldBlock
                    && err.kind() != std::io::ErrorKind::Interrupted
                {
                    return Ok(Err(format!("read: {err}")));
                }
            }
        }
    }
    Ok(Ok(Some(String::from_utf8_lossy(&data).into_owned())))
}

fn serve(class: String) -> std::io::Result<i32> {
    let wl = Wl::connect()?;
    let sink = stdout_sink();
    let seat = Seat::new(&wl, sink.clone()).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "wl_seat is not announced")
    })?;
    let state: Shared = Rc::default();
    let devices = devices(&wl, &seat, &state)?;
    let window = Toplevel::new(
        &wl,
        sink,
        ToplevelOptions {
            title: class.clone(),
            app_id: class,
            size: (320, 240),
            ..Default::default()
        },
    )?;
    window.wait_configured(&wl, STEP)?;
    wl.roundtrip(STEP)?;
    emit("ready");

    let mut stdin = StdinLines::new();
    loop {
        if window.is_closed() {
            return Ok(0);
        }
        let ready = wait_ready(&wl, Some(&stdin), Some(Duration::from_millis(250)))?;
        if ready.wayland {
            wl.pump()?;
        }
        if !ready.stdin {
            continue;
        }
        for line in stdin.read_lines()? {
            let (command, rest) = line.split_once(' ').unwrap_or((&line, ""));
            let (kind_text, text) = rest.split_once(' ').unwrap_or((rest, ""));
            let kind = Kind::parse(kind_text.trim());
            match (command, kind) {
                ("quit", _) => return Ok(0),
                ("set", Some(kind)) => {
                    if set_selection(&devices, &seat, &state, kind, text) {
                        wl.roundtrip(STEP)?;
                        emit(&format!("set {}", kind.name()));
                    } else {
                        emit(&format!("error cannot create a {} source", kind.name()));
                    }
                }
                ("get", Some(kind)) => match get_selection(&wl, &state, kind)? {
                    Ok(Some(text)) => emit(&format!("selection {} {text}", kind.name())),
                    Ok(None) => emit(&format!("selection-none {}", kind.name())),
                    Err(reason) => emit(&format!("selection-failed {} {reason}", kind.name())),
                },
                _ => emit(&format!("error unknown command {line:?}")),
            }
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut class = NAME.to_string();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--class" => match args.next() {
                Some(v) => class = v,
                None => {
                    eprintln!("{NAME}: --class needs a value\n{USAGE}");
                    std::process::exit(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return;
            }
            other => {
                eprintln!("{NAME}: unknown argument {other:?}\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    match serve(class) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("{NAME}: {e}");
            std::process::exit(1);
        }
    }
}
