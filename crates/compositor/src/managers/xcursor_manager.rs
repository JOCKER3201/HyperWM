// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// A small Xcursor implementation: the theme search, the loading of the theme's cursors and the standard shape names.
//
// libXcursor is replaced by hyperwm-xcursor's Xcursor reader (`xcursor::library_path`, `xcursor::file_load_images` on the file's bytes and `xcursor::shape_load_images` on the process's theme search).
// `load_all_from_dir` retries a file at size 24 on the same bytes; a directory's entries are read in name order (the order of a directory listing is unspecified).
// `sync_gsettings` uses hypertk-dconf in place of GIO (LGPL): the schema `org.gnome.desktop.interface` is looked up in the GSettings schema directories and the differing keys are written at the schema's path by a small dconf client of its own (the configuration itself is in Lua files, not in dconf); without a dconf writer nothing is written (GIO's memory backend keeps nothing either).
// The members are `Cell`/`Mut` (the manager is reached through `&self`); `XCursors` is never written after it is shared, so its fields are plain.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::Path;

use hyperwm_config::shared::types::Integer;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};
use hyperwm_xcursor::{self as xcursor, ThemeSearch, XcursorImages};

use crate::config::config_value::ConfigValue;
use crate::helpers::cursor_shapes::CURSOR_SHAPE_NAMES;
use crate::log;

