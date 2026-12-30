// HyperWM tests of src/protocols/primary_selection.rs, data_device_wlr.rs and
// ext_data_device.rs: primary-selection-unstable-v1,
// wlr-data-control-unstable-v1 and ext-data-control-v1 with in-process
// clients over socketpairs, the seat manager and the core data device.
// Expected values come from the protocol implementations and the protocol XMLs.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.

mod common;
mod desktop_protocols_support;

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::rc::Rc;

use common::{BoundClient, Fixture, Globals};
use desktop_protocols_support::{Log, ProtocolGuard, Protocols, log};
use hyperwm_compositor::config::config_value::{ConfigData, ConfigSlotRef};
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_compositor::protocols::core::seat::WlSeatResource;
use hyperwm_test_client::Proxy;
use hyperwm_test_client::client::ext_data_control_v1::{
    CcExtDataControlDeviceV1, CcExtDataControlManagerV1, CcExtDataControlOfferV1,
    CcExtDataControlSourceV1, EXT_DATA_CONTROL_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::primary_selection_unstable_v1::{
    CcZwpPrimarySelectionDeviceManagerV1, CcZwpPrimarySelectionDeviceV1,
    CcZwpPrimarySelectionOfferV1, CcZwpPrimarySelectionSourceV1,
    ZWP_PRIMARY_SELECTION_DEVICE_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::wayland::{CcWlSeat, WL_SEAT_INTERFACE};
use hyperwm_test_client::client::wlr_data_control_unstable_v1::{
    CcZwlrDataControlDeviceV1, CcZwlrDataControlManagerV1, CcZwlrDataControlOfferV1,
    CcZwlrDataControlSourceV1, ZWLR_DATA_CONTROL_MANAGER_V1_INTERFACE,
};
use hyperwm_utils::memory::Sp;

/// The seat, the core data device, the seat manager, the options and this
/// unit's selection protocols.
struct SelectionTest {
    options: HashMap<String, ConfigSlotRef>,
    // Dropped before the fixture: the protocols reset before the display.
    _protocols: ProtocolGuard,
    fixture: Fixture,
}

impl SelectionTest {
    fn new() -> SelectionTest {
        let options = desktop_protocols_support::serve_options(&[]);
        let fixture = Fixture::new(Globals {
            seat: true,
            data: true,
            seat_manager: true,
            ..Globals::default()
        });
        let protocols = Protocols {
            primary_selection: true,
            data_wlr: true,
            ext_data_device: true,
            ..Protocols::default()
        }
        .create();
        SelectionTest {
            options,
            _protocols: protocols,
            fixture,
        }
    }

    fn set_option(&self, name: &str, data: ConfigData) {
        self.options
            .get(name)
            .unwrap_or_else(|| panic!("option {name}"))
            .set_data(data);
    }

    fn connect(&self) -> SelClient {
        let client = self.fixture.connect();
        let seat = CcWlSeat::new(client.bind(&WL_SEAT_INTERFACE, 9));
        self.fixture.roundtrip(&client);
        SelClient { client, seat }
    }

    fn roundtrip(&self, c: &SelClient) {
        self.fixture.roundtrip(&c.client);
    }

    fn roundtrip_all(&self, clients: &[&SelClient]) {
        for c in clients {
            self.roundtrip(c);
        }
        for c in clients {
            self.roundtrip(c);
        }
    }
}

impl Drop for SelectionTest {
    fn drop(&mut self) {
        self.fixture.display.destroy_clients();
    }
}

struct SelClient {
    client: BoundClient,
    seat: Sp<CcWlSeat>,
}

/// An offer a device announced, with its mime types.
struct Offer<T> {
    offer: Sp<T>,
    mimes: Log<String>,
}

/// The offers a device announced, by object id.
type Offers<T> = Rc<RefCell<Vec<(u32, Offer<T>)>>>;

/// The `send` requests a source got: (mime, fd).
type Sends = Rc<RefCell<Vec<(String, OwnedFd)>>>;

/// What a data-control device got: its offers (by id) and the selections
/// and primary selections (`None` for a null offer).
struct DeviceLog<T> {
    offers: Offers<T>,
    selections: Log<Option<u32>>,
    primary: Log<Option<u32>>,
}

impl<T> DeviceLog<T> {
    fn offer(&self, id: u32) -> Sp<T> {
        self.offers
            .borrow()
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, o)| o.offer.clone())
            .expect("offer")
    }

    fn mimes(&self, id: u32) -> Vec<String> {
        self.offers
            .borrow()
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, o)| o.mimes.borrow().clone())
            .expect("offer")
    }
}

