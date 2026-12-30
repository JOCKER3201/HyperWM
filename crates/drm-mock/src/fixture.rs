// HyperWM (mock-drm): sysfs, /dev and
// udev runtime trees laid out as the kernel's sysfs documentation describes
// DRM devices (class/drm, dev/char, the bus parent, uevent files) and kernel
// uevent messages in the format of the kernel's hotplug documentation
// (`ACTION@DEVPATH` followed by `KEY=VALUE` strings).

//! sysfs, `/dev` and udev-database trees describing mock devices, and
//! kernel uevent messages for hotplug injection.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use hypertk_uevent::{Udev, UdevRoots, wire};
use hyperwm_drm::{DRM_MAJOR, DrmRoots};

use crate::device::MockDrm;

/// The bus a mock device sits on in sysfs.
#[derive(Clone, Debug)]
pub enum MockBus {
    /// A PCI device with vendor and device id (`0x8086`, ...).
    Pci {
        vendor: u16,
        device: u16,
        slot: String,
    },
    /// A platform device (`simple-framebuffer`, ...).
    Platform { name: String },
}

#[derive(Clone, Debug)]
struct FixtureDevice {
    primary_rdev: u64,
    primary_minor: u32,
    render_minor: Option<u32>,
    /// The parent's devpath (`/devices/pci0000:00/0000:00:02.0`).
    parent: String,
}

impl FixtureDevice {
    fn card_devpath(&self) -> String {
        format!("{}/drm/card{}", self.parent, self.primary_minor)
    }
}

/// A fixture tree under a caller-chosen directory (tests pass
/// `env!("CARGO_TARGET_TMPDIR")`; a library cannot read that variable).
pub struct MockFixture {
    pub root: PathBuf,
    pub sys: PathBuf,
    pub dev: PathBuf,
    pub run: PathBuf,
    devices: Mutex<Vec<FixtureDevice>>,
    seqnum: AtomicU64,
}

impl std::fmt::Debug for MockFixture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockFixture")
            .field("root", &self.root)
            .finish()
    }
}

fn write(path: &Path, contents: impl AsRef<[u8]>) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create a fixture directory");
    }
    fs::write(path, contents).expect("write a fixture file");
}

fn link(target: &Path, at: &Path) {
    if let Some(parent) = at.parent() {
        fs::create_dir_all(parent).expect("create a fixture directory");
    }
    let _ = fs::remove_file(at);
    symlink(target, at).expect("create a fixture symlink");
}

impl MockFixture {
    /// An empty tree at `base/name` (an existing one is removed first):
    /// `sys/` (with `devices`, `class/drm`, `dev/char`, `bus`), `dev/dri/`
    /// and an empty `run/udev/` (no udev daemon).
    pub fn new(base: &Path, name: &str) -> MockFixture {
        let root = base.join(name);
        let _ = fs::remove_dir_all(&root);
        let fixture = MockFixture {
            sys: root.join("sys"),
            dev: root.join("dev"),
            run: root.join("run").join("udev"),
            root,
            devices: Mutex::new(Vec::new()),
            seqnum: AtomicU64::new(1),
        };
        for dir in [
            fixture.sys.join("devices"),
            fixture.sys.join("class").join("drm"),
            fixture.sys.join("dev").join("char"),
            fixture.sys.join("bus"),
            fixture.dev.join("dri"),
            fixture.run.clone(),
        ] {
            fs::create_dir_all(dir).expect("create a fixture directory");
        }
        fixture
    }

    fn path(&self, devpath: &str) -> PathBuf {
        self.sys.join(devpath.trim_start_matches('/'))
    }

    /// Writes the bus parent of a DRM device; returns its devpath.
    fn add_parent(&self, bus: &MockBus, driver: &str, first: bool) -> String {
        match bus {
            MockBus::Pci {
                vendor,
                device,
                slot,
            } => {
                let devpath = format!("/devices/pci0000:00/{slot}");
                let dir = self.path(&devpath);
                write(
                    &dir.join("uevent"),
                    format!(
                        "DRIVER={driver}\nPCI_CLASS=30000\nPCI_ID={vendor:04X}:{device:04X}\nPCI_SUBSYS_ID={vendor:04X}:{device:04X}\nPCI_SLOT_NAME={slot}\nMODALIAS=pci:v0000{vendor:04X}d0000{device:04X}sv0000{vendor:04X}sd0000{device:04X}bc03sc00i00\n"
                    ),
                );
                write(&dir.join("vendor"), format!("0x{vendor:04x}\n"));
                write(&dir.join("device"), format!("0x{device:04x}\n"));
                write(&dir.join("subsystem_vendor"), format!("0x{vendor:04x}\n"));
                write(&dir.join("subsystem_device"), format!("0x{device:04x}\n"));
                write(&dir.join("revision"), "0x00\n");
                write(&dir.join("class"), "0x030000\n");
                write(&dir.join("boot_vga"), if first { "1\n" } else { "0\n" });
                let bus_dir = self.sys.join("bus").join("pci");
                link(&bus_dir, &dir.join("subsystem"));
                link(&dir, &bus_dir.join("devices").join(slot));
                let driver_dir = bus_dir.join("drivers").join(driver);
                fs::create_dir_all(&driver_dir).expect("create a fixture directory");
                link(&driver_dir, &dir.join("driver"));
                devpath
            }
            MockBus::Platform { name } => {
                let devpath = format!("/devices/platform/{name}");
                let dir = self.path(&devpath);
                write(
                    &dir.join("uevent"),
                    format!("DRIVER={driver}\nMODALIAS=platform:{name}\n"),
                );
                let bus_dir = self.sys.join("bus").join("platform");
                link(&bus_dir, &dir.join("subsystem"));
                link(&dir, &bus_dir.join("devices").join(name));
                let driver_dir = bus_dir.join("drivers").join(driver);
                fs::create_dir_all(&driver_dir).expect("create a fixture directory");
                link(&driver_dir, &dir.join("driver"));
                devpath
            }
        }
    }