/// The built-in 32x32 `left_ptr`.
#[rustfmt::skip]
static BUILTIN_XCURSOR_PIXELS: [u32; 1024] = [
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x1b001816, 0x01000101, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x8e008173, 0x5f00564d, 0x16001412, 0x09000807,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x2b002624, 0x05000404, 0x00000000, 0x35002f2b, 0xd400bead, 0xc300b09e, 0x90008275,
    0x44003e37, 0x04000403, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x67005a56, 0x6f00615c, 0x00000000, 0x00000000, 0x8b007c72, 0xf200d7c6, 0xfa00e0cc,
    0xe800d0bd, 0xa0009181, 0x44003e37, 0x1a001815, 0x06000505, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x8d007976, 0xd600b8b3, 0x2500201f, 0x00000000, 0x17001413, 0xbd00a79c, 0xf600dacb,
    0xff00e3d1, 0xfc00e1ce, 0xe800d0bc, 0xbf00ac9b, 0x95008778, 0x51004a41, 0x0f000e0c, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x92007b7b, 0xf500d0cf, 0x9e008685, 0x00000000, 0x00000000, 0x23001f1d, 0x64005853,
    0x9b008980, 0xd900bfb3, 0xfb00dfce, 0xff00e4d0, 0xfb00e1cd, 0xec00d5c0, 0xa7009788, 0x47004139,
    0x1e001b18, 0x05000504, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0xa200878a, 0xff00d6d9, 0xd600b4b5, 0x0e000c0c, 0x00000000, 0x00000000, 0x02000202,
    0x0c000b0a, 0x30002a28, 0x8e007d75, 0xd600bdb0, 0xef00d4c4, 0xfb00e0ce, 0xff00e4d0, 0xe600cfbb,
    0xb800a695, 0x5f00564d, 0x06000505, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x02000202, 0xc600a3aa, 0xff00d3da, 0xea00c3c8, 0x08000707, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x01000101, 0x2a002523, 0x61005550, 0x9500837b, 0xd800bfb1, 0xfd00e1cf,
    0xff00e5d0, 0xf500dcc7, 0x7c007065, 0x2a002622, 0x01000101, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x06000505, 0xd600aeb9, 0xff00d0dc, 0xcc00a7af, 0x04000303, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x01000101, 0x01000101, 0x2c002724, 0xa1008e85,
    0xe600ccbd, 0xf800ddcb, 0xef00d6c3, 0xc300af9f, 0x2c002824, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x09000708, 0xd800adbc, 0xff00cdde, 0xb90095a0, 0x02000202, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x10000e0d,
    0x4b00423e, 0xa4009088, 0xfd00dfd0, 0xff00e3d1, 0xae009c8f, 0x42003b36, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x14001012, 0xf400c0d6, 0xff00cadf, 0xb2008e9c, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x02000202, 0x1200100f, 0xa2008e86, 0xec00cfc3, 0xfc00ded0, 0xc300ada0, 0x15001311, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x2e002429, 0xfd00c4e0, 0xff00c7e2, 0x8f00707e, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x1e001a19, 0x75006662, 0xfb00dbd1, 0xf700d9cc, 0x9600847c, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x3e002f37, 0xfc00c1e1, 0xff00c5e3, 0x60004b55, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x15001212, 0xa6008f8b, 0xff00ddd5, 0xf800d8ce, 0x36002f2d,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x51003d49, 0xfe00bfe5, 0xfe00c1e4, 0x4c003a44, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x01000101, 0x1d001918, 0xf400d1cd, 0xfe00dad5, 0xb3009a96,
    0x03000303, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x66004b5d, 0xff00bee7, 0xfd00bee5, 0x4500343f, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x02000202, 0x82006e6e, 0xff00d8d7, 0xd800b9b6,
    0x33002c2b, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x70005267, 0xff00bbe9, 0xfa00b8e3, 0x29001e25, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x3f003536, 0xea00c3c7, 0xf800d1d3,
    0x4a003e3f, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x5f004458, 0xff00b8eb, 0xf400b1e0, 0x29001e26, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x1b001617, 0xe100bac0, 0xff00d4da,
    0x82006c6f, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x5a004054, 0xfe00b4eb, 0xfb00b3e8, 0x3b002a36, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x0a000809, 0xc900a4ad, 0xff00d1dc,
    0x88007075, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x44002f3f, 0xf300aae3, 0xfc00b1ea, 0x48003343, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x05000404, 0xdf00b3c2, 0xff00cedd,
    0x8f00747c, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x25001a23, 0xf200a6e4, 0xff00b1ef, 0x84005c7c, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x09000708, 0xe400b5c8, 0xff00cbdf,
    0x78006068, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x12000c11, 0xc00082b6, 0xff00aef1, 0xaa0075a0, 0x11000c10, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x1e00171b, 0xf700c1db, 0xff00c8e1,
    0x4b003b42, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x05000305, 0x8d005f86, 0xfc00aaef, 0xed00a0e1, 0x26001a24, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x6f005463, 0xff00c4e3, 0xf500beda,
    0x0c00090b, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x3e00293b, 0xed009de2, 0xff00aaf3, 0x8b005d84, 0x04000304, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x07000506, 0xeb00b1d4, 0xff00c1e6, 0xba008ea7,
    0x02000202, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0xb20075ab, 0xff00a7f4, 0xf300a1e9, 0x35002333, 0x06000406, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x8900647d, 0xff00bde8, 0xfb00bce2, 0x26001d22,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x2b001c29, 0xf1009ce8, 0xfe00a5f4, 0xc60082be, 0x3b002738, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x01000101, 0x54003c4d, 0xfd00b8e8, 0xff00baea, 0x96006f89, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x78004d74, 0xe20091da, 0xff00a5f6, 0xb60077af, 0x42002b3f,
    0x0c00080c, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x9400688a, 0xff00b5ed, 0xff00b6ec, 0xcc0093bc, 0x02000102, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x04000304, 0x8100527d, 0xeb0096e4, 0xf900a0f1, 0xdc008dd4,
    0x9b006595, 0x32002130, 0x0a00070a, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x2100161f,
    0x5300394e, 0xe2009cd4, 0xff00b1ef, 0xff00b2ee, 0xc8008cba, 0x17001015, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x19001018, 0x5e003b5b, 0xcb0081c5, 0xff00a2f8,
    0xfc00a1f4, 0xde0090d6, 0xa9006da3, 0x8300567e, 0x6f00496a, 0x76004e71, 0xbb007db2, 0xeb009edf,
    0xfb00a9ee, 0xff00adf1, 0xfd00adee, 0x9e006d95, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x04000304, 0x34002133, 0xa60069a1,
    0xd70089d1, 0xf2009bea, 0xff00a3f7, 0xfb00a1f2, 0xfb00a2f2, 0xff00a6f5, 0xff00a8f4, 0xfd00a7f2,
    0xed009ee2, 0xcf008bc5, 0x14000e13, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x11000b11,
    0x35002134, 0x5b003959, 0x8b005887, 0xb30072ae, 0xc90080c3, 0xd10086ca, 0xa6006ba0, 0x65004261,
    0x3c002839, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x01000101, 0x06000406, 0x0d00080d, 0x0f000a0f, 0x0a00060a, 0x01000101, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
    0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000, 0x00000000,
];

