// HyperWM (vulkan-core).

//! DRM nodes (`dev_t`) as used for physical device selection
//! (`VK_EXT_physical_device_drm`).

use std::fmt;
use std::io;
use std::os::fd::BorrowedFd;
use std::path::Path;

use hyperwm_drm::DRM_MAJOR;

/// A DRM device node, identified by its `dev_t` (major 226).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DrmNode {
    dev: u64,
}

/// The first minor number of render nodes (`DRM_MINOR_RENDER * 64`).
const RENDER_MINOR_FIRST: u32 = 128;
/// The last minor number of render nodes.
const RENDER_MINOR_LAST: u32 = 191;

impl DrmNode {
    /// The node with this `dev_t`.
    pub fn from_dev_t(dev: u64) -> DrmNode {
        DrmNode { dev }
    }

    /// The node with this major and minor number (`makedev`).
    pub fn from_major_minor(major: u32, minor: u32) -> DrmNode {
        DrmNode {
            dev: rustix::fs::makedev(major, minor),
        }
    }

    /// The node an open DRM fd refers to (also the fd of an in-process mock
    /// device, through [`hyperwm_drm::drm_fd_rdev`]).
    pub fn from_fd(fd: BorrowedFd<'_>) -> io::Result<DrmNode> {
        let dev = hyperwm_drm::drm_fd_rdev(fd)?;
        let node = DrmNode { dev };
        if node.major() != DRM_MAJOR {
            return Err(io::Error::from_raw_os_error(
                rustix::io::Errno::NODEV.raw_os_error(),
            ));
        }
        Ok(node)
    }

    /// The node with the `dev_t` in `bytes`, in the machine's byte order, as
    /// `zwp_linux_dmabuf_feedback_v1`'s `main_device` and
    /// `tranche_target_device` events carry it; `None` unless `bytes` holds
    /// exactly one 64-bit `dev_t` (its size on every Linux target).
    pub fn from_dev_t_bytes(bytes: &[u8]) -> Option<DrmNode> {
        let bytes: [u8; 8] = bytes.try_into().ok()?;
        Some(DrmNode::from_dev_t(u64::from_ne_bytes(bytes)))
    }

    /// The node of a device file (`/dev/dri/renderD128`, `/dev/dri/card0`):
    /// its `st_rdev`. Fails with `ENODEV` for a file that is no DRM
    /// character device.
    pub fn from_path(path: &Path) -> io::Result<DrmNode> {
        let stat = rustix::fs::stat(path)?;
        let node = DrmNode {
            dev: stat.st_rdev as u64,
        };
        let is_char_device = rustix::fs::FileType::from_raw_mode(stat.st_mode)
            == rustix::fs::FileType::CharacterDevice;
        if !is_char_device || node.major() != DRM_MAJOR {
            return Err(io::Error::from_raw_os_error(
                rustix::io::Errno::NODEV.raw_os_error(),
            ));
        }
        Ok(node)
    }

    /// The node's `dev_t`.
    pub fn dev_t(self) -> u64 {
        self.dev
    }

    /// The major number.
    pub fn major(self) -> u32 {
        rustix::fs::major(self.dev)
    }

    /// The minor number.
    pub fn minor(self) -> u32 {
        rustix::fs::minor(self.dev)
    }

    /// Whether this is a render node (minor 128 to 191).
    pub fn is_render(self) -> bool {
        (RENDER_MINOR_FIRST..=RENDER_MINOR_LAST).contains(&self.minor())
    }

    /// The node as `VkPhysicalDeviceDrmPropertiesEXT` reports it (signed
    /// major and minor), or `None` for values that cannot be a `dev_t`.
    pub fn from_vk(major: i64, minor: i64) -> Option<DrmNode> {
        let major = u32::try_from(major).ok()?;
        let minor = u32::try_from(minor).ok()?;
        Some(DrmNode::from_major_minor(major, minor))
    }
}

impl fmt::Display for DrmNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.major(), self.minor())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn major_and_minor_round_trip() {
        // The Linux dev_t encoding (glibc's and musl's makedev): major
        // bits 8..20 and 32..44, minor bits 0..8 and 20..32.
        let node = DrmNode::from_major_minor(226, 128);
        assert_eq!(node.dev_t(), (226 << 8) | 128);
        assert_eq!((node.major(), node.minor()), (226, 128));
        assert_eq!(DrmNode::from_dev_t(node.dev_t()), node);
        let wide = DrmNode::from_major_minor(226, 0x12345);
        assert_eq!((wide.major(), wide.minor()), (226, 0x12345));
        assert_eq!(node.to_string(), "226:128");
    }

    #[test]
    fn render_nodes_are_minors_128_to_191() {
        assert!(!DrmNode::from_major_minor(226, 0).is_render());
        assert!(!DrmNode::from_major_minor(226, 64).is_render());
        assert!(!DrmNode::from_major_minor(226, 127).is_render());
        assert!(DrmNode::from_major_minor(226, 128).is_render());
        assert!(DrmNode::from_major_minor(226, 191).is_render());
        assert!(!DrmNode::from_major_minor(226, 192).is_render());
    }

    #[test]
    fn dev_t_bytes_of_dmabuf_feedback() {
        let node = DrmNode::from_major_minor(226, 128);
        assert_eq!(
            DrmNode::from_dev_t_bytes(&node.dev_t().to_ne_bytes()),
            Some(node)
        );
        assert_eq!(DrmNode::from_dev_t_bytes(&[0; 4]), None, "a 32-bit dev_t");
        assert_eq!(DrmNode::from_dev_t_bytes(&[0; 9]), None);
        assert_eq!(DrmNode::from_dev_t_bytes(&[]), None);
    }

    #[test]
    fn paths_that_are_no_drm_devices() {
        let errno = |path: &str| {
            DrmNode::from_path(Path::new(path))
                .expect_err(path)
                .raw_os_error()
        };
        let nodev = Some(rustix::io::Errno::NODEV.raw_os_error());
        // A character device of another major (mem, 1:3), a directory.
        assert_eq!(errno("/dev/null"), nodev);
        assert_eq!(errno("/"), nodev);
        assert_eq!(
            errno("/nonexistent-hyperwm-test-path"),
            Some(rustix::io::Errno::NOENT.raw_os_error())
        );
    }

    #[test]
    fn vulkan_values() {
        assert_eq!(
            DrmNode::from_vk(226, 1),
            Some(DrmNode::from_major_minor(226, 1))
        );
        assert_eq!(DrmNode::from_vk(-1, 0), None);
        assert_eq!(DrmNode::from_vk(226, i64::from(u32::MAX) + 1), None);
    }
}