/// Writes `payload` to the fd a source got and reads it on the pipe's read
/// end the receiving client kept.
fn transfer(fd: OwnedFd, read_end: OwnedFd, payload: &[u8]) -> Vec<u8> {
    let mut w = std::fs::File::from(fd);
    w.write_all(payload).expect("write");
    drop(w);
    let mut r = std::fs::File::from(read_end);
    let mut out = Vec::new();
    r.read_to_end(&mut out).expect("read");
    out
}

// wlr-data-control-unstable-v1

fn wlr_device(
    t: &SelectionTest,
    c: &SelClient,
    version: u32,
) -> (
    Sp<CcZwlrDataControlManagerV1>,
    Sp<CcZwlrDataControlDeviceV1>,
    DeviceLog<CcZwlrDataControlOfferV1>,
) {
    let manager = CcZwlrDataControlManagerV1::new(
        c.client
            .bind(&ZWLR_DATA_CONTROL_MANAGER_V1_INTERFACE, version),
    );
    let device =
        CcZwlrDataControlDeviceV1::new(manager.send_get_data_device(&c.seat).expect("device"));
    let log = DeviceLog {
        offers: Rc::default(),
        selections: log(),
        primary: log(),
    };
    let o = log.offers.clone();
    device.set_data_offer(move |_, proxy: &Proxy| {
        let offer = CcZwlrDataControlOfferV1::new(proxy.clone());
        let mimes = desktop_protocols_support::log();
        let m = mimes.clone();
        offer.set_offer(move |_, mime| m.borrow_mut().push(mime.to_owned()));
        o.borrow_mut().push((proxy.id(), Offer { offer, mimes }));
    });
    let s = log.selections.clone();
    device.set_selection(move |_, offer| s.borrow_mut().push(offer.map(|p| p.id())));
    let p = log.primary.clone();
    device.set_primary_selection(move |_, offer| p.borrow_mut().push(offer.map(|p| p.id())));
    t.roundtrip(c);
    (manager, device, log)
}

fn wlr_source(
    t: &SelectionTest,
    c: &SelClient,
    manager: &CcZwlrDataControlManagerV1,
    mimes: &[&str],
) -> (Sp<CcZwlrDataControlSourceV1>, Sends, Rc<RefCell<u32>>) {
    let source = CcZwlrDataControlSourceV1::new(manager.send_create_data_source().expect("source"));
    for m in mimes {
        source.send_offer(m);
    }
    let sends: Sends = Rc::default();
    let s = sends.clone();
    source.set_send(move |_, mime, fd| s.borrow_mut().push((mime.to_owned(), fd)));
    let cancelled = Rc::new(RefCell::new(0));
    let k = cancelled.clone();
    source.set_cancelled(move |_| *k.borrow_mut() += 1);
    t.roundtrip(c);
    (source, sends, cancelled)
}

#[test]
fn wlr_new_device_gets_the_current_selections() {
    let t = SelectionTest::new();
    let c = t.connect();
    let (_m, _d, log) = wlr_device(&t, &c, 2);
    assert_eq!(*log.selections.borrow(), vec![None]);
    assert_eq!(*log.primary.borrow(), vec![None]);
    assert!(log.offers.borrow().is_empty());
}

#[test]
fn wlr_version_one_device_gets_no_primary_selection() {
    let t = SelectionTest::new();
    let c = t.connect();
    let (_m, _d, log) = wlr_device(&t, &c, 1);
    assert_eq!(*log.selections.borrow(), vec![None]);
    assert!(log.primary.borrow().is_empty());
}

#[test]
fn wlr_set_selection_reaches_the_seat_and_every_device() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let (ma, da, _la) = wlr_device(&t, &a, 2);
    let (_mb, _db, lb) = wlr_device(&t, &b, 2);
    let (source, _sends, _cancelled) = wlr_source(&t, &a, &ma, &["text/plain", "text/html"]);

    da.send_set_selection(Some(&source));
    t.roundtrip_all(&[&a, &b]);

    assert!(
        G_SEAT_MANAGER
            .pin()
            .selection
            .borrow()
            .current_selection
            .valid()
    );
    let selections = lb.selections.borrow().clone();
    assert_eq!(selections.len(), 2);
    let id = selections[1].expect("an offer");
    assert_eq!(
        lb.mimes(id),
        vec!["text/plain".to_owned(), "text/html".to_owned()]
    );
}

