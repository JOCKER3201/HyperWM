// libdrm's device enumeration (xf86drm.c: drmGetDevice2, drmGetDevices2,
// drmGetDeviceFromDevId, drmGetDeviceNameFromFd2, drmGetNodeTypeFromFd,
// drmGetPrimaryDeviceNameFromFd, drmGetRenderDeviceNameFromFd; MIT, see
// LICENSES/libdrm-MIT.txt), done without libudev: the information comes from
// sysfs (/sys/dev/char/<major>:<minor>/) and the node names under /dev/dri.
//
// The public functions use the real /sys and /dev/dri; the `*_in` functions
// take a [`DrmRoots`] so that tests can run on a synthetic tree.
//
// PORT: for the fd of an in-process device (crate::hook) the fd based functions take `st_rdev` and the roots from its hook.

use std::fs;
use std::io;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};

use rustix::fs::{FileType, fstat, major, makedev, minor};

/// `DRM_DIR_NAME`: the directory of the DRM node files.
pub const DRM_DIR_NAME: &str = "/dev/dri";
/// `DRM_PRIMARY_MINOR_NAME`: the name prefix of primary nodes.
pub const DRM_PRIMARY_MINOR_NAME: &str = "card";
/// `DRM_CONTROL_MINOR_NAME` (deprecated): the name prefix of control nodes.
pub const DRM_CONTROL_MINOR_NAME: &str = "controlD";
/// `DRM_RENDER_MINOR_NAME`: the name prefix of render nodes.
pub const DRM_RENDER_MINOR_NAME: &str = "renderD";

pub const DRM_NODE_PRIMARY: usize = 0;
/// Control nodes are deprecated; they are never returned.
pub const DRM_NODE_CONTROL: usize = 1;
pub const DRM_NODE_RENDER: usize = 2;
pub const DRM_NODE_MAX: usize = 3;

pub const DRM_BUS_PCI: i32 = 0;
pub const DRM_BUS_USB: i32 = 1;
pub const DRM_BUS_PLATFORM: i32 = 2;
pub const DRM_BUS_HOST1X: i32 = 3;
pub const DRM_BUS_FAUX: i32 = 4;

/// `DRM_DEVICE_GET_PCI_REVISION`.
pub const DRM_DEVICE_GET_PCI_REVISION: u32 = 1 << 0;

/// The character device major number of DRM nodes (`DRM_MAJOR`).
pub const DRM_MAJOR: u32 = 226;

/// `drmPciBusInfo`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmPciBusInfo {
    pub domain: u16,
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
}

/// `drmPciDeviceInfo`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmPciDeviceInfo {
    pub vendor_id: u16,
    pub device_id: u16,
    pub subvendor_id: u16,
    pub subdevice_id: u16,
    pub revision_id: u8,
}

/// `drmUsbBusInfo`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmUsbBusInfo {
    pub bus: u8,
    pub dev: u8,
}

/// `drmUsbDeviceInfo`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmUsbDeviceInfo {
    pub vendor: u16,
    pub product: u16,
}

/// The `businfo` union of `drmDevice`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrmBusInfo {
    Pci(DrmPciBusInfo),
    Usb(DrmUsbBusInfo),
    /// `drmPlatformBusInfo::fullname`.
    Platform(String),
    /// `drmHost1xBusInfo::fullname`.
    Host1x(String),
    /// `drmFauxBusInfo::name`.
    Faux(String),
}

/// The `deviceinfo` union of `drmDevice`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrmDeviceInfo {
    Pci(DrmPciDeviceInfo),
    Usb(DrmUsbDeviceInfo),
    /// The `compatible` strings of a platform device.
    Platform(Vec<String>),
    /// The `compatible` strings of a host1x device.
    Host1x(Vec<String>),
    /// Faux devices carry no device info.
    None,
}

/// `drmDevice`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrmDevice {
    /// Node paths indexed by `DRM_NODE_*`; `None` where the node is absent.
    pub nodes: [Option<String>; DRM_NODE_MAX],
    /// Bitmask of `1 << DRM_NODE_*`.
    pub available_nodes: u32,
    pub businfo: DrmBusInfo,
    pub deviceinfo: DrmDeviceInfo,
}

