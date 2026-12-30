// Ported from PipeWire 1.6.12 (MIT):
//   src/pipewire/private.h (struct pw_node_activation,
//   pw_node_activation_state, trigger_target_v0, trigger_target_v1,
//   get_time_ns)
//   spa/include/spa/node/io.h (struct spa_io_clock, spa_io_position,
//   spa_io_segment, spa_io_video_size: the parts of the activation the
//   driver touches)
// See LICENSES/pipewire-MIT.txt.
//
// PORT: the C structs live in memory shared with the daemon, so they are
// PORT: described by their byte offsets (x86-64 and every other LP64 or
// PORT: ILP32 ABI PipeWire runs on lay them out the same: only u32, i32,
// PORT: u64, f32, f64 and arrays of them, each naturally aligned) and read
// PORT: and written with atomics through MemMap.
// PORT: the bitfield word after `status` holds version (bit 0),
// PORT: pending_sync (bit 1) and pending_new_pos (bit 2), the order C
// PORT: compilers allocate bitfields on little- and big-endian Linux.
//
// Owner (fleet Picture and tools): unit pipewire-stream; docs/PICTURE.md.

//! The activation record of a node and the targets a node triggers.

use std::os::fd::{AsFd, OwnedFd};
use std::rc::Rc;
use std::sync::atomic::Ordering;

use crate::mem::MemMap;

/// `PW_VERSION_NODE_ACTIVATION`.
pub const NODE_ACTIVATION_VERSION: u32 = 1;

/// `PW_NODE_ACTIVATION_*` status values.
pub mod status {
    /// `PW_NODE_ACTIVATION_NOT_TRIGGERED`.
    pub const NOT_TRIGGERED: u32 = 0;
    /// `PW_NODE_ACTIVATION_TRIGGERED`.
    pub const TRIGGERED: u32 = 1;
    /// `PW_NODE_ACTIVATION_AWAKE`.
    pub const AWAKE: u32 = 2;
    /// `PW_NODE_ACTIVATION_FINISHED`.
    pub const FINISHED: u32 = 3;
    /// `PW_NODE_ACTIVATION_INACTIVE`.
    pub const INACTIVE: u32 = 4;

    /// `PW_NODE_ACTIVATION_PENDING_TRIGGER(status)`.
    pub fn pending_trigger(status: u32) -> bool {
        status <= AWAKE
    }
}

/// `PW_NODE_ACTIVATION_FLAG_*`.
pub mod flag {
    /// `PW_NODE_ACTIVATION_FLAG_PROFILER`.
    pub const PROFILER: u32 = 1 << 0;
    /// `PW_NODE_ACTIVATION_FLAG_ASYNC`.
    pub const ASYNC: u32 = 1 << 1;
}

/// `PW_NODE_ACTIVATION_COMMAND_*`.
pub mod command {
    /// `PW_NODE_ACTIVATION_COMMAND_NONE`.
    pub const NONE: u32 = 0;
    /// `PW_NODE_ACTIVATION_COMMAND_START`.
    pub const START: u32 = 1;
    /// `PW_NODE_ACTIVATION_COMMAND_STOP`.
    pub const STOP: u32 = 2;
}

/// `enum spa_io_position_state`.
pub mod position_state {
    /// `SPA_IO_POSITION_STATE_STOPPED`.
    pub const STOPPED: u32 = 0;
    /// `SPA_IO_POSITION_STATE_STARTING`.
    pub const STARTING: u32 = 1;
    /// `SPA_IO_POSITION_STATE_RUNNING`.
    pub const RUNNING: u32 = 2;
}

/// `SPA_IO_CLOCK_FLAG_XRUN_RECOVER`.
pub const CLOCK_FLAG_XRUN_RECOVER: u32 = 1 << 1;
/// `SPA_IO_CLOCK_FLAG_LAZY`.
pub const CLOCK_FLAG_LAZY: u32 = 1 << 2;
/// `SPA_IO_SEGMENT_BAR_FLAG_VALID`.
pub const SEGMENT_BAR_FLAG_VALID: u32 = 1 << 0;
/// `SPA_IO_SEGMENT_VIDEO_FLAG_VALID`.
pub const SEGMENT_VIDEO_FLAG_VALID: u32 = 1 << 0;