#[test]
fn wlr_receive_reaches_the_source_with_the_fd() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let (ma, da, _la) = wlr_device(&t, &a, 2);
    let (_mb, _db, lb) = wlr_device(&t, &b, 2);
    let (source, sends, _cancelled) = wlr_source(&t, &a, &ma, &["text/plain"]);
    da.send_set_selection(Some(&source));
    t.roundtrip_all(&[&a, &b]);
    let id = lb
        .selections
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("offer");

    let (read_end, write_end) = rustix::pipe::pipe().expect("pipe");
    lb.offer(id).send_receive("text/plain", write_end.as_fd());
    drop(write_end);
    t.roundtrip_all(&[&b, &a]);

    let (mime, fd) = sends.borrow_mut().pop().expect("a send request");
    assert_eq!(mime, "text/plain");
    assert_eq!(transfer(fd, read_end, b"hello"), b"hello");
}

#[test]
fn wlr_receive_with_an_unknown_mime_is_not_forwarded() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let (ma, da, _la) = wlr_device(&t, &a, 2);
    let (_mb, _db, lb) = wlr_device(&t, &b, 2);
    let (source, sends, _cancelled) = wlr_source(&t, &a, &ma, &["text/plain"]);
    da.send_set_selection(Some(&source));
    t.roundtrip_all(&[&a, &b]);
    let id = lb
        .selections
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("offer");

    let (_read_end, write_end) = rustix::pipe::pipe().expect("pipe");
    lb.offer(id).send_receive("image/png", write_end.as_fd());
    t.roundtrip_all(&[&b, &a]);
    assert!(sends.borrow().is_empty());
}

#[test]
fn wlr_offer_of_a_replaced_selection_is_dead() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let (ma, da, _la) = wlr_device(&t, &a, 2);
    let (_mb, _db, lb) = wlr_device(&t, &b, 2);
    let (first, first_sends, first_cancelled) = wlr_source(&t, &a, &ma, &["text/plain"]);
    da.send_set_selection(Some(&first));
    t.roundtrip_all(&[&a, &b]);
    let old = lb
        .selections
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("offer");

    let (second, _second_sends, _c) = wlr_source(&t, &a, &ma, &["text/plain"]);
    da.send_set_selection(Some(&second));
    t.roundtrip_all(&[&a, &b]);
    // the replaced source is cancelled
    assert_eq!(*first_cancelled.borrow(), 1);

    let (_read_end, write_end) = rustix::pipe::pipe().expect("pipe");
    lb.offer(old).send_receive("text/plain", write_end.as_fd());
    t.roundtrip_all(&[&b, &a]);
    assert!(first_sends.borrow().is_empty());
}

#[test]
fn wlr_clearing_the_selection_sends_a_null_offer() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let (ma, da, _la) = wlr_device(&t, &a, 2);
    let (_mb, _db, lb) = wlr_device(&t, &b, 2);
    let (source, _sends, _cancelled) = wlr_source(&t, &a, &ma, &["text/plain"]);
    da.send_set_selection(Some(&source));
    t.roundtrip_all(&[&a, &b]);

    da.send_set_selection(None);
    t.roundtrip_all(&[&a, &b]);
    assert_eq!(lb.selections.borrow().last().cloned(), Some(None));
    assert!(
        !G_SEAT_MANAGER
            .pin()
            .selection
            .borrow()
            .current_selection
            .valid()
    );
}

#[test]
fn wlr_destroying_the_selection_source_clears_the_selection() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let (ma, da, _la) = wlr_device(&t, &a, 2);
    let (_mb, _db, lb) = wlr_device(&t, &b, 2);
    let (source, _sends, _cancelled) = wlr_source(&t, &a, &ma, &["text/plain"]);
    da.send_set_selection(Some(&source));
    t.roundtrip_all(&[&a, &b]);

    source.send_destroy();
    t.roundtrip_all(&[&a, &b]);
    assert_eq!(lb.selections.borrow().last().cloned(), Some(None));
    assert!(
        !G_SEAT_MANAGER
            .pin()
            .selection
            .borrow()
            .current_selection
            .valid()
    );
}