/// The x cursor image.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct XCursorImage {
    pub size: Vector2D,
    pub hotspot: Vector2D,
    /// XPixel is a u32
    pub pixels: Vec<u32>,
    /// animation delay to next frame (ms)
    pub delay: u32,
}

/// The x cursors.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct XCursors {
    pub images: Vec<XCursorImage>,
    pub shape: String,
}

impl Object for XCursors {}
hyperwm_utils::impl_castable!(XCursors);

/// The x cursor manager.
pub struct XCursorManager {
    last_load_size: Cell<i32>,
    last_load_scale: Cell<f32>,
    theme_name: Mut<String>,
    default_cursor: Mut<Sp<XCursors>>,
    builtin_cursor: Mut<Sp<XCursors>>,
    cursors: Mut<Vec<Sp<XCursors>>>,
}

impl Object for XCursorManager {}
hyperwm_utils::impl_castable!(XCursorManager);

impl Default for XCursorManager {
    fn default() -> Self {
        XCursorManager::new()
    }
}

/// `~` at the start of a path is `$HOME`.
fn expand_tilde(path: &str) -> String {
    if let Some(rest) = path.strip_prefix('~') {
        if let Ok(home) = std::env::var("HOME") {
            return format!("{home}{rest}");
        }
    }
    path.to_string()
}

/// Trims " \t\n\r" from both ends.
fn trim_ws(s: &str) -> &str {
    s.trim_matches(|c| c == ' ' || c == '\t' || c == '\n' || c == '\r')
}

/// The themes of an `index.theme`'s
/// `Inherits=` lines.
fn get_inherit_themes(index_theme: &Path) -> Vec<String> {
    let mut themes = Vec::new();

    log!(
        Debug,
        "XCursor parsing index.theme {}",
        index_theme.display()
    );

    let Ok(bytes) = std::fs::read(index_theme) else {
        return themes;
    };
    let text = String::from_utf8_lossy(&bytes);

    for line in text.split('\n') {
        if line.is_empty() {
            continue;
        }

        // Trim leading and trailing whitespace
        let line = trim_ws(line);

        // an occurrence of `Inherits` starting at index 8 or before.
        let found = line.match_indices("Inherits").any(|(i, _)| i <= 8);
        if found {
            // Check if line starts with "Inherits"
            let inherit_themes = line.get(8..).unwrap_or(""); // Extract the part after "Inherits"
            if inherit_themes.is_empty() {
                continue;
            }

            // Remove leading whitespace from the inherited themes and =
            let inherit_themes = inherit_themes.trim_start_matches([' ', '\t', '\n', '\r']);

            if inherit_themes.is_empty() {
                continue;
            }

            let Some(inherit_themes) = inherit_themes.strip_prefix('=') else {
                continue; // not correct formatted index.theme
            };

            let inherit_themes = inherit_themes.trim_start_matches([' ', '\t', '\n', '\r']);

            for inherit_theme in inherit_themes.split(',') {
                if inherit_theme.is_empty() {
                    continue;
                }

                // Trim leading and trailing whitespace from each theme
                themes.push(trim_ws(inherit_theme).to_string());
            }
        }
    }

    themes
}