impl DrmDevice {
    /// The `DRM_BUS_*` value of this device.
    pub fn bustype(&self) -> i32 {
        match self.businfo {
            DrmBusInfo::Pci(_) => DRM_BUS_PCI,
            DrmBusInfo::Usb(_) => DRM_BUS_USB,
            DrmBusInfo::Platform(_) => DRM_BUS_PLATFORM,
            DrmBusInfo::Host1x(_) => DRM_BUS_HOST1X,
            DrmBusInfo::Faux(_) => DRM_BUS_FAUX,
        }
    }

    /// Whether a node of the given type is available.
    pub fn has_node(&self, node_type: usize) -> bool {
        node_type < DRM_NODE_MAX && self.available_nodes & (1 << node_type) != 0
    }

    /// Whether one of the device's nodes has this path.
    pub fn has_node_named(&self, name: &str) -> bool {
        (0..DRM_NODE_MAX).any(|i| self.has_node(i) && self.nodes[i].as_deref() == Some(name))
    }
}

/// `drmDevicesEqual`: two descriptions of the same bus device.
pub fn drm_devices_equal(a: &DrmDevice, b: &DrmDevice) -> bool {
    a.businfo == b.businfo
}

/// Where the device information is read from.
#[derive(Clone, Debug)]
pub struct DrmRoots {
    /// The sysfs mount (`/sys`).
    pub sysfs: PathBuf,
    /// The directory of the node paths (`/dev/dri`).
    pub dev_dri: PathBuf,
}

impl Default for DrmRoots {
    fn default() -> Self {
        Self {
            sysfs: PathBuf::from("/sys"),
            dev_dri: PathBuf::from(DRM_DIR_NAME),
        }
    }
}

impl DrmRoots {
    fn char_dir(&self, maj: u32, min: u32) -> PathBuf {
        self.sysfs
            .join("dev")
            .join("char")
            .join(format!("{maj}:{min}"))
    }
}

/// `drmGetMinorType`: the node type encoded in a minor number.
fn minor_type(min: u32) -> io::Result<usize> {
    match min >> 6 {
        0 => Ok(DRM_NODE_PRIMARY),
        1 => Ok(DRM_NODE_CONTROL),
        2 => Ok(DRM_NODE_RENDER),
        _ => Err(io::Error::from_raw_os_error(
            rustix::io::Errno::INVAL.raw_os_error(),
        )),
    }
}

/// `drmNodeIsDRM`: whether the character device belongs to a DRM device.
fn node_is_drm(roots: &DrmRoots, maj: u32, min: u32) -> bool {
    maj == DRM_MAJOR && roots.char_dir(maj, min).join("device").join("drm").is_dir()
}

fn einval() -> io::Error {
    io::Error::from_raw_os_error(rustix::io::Errno::INVAL.raw_os_error())
}

fn enodev() -> io::Error {
    io::Error::from_raw_os_error(rustix::io::Errno::NODEV.raw_os_error())
}

/// The `st_rdev` of a character device fd; `EINVAL` for anything else.
fn rdev_of_fd(fd: impl AsFd) -> io::Result<u64> {
    let fd = fd.as_fd();
    if let Some(hook) = crate::hook::drm_hook_lookup(fd) {
        return Ok(hook.rdev(fd));
    }
    let st = fstat(fd)?;
    if FileType::from_raw_mode(st.st_mode) != FileType::CharacterDevice {
        return Err(einval());
    }
    Ok(st.st_rdev as u64)
}

/// The `st_rdev` of an open DRM node (`fstat`), or what the hook of an
/// in-process device reports for its fd; `EINVAL` for anything that is not a
/// character device. HyperWM addition: callers use it instead of calling `fstat` themselves.
pub fn drm_fd_rdev(fd: impl AsFd) -> io::Result<u64> {
    rdev_of_fd(fd)
}

/// `drmGetNodeTypeFromDevId` on an explicit tree.
pub fn drm_get_node_type_from_dev_id_in(roots: &DrmRoots, dev_id: u64) -> io::Result<usize> {
    let (maj, min) = (major(dev_id), minor(dev_id));
    if !node_is_drm(roots, maj, min) {
        return Err(einval());
    }
    minor_type(min)
}