#[test]
fn wlr_primary_selection_reaches_version_two_devices() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let (ma, da, _la) = wlr_device(&t, &a, 2);
    let (_mb, _db, lb) = wlr_device(&t, &b, 2);
    let (source, sends, _cancelled) = wlr_source(&t, &a, &ma, &["text/plain"]);

    da.send_set_primary_selection(Some(&source));
    t.roundtrip_all(&[&a, &b]);
    assert!(
        G_SEAT_MANAGER
            .pin()
            .selection
            .borrow()
            .current_primary_selection
            .valid()
    );
    let id = lb
        .primary
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("offer");
    assert_eq!(lb.mimes(id), vec!["text/plain".to_owned()]);
    // the regular selection is untouched
    assert_eq!(*lb.selections.borrow(), vec![None]);

    let (read_end, write_end) = rustix::pipe::pipe().expect("pipe");
    lb.offer(id).send_receive("text/plain", write_end.as_fd());
    drop(write_end);
    t.roundtrip_all(&[&b, &a]);
    let (_mime, fd) = sends.borrow_mut().pop().expect("a send request");
    assert_eq!(transfer(fd, read_end, b"primary"), b"primary");

    da.send_set_primary_selection(None);
    t.roundtrip_all(&[&a, &b]);
    assert_eq!(lb.primary.borrow().last().cloned(), Some(None));
}

#[test]
fn wlr_setting_a_used_source_again_still_works() {
    let t = SelectionTest::new();
    let a = t.connect();
    let (ma, da, la) = wlr_device(&t, &a, 2);
    let (source, _sends, _cancelled) = wlr_source(&t, &a, &ma, &["text/plain"]);
    da.send_set_selection(Some(&source));
    t.roundtrip(&a);
    da.send_set_primary_selection(Some(&source));
    t.roundtrip(&a);
    assert!(la.primary.borrow().last().cloned().flatten().is_some());
}

#[test]
fn wlr_data_control_reaches_ext_data_control_devices() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let (ma, da, _la) = wlr_device(&t, &a, 2);
    let (_mb, _db, lb) = ext_device(&t, &b);
    let (source, _sends, _cancelled) = wlr_source(&t, &a, &ma, &["text/plain"]);

    da.send_set_selection(Some(&source));
    t.roundtrip_all(&[&a, &b]);
    let id = lb
        .selections
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("offer");
    assert_eq!(lb.mimes(id), vec!["text/plain".to_owned()]);
}

// ext-data-control-v1

fn ext_device(
    t: &SelectionTest,
    c: &SelClient,
) -> (
    Sp<CcExtDataControlManagerV1>,
    Sp<CcExtDataControlDeviceV1>,
    DeviceLog<CcExtDataControlOfferV1>,
) {
    let manager =
        CcExtDataControlManagerV1::new(c.client.bind(&EXT_DATA_CONTROL_MANAGER_V1_INTERFACE, 1));
    let device =
        CcExtDataControlDeviceV1::new(manager.send_get_data_device(&c.seat).expect("device"));
    let log = DeviceLog {
        offers: Rc::default(),
        selections: log(),
        primary: log(),
    };
    let o = log.offers.clone();
    device.set_data_offer(move |_, proxy: &Proxy| {
        let offer = CcExtDataControlOfferV1::new(proxy.clone());
        let mimes = desktop_protocols_support::log();
        let m = mimes.clone();
        offer.set_offer(move |_, mime| m.borrow_mut().push(mime.to_owned()));
        o.borrow_mut().push((proxy.id(), Offer { offer, mimes }));
    });
    let s = log.selections.clone();
    device.set_selection(move |_, offer| s.borrow_mut().push(offer.map(|p| p.id())));
    let p = log.primary.clone();
    device.set_primary_selection(move |_, offer| p.borrow_mut().push(offer.map(|p| p.id())));
    t.roundtrip(c);
    (manager, device, log)
}

fn ext_source(
    t: &SelectionTest,
    c: &SelClient,
    manager: &CcExtDataControlManagerV1,
    mimes: &[&str],
) -> (Sp<CcExtDataControlSourceV1>, Sends) {
    let source = CcExtDataControlSourceV1::new(manager.send_create_data_source().expect("source"));
    for m in mimes {
        source.send_offer(m);
    }
    let sends: Sends = Rc::default();
    let s = sends.clone();
    source.set_send(move |_, mime, fd| s.borrow_mut().push((mime.to_owned(), fd)));
    t.roundtrip(c);
    (source, sends)
}