    /// Writes one DRM minor (`card<N>` or `renderD<N>`) below `parent`.
    fn add_minor(&self, parent: &str, name: &str, minor: u32) {
        let devpath = format!("{parent}/drm/{name}");
        let dir = self.path(&devpath);
        write(
            &dir.join("uevent"),
            format!("MAJOR={DRM_MAJOR}\nMINOR={minor}\nDEVNAME=dri/{name}\nDEVTYPE=drm_minor\n"),
        );
        write(&dir.join("dev"), format!("{DRM_MAJOR}:{minor}\n"));
        link(&self.sys.join("class").join("drm"), &dir.join("subsystem"));
        link(&self.path(parent), &dir.join("device"));
        link(&dir, &self.sys.join("class").join("drm").join(name));
        link(
            &dir,
            &self
                .sys
                .join("dev")
                .join("char")
                .join(format!("{DRM_MAJOR}:{minor}")),
        );
        write(&self.dev.join("dri").join(name), "");
    }

    /// Writes (or rewrites) the connector directories of a card.
    fn write_connectors(&self, drm: &MockDrm, device: &FixtureDevice) {
        let state = drm.snapshot();
        let card = format!("card{}", device.primary_minor);
        for connector in &state.connectors {
            let name = format!("{card}-{}", connector.name);
            let dir = self.path(&format!("{}/{name}", device.card_devpath()));
            write(&dir.join("uevent"), "DEVTYPE=drm_connector\n");
            write(
                &dir.join("status"),
                if connector.connected {
                    "connected\n"
                } else {
                    "disconnected\n"
                },
            );
            write(
                &dir.join("enabled"),
                if connector.crtc_id != 0 {
                    "enabled\n"
                } else {
                    "disabled\n"
                },
            );
            write(
                &dir.join("dpms"),
                if connector.dpms == 0 { "On\n" } else { "Off\n" },
            );
            write(&dir.join("connector_id"), format!("{}\n", connector.id));
            write(
                &dir.join("edid"),
                connector.edid.clone().unwrap_or_default(),
            );
            let modes: String = connector
                .modes
                .iter()
                .map(|m| format!("{}x{}\n", m.hdisplay, m.vdisplay))
                .collect();
            write(&dir.join("modes"), modes);
            link(&self.sys.join("class").join("drm"), &dir.join("subsystem"));
            link(&dir, &self.sys.join("class").join("drm").join(&name));
        }
    }

    /// Describes `drm` in the tree: `/sys/class/drm/cardN` and `renderD*`,
    /// `/sys/dev/char/226:N`, the parent bus device, `uevent` files with
    /// `DEVNAME`, `DEVTYPE=drm_minor`, `MAJOR`/`MINOR`, the connector
    /// directories, and the node names under `dev/dri`; points the device's
    /// fds at these roots.
    pub fn add_drm_device(&self, drm: &MockDrm, bus: MockBus) {
        let config = drm.config();
        let mut devices = self.devices.lock().unwrap_or_else(|e| e.into_inner());
        let parent = self.add_parent(&bus, &config.driver, devices.is_empty());
        self.add_minor(
            &parent,
            &format!("card{}", config.primary_minor),
            config.primary_minor,
        );
        if let Some(render) = config.render_minor {
            self.add_minor(&parent, &format!("renderD{render}"), render);
        }
        let device = FixtureDevice {
            primary_rdev: drm.primary_rdev(),
            primary_minor: config.primary_minor,
            render_minor: config.render_minor,
            parent,
        };
        drm.set_roots(self.drm_roots());
        self.write_connectors(drm, &device);
        devices.retain(|d| d.primary_rdev != device.primary_rdev);
        devices.push(device);
    }