/// `drmGetNodeTypeFromDevId`: `DRM_NODE_PRIMARY` or `DRM_NODE_RENDER` for a
/// `dev_t`.
pub fn drm_get_node_type_from_dev_id(dev_id: u64) -> io::Result<usize> {
    drm_get_node_type_from_dev_id_in(&DrmRoots::default(), dev_id)
}

/// `drmGetNodeTypeFromFd` on an explicit tree.
pub fn drm_get_node_type_from_fd_in(roots: &DrmRoots, fd: impl AsFd) -> io::Result<usize> {
    drm_get_node_type_from_dev_id_in(roots, rdev_of_fd(fd)?)
}

/// `drmGetNodeTypeFromFd`: `DRM_NODE_PRIMARY` or `DRM_NODE_RENDER` for an open
/// DRM node.
pub fn drm_get_node_type_from_fd(fd: impl AsFd) -> io::Result<usize> {
    let fd = fd.as_fd();
    drm_get_node_type_from_fd_in(&crate::hook::roots_for(fd), fd)
}

/// The node name prefix of a node type (`card`, `controlD`, `renderD`).
fn node_prefix(node_type: usize) -> &'static str {
    match node_type {
        DRM_NODE_PRIMARY => DRM_PRIMARY_MINOR_NAME,
        DRM_NODE_CONTROL => DRM_CONTROL_MINOR_NAME,
        _ => DRM_RENDER_MINOR_NAME,
    }
}

/// Splits `card0`, `renderD128` or `controlD64` into node type and minor.
fn parse_node_name(name: &str) -> Option<(usize, u32)> {
    for node_type in [DRM_NODE_PRIMARY, DRM_NODE_CONTROL, DRM_NODE_RENDER] {
        if let Some(rest) = name.strip_prefix(node_prefix(node_type))
            && !rest.is_empty()
            && rest.bytes().all(|b| b.is_ascii_digit())
            && let Ok(n) = rest.parse::<u32>()
        {
            // The number in a primary node's name is its minor; render and
            // control nodes are named after their (offset) minor too.
            return Some((node_type, n));
        }
    }
    None
}

/// `drmGetDeviceNameFromFd2` on an explicit tree: the path of the node, read
/// from the `DEVNAME` of its uevent file.
pub fn drm_get_device_name_from_fd2_in(roots: &DrmRoots, fd: impl AsFd) -> io::Result<String> {
    let rdev = rdev_of_fd(fd)?;
    let (maj, min) = (major(rdev), minor(rdev));
    if !node_is_drm(roots, maj, min) {
        return Err(einval());
    }
    let uevent = fs::read_to_string(roots.char_dir(maj, min).join("uevent"));
    if let Ok(text) = uevent
        && let Some(devname) = uevent_value(&text, "DEVNAME")
    {
        // DRM nodes are named `dri/<node>`; resolving them against
        // `roots.dev_dri` gives "/dev/dri/<node>" on the real system and the
        // fixture's node path on a synthetic tree.
        if let Some(node) = devname.strip_prefix("dri/") {
            return Ok(roots.dev_dri.join(node).to_string_lossy().into_owned());
        }
        return Ok(format!("/dev/{devname}"));
    }
    // Same naming as libdrm's drmGetMinorName() when sysfs has no DEVNAME.
    let node_type = minor_type(min)?;
    Ok(roots
        .dev_dri
        .join(format!("{}{min}", node_prefix(node_type)))
        .to_string_lossy()
        .into_owned())
}

/// `drmGetDeviceNameFromFd2`: the path of the node an fd refers to
/// ("/dev/dri/card0").
pub fn drm_get_device_name_from_fd2(fd: impl AsFd) -> io::Result<String> {
    let fd = fd.as_fd();
    drm_get_device_name_from_fd2_in(&crate::hook::roots_for(fd), fd)
}

/// `drmGetPrimaryDeviceNameFromFd` on an explicit tree.
pub fn drm_get_primary_device_name_from_fd_in(
    roots: &DrmRoots,
    fd: impl AsFd,
) -> io::Result<String> {
    node_name_from_fd(roots, fd, DRM_NODE_PRIMARY)
}