#[test]
fn ext_new_device_gets_both_current_selections() {
    let t = SelectionTest::new();
    let c = t.connect();
    let (_m, _d, log) = ext_device(&t, &c);
    assert_eq!(*log.selections.borrow(), vec![None]);
    assert_eq!(*log.primary.borrow(), vec![None]);
}

#[test]
fn ext_selection_and_primary_selection_round_trip() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let (ma, da, _la) = ext_device(&t, &a);
    let (_mb, _db, lb) = ext_device(&t, &b);
    let (source, sends) = ext_source(&t, &a, &ma, &["text/plain"]);

    da.send_set_selection(Some(&source));
    t.roundtrip_all(&[&a, &b]);
    let id = lb
        .selections
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("offer");
    assert_eq!(lb.mimes(id), vec!["text/plain".to_owned()]);

    let (read_end, write_end) = rustix::pipe::pipe().expect("pipe");
    lb.offer(id).send_receive("text/plain", write_end.as_fd());
    drop(write_end);
    t.roundtrip_all(&[&b, &a]);
    let (_mime, fd) = sends.borrow_mut().pop().expect("a send request");
    assert_eq!(transfer(fd, read_end, b"ext"), b"ext");

    let (primary, _psends) = ext_source(&t, &a, &ma, &["text/uri-list"]);
    da.send_set_primary_selection(Some(&primary));
    t.roundtrip_all(&[&a, &b]);
    let pid = lb
        .primary
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("offer");
    assert_eq!(lb.mimes(pid), vec!["text/uri-list".to_owned()]);

    da.send_set_selection(None);
    da.send_set_primary_selection(None);
    t.roundtrip_all(&[&a, &b]);
    assert_eq!(lb.selections.borrow().last().cloned(), Some(None));
    assert_eq!(lb.primary.borrow().last().cloned(), Some(None));
}

#[test]
fn ext_source_destroy_clears_the_selection() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let (ma, da, _la) = ext_device(&t, &a);
    let (_mb, _db, lb) = ext_device(&t, &b);
    let (source, _sends) = ext_source(&t, &a, &ma, &["text/plain"]);
    da.send_set_selection(Some(&source));
    t.roundtrip_all(&[&a, &b]);

    source.send_destroy();
    t.roundtrip_all(&[&a, &b]);
    assert_eq!(lb.selections.borrow().last().cloned(), Some(None));
}

#[test]
fn ext_data_control_reaches_wlr_devices() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let (ma, da, _la) = ext_device(&t, &a);
    let (_mb, _db, lb) = wlr_device(&t, &b, 2);
    let (source, _sends) = ext_source(&t, &a, &ma, &["text/plain"]);
    da.send_set_primary_selection(Some(&source));
    t.roundtrip_all(&[&a, &b]);
    let id = lb
        .primary
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("offer");
    assert_eq!(lb.mimes(id), vec!["text/plain".to_owned()]);
}

// primary-selection-unstable-v1

/// A primary selection device and what it got.
struct PrimaryDevice {
    manager: Sp<CcZwpPrimarySelectionDeviceManagerV1>,
    device: Sp<CcZwpPrimarySelectionDeviceV1>,
    log: DeviceLog<CcZwpPrimarySelectionOfferV1>,
}

fn primary_device(t: &SelectionTest, c: &SelClient) -> PrimaryDevice {
    let manager = CcZwpPrimarySelectionDeviceManagerV1::new(
        c.client
            .bind(&ZWP_PRIMARY_SELECTION_DEVICE_MANAGER_V1_INTERFACE, 1),
    );
    let device =
        CcZwpPrimarySelectionDeviceV1::new(manager.send_get_device(&c.seat).expect("device"));
    let log = DeviceLog {
        offers: Rc::default(),
        selections: log(),
        primary: log(),
    };
    let o = log.offers.clone();
    device.set_data_offer(move |_, proxy: &Proxy| {
        let offer = CcZwpPrimarySelectionOfferV1::new(proxy.clone());
        let mimes = desktop_protocols_support::log();
        let m = mimes.clone();
        offer.set_offer(move |_, mime| m.borrow_mut().push(mime.to_owned()));
        o.borrow_mut().push((proxy.id(), Offer { offer, mimes }));
    });
    let s = log.selections.clone();
    device.set_selection(move |_, offer| s.borrow_mut().push(offer.map(|p| p.id())));
    t.roundtrip(c);
    PrimaryDevice {
        manager,
        device,
        log,
    }
}

