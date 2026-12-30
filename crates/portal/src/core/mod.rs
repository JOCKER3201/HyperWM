// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// dbus_bridge is the way D-Bus calls reach the portal's thread, and
// portal_config reads the portal's settings (the portal section of
// hyperde.lua).

pub mod dbus_bridge;
pub mod portal_config;
pub mod portal_manager;