/// `drmGetPrimaryDeviceNameFromFd`: the primary node of the device an fd
/// refers to.
pub fn drm_get_primary_device_name_from_fd(fd: impl AsFd) -> io::Result<String> {
    let fd = fd.as_fd();
    drm_get_primary_device_name_from_fd_in(&crate::hook::roots_for(fd), fd)
}

/// `drmGetRenderDeviceNameFromFd` on an explicit tree.
pub fn drm_get_render_device_name_from_fd_in(
    roots: &DrmRoots,
    fd: impl AsFd,
) -> io::Result<String> {
    node_name_from_fd(roots, fd, DRM_NODE_RENDER)
}

/// `drmGetRenderDeviceNameFromFd`: the render node of the device an fd refers
/// to, or `ENODEV` when it has none.
pub fn drm_get_render_device_name_from_fd(fd: impl AsFd) -> io::Result<String> {
    let fd = fd.as_fd();
    drm_get_render_device_name_from_fd_in(&crate::hook::roots_for(fd), fd)
}

fn node_name_from_fd(roots: &DrmRoots, fd: impl AsFd, node_type: usize) -> io::Result<String> {
    let device = drm_get_device2_in(roots, fd, 0)?;
    device.nodes[node_type].clone().ok_or_else(enodev)
}

/// `drmGetDevice2` on an explicit tree.
pub fn drm_get_device2_in(roots: &DrmRoots, fd: impl AsFd, flags: u32) -> io::Result<DrmDevice> {
    drm_get_device_from_dev_id_in(roots, rdev_of_fd(fd)?, flags)
}

/// `drmGetDevice2`.
pub fn drm_get_device2(fd: impl AsFd, flags: u32) -> io::Result<DrmDevice> {
    let fd = fd.as_fd();
    drm_get_device2_in(&crate::hook::roots_for(fd), fd, flags)
}

/// `drmGetDevice`.
pub fn drm_get_device(fd: impl AsFd) -> io::Result<DrmDevice> {
    drm_get_device2(fd, 0)
}

/// `drmGetDeviceFromDevId`.
pub fn drm_get_device_from_dev_id(dev_id: u64, flags: u32) -> io::Result<DrmDevice> {
    drm_get_device_from_dev_id_in(&DrmRoots::default(), dev_id, flags)
}

