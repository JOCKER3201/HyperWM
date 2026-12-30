//! Device enumeration on a synthetic sysfs tree under the target directory
//! (never the real /sys or /dev/dri).

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use hyperwm_drm::*;
use rustix::fs::makedev;

struct Tree {
    roots: DrmRoots,
    dev_dri: PathBuf,
}

impl Tree {
    fn new(name: &str) -> Tree {
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("drm-device-tests")
            .join(name);
        let _ = fs::remove_dir_all(&base);
        let sysfs = base.join("sys");
        let dev_dri = base.join("dev-dri");
        fs::create_dir_all(sysfs.join("dev/char")).unwrap();
        fs::create_dir_all(&dev_dri).unwrap();
        // Node paths are reported as /dev/dri/<name>; the directory listing
        // used by the enumeration is `dev_dri`.
        Tree {
            roots: DrmRoots {
                sysfs,
                dev_dri: dev_dri.clone(),
            },
            dev_dri,
        }
    }

    fn char_dir(&self, minor: u32) -> PathBuf {
        self.roots
            .sysfs
            .join("dev/char")
            .join(format!("{DRM_MAJOR}:{minor}"))
    }

    /// Adds a device with the given nodes (name, minor) and bus.
    fn add_device(
        &self,
        dir_name: &str,
        subsystem: &str,
        nodes: &[(&str, u32)],
        files: &[(&str, &str)],
    ) {
        let device = self.roots.sysfs.join("devices").join(dir_name);
        fs::create_dir_all(device.join("drm")).unwrap();
        let subsystem_dir = self.roots.sysfs.join("bus").join(subsystem);
        fs::create_dir_all(&subsystem_dir).unwrap();
        symlink(&subsystem_dir, device.join("subsystem")).unwrap();
        for (file, content) in files {
            let path = device.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        for (name, minor) in nodes {
            fs::create_dir_all(device.join("drm").join(name)).unwrap();
            let char_dir = self.char_dir(*minor);
            fs::create_dir_all(&char_dir).unwrap();
            symlink(&device, char_dir.join("device")).unwrap();
            fs::write(
                char_dir.join("uevent"),
                format!("MAJOR=226\nMINOR={minor}\nDEVNAME=dri/{name}\n"),
            )
            .unwrap();
            fs::write(self.dev_dri.join(name), "").unwrap();
        }
    }

    fn node_path(&self, name: &str) -> String {
        self.dev_dri.join(name).to_string_lossy().into_owned()
    }
}

fn pci_files() -> Vec<(&'static str, &'static str)> {
    vec![
        ("uevent", "DRIVER=amdgpu\nPCI_SLOT_NAME=0000:03:00.0\n"),
        ("vendor", "0x1002\n"),
        ("device", "0x744c\n"),
        ("subsystem_vendor", "0x1458\n"),
        ("subsystem_device", "0x2422\n"),
        ("revision", "0xc8\n"),
    ]
}

#[test]
fn pci_device_from_dev_id() {
    let tree = Tree::new("pci");
    tree.add_device(
        "pci0000:00/0000:03:00.0",
        "pci",
        &[("card0", 0), ("renderD128", 128)],
        &pci_files(),
    );

    let dev = drm_get_device_from_dev_id_in(
        &tree.roots,
        makedev(DRM_MAJOR, 128),
        DRM_DEVICE_GET_PCI_REVISION,
    )
    .unwrap();
    assert_eq!(
        dev.available_nodes,
        (1 << DRM_NODE_PRIMARY) | (1 << DRM_NODE_RENDER)
    );
    assert_eq!(
        dev.nodes[DRM_NODE_PRIMARY].as_deref(),
        Some(tree.node_path("card0").as_str())
    );
    assert_eq!(
        dev.nodes[DRM_NODE_RENDER].as_deref(),
        Some(tree.node_path("renderD128").as_str())
    );
    assert_eq!(dev.nodes[DRM_NODE_CONTROL], None);
    assert_eq!(dev.bustype(), DRM_BUS_PCI);
    assert_eq!(
        dev.businfo,
        DrmBusInfo::Pci(DrmPciBusInfo {
            domain: 0,
            bus: 3,
            dev: 0,
            func: 0
        })
    );
    assert_eq!(
        dev.deviceinfo,
        DrmDeviceInfo::Pci(DrmPciDeviceInfo {
            vendor_id: 0x1002,
            device_id: 0x744c,
            subvendor_id: 0x1458,
            subdevice_id: 0x2422,
            revision_id: 0xc8,
        })
    );
    assert!(dev.has_node(DRM_NODE_RENDER));
    assert!(dev.has_node_named(&tree.node_path("card0")));
    assert!(!dev.has_node_named(&tree.node_path("card1")));

    // Without the flag the revision is not read.
    let dev = drm_get_device_from_dev_id_in(&tree.roots, makedev(DRM_MAJOR, 0), 0).unwrap();
    match dev.deviceinfo {
        DrmDeviceInfo::Pci(info) => assert_eq!(info.revision_id, 0xff),
        other => panic!("unexpected device info {other:?}"),
    }
}

#[test]
fn platform_device_and_node_types() {
    let tree = Tree::new("platform");
    tree.add_device(
        "platform/vkms",
        "platform",
        &[("card1", 1)],
        &[
            ("uevent", "OF_FULLNAME=/soc/vkms\n"),
            ("of_node/compatible", "vendor,vkms\0vendor,generic\0"),
        ],
    );
    let dev = drm_get_device_from_dev_id_in(&tree.roots, makedev(DRM_MAJOR, 1), 0).unwrap();
    assert_eq!(dev.available_nodes, 1 << DRM_NODE_PRIMARY);
    assert_eq!(dev.businfo, DrmBusInfo::Platform("/soc/vkms".to_string()));
    assert_eq!(
        dev.deviceinfo,
        DrmDeviceInfo::Platform(vec![
            "vendor,vkms".to_string(),
            "vendor,generic".to_string()
        ])
    );
    assert_eq!(
        drm_get_node_type_from_dev_id_in(&tree.roots, makedev(DRM_MAJOR, 1)).unwrap(),
        DRM_NODE_PRIMARY
    );
    // Not a DRM device.
    assert!(drm_get_node_type_from_dev_id_in(&tree.roots, makedev(DRM_MAJOR, 9)).is_err());
    assert!(drm_get_node_type_from_dev_id_in(&tree.roots, makedev(4, 1)).is_err());
}

#[test]
fn render_node_type_comes_from_its_minor() {
    let tree = Tree::new("render-type");
    tree.add_device(
        "pci0000:00/0000:03:00.0",
        "pci",
        &[("card0", 0), ("renderD128", 128)],
        &pci_files(),
    );
    assert_eq!(
        drm_get_node_type_from_dev_id_in(&tree.roots, makedev(DRM_MAJOR, 128)).unwrap(),
        DRM_NODE_RENDER
    );
}

#[test]
fn enumeration_reports_each_device_once() {
    let tree = Tree::new("enumerate");
    tree.add_device(
        "pci0000:00/0000:03:00.0",
        "pci",
        &[("card0", 0), ("renderD128", 128)],
        &pci_files(),
    );
    tree.add_device(
        "platform/vkms",
        "platform",
        &[("card1", 1)],
        &[("uevent", "OF_FULLNAME=vkms\n")],
    );
    // Entries that are not DRM nodes are ignored.
    fs::write(tree.dev_dri.join("by-path"), "").unwrap();
    fs::write(tree.dev_dri.join("controlD64"), "").unwrap();

    let devices = drm_get_devices2_in(&tree.roots, 0).unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].bustype(), DRM_BUS_PCI);
    assert_eq!(devices[1].bustype(), DRM_BUS_PLATFORM);
    assert!(drm_devices_equal(&devices[0], &devices[0]));
    assert!(!drm_devices_equal(&devices[0], &devices[1]));
}

#[test]
fn unknown_subsystem_is_rejected() {
    let tree = Tree::new("unknown-bus");
    tree.add_device("weird/dev", "weird", &[("card2", 2)], &[]);
    assert!(drm_get_device_from_dev_id_in(&tree.roots, makedev(DRM_MAJOR, 2), 0).is_err());
}
