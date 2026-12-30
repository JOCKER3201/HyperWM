// Ported from libei 1.6.0 (MIT):
//   src/libeis-region.c
//   src/libeis-region.h
// See LICENSES/libei-MIT.txt.

use crate::libeis_device::{Device, DeviceState, DeviceType};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub(crate) struct RegionInner {
    /// The device the region is being built for; released by [`Region::add`].
    device: RefCell<Option<Device>>,
    x: Cell<u32>,
    y: Cell<u32>,
    width: Cell<u32>,
    height: Cell<u32>,
    physical_scale: Cell<f64>,
    mapping_id: RefCell<Option<String>>,
    added_to_device: Cell<bool>,
}

/// A region of a virtual device in logical pixels (`struct eis_region`).
#[derive(Clone)]
pub struct Region(pub(crate) Rc<RegionInner>);

impl PartialEq for Region {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Device {
    /// `eis_device_new_region()`: `None` on a physical device, which has no regions.
    pub fn new_region(&self) -> Option<Region> {
        match self.device_type() {
            DeviceType::Virtual => {}
            DeviceType::Physical => {
                log_bug_client!(self, "Regions on physical devices are not supported");
                return None;
            }
        }
        Some(Region(Rc::new(RegionInner {
            device: RefCell::new(Some(self.clone())),
            x: Cell::new(0),
            y: Cell::new(0),
            width: Cell::new(0),
            height: Cell::new(0),
            physical_scale: Cell::new(1.0),
            mapping_id: RefCell::new(None),
            added_to_device: Cell::new(false),
        })))
    }
}

impl Region {
    /// `eis_region_get_x()`
    pub fn x(&self) -> u32 {
        self.0.x.get()
    }

    /// `eis_region_get_y()`
    pub fn y(&self) -> u32 {
        self.0.y.get()
    }

    /// `eis_region_get_width()`
    pub fn width(&self) -> u32 {
        self.0.width.get()
    }

    /// `eis_region_get_height()`
    pub fn height(&self) -> u32 {
        self.0.height.get()
    }

    /// `eis_region_get_physical_scale()`
    pub fn physical_scale(&self) -> f64 {
        self.0.physical_scale.get()
    }

    /// `eis_region_get_mapping_id()`
    pub fn mapping_id(&self) -> Option<String> {
        self.0.mapping_id.borrow().clone()
    }

    pub(crate) fn clear_mapping_id(&self) {
        *self.0.mapping_id.borrow_mut() = None;
    }

    /// `eis_region_set_offset()`
    pub fn set_offset(&self, x: u32, y: u32) {
        if self.0.added_to_device.get() {
            return;
        }
        self.0.x.set(x);
        self.0.y.set(y);
    }

    /// `eis_region_set_size()`
    pub fn set_size(&self, w: u32, h: u32) {
        if self.0.added_to_device.get() {
            return;
        }
        self.0.width.set(w);
        self.0.height.set(h);
    }

    /// `eis_region_set_physical_scale()`
    pub fn set_physical_scale(&self, scale: f64) {
        if self.0.added_to_device.get() {
            return;
        }
        if scale > 0.0 {
            self.0.physical_scale.set(scale);
        }
    }

    /// `eis_region_set_mapping_id()`
    pub fn set_mapping_id(&self, mapping_id: &str) {
        if self.0.added_to_device.get() {
            return;
        }
        *self.0.mapping_id.borrow_mut() = Some(mapping_id.to_owned());
    }

    /// `eis_region_add()`: attaches the region to its device, before the device is added.
    pub fn add(&self) {
        let Some(device) = self.0.device.borrow().clone() else {
            return;
        };
        if device.state() != DeviceState::New {
            log_bug_client!(device, "add: device already (dis)connected");
            return;
        }
        if self.0.added_to_device.get() {
            return;
        }
        self.0.added_to_device.set(true);
        device.0.regions.borrow_mut().push(self.clone());
        // The device now owns the region and the region no longer needs the device.
        *self.0.device.borrow_mut() = None;
    }

    /// `eis_region_contains()`
    pub fn contains(&self, x: f64, y: f64) -> bool {
        let (rx, ry) = (self.0.x.get() as f64, self.0.y.get() as f64);
        let (rw, rh) = (self.0.width.get() as f64, self.0.height.get() as f64);
        x >= rx && x < rx + rw && y >= ry && y < ry + rh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bare_region() -> Region {
        Region(Rc::new(RegionInner {
            device: RefCell::new(None),
            x: Cell::new(0),
            y: Cell::new(0),
            width: Cell::new(0),
            height: Cell::new(0),
            physical_scale: Cell::new(1.0),
            mapping_id: RefCell::new(None),
            added_to_device: Cell::new(false),
        }))
    }

    #[test]
    fn region_setters() {
        let r = bare_region();
        r.set_size(1, 2);
        r.set_offset(3, 4);
        r.set_physical_scale(5.6);
        assert_eq!(r.width(), 1);
        assert_eq!(r.height(), 2);
        assert_eq!(r.x(), 3);
        assert_eq!(r.y(), 4);
        assert_eq!(r.physical_scale(), 5.6);
    }

    #[test]
    fn region_contains() {
        let r = bare_region();
        r.set_size(100, 200);
        r.set_offset(300, 400);
        assert!(r.contains(300.0, 400.0));
        assert!(r.contains(399.9, 599.9));
        assert!(!r.contains(299.9, 400.0));
        assert!(!r.contains(300.0, 399.9));
        assert!(!r.contains(400.1, 400.0));
        assert!(!r.contains(400.0, 399.9));
        assert!(!r.contains(299.9, 599.9));
        assert!(!r.contains(300.0, 600.1));
        assert!(!r.contains(400.0, 599.9));
        assert!(!r.contains(399.0, 600.0));
    }

    #[test]
    fn region_ignores_scale_zero() {
        let r = bare_region();
        r.set_physical_scale(0.0);
        assert_eq!(r.physical_scale(), 1.0);
    }
}