pub fn get_legacy_shape_name(shape: &str) -> String {
    match shape {
        "invalid" => String::new(),
        "default" => "left_ptr".into(),
        "context-menu" => "left_ptr".into(),
        "help" => "left_ptr".into(),
        "pointer" => "hand2".into(),
        "progress" => "watch".into(),
        "wait" => "watch".into(),
        "cell" => "plus".into(),
        "crosshair" => "cross".into(),
        "text" => "xterm".into(),
        "vertical-text" => "xterm".into(),
        "alias" => "dnd-link".into(),
        "copy" => "dnd-copy".into(),
        "move" => "dnd-move".into(),
        "no-drop" => "dnd-none".into(),
        "not-allowed" => "crossed_circle".into(),
        "grab" => "hand1".into(),
        "grabbing" => "hand1".into(),
        "e-resize" => "right_side".into(),
        "n-resize" => "top_side".into(),
        "ne-resize" => "top_right_corner".into(),
        "nw-resize" => "top_left_corner".into(),
        "s-resize" => "bottom_side".into(),
        "se-resize" => "bottom_right_corner".into(),
        "sw-resize" => "bottom_left_corner".into(),
        "w-resize" => "left_side".into(),
        "ew-resize" => "sb_h_double_arrow".into(),
        "ns-resize" => "sb_v_double_arrow".into(),
        "nesw-resize" => "fd_double_arrow".into(),
        "nwse-resize" => "bd_double_arrow".into(),
        "col-resize" => "sb_h_double_arrow".into(),
        "row-resize" => "sb_v_double_arrow".into(),
        "all-scroll" => "fleur".into(),
        "zoom-in" => "left_ptr".into(),
        "zoom-out" => "left_ptr".into(),
        "dnd-ask" => "dnd-copy".into(),
        "all-resize" => "fleur".into(),
        _ => String::new(),
    }
}

/// The standard cursor names: taken from
/// https://gitlab.freedesktop.org/xorg/lib/libxcursor/-/blob/master/src/library.c
const XCURSOR_STANDARD_NAMES: [&str; 77] = [
    "X_cursor",
    "arrow",
    "based_arrow_down",
    "based_arrow_up",
    "boat",
    "bogosity",
    "bottom_left_corner",
    "bottom_right_corner",
    "bottom_side",
    "bottom_tee",
    "box_spiral",
    "center_ptr",
    "circle",
    "clock",
    "coffee_mug",
    "cross",
    "cross_reverse",
    "crosshair",
    "diamond_cross",
    "dot",
    "dotbox",
    "double_arrow",
    "draft_large",
    "draft_small",
    "draped_box",
    "exchange",
    "fleur",
    "gobbler",
    "gumby",
    "hand1",
    "hand2",
    "heart",
    "icon",
    "iron_cross",
    "left_ptr",
    "left_side",
    "left_tee",
    "leftbutton",
    "ll_angle",
    "lr_angle",
    "man",
    "middlebutton",
    "mouse",
    "pencil",
    "pirate",
    "plus",
    "question_arrow",
    "right_ptr",
    "right_side",
    "right_tee",
    "rightbutton",
    "rtl_logo",
    "sailboat",
    "sb_down_arrow",
    "sb_h_double_arrow",
    "sb_left_arrow",
    "sb_right_arrow",
    "sb_up_arrow",
    "sb_v_double_arrow",
    "shuttle",
    "sizing",
    "spider",
    "spraycan",
    "star",
    "target",
    "tcross",
    "top_left_arrow",
    "top_left_corner",
    "top_right_corner",
    "top_side",
    "top_tee",
    "trek",
    "ul_angle",
    "umbrella",
    "ur_angle",
    "watch",
    "xterm",
];

/// The GSettings schema of the cursor keys.
pub const GNOME_INTERFACE_SCHEMA: &str = "org.gnome.desktop.interface";

thread_local! {
    /// The dconf client options of the cursor sync (`None`: the environment's databases and session bus).
    static GSETTINGS_OPTIONS: std::cell::RefCell<Option<hypertk_dconf::ClientOptions>> =
        const { std::cell::RefCell::new(None) };
}