/// `drmGetDeviceFromDevId` on an explicit tree: describes the device that owns
/// the DRM node with this `dev_t`, with all of its nodes.
pub fn drm_get_device_from_dev_id_in(
    roots: &DrmRoots,
    dev_id: u64,
    flags: u32,
) -> io::Result<DrmDevice> {
    let (maj, min) = (major(dev_id), minor(dev_id));
    if !node_is_drm(roots, maj, min) {
        return Err(einval());
    }
    minor_type(min)?;
    let device_dir = roots.char_dir(maj, min).join("device");

    // The nodes of the device are the entries of <device>/drm.
    let mut nodes: [Option<String>; DRM_NODE_MAX] = [None, None, None];
    let mut available_nodes = 0u32;
    for entry in fs::read_dir(device_dir.join("drm"))? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some((node_type, _)) = file_name.to_str().and_then(parse_node_name) else {
            continue;
        };
        // libdrm never reports control nodes.
        if node_type == DRM_NODE_CONTROL {
            continue;
        }
        nodes[node_type] = Some(
            roots
                .dev_dri
                .join(&file_name)
                .to_string_lossy()
                .into_owned(),
        );
        available_nodes |= 1 << node_type;
    }
    if available_nodes == 0 {
        return Err(enodev());
    }

    let subsystem = fs::read_link(device_dir.join("subsystem"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .ok_or_else(enodev)?;
    let uevent = fs::read_to_string(device_dir.join("uevent")).unwrap_or_default();

    let (businfo, deviceinfo) = match subsystem.as_str() {
        "pci" => parse_pci(&device_dir, &uevent, flags)?,
        "usb" => parse_usb(&device_dir)?,
        "platform" => {
            let name = platform_name(&device_dir, &uevent);
            (
                DrmBusInfo::Platform(name),
                DrmDeviceInfo::Platform(read_compatible(&device_dir)),
            )
        }
        "host1x" => {
            let name = platform_name(&device_dir, &uevent);
            (
                DrmBusInfo::Host1x(name),
                DrmDeviceInfo::Host1x(read_compatible(&device_dir)),
            )
        }
        "faux" => {
            let name = device_dir
                .canonicalize()
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default();
            (DrmBusInfo::Faux(name), DrmDeviceInfo::None)
        }
        _ => return Err(enodev()),
    };

    Ok(DrmDevice {
        nodes,
        available_nodes,
        businfo,
        deviceinfo,
    })
}

/// `drmGetDevices2` on an explicit tree: every DRM device found under
/// `roots.dev_dri`, each reported once.
pub fn drm_get_devices2_in(roots: &DrmRoots, flags: u32) -> io::Result<Vec<DrmDevice>> {
    let mut names: Vec<(usize, u32)> = Vec::new();
    for entry in fs::read_dir(&roots.dev_dri)? {
        let entry = entry?;
        if let Some((node_type, min)) = entry.file_name().to_str().and_then(parse_node_name)
            && node_type != DRM_NODE_CONTROL
        {
            names.push((node_type, min));
        }
    }
    // Primary nodes first, then by minor, so the result order is stable.
    names.sort();

    let mut devices: Vec<DrmDevice> = Vec::new();
    for (_, min) in names {
        let Ok(device) = drm_get_device_from_dev_id_in(roots, makedev(DRM_MAJOR, min), flags)
        else {
            continue;
        };
        if !devices.iter().any(|d| drm_devices_equal(d, &device)) {
            devices.push(device);
        }
    }
    Ok(devices)
}

/// `drmGetDevices2`.
pub fn drm_get_devices2(flags: u32) -> io::Result<Vec<DrmDevice>> {
    drm_get_devices2_in(&DrmRoots::default(), flags)
}

/// `drmGetDevices`.
pub fn drm_get_devices() -> io::Result<Vec<DrmDevice>> {
    drm_get_devices2(0)
}

fn uevent_value<'a>(uevent: &'a str, key: &str) -> Option<&'a str> {
    uevent
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
}

/// Parses "0x10de" (sysfs PCI id files) or plain hex.
fn parse_hex(text: &str) -> Option<u32> {
    let text = text.trim();
    let text = text.strip_prefix("0x").unwrap_or(text);
    u32::from_str_radix(text, 16).ok()
}

fn read_hex(dir: &Path, file: &str) -> io::Result<u32> {
    let text = fs::read_to_string(dir.join(file))?;
    parse_hex(&text).ok_or_else(einval)
}

/// Parses "dddd:bb:dd.f" (`PCI_SLOT_NAME`).
fn parse_pci_slot(slot: &str) -> Option<DrmPciBusInfo> {
    let (domain, rest) = slot.split_once(':')?;
    let (bus, rest) = rest.split_once(':')?;
    let (dev, func) = rest.split_once('.')?;
    Some(DrmPciBusInfo {
        domain: u16::from_str_radix(domain, 16).ok()?,
        bus: u8::from_str_radix(bus, 16).ok()?,
        dev: u8::from_str_radix(dev, 16).ok()?,
        func: u8::from_str_radix(func, 16).ok()?,
    })
}

fn parse_pci(
    device_dir: &Path,
    uevent: &str,
    flags: u32,
) -> io::Result<(DrmBusInfo, DrmDeviceInfo)> {
    let slot = uevent_value(uevent, "PCI_SLOT_NAME").ok_or_else(enodev)?;
    let bus = parse_pci_slot(slot).ok_or_else(einval)?;
    let revision_id = if flags & DRM_DEVICE_GET_PCI_REVISION != 0 {
        read_hex(device_dir, "revision").unwrap_or(0xff) as u8
    } else {
        0xff
    };
    let info = DrmPciDeviceInfo {
        vendor_id: read_hex(device_dir, "vendor")? as u16,
        device_id: read_hex(device_dir, "device")? as u16,
        subvendor_id: read_hex(device_dir, "subsystem_vendor")? as u16,
        subdevice_id: read_hex(device_dir, "subsystem_device")? as u16,
        revision_id,
    };
    Ok((DrmBusInfo::Pci(bus), DrmDeviceInfo::Pci(info)))
}