/// Offsets in `struct spa_io_clock` (160 bytes): `u32 flags`, `u32 id`,
/// `char name[64]`, then naturally aligned `u64 nsec` (72), `spa_fraction
/// rate` (80), `u64 position` (88), `u64 duration` (96), `i64 delay`
/// (104), `f64 rate_diff` (112), `u64 next_nsec` (120), `spa_fraction
/// target_rate` (128), `u64 target_duration` (136), `u32 target_seq`
/// (144), `u32 cycle` (148), `u64 xrun` (152).
pub mod clock {
    /// `flags`.
    pub const FLAGS: usize = 0;
    /// `id`.
    pub const ID: usize = 4;
    /// `nsec`.
    pub const NSEC: usize = 72;
    /// `rate.num`.
    pub const RATE_NUM: usize = 80;
    /// `rate.denom`.
    pub const RATE_DENOM: usize = 84;
    /// `position`.
    pub const POSITION: usize = 88;
    /// `duration`.
    pub const DURATION: usize = 96;
    /// `target_rate.num`.
    pub const TARGET_RATE_NUM: usize = 128;
    /// `target_rate.denom`.
    pub const TARGET_RATE_DENOM: usize = 132;
    /// `target_duration`.
    pub const TARGET_DURATION: usize = 136;
    /// `cycle`.
    pub const CYCLE: usize = 148;
    /// `sizeof(struct spa_io_clock)`.
    pub const SIZE: usize = 160;
}

/// Offsets in `struct spa_io_segment` (184 bytes): `u32 version`, `u32
/// flags`, `u64 start` (8), `u64 duration` (16), `f64 rate` (24), `u64
/// position` (32), `spa_io_segment_bar bar` (40, 64 bytes), and
/// `spa_io_segment_video video` (104, 80 bytes).
pub mod segment {
    /// `version`.
    pub const VERSION: usize = 0;
    /// `flags`.
    pub const FLAGS: usize = 4;
    /// `start`.
    pub const START: usize = 8;
    /// `duration`.
    pub const DURATION: usize = 16;
    /// `rate`.
    pub const RATE: usize = 24;
    /// `position`.
    pub const POSITION: usize = 32;
    /// `bar` (its `flags` first).
    pub const BAR: usize = 40;
    /// `sizeof(struct spa_io_segment_bar)`.
    pub const BAR_SIZE: usize = 64;
    /// `video` (its `flags` first).
    pub const VIDEO: usize = 104;
    /// `sizeof(struct spa_io_segment_video)`.
    pub const VIDEO_SIZE: usize = 80;
    /// `sizeof(struct spa_io_segment)`.
    pub const SIZE: usize = 184;
}

/// Offsets in `struct spa_io_position` (1688 bytes): `spa_io_clock clock`
/// (0), `spa_io_video_size video` (160, 40 bytes), `i64 offset` (200), `u32
/// state` (208), `u32 n_segments` (212), `spa_io_segment segments[8]`
/// (216).
pub mod position {
    /// `clock`.
    pub const CLOCK: usize = 0;
    /// `offset`.
    pub const OFFSET: usize = 200;
    /// `state`.
    pub const STATE: usize = 208;
    /// `segments[0]`.
    pub const SEGMENTS: usize = 216;
    /// `sizeof(struct spa_io_position)`.
    pub const SIZE: usize = 1688;
}