/// Points the cursor sync's dconf client at other databases and another bus on this thread (tests: a private dconf
/// environment); `None` returns to the environment's.
pub fn set_gsettings_options(options: Option<hypertk_dconf::ClientOptions>) {
    GSETTINGS_OPTIONS.with(|slot| *slot.borrow_mut() = options);
}

/// The options of the cursor sync's dconf client.
fn gsettings_options() -> hypertk_dconf::ClientOptions {
    GSETTINGS_OPTIONS.with(|slot| slot.borrow().clone().unwrap_or_default())
}

/// The databases the options name, read without a bus connection; `None` when they cannot be opened.
fn gsettings_engine(options: &hypertk_dconf::ClientOptions) -> Option<hypertk_dconf::Engine> {
    let paths = match &options.paths {
        Some(paths) => paths.clone(),
        None => hypertk_dconf::DconfPaths::from_env().ok()?,
    };
    let profile = match &options.profile {
        Some(profile) => profile.clone(),
        None => hypertk_dconf::Profile::load(&paths, std::env::var_os("DCONF_PROFILE").as_deref())
            .ok()?,
    };
    hypertk_dconf::Engine::new(profile, paths).ok()
}

/// Writes `values` (key name, value) to [`GNOME_INTERFACE_SCHEMA`] in dconf, standalone: the schema is looked up in
/// the GSettings schema directories (a key it lacks is skipped with a warning), the keys whose value in the databases
/// already equals the new one are left alone (read without a bus connection), and the rest is written in one change
/// set by a dconf client created for the write and waited for. Nothing differs: no client and no bus connection.
/// Without a dconf writer nothing is written (logged).
pub fn write_gnome_interface(values: &[(&str, hypertk_dconf::Variant)]) {
    write_gnome_interface_with(
        &hypertk_dconf::SchemaSource::from_env(),
        gsettings_options(),
        values,
    );
}

/// [`write_gnome_interface`] with the schema looked up in `schemas` and the databases and bus of `options` (tests:
/// a fixture schema and a private dconf environment).
pub fn write_gnome_interface_with(
    schemas: &hypertk_dconf::SchemaSource,
    options: hypertk_dconf::ClientOptions,
    values: &[(&str, hypertk_dconf::Variant)],
) {
    let Some(schema) = schemas.lookup(GNOME_INTERFACE_SCHEMA) else {
        log!(
            Warn,
            "GSettings schema {} doesn't exist",
            GNOME_INTERFACE_SCHEMA
        );
        return;
    };
    let Some(path) = schema.path.clone() else {
        log!(
            Warn,
            "GSettings schema {} has no path",
            GNOME_INTERFACE_SCHEMA
        );
        return;
    };
    let current = gsettings_engine(&options);
    let mut changeset = hypertk_dconf::Changeset::new();
    for (name, value) in values {
        if schema.key(name).is_none() {
            log!(
                Warn,
                "GSettings parameter doesn't exist {} in {}",
                name,
                GNOME_INTERFACE_SCHEMA
            );
            continue;
        }
        let key = format!("{path}{name}");
        if current
            .as_ref()
            .and_then(|engine| engine.read(&key))
            .as_ref()
            == Some(value)
        {
            continue;
        }
        changeset.set(&key, value.clone());
    }
    if changeset.is_empty() {
        return;
    }
    let client = match hypertk_dconf::Client::new(options) {
        Ok(client) => client,
        Err(e) => {
            log!(
                Warn,
                "GSettings failed to allocate new settings with category {}: {}",
                GNOME_INTERFACE_SCHEMA,
                e
            );
            return;
        }
    };
    if let Err(e) = client.change(changeset) {
        log!(
            Warn,
            "GSettings failed to write {}: {}",
            GNOME_INTERFACE_SCHEMA,
            e
        );
        return;
    }
    if let Err(e) = client.sync() {
        log!(
            Warn,
            "GSettings failed to sync {}: {}",
            GNOME_INTERFACE_SCHEMA,
            e
        );
        return;
    }
    // The writer's answer: a refused write is reported, not lost.
    client.dispatch();
    if let Some(e) = client.take_error() {
        log!(
            Warn,
            "GSettings failed to write {}: {}",
            GNOME_INTERFACE_SCHEMA,
            e
        );
    }
}