fn parse_usb(device_dir: &Path) -> io::Result<(DrmBusInfo, DrmDeviceInfo)> {
    // The DRM device is a USB interface; the USB device is its parent.
    let usb_dir = device_dir.join("..");
    let decimal = |file: &str| -> io::Result<u32> {
        fs::read_to_string(usb_dir.join(file))?
            .trim()
            .parse()
            .map_err(|_| einval())
    };
    let bus = DrmUsbBusInfo {
        bus: decimal("busnum")? as u8,
        dev: decimal("devnum")? as u8,
    };
    let info = DrmUsbDeviceInfo {
        vendor: read_hex(&usb_dir, "idVendor")? as u16,
        product: read_hex(&usb_dir, "idProduct")? as u16,
    };
    Ok((DrmBusInfo::Usb(bus), DrmDeviceInfo::Usb(info)))
}

fn platform_name(device_dir: &Path, uevent: &str) -> String {
    if let Some(name) = uevent_value(uevent, "OF_FULLNAME") {
        return name.to_string();
    }
    device_dir
        .canonicalize()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// The NUL separated strings of `of_node/compatible`.
fn read_compatible(device_dir: &Path) -> Vec<String> {
    let Ok(bytes) = fs::read(device_dir.join("of_node").join("compatible")) else {
        return Vec::new();
    };
    bytes
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_names_parse() {
        assert_eq!(parse_node_name("card0"), Some((DRM_NODE_PRIMARY, 0)));
        assert_eq!(parse_node_name("card12"), Some((DRM_NODE_PRIMARY, 12)));
        assert_eq!(parse_node_name("renderD128"), Some((DRM_NODE_RENDER, 128)));
        assert_eq!(parse_node_name("controlD64"), Some((DRM_NODE_CONTROL, 64)));
        assert_eq!(parse_node_name("card"), None);
        assert_eq!(parse_node_name("version"), None);
        assert_eq!(parse_node_name("card0-DP-1"), None);
    }

    #[test]
    fn minor_types() {
        assert_eq!(minor_type(0).unwrap(), DRM_NODE_PRIMARY);
        assert_eq!(minor_type(63).unwrap(), DRM_NODE_PRIMARY);
        assert_eq!(minor_type(64).unwrap(), DRM_NODE_CONTROL);
        assert_eq!(minor_type(128).unwrap(), DRM_NODE_RENDER);
        assert_eq!(minor_type(191).unwrap(), DRM_NODE_RENDER);
        assert!(minor_type(192).is_err());
    }

    #[test]
    fn pci_slot_and_hex_parse() {
        assert_eq!(
            parse_pci_slot("0000:03:00.0"),
            Some(DrmPciBusInfo {
                domain: 0,
                bus: 3,
                dev: 0,
                func: 0
            })
        );
        assert_eq!(
            parse_pci_slot("0001:af:1f.7"),
            Some(DrmPciBusInfo {
                domain: 1,
                bus: 0xaf,
                dev: 0x1f,
                func: 7
            })
        );
        assert_eq!(parse_pci_slot("nonsense"), None);
        assert_eq!(parse_hex("0x10de\n"), Some(0x10de));
        assert_eq!(parse_hex("1002"), Some(0x1002));
        assert_eq!(parse_hex("zz"), None);
    }

    #[test]
    fn uevent_values() {
        let text = "MAJOR=226\nDEVNAME=dri/card0\nDEVTYPE=drm_minor\n";
        assert_eq!(uevent_value(text, "DEVNAME"), Some("dri/card0"));
        assert_eq!(uevent_value(text, "DEV"), None);
    }

    #[test]
    fn device_name_and_node_type_from_a_non_device_fd_fail() {
        // A regular file is not a character device.
        let file = std::fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
        // A tree that does not exist: nothing may be read from the host.
        let roots = DrmRoots {
            sysfs: PathBuf::from("nonexistent-sysfs"),
            dev_dri: PathBuf::from("nonexistent-dri"),
        };
        assert!(drm_get_node_type_from_fd_in(&roots, &file).is_err());
        assert!(drm_get_device_name_from_fd2_in(&roots, &file).is_err());
        assert!(drm_get_render_device_name_from_fd_in(&roots, &file).is_err());
    }
}