/// Offsets in `struct pw_node_activation` (2312 bytes): `u32 status` (0),
/// the bitfield word (4), `pw_node_activation_state state[2]` (8, 12 bytes
/// each: `int status`, `i32 required`, `i32 pending`), `u64 signal_time`
/// (32), `awake_time` (40), `finish_time` (48), `prev_signal_time` (56),
/// `spa_io_segment reposition` (64), `segment` (248), `u32
/// segment_owner[16]` (432), `u64 prev_awake_time` (496),
/// `prev_finish_time` (504), `u32 padding[7]` (512), `u32 client_version`
/// (540), `server_version` (544), `active_driver_id` (548), `driver_id`
/// (552), `flags` (556), `spa_io_position position` (560), `u64
/// sync_timeout` (2248), `sync_left` (2256), `f32 cpu_load[3]` (2264), `u32
/// xrun_count` (2276), `u64 xrun_time` (2280), `xrun_delay` (2288),
/// `max_delay` (2296), `u32 command` (2304), `reposition_owner` (2308).
pub mod offsets {
    /// `status`.
    pub const STATUS: usize = 0;
    /// The bitfield word (`version`, `pending_sync`, `pending_new_pos`).
    pub const BITS: usize = 4;
    /// `state[0].status`.
    pub const STATE0_STATUS: usize = 8;
    /// `state[0].required`.
    pub const STATE0_REQUIRED: usize = 12;
    /// `state[0].pending`.
    pub const STATE0_PENDING: usize = 16;
    /// `signal_time`.
    pub const SIGNAL_TIME: usize = 32;
    /// `awake_time`.
    pub const AWAKE_TIME: usize = 40;
    /// `finish_time`.
    pub const FINISH_TIME: usize = 48;
    /// `prev_signal_time`.
    pub const PREV_SIGNAL_TIME: usize = 56;
    /// `reposition`.
    pub const REPOSITION: usize = 64;
    /// `segment`.
    pub const SEGMENT: usize = 248;
    /// `segment_owner[0]`.
    pub const SEGMENT_OWNER: usize = 432;
    /// `prev_awake_time`.
    pub const PREV_AWAKE_TIME: usize = 496;
    /// `prev_finish_time`.
    pub const PREV_FINISH_TIME: usize = 504;
    /// `client_version`.
    pub const CLIENT_VERSION: usize = 540;
    /// `server_version`.
    pub const SERVER_VERSION: usize = 544;
    /// `active_driver_id`.
    pub const ACTIVE_DRIVER_ID: usize = 548;
    /// `driver_id`.
    pub const DRIVER_ID: usize = 552;
    /// `flags`.
    pub const FLAGS: usize = 556;
    /// `position`.
    pub const POSITION: usize = 560;
    /// `sync_timeout`.
    pub const SYNC_TIMEOUT: usize = 2248;
    /// `sync_left`.
    pub const SYNC_LEFT: usize = 2256;
    /// `cpu_load[0]`.
    pub const CPU_LOAD: usize = 2264;
    /// `xrun_count`.
    pub const XRUN_COUNT: usize = 2276;
    /// `xrun_time`.
    pub const XRUN_TIME: usize = 2280;
    /// `xrun_delay`.
    pub const XRUN_DELAY: usize = 2288;
    /// `max_delay`.
    pub const MAX_DELAY: usize = 2296;
    /// `command`.
    pub const COMMAND: usize = 2304;
    /// `reposition_owner`.
    pub const REPOSITION_OWNER: usize = 2308;
    /// `sizeof(struct pw_node_activation)`.
    pub const SIZE: usize = 2312;
}

/// The `pending_sync` bit of the bitfield word.
pub const BIT_PENDING_SYNC: u32 = 1 << 1;
/// The `pending_new_pos` bit of the bitfield word.
pub const BIT_PENDING_NEW_POS: u32 = 1 << 2;

/// A `struct pw_node_activation` in shared memory.
#[derive(Clone, Debug)]
pub struct Activation {
    map: Rc<MemMap>,
}

impl Activation {
    /// The activation at the start of `map`; `None` when the mapping is
    /// smaller than the struct.
    pub fn new(map: Rc<MemMap>) -> Option<Activation> {
        (map.size() >= offsets::SIZE).then_some(Activation { map })
    }