impl XCursorManager {
    pub fn new() -> XCursorManager {
        let builtin_cursor = XCursors {
            images: vec![XCursorImage {
                size: Vector2D::new(32.0, 32.0),
                hotspot: Vector2D::new(3.0, 2.0),
                pixels: BUILTIN_XCURSOR_PIXELS.to_vec(),
                delay: 0,
            }],
            shape: "left_ptr".to_string(),
        };
        let builtin_cursor = make_shared(builtin_cursor);

        XCursorManager {
            last_load_size: Cell::new(0),
            last_load_scale: Cell::new(0.0),
            theme_name: Mut::new(String::new()),
            default_cursor: Mut::new(builtin_cursor.clone()),
            builtin_cursor: Mut::new(builtin_cursor),
            cursors: Mut::new(Vec::new()),
        }
    }

    pub fn load_theme(&self, name: &str, size: i32, scale: f32) {
        if f64::from(self.last_load_size.get()) == f64::from(size) * f64::from(scale.ceil())
            && *self.theme_name.borrow() == name
            && self.last_load_scale.get() == scale
        {
            return;
        }

        self.last_load_size
            .set((f64::from(size) * f64::from(scale.ceil())) as i32);
        self.last_load_scale.set(scale);
        self.theme_name.set(if name.is_empty() {
            "default".to_string()
        } else {
            name.to_string()
        });
        self.default_cursor.reset();
        self.cursors.clear();

        let paths = self.theme_paths(&self.theme_name.get());
        if paths.is_empty() {
            log!(
                Err,
                "XCursor librarypath is empty loading standard XCursors"
            );
            self.cursors
                .set(self.load_standard_cursors(&self.theme_name.get(), self.last_load_size.get()));
        } else {
            for p in &paths {
                let dir_cursors = self.load_all_from_dir(p, self.last_load_size.get());
                for c in dir_cursors {
                    if !self.cursors.any(|dp| dp.shape == c.shape) {
                        self.cursors.push(c);
                    }
                }
            }
        }

        if self.cursors.is_empty() {
            log!(
                Err,
                "XCursor failed finding any shapes in theme \"{}\".",
                self.theme_name.get()
            );
            self.default_cursor.set(self.builtin_cursor.get());
            return;
        }

        for shape in CURSOR_SHAPE_NAMES {
            let legacy_name = get_legacy_shape_name(shape);
            if legacy_name.is_empty() {
                continue;
            }

            let it = self.cursors.find(|c| c.shape == legacy_name);

            let Some(it) = it else {
                log!(
                    Debug,
                    "XCursor failed to find a legacy shape with name {}, skipping",
                    legacy_name
                );
                continue;
            };

            if self.cursors.any(|dp| dp.shape == shape) {
                log!(
                    Debug,
                    "XCursor already has a shape {} loaded, skipping",
                    shape
                );
                continue;
            }

            let cursor = XCursors {
                images: it.images.clone(),
                shape: shape.to_string(),
            };

            self.cursors.push(make_shared(cursor));
        }

        self.sync_gsettings();
    }

    pub fn get_shape(&self, shape: &str, size: i32, scale: f32) -> Sp<XCursors> {
        // monitor scaling changed etc, so reload theme with new size.
        if f64::from(size) * f64::from(scale.ceil()) != f64::from(self.last_load_size.get())
            || scale != self.last_load_scale.get()
        {
            self.load_theme(&self.theme_name.get(), size, scale);
        }

        // try to get an icon we know if we have one
        if let Some(c) = self.cursors.find(|c| c.shape == shape) {
            return c;
        }

        log!(
            Warn,
            "XCursor couldn't find shape {} , using default cursor instead",
            shape
        );
        self.default_cursor.get()
    }