fn primary_source(
    t: &SelectionTest,
    c: &SelClient,
    manager: &CcZwpPrimarySelectionDeviceManagerV1,
    mimes: &[&str],
) -> (Sp<CcZwpPrimarySelectionSourceV1>, Sends) {
    let source = CcZwpPrimarySelectionSourceV1::new(manager.send_create_source().expect("source"));
    for m in mimes {
        source.send_offer(m);
    }
    let sends: Sends = Rc::default();
    let s = sends.clone();
    source.set_send(move |_, mime, fd| s.borrow_mut().push((mime.to_owned(), fd)));
    t.roundtrip(c);
    (source, sends)
}

/// Gives the pointer focus to `c`'s wl_seat resource.
fn focus_pointer(c: &SelClient) {
    let id = c.seat.proxy().expect("seat proxy").id();
    let resource = WlSeatResource::from_resource(Some(&c.client.server_object(id).expect("seat")));
    assert!(resource.valid());
    G_SEAT_MANAGER
        .pin()
        .state
        .borrow_mut()
        .pointer_focus_resource = resource.downgrade();
}

#[test]
fn primary_set_selection_sets_the_seat_selection() {
    let t = SelectionTest::new();
    let a = t.connect();
    let pa = primary_device(&t, &a);
    let (source, _sends) = primary_source(&t, &a, &pa.manager, &["text/plain"]);

    pa.device.send_set_selection(Some(&source), 0);
    t.roundtrip(&a);
    assert!(
        G_SEAT_MANAGER
            .pin()
            .selection
            .borrow()
            .current_primary_selection
            .valid()
    );

    pa.device.send_set_selection(None, 0);
    t.roundtrip(&a);
    assert!(
        !G_SEAT_MANAGER
            .pin()
            .selection
            .borrow()
            .current_primary_selection
            .valid()
    );
}

#[test]
fn primary_selection_is_ignored_when_middle_click_paste_is_off() {
    let t = SelectionTest::new();
    t.set_option("misc:middle_click_paste", ConfigData::Int(0));
    let a = t.connect();
    let pa = primary_device(&t, &a);
    let (source, _sends) = primary_source(&t, &a, &pa.manager, &["text/plain"]);

    pa.device.send_set_selection(Some(&source), 0);
    t.roundtrip(&a);
    assert!(
        !G_SEAT_MANAGER
            .pin()
            .selection
            .borrow()
            .current_primary_selection
            .valid()
    );
}

#[test]
fn primary_selection_goes_to_the_pointer_focused_client() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let pa = primary_device(&t, &a);
    let pb = primary_device(&t, &b);
    focus_pointer(&b);
    let (source, sends) = primary_source(&t, &a, &pa.manager, &["text/plain", "UTF8_STRING"]);

    pa.device.send_set_selection(Some(&source), 0);
    t.roundtrip_all(&[&a, &b]);

    let id = pb
        .log
        .selections
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("offer");
    assert_eq!(
        pb.log.mimes(id),
        vec!["text/plain".to_owned(), "UTF8_STRING".to_owned()]
    );
    // the source's own client is not focused: it got nothing
    assert!(pa.log.selections.borrow().is_empty());

    let (read_end, write_end) = rustix::pipe::pipe().expect("pipe");
    pb.log
        .offer(id)
        .send_receive("UTF8_STRING", write_end.as_fd());
    drop(write_end);
    t.roundtrip_all(&[&b, &a]);
    let (mime, fd) = sends.borrow_mut().pop().expect("a send request");
    assert_eq!(mime, "UTF8_STRING");
    assert_eq!(transfer(fd, read_end, b"middle"), b"middle");
}

