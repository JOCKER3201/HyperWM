//! Fixture trees and uevent messages of the mock device, read back by
//! hypertk-uevent (devices, enumeration, a `Monitor` on a socket pair) and by
//! hyperwm-drm's device lookups, fd based and `_in`.

mod common;

use std::os::fd::OwnedFd;
use std::path::Path;

use common::*;
use hypertk_uevent::device::makedev;
use hypertk_uevent::{Device, Enumerate, Monitor, MonitorSource};
use hyperwm_drm::*;
use hyperwm_drm_mock::*;
use rustix::net::{AddressFamily, SendFlags, SocketFlags, SocketType, send, socketpair};

fn pci() -> MockBus {
    MockBus::Pci {
        vendor: 0x8086,
        device: 0x46a6,
        slot: "0000:00:02.0".into(),
    }
}

fn second() -> MockDrmConfig {
    MockDrmConfig {
        primary_minor: 1,
        render_minor: Some(129),
        driver: "amdgpu".into(),
        ..MockDrmConfig::dual_output()
    }
}

#[test]
fn the_tree_describes_the_device_to_udev() {
    let fixture = MockFixture::new(&tmp(), "fixture-udev");
    let gpu = MockDrm::new(MockDrmConfig::single_output());
    fixture.add_drm_device(&gpu, pci());
    let udev = fixture.udev();
    let card = Device::new_from_syspath(&udev, fixture.sys.join("class/drm/card0")).unwrap();
    assert_eq!(card.subsystem(), Some("drm"));
    assert_eq!(card.devtype(), Some("drm_minor"));
    assert_eq!(card.sysname(), "card0");
    assert_eq!(card.devpath(), "/devices/pci0000:00/0000:00:02.0/drm/card0");
    assert_eq!(card.devnum(), makedev(226, 0));
    assert_eq!(
        Path::new(card.devnode().unwrap()),
        fixture.dev.join("dri/card0")
    );
    let parent = card.parent().unwrap();
    assert_eq!(parent.subsystem(), Some("pci"));
    assert_eq!(parent.driver(), Some("i915"));
    assert_eq!(parent.sysattr_value("boot_vga").as_deref(), Some("1"));
    assert_eq!(parent.property_value("PCI_SLOT_NAME"), Some("0000:00:02.0"));
    let by_num = Device::new_from_devnum(&udev, 'c', makedev(226, 128)).unwrap();
    assert_eq!(by_num.sysname(), "renderD128");

    // Enumeration finds both minors and the connector (which has no node).
    let mut e = Enumerate::new(&udev);
    e.add_match_subsystem("drm");
    e.scan_devices().unwrap();
    let mut names: Vec<String> = e
        .devices()
        .iter()
        .map(|d| d.sysname().to_string())
        .collect();
    names.sort();
    assert_eq!(names, ["card0", "card0-eDP-1", "renderD128"]);
    let connector =
        Device::new_from_syspath(&udev, fixture.sys.join("class/drm/card0-eDP-1")).unwrap();
    assert!(connector.devnode().is_none());
    assert_eq!(
        connector.sysattr_value("status").as_deref(),
        Some("connected")
    );
    // An empty /run/udev: no daemon.
    assert!(!udev.daemon_running());
    assert_eq!(fixture.udev_roots().run, fixture.run);
}

#[test]
fn fd_lookups_go_through_the_fixture() {
    let fixture = MockFixture::new(&tmp(), "fixture-lookups");
    let gpu = MockDrm::new(MockDrmConfig::single_output());
    fixture.add_drm_device(&gpu, pci());
    let primary = gpu.open_primary().unwrap();
    let render = gpu.open_render().unwrap();
    assert_eq!(drm_fd_rdev(&primary).unwrap(), makedev(226, 0));
    assert_eq!(drm_fd_rdev(&render).unwrap(), makedev(226, 128));
    assert_eq!(
        drm_get_node_type_from_fd(&primary).unwrap(),
        DRM_NODE_PRIMARY
    );
    assert_eq!(drm_get_node_type_from_fd(&render).unwrap(), DRM_NODE_RENDER);
    assert!(drm_is_kms(&primary));
    assert!(!drm_is_kms(&render));
    let card = fixture.primary_node(&gpu).to_string_lossy().into_owned();
    let render_node = fixture
        .render_node(&gpu)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(drm_get_device_name_from_fd2(&primary).unwrap(), card);
    assert_eq!(drm_get_device_name_from_fd2(&render).unwrap(), render_node);
    assert_eq!(
        drm_get_render_device_name_from_fd(&primary).unwrap(),
        render_node
    );
    assert_eq!(drm_get_primary_device_name_from_fd(&render).unwrap(), card);
    let device = drm_get_device2(&primary, DRM_DEVICE_GET_PCI_REVISION).unwrap();
    assert_eq!(
        device.businfo,
        DrmBusInfo::Pci(DrmPciBusInfo {
            domain: 0,
            bus: 0,
            dev: 2,
            func: 0
        })
    );
    assert_eq!(
        device.deviceinfo,
        DrmDeviceInfo::Pci(DrmPciDeviceInfo {
            vendor_id: 0x8086,
            device_id: 0x46a6,
            subvendor_id: 0x8086,
            subdevice_id: 0x46a6,
            revision_id: 0
        })
    );
    assert!(device.has_node_named(&card) && device.has_node_named(&render_node));
    // The `_in` lookups by dev_t on the same roots.
    let roots = fixture.drm_roots();
    assert_eq!(
        drm_get_node_type_from_dev_id_in(&roots, makedev(226, 128)).unwrap(),
        DRM_NODE_RENDER
    );
    assert_eq!(
        drm_get_device_from_dev_id_in(&roots, gpu.primary_rdev(), 0)
            .unwrap()
            .businfo,
        device.businfo
    );

    // A second GPU on a platform bus.
    let other = MockDrm::new(second());
    fixture.add_drm_device(
        &other,
        MockBus::Platform {
            name: "simple-framebuffer.0".into(),
        },
    );
    let devices = drm_get_devices2_in(&roots, 0).unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(
        devices[1].businfo,
        DrmBusInfo::Platform("simple-framebuffer.0".into())
    );
    let fd = other.open_primary().unwrap();
    assert_eq!(drm_get_device2(&fd, 0).unwrap().businfo, devices[1].businfo);
    assert_eq!(other.roots().sysfs, fixture.sys);
}