    /// Creates the cursor of a shape from its images (private).
    fn create_cursor(&self, shape: &str, x_images: &XcursorImages) -> Sp<XCursors> {
        let mut xcursor = XCursors::default();

        for x_image in &x_images.images {
            let count = x_image.width as usize * x_image.height as usize;
            let mut pixels = vec![0u32; count];
            let n = count.min(x_image.pixels.len());
            pixels[..n].copy_from_slice(&x_image.pixels[..n]);
            xcursor.images.push(XCursorImage {
                size: Vector2D::new(
                    f64::from(x_image.width as i32),
                    f64::from(x_image.height as i32),
                ),
                hotspot: Vector2D::new(
                    f64::from(x_image.xhot as i32),
                    f64::from(x_image.yhot as i32),
                ),
                pixels,
                delay: x_image.delay,
            });
        }

        xcursor.shape = shape.to_string();

        make_shared(xcursor)
    }

    /// The directories of a theme in the library path (private).
    fn theme_paths(&self, theme: &str) -> BTreeSet<String> {
        let path = xcursor::library_path();

        let mut paths: BTreeSet<String> = BTreeSet::new();
        let mut inherits: BTreeSet<String> = BTreeSet::new();

        let scan_theme =
            |t: &str, paths: &mut BTreeSet<String>, inherits: &mut BTreeSet<String>| {
                log!(Debug, "XCursor scanning theme {}", t);

                // a trailing ':' leaves no empty entry
                let mut lines: Vec<&str> = path.split(':').collect();
                if lines.last().is_some_and(|l| l.is_empty()) {
                    lines.pop();
                }
                for line in lines {
                    let p = expand_tilde(&format!("{line}/{t}/cursors"));
                    if Path::new(&p).is_dir() {
                        log!(Debug, "XCursor using theme path {}", p);
                        paths.insert(p);
                    }

                    let inherit = expand_tilde(&format!("{line}/{t}/index.theme"));
                    if Path::new(&inherit).is_file() {
                        let inherit_themes = get_inherit_themes(Path::new(&inherit));
                        for i in inherit_themes {
                            log!(Debug, "XCursor theme {} inherits {}", t, i);
                            inherits.insert(i);
                        }
                    }
                }
            };

        // XcursorLibraryPath() never returns null.
        scan_theme(theme, &mut paths, &mut inherits);
        while !inherits.is_empty() {
            let old_inherits = inherits.clone();
            for i in &old_inherits {
                scan_theme(i, &mut paths, &mut inherits);
            }

            if old_inherits.len() == inherits.len() {
                break;
            }
        }

        paths
    }

    /// Loads the standard cursors of the theme at a size (private).
    fn load_standard_cursors(&self, name: &str, size: i32) -> Vec<Sp<XCursors>> {
        let mut new_cursors: Vec<Sp<XCursors>> = Vec::new();
        let search = ThemeSearch::from_env();

        // load the default xcursor shapes that exist in the theme
        for (i, shape) in XCURSOR_STANDARD_NAMES.iter().enumerate() {
            let mut x_images = xcursor::shape_load_images(
                &search,
                (i << 1) as i32, /* wtf xcursor? */
                Some(name),
                size,
            );

            if x_images.is_none() {
                log!(
                    Warn,
                    "XCursor failed to find a shape with name {}, trying size 24.",
                    shape
                );
                x_images = xcursor::shape_load_images(
                    &search,
                    (i << 1) as i32, /* wtf xcursor? */
                    Some(name),
                    24,
                );

                if x_images.is_none() {
                    log!(
                        Warn,
                        "XCursor failed to find a shape with name {}, skipping",
                        shape
                    );
                    continue;
                }
            }

            let cursor = self.create_cursor(shape, x_images.as_ref().expect("checked above"));
            new_cursors.push(cursor.clone());

            if self.default_cursor.borrow().is_null() && (*shape == "left_ptr" || *shape == "arrow")
            {
                self.default_cursor.set(cursor);
            }
        }

        // broken theme.. just set it.
        if !new_cursors.is_empty() && self.default_cursor.borrow().is_null() {
            self.default_cursor.set(new_cursors[0].clone());
        }

        new_cursors
    }