    /// Removes the nodes of `drm` from the tree (after a `remove` uevent the
    /// kernel has deleted them).
    pub fn remove_drm_device(&self, drm: &MockDrm) {
        let mut devices = self.devices.lock().unwrap_or_else(|e| e.into_inner());
        let rdev = drm.primary_rdev();
        let Some(index) = devices.iter().position(|d| d.primary_rdev == rdev) else {
            return;
        };
        let device = devices.remove(index);
        let mut names = vec![(
            format!("card{}", device.primary_minor),
            device.primary_minor,
        )];
        if let Some(render) = device.render_minor {
            names.push((format!("renderD{render}"), render));
        }
        for (name, minor) in names {
            let _ = fs::remove_file(self.sys.join("class").join("drm").join(&name));
            let _ = fs::remove_file(
                self.sys
                    .join("dev")
                    .join("char")
                    .join(format!("{DRM_MAJOR}:{minor}")),
            );
            let _ = fs::remove_file(self.dev.join("dri").join(&name));
        }
        if let Ok(entries) = fs::read_dir(self.sys.join("class").join("drm")) {
            let prefix = format!("card{}-", device.primary_minor);
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with(&prefix) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let _ = fs::remove_dir_all(self.path(&format!("{}/drm", device.parent)));
    }

    /// The roots for hypertk-uevent.
    pub fn udev_roots(&self) -> UdevRoots {
        UdevRoots {
            sys: self.sys.clone(),
            dev: self.dev.clone(),
            run: self.run.clone(),
        }
    }

    /// A udev context on the tree.
    pub fn udev(&self) -> Udev {
        Udev::with_roots(self.udev_roots())
    }

    /// The roots for hyperwm-drm's device lookups.
    pub fn drm_roots(&self) -> DrmRoots {
        DrmRoots {
            sysfs: self.sys.clone(),
            dev_dri: self.dev.join("dri"),
        }
    }

    /// The path of the primary node of `drm` in the tree (`<dev>/dri/cardN`).
    pub fn primary_node(&self, drm: &MockDrm) -> PathBuf {
        self.dev
            .join("dri")
            .join(format!("card{}", drm.config().primary_minor))
    }

    /// The path of the render node of `drm` in the tree, if it has one.
    pub fn render_node(&self, drm: &MockDrm) -> Option<PathBuf> {
        drm.config()
            .render_minor
            .map(|m| self.dev.join("dri").join(format!("renderD{m}")))
    }

    fn device(&self, drm: &MockDrm) -> FixtureDevice {
        let rdev = drm.primary_rdev();
        let devices = self.devices.lock().unwrap_or_else(|e| e.into_inner());
        devices
            .iter()
            .find(|d| d.primary_rdev == rdev)
            .cloned()
            .expect("the mock device was added to this fixture with add_drm_device")
    }

    fn card_message(
        &self,
        device: &FixtureDevice,
        action: &str,
        extra: &[(&str, String)],
    ) -> Vec<u8> {
        let devpath = device.card_devpath();
        let minor = device.primary_minor.to_string();
        let devname = format!("dri/card{}", device.primary_minor);
        let seqnum = self.seqnum.fetch_add(1, Ordering::Relaxed).to_string();
        let major = DRM_MAJOR.to_string();
        let mut props: Vec<(&str, &str)> = vec![
            ("ACTION", action),
            ("DEVPATH", &devpath),
            ("SUBSYSTEM", "drm"),
        ];
        for (k, v) in extra {
            props.push((k, v));
        }
        props.extend_from_slice(&[
            ("DEVNAME", &devname),
            ("DEVTYPE", "drm_minor"),
            ("SEQNUM", &seqnum),
            ("MAJOR", &major),
            ("MINOR", &minor),
        ]);
        wire::encode_kernel(&props)
    }

    /// A kernel uevent message (`action@devpath` plus `KEY=value` lines) for
    /// a hypertk-uevent `Monitor` created with `Monitor::from_fd` on a socket
    /// pair: `drm_hotplug_uevent(drm, Some(connector_id), None)` is the
    /// `change` event with `HOTPLUG=1` the kernel sends after a connector
    /// changes. The connector directories are rewritten first.
    pub fn drm_hotplug_uevent(
        &self,
        drm: &MockDrm,
        connector: Option<u32>,
        property: Option<u32>,
    ) -> Vec<u8> {
        let device = self.device(drm);
        self.write_connectors(drm, &device);
        let mut extra = vec![("HOTPLUG", "1".to_string())];
        if let Some(c) = connector {
            extra.push(("CONNECTOR", c.to_string()));
        }
        if let Some(p) = property {
            extra.push(("PROPERTY", p.to_string()));
        }
        self.card_message(&device, "change", &extra)
    }

    /// The `change` event with `LEASE=1`.
    pub fn drm_lease_uevent(&self, drm: &MockDrm) -> Vec<u8> {
        let device = self.device(drm);
        self.card_message(&device, "change", &[("LEASE", "1".to_string())])
    }

    /// An `add` or `remove` uevent for the card node of `drm`.
    pub fn drm_card_uevent(&self, drm: &MockDrm, action: &str) -> Vec<u8> {
        let device = self.device(drm);
        self.card_message(&device, action, &[])
    }
}