    /// The mapping.
    pub fn map(&self) -> &Rc<MemMap> {
        &self.map
    }

    /// Whether both handles map the same block at the same place.
    pub fn same(&self, other: &Activation) -> bool {
        Rc::ptr_eq(&self.map, &other.map)
    }

    /// `SPA_ATOMIC_LOAD(a->status)`.
    pub fn status(&self) -> u32 {
        self.map.read_u32(offsets::STATUS)
    }

    /// `SPA_ATOMIC_STORE(a->status, value)`.
    pub fn set_status(&self, value: u32) {
        self.map.write_u32(offsets::STATUS, value);
    }

    /// `SPA_ATOMIC_CAS(a->status, old, new)`.
    pub fn cas_status(&self, old: u32, new: u32) -> bool {
        self.map
            .u32_at(offsets::STATUS)
            .compare_exchange(old, new, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// `SPA_ATOMIC_XCHG(a->status, value)`.
    pub fn xchg_status(&self, value: u32) -> u32 {
        self.map
            .u32_at(offsets::STATUS)
            .swap(value, Ordering::SeqCst)
    }

    /// `pw_node_activation_state_reset(&a->state[0])`.
    pub fn reset_state(&self) {
        let required = self.map.read_i32(offsets::STATE0_REQUIRED);
        self.map.write_i32(offsets::STATE0_PENDING, required);
    }

    /// `SPA_ATOMIC_DEC(a->state[0].pending)`: the new value.
    pub fn dec_pending(&self) -> i32 {
        self.map
            .i32_at(offsets::STATE0_PENDING)
            .fetch_sub(1, Ordering::SeqCst)
            - 1
    }

    /// `a->state[0].pending`.
    pub fn pending(&self) -> i32 {
        self.map.read_i32(offsets::STATE0_PENDING)
    }

    /// `a->state[0].pending = value`.
    pub fn set_pending(&self, value: i32) {
        self.map.write_i32(offsets::STATE0_PENDING, value);
    }

    /// `a->state[0].required`.
    pub fn required(&self) -> i32 {
        self.map.read_i32(offsets::STATE0_REQUIRED)
    }

    /// `SPA_ATOMIC_INC` / `DEC` of `a->state[0].required`.
    pub fn add_required(&self, delta: i32) {
        self.map
            .i32_at(offsets::STATE0_REQUIRED)
            .fetch_add(delta, Ordering::SeqCst);
    }

    /// `a->state[0].status = value`.
    pub fn set_state_status(&self, value: i32) {
        self.map.write_i32(offsets::STATE0_STATUS, value);
    }

    /// A `u32` field.
    pub fn u32(&self, offset: usize) -> u32 {
        self.map.read_u32(offset)
    }

    /// Sets a `u32` field.
    pub fn set_u32(&self, offset: usize, value: u32) {
        self.map.write_u32(offset, value);
    }

    /// `SPA_ATOMIC_XCHG` of a `u32` field.
    pub fn xchg_u32(&self, offset: usize, value: u32) -> u32 {
        self.map.u32_at(offset).swap(value, Ordering::SeqCst)
    }

    /// A `u64` field.
    pub fn u64(&self, offset: usize) -> u64 {
        self.map.read_u64(offset)
    }

    /// Sets a `u64` field.
    pub fn set_u64(&self, offset: usize, value: u64) {
        self.map.write_u64(offset, value);
    }

    /// Clears or sets bits of the bitfield word.
    pub fn set_bits(&self, bits: u32, value: bool) {
        let word = self.map.u32_at(offsets::BITS);
        if value {
            word.fetch_or(bits, Ordering::SeqCst);
        } else {
            word.fetch_and(!bits, Ordering::SeqCst);
        }
    }

    /// Whether `bits` are all set in the bitfield word.
    pub fn bits(&self, bits: u32) -> bool {
        self.map.read_u32(offsets::BITS) & bits == bits
    }

    /// `update_xrun_stats`.
    pub fn update_xrun_stats(&self, count: u32, trigger: u64, delay: u64) {
        let xruns = self.u32(offsets::XRUN_COUNT).wrapping_add(count);
        self.set_u32(offsets::XRUN_COUNT, xruns);
        self.set_u64(offsets::XRUN_TIME, trigger);
        self.set_u64(offsets::XRUN_DELAY, delay);
        let max = self.u64(offsets::MAX_DELAY).max(delay);
        self.set_u64(offsets::MAX_DELAY, max);
    }

    /// `calculate_stats`: the averaged CPU load of the last cycle.
    pub fn calculate_stats(&self) {
        let signal_time = self.u64(offsets::SIGNAL_TIME);
        let prev_signal_time = self.u64(offsets::PREV_SIGNAL_TIME);
        let process_time = self.u64(offsets::FINISH_TIME).wrapping_sub(signal_time);
        let period_time = signal_time.wrapping_sub(prev_signal_time);
        if signal_time > prev_signal_time {
            let load = process_time as f32 / period_time as f32;
            let at = |index: usize| offsets::CPU_LOAD + 4 * index;
            let load0 = (self.map.read_f32(at(0)) + load) / 2.0;
            let load1 = (self.map.read_f32(at(1)) * 7.0 + load) / 8.0;
            let load2 = (self.map.read_f32(at(2)) * 31.0 + load) / 32.0;
            self.map.write_f32(at(0), load0);
            self.map.write_f32(at(1), load1);
            self.map.write_f32(at(2), load2);
        }
    }
}

/// `get_time_ns`: `CLOCK_MONOTONIC` in nanoseconds.
pub fn now_ns() -> u64 {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    (now.tv_sec as u64)
        .wrapping_mul(crate::spa::NSEC_PER_SEC)
        .wrapping_add(now.tv_nsec as u64)
}

/// `spa_system_eventfd_write(fd, 1)`.
pub fn eventfd_write(fd: &impl AsFd, count: u64) -> rustix::io::Result<()> {
    rustix::io::write(fd, &count.to_ne_bytes()).map(|_| ())
}

/// `spa_system_eventfd_read`.
pub fn eventfd_read(fd: &impl AsFd) -> rustix::io::Result<u64> {
    let mut bytes = [0u8; 8];
    let read = rustix::io::read(fd, &mut bytes)?;
    if read != 8 {
        return Err(rustix::io::Errno::INVAL);
    }
    Ok(u64::from_ne_bytes(bytes))
}

/// `struct pw_node_target`: a node this node signals when it finishes.
#[derive(Debug)]
pub struct Target {
    /// The node's id.
    pub id: u32,
    /// Its activation record.
    pub activation: Activation,
    /// Its eventfd.
    pub fd: Rc<OwnedFd>,
    /// `t->active`.
    pub active: bool,
}

impl Target {
    /// `trigger_target_v1` / `trigger_target_v0` (by the target's
    /// `server_version`): decrements the pending count and wakes the node
    /// when it reaches zero. Returns 1 when the node was woken, 0 when it
    /// still waits, a negative errno when it could not be woken.
    pub fn trigger(&self, nsec: u64) -> i32 {
        let a = &self.activation;
        let pending = a.dec_pending();
        let mut res = i32::from(pending == 0);
        if res != 0 {
            let ready = if a.u32(offsets::SERVER_VERSION) < 1 {
                // trigger_target_v0: a plain store.
                a.set_status(status::TRIGGERED);
                true
            } else {
                a.cas_status(status::NOT_TRIGGERED, status::TRIGGERED)
            };
            if ready {
                a.set_u64(offsets::SIGNAL_TIME, nsec);
                if let Err(error) = eventfd_write(self.fd.as_ref(), 1) {
                    log::warn!("write to PipeWire node {} failed: {error}", self.id);
                    res = -error.raw_os_error();
                }
            } else {
                res = -crate::spa::errno::EIO;
            }
        }
        res
    }
}