#[test]
fn primary_pointer_focus_change_offers_the_selection_again() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let pa = primary_device(&t, &a);
    let pb = primary_device(&t, &b);
    let (source, sends) = primary_source(&t, &a, &pa.manager, &["text/plain"]);
    pa.device.send_set_selection(Some(&source), 0);
    t.roundtrip(&a);
    assert!(pb.log.selections.borrow().is_empty());

    focus_pointer(&b);
    G_SEAT_MANAGER.pin().events.pointer_focus_change.emit(());
    t.roundtrip_all(&[&a, &b]);
    let first = pb
        .log
        .selections
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("offer");

    // a focus change marks the old offers dead and offers anew
    G_SEAT_MANAGER.pin().events.pointer_focus_change.emit(());
    t.roundtrip_all(&[&a, &b]);
    let second = pb
        .log
        .selections
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("offer");
    assert_ne!(first, second);

    let (_read_end, write_end) = rustix::pipe::pipe().expect("pipe");
    pb.log
        .offer(first)
        .send_receive("text/plain", write_end.as_fd());
    t.roundtrip_all(&[&b, &a]);
    assert!(sends.borrow().is_empty());
}

#[test]
fn primary_clearing_the_selection_sends_null_to_the_focused_client() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let pa = primary_device(&t, &a);
    let pb = primary_device(&t, &b);
    focus_pointer(&b);
    let (source, _sends) = primary_source(&t, &a, &pa.manager, &["text/plain"]);
    pa.device.send_set_selection(Some(&source), 0);
    t.roundtrip_all(&[&a, &b]);

    pa.device.send_set_selection(None, 0);
    t.roundtrip_all(&[&a, &b]);
    assert_eq!(pb.log.selections.borrow().last().cloned(), Some(None));
}

#[test]
fn primary_focused_client_without_a_device_keeps_the_selection() {
    // The pointer-focused client has no primary selection device (Xwayland,
    // which serves X11 clients, never binds one): the selection stays the
    // seat's and goes to the next pointer-focused client that has a device,
    // as the clipboard does. Clearing it here would lose every primary
    // selection an X11 client takes.
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let c = t.connect();
    let pa = primary_device(&t, &a);
    let pc = primary_device(&t, &c);
    focus_pointer(&b);
    let (source, _sends) = primary_source(&t, &a, &pa.manager, &["text/plain"]);

    pa.device.send_set_selection(Some(&source), 0);
    t.roundtrip_all(&[&a, &b, &c]);
    assert!(
        G_SEAT_MANAGER
            .pin()
            .selection
            .borrow()
            .current_primary_selection
            .valid()
    );
    assert!(pc.log.selections.borrow().is_empty());

    focus_pointer(&c);
    G_SEAT_MANAGER.pin().events.pointer_focus_change.emit(());
    t.roundtrip_all(&[&a, &b, &c]);
    assert!(
        pc.log
            .selections
            .borrow()
            .last()
            .cloned()
            .flatten()
            .is_some(),
        "the next focused client with a device gets the offer"
    );
}

#[test]
fn primary_source_destroy_clears_the_seat_selection() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let pa = primary_device(&t, &a);
    let pb = primary_device(&t, &b);
    focus_pointer(&b);
    let (source, _sends) = primary_source(&t, &a, &pa.manager, &["text/plain"]);
    pa.device.send_set_selection(Some(&source), 0);
    t.roundtrip_all(&[&a, &b]);

    source.send_destroy();
    t.roundtrip_all(&[&a, &b]);
    assert!(
        !G_SEAT_MANAGER
            .pin()
            .selection
            .borrow()
            .current_primary_selection
            .valid()
    );
    assert_eq!(pb.log.selections.borrow().last().cloned(), Some(None));
}

#[test]
fn primary_selection_reaches_data_control_devices() {
    let t = SelectionTest::new();
    let a = t.connect();
    let b = t.connect();
    let pa = primary_device(&t, &a);
    let (_mb, _db, lb) = wlr_device(&t, &b, 2);
    let (_me, _de, le) = ext_device(&t, &b);
    let (source, _sends) = primary_source(&t, &a, &pa.manager, &["text/plain"]);

    pa.device.send_set_selection(Some(&source), 0);
    t.roundtrip_all(&[&a, &b]);
    let id = lb
        .primary
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("wlr offer");
    assert_eq!(lb.mimes(id), vec!["text/plain".to_owned()]);
    let id = le
        .primary
        .borrow()
        .last()
        .cloned()
        .flatten()
        .expect("ext offer");
    assert_eq!(le.mimes(id), vec!["text/plain".to_owned()]);
}