fn pair() -> (OwnedFd, OwnedFd) {
    socketpair(
        AddressFamily::UNIX,
        SocketType::SEQPACKET,
        SocketFlags::CLOEXEC,
        None,
    )
    .unwrap()
}

#[test]
fn uevents_reach_a_monitor() {
    let fixture = MockFixture::new(&tmp(), "fixture-uevents");
    let gpu = MockDrm::new(MockDrmConfig::single_output());
    fixture.add_drm_device(&gpu, pci());
    let udev = fixture.udev();
    let (rx, tx) = pair();
    let mut monitor = Monitor::from_fd(&udev, rx, MonitorSource::Kernel);
    monitor.filter_add_match_subsystem_devtype("drm", None);
    let connector = gpu.snapshot().connectors[0].id;

    gpu.disconnect(0);
    let message = fixture.drm_hotplug_uevent(&gpu, Some(connector), Some(77));
    assert!(message.starts_with(b"change@/devices/pci0000:00/0000:00:02.0/drm/card0\0"));
    send(&tx, &message, SendFlags::empty()).unwrap();
    let dev = monitor.receive_device().unwrap();
    assert_eq!(dev.action(), Some("change"));
    assert_eq!(dev.subsystem(), Some("drm"));
    assert_eq!(dev.sysname(), "card0");
    assert_eq!(dev.property_value("HOTPLUG"), Some("1"));
    assert_eq!(
        dev.property_value("CONNECTOR"),
        Some(connector.to_string().as_str())
    );
    assert_eq!(dev.property_value("PROPERTY"), Some("77"));
    assert_eq!(dev.devnum(), makedev(226, 0));
    assert_eq!(
        Path::new(dev.devnode().unwrap()),
        fixture.dev.join("dri/card0")
    );
    // The connector's sysfs status follows the hotplug.
    let status = std::fs::read_to_string(fixture.sys.join("class/drm/card0-eDP-1/status")).unwrap();
    assert_eq!(status, "disconnected\n");

    send(&tx, &fixture.drm_lease_uevent(&gpu), SendFlags::empty()).unwrap();
    let dev = monitor.receive_device().unwrap();
    assert_eq!(dev.property_value("LEASE"), Some("1"));
    assert_eq!(dev.property_value("HOTPLUG"), None);

    send(
        &tx,
        &fixture.drm_card_uevent(&gpu, "remove"),
        SendFlags::empty(),
    )
    .unwrap();
    let dev = monitor.receive_device().unwrap();
    assert_eq!(dev.action(), Some("remove"));
    // Sequence numbers increase.
    let a = fixture.drm_card_uevent(&gpu, "add");
    let b = fixture.drm_card_uevent(&gpu, "add");
    assert_ne!(a, b);
    assert!(monitor.receive_device().is_none());
}

#[test]
fn removing_a_device_deletes_its_nodes() {
    let fixture = MockFixture::new(&tmp(), "fixture-remove");
    let gpu = MockDrm::new(MockDrmConfig::single_output());
    fixture.add_drm_device(&gpu, pci());
    assert!(fixture.dev.join("dri/card0").exists());
    fixture.remove_drm_device(&gpu);
    assert!(!fixture.dev.join("dri/card0").exists());
    assert!(!fixture.dev.join("dri/renderD128").exists());
    assert!(!fixture.sys.join("class/drm/card0").exists());
    assert!(!fixture.sys.join("class/drm/card0-eDP-1").exists());
    assert!(
        drm_get_devices2_in(&fixture.drm_roots(), 0)
            .unwrap()
            .is_empty()
    );
    // A new tree under the same name starts empty.
    let again = MockFixture::new(&tmp(), "fixture-remove");
    assert!(!again.sys.join("devices/pci0000:00").exists());
}