    /// Loads all the cursor files of a directory at a size (private).
    fn load_all_from_dir(&self, path: &str, size: i32) -> Vec<Sp<XCursors>> {
        let mut new_cursors: Vec<Sp<XCursors>> = Vec::new();

        let dir = Path::new(path);
        if dir.is_dir() {
            let mut entries: Vec<std::fs::DirEntry> = match std::fs::read_dir(dir) {
                Ok(it) => it.filter_map(Result::ok).collect(),
                Err(e) => {
                    log!(
                        Err,
                        "XCursor path {} can't be loaded: threw error {}",
                        path,
                        e
                    );
                    Vec::new()
                }
            };
            entries.sort_by_key(|e| e.file_name());

            for entry in entries {
                let file_type = entry.file_type();
                let ok = match &file_type {
                    Ok(ft) => ft.is_file() || ft.is_symlink(),
                    Err(_) => false,
                };
                if !ok {
                    let stem = entry
                        .path()
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    match file_type {
                        Err(e) => log!(Warn, "XCursor failed to load shape {}: {}", stem, e),
                        Ok(_) => log!(Warn, "XCursor failed to load shape {}: {}", stem, "Success"),
                    }
                    continue;
                }

                let full = entry.path();
                let Ok(data) = std::fs::read(&full) else {
                    continue;
                };

                let mut x_images = xcursor::file_load_images(&data, size);

                if x_images.is_none() {
                    log!(
                        Warn,
                        "XCursor failed to load image {}, trying size 24.",
                        full.display()
                    );
                    x_images = xcursor::file_load_images(&data, 24);

                    if x_images.is_none() {
                        log!(
                            Warn,
                            "XCursor failed to load image {}, skipping",
                            full.display()
                        );
                        continue;
                    }
                }

                let shape = entry.file_name().to_string_lossy().into_owned();
                let cursor = self.create_cursor(&shape, x_images.as_ref().expect("checked above"));
                new_cursors.push(cursor.clone());

                if self.default_cursor.borrow().is_null()
                    && (shape == "left_ptr" || shape == "arrow")
                {
                    self.default_cursor.set(cursor);
                }
            }
        }

        // broken theme.. just set it.
        if !new_cursors.is_empty() && self.default_cursor.borrow().is_null() {
            self.default_cursor.set(new_cursors[0].clone());
        }

        new_cursors
    }

    /// Writes the loaded theme's name and unscaled size to `org.gnome.desktop.interface` `cursor-theme` and
    /// `cursor-size` (gated by `cursor:sync_gsettings_theme`): the compositor is their single writer (the shell's
    /// GTK bridge leaves them alone). Through [`write_gnome_interface`]: only differing keys are written, by a small
    /// dconf client of its own.
    pub fn sync_gsettings(&self) {
        let syncgsettings = ConfigValue::<Integer>::new("cursor:sync_gsettings_theme");
        if syncgsettings.get() == 0 {
            return;
        }

        let unscaled_size = (f64::from(self.last_load_size.get())
            / f64::from(self.last_load_scale.get().ceil())) as i32;
        write_gnome_interface(&[
            (
                "cursor-theme",
                hypertk_dconf::Variant::String(self.theme_name.get()),
            ),
            ("cursor-size", hypertk_dconf::Variant::Int32(unscaled_size)),
        ]);
    }

    /// The loaded theme's name, for tests and diagnostics.
    pub fn theme_name(&self) -> String {
        self.theme_name.get()
    }

    /// The size the theme was last loaded at, for tests
    /// and diagnostics.
    pub fn last_load_size(&self) -> i32 {
        self.last_load_size.get()
    }

    /// The loaded shapes, for tests and diagnostics.
    pub fn cursors(&self) -> Vec<Sp<XCursors>> {
        self.cursors.snapshot()
    }
}
