// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The zram service (docs/BACKGROUND.md section 3.9), the root binary
// `hyperde-zram` of this crate (src/main.rs), which links neither mlua nor
// hypertk-luaconf (`cargo xtask no-lua-check`):
// the module, comp_algorithm, backing_dev and disksize in that order, mkswap
// and swapon with a priority, the resize and reset path, writeback with its
// limit, statistics from mm_stat, vm.swappiness and vm.page-cluster, the
// configuration in /etc with a generic default in the repository
// (data/zram/zram.conf); the privileged helper org.hyperde.Memory1 on the
// system bus (polkit action org.hyperde.memory.configure,
// data/zram/org.hyperde.memory.policy), which also protects the session's
// processes against the OOM killer and delegates a cgroup subtree to the
// session (docs/BACKGROUND.md section 7); and the session's side (HyperWM's
// background switch as zram comes and goes, the notification when zram is
// missing).
//
// Owner (fleet Picture and tools): unit hyperde-zram; docs/PICTURE.md. Moved
// out of crates/hyperde into this crate by unit zram-crate (fleet 4).
//
// The kernel's zram interface is documented in the Linux kernel's
// Documentation/admin-guide/blockdev/zram.rst; only the file names and
// the order of operations that document gives are used here.

//! zram.
//!
//! # The service (root)
//!
//! `hyperde-zram daemon` ([`cli`]) sets zram up from the configuration in
//! `/etc/hyperde/zram.conf` ([`config`]) and serves `org.hyperde.Memory1` on
//! the system bus ([`service`]). The order of the setup ([`setup`]) is the
//! kernel's: load the module, choose `comp_algorithm`, give `backing_dev`
//! (writeback), set `disksize`, `mkswap`, `swapon` with a priority, then the
//! writeback limit and `vm.swappiness` and `vm.page-cluster`. A resize, or a
//! change of the algorithm, swaps off, resets the device and sets it up
//! again; when swapoff is not possible (not enough free memory to take the
//! compressed pages back) the configuration is stored and applies at the
//! next boot. Idle pages are written back by a scheduler ([`writeback`]).
//!
//! # The session's cgroup
//!
//! [`delegate`] is the privileged cgroup setup of docs/BACKGROUND.md section 7
//! for a session without a systemd user manager (`DelegateCgroup`): the
//! helper makes `/<session>/hyperde` below the login session's own cgroup
//! (elogind's layout, so that no process leaves its login session), or
//! `/hyperde/user-<uid>/session-<id>` outside a login session, enables the
//! controllers and `memory.low` on its ancestors, hands it to the caller and
//! moves the caller into it, so that HyperDE's apps setup can create leaves
//! and use napping, `memory.*` and the freezer. [`protect`] gives the
//! session's processes a negative `oom_score_adj`.
//!
//! # The session's side
//!
//! [`session`] holds what HyperDE does as zram comes and goes: it switches
//! HyperWM's background state on and off and shows a notification while zram
//! is missing (docs/BACKGROUND.md sections 3.9 and 4).
//!
//! # Replaceable interfaces
//!
//! Every file the service reads or writes goes through [`system::Fs`] and
//! every program it runs through [`system::Commands`]; the bus and polkit
//! through [`authority::Authority`]. The tests replace them with a rooted
//! tree under the target directory, recorded commands and a fake
//! authority.

pub mod authority;
pub mod cli;
pub mod config;
pub mod delegate;
pub mod kernel;
pub mod protect;
pub mod service;
pub mod session;
pub mod setup;
pub mod system;
pub mod validate;
pub mod writeback;

mod log;

/// The device the service manages.
pub const DEVICE_NAME: &str = "zram0";
/// Its node, as `mkswap`, `swapon` and `/proc/swaps` name it.
pub const DEVICE_NODE: &str = "/dev/zram0";
/// Its directory in sysfs.
pub const SYSFS_DIR: &str = "/sys/block/zram0";
/// Where the configuration lives (a generic default is installed there).
pub const CONFIG_PATH: &str = "/etc/hyperde/zram.conf";
/// The size of a page, the unit of the writeback limit.
pub const PAGE_SIZE: u64 = 4096;
