// Ported from PipeWire 1.6.12 (MIT):
//   src/pipewire/mem.h, src/pipewire/mem.c (pw_mempool as a client uses it:
//   blocks announced with core.add_mem, pw_mempool_map_id,
//   pw_map_range_init)
// See LICENSES/pipewire-MIT.txt.
//
// PORT: a block is an Rc around its fd; a mapping holds the block alive
// PORT: and unmaps on drop (pw_memmap_free); mappings are not shared
// PORT: between users of the same range (pw_mempool reuses an existing
// PORT: mapping of the block); tags are kept by the users.
// PORT: the memory is shared with the daemon and its other clients, so it
// PORT: is only accessed through atomics at checked offsets; a range that
// PORT: does not start on an 8-byte boundary is refused (every area
// PORT: PipeWire hands out is aligned that way).
//
// Owner (fleet Picture and tools): unit pipewire-stream; docs/PICTURE.md.

//! Memory the daemon shares with the client: activation records, IO areas
//! and the metadata of buffers.

use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};

use rustix::mm::{MapFlags, ProtFlags};

use crate::spa::errno;

/// `PW_MEMBLOCK_FLAG_READABLE`.
pub const MEMBLOCK_FLAG_READABLE: u32 = 1 << 0;
/// `PW_MEMBLOCK_FLAG_WRITABLE`.
pub const MEMBLOCK_FLAG_WRITABLE: u32 = 1 << 1;

/// A block of memory announced by `core.add_mem` (`struct pw_memblock`).
#[derive(Debug)]
pub struct MemBlock {
    /// The id the daemon gave it.
    pub id: u32,
    /// `enum spa_data_type` of the memory.
    pub mem_type: u32,
    /// `PW_MEMBLOCK_FLAG_*`.
    pub flags: u32,
    /// The memory.
    pub fd: OwnedFd,
}

/// `struct pw_map_range`: the page-aligned part of a file to map so that
/// `size` bytes at `offset` are inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapRange {
    /// Offset of the data in the first mapped page.
    pub start: u32,
    /// Page-aligned offset in the file.
    pub offset: u32,
    /// Bytes to map.
    pub size: u32,
}

/// `pw_map_range_init`; `Err(-EOVERFLOW)` when the range overflows.
pub fn map_range(offset: u32, size: u32, page_size: u32) -> Result<MapRange, i32> {
    let aligned = offset - offset % page_size;
    let start = offset - aligned;
    if size > u32::MAX - start {
        return Err(-errno::EOVERFLOW);
    }
    // Check that rounding up to page_size won't overflow.
    if start + size > u32::MAX - (page_size - 1) {
        return Err(-errno::EOVERFLOW);
    }
    let end = start + size;
    let rounded = end.div_ceil(page_size) * page_size;
    Ok(MapRange {
        start,
        offset: aligned,
        size: rounded,
    })
}

/// A mapped range of a block (`struct pw_memmap`), read and written with
/// atomics at offsets relative to the range's start.
#[derive(Debug)]
pub struct MemMap {
    /// The block, kept alive while mapped.
    block: Rc<MemBlock>,
    /// The base of the mapping (page aligned).
    base: *mut u8,
    /// Bytes mapped from `base`.
    mapped: usize,
    /// Offset of the range in the mapping.
    start: usize,
    /// Bytes of the range.
    size: usize,
}

impl MemMap {
    /// `pw_mempool_map_id` with `PW_MEMMAP_FLAG_READWRITE`: maps `size`
    /// bytes at `offset` of `block`. Fails with a negative errno.
    pub fn map(block: &Rc<MemBlock>, offset: u32, size: u32) -> Result<MemMap, i32> {
        let page_size = u32::try_from(rustix::param::page_size()).unwrap_or(4096);
        let range = map_range(offset, size, page_size)?;
        if !offset.is_multiple_of(8) {
            return Err(-errno::EINVAL);
        }
        if range.size == 0 {
            return Err(-errno::EINVAL);
        }
        // SAFETY: a new shared mapping of the block's fd at a page-aligned
        // offset; nothing else refers to the returned memory yet, and it is
        // only accessed through atomics below.
        let base = unsafe {
            rustix::mm::mmap(
                std::ptr::null_mut(),
                range.size as usize,
                ProtFlags::READ | ProtFlags::WRITE,
                MapFlags::SHARED,
                &block.fd,
                u64::from(range.offset),
            )
        }
        .map_err(|error| -error.raw_os_error())?;
        Ok(MemMap {
            block: block.clone(),
            base: base.cast::<u8>(),
            mapped: range.size as usize,
            start: range.start as usize,
            size: size as usize,
        })
    }

    /// The id of the mapped block.
    pub fn block_id(&self) -> u32 {
        self.block.id
    }

    /// The size of the range.
    pub fn size(&self) -> usize {
        self.size
    }

    /// The address of `offset` (checked: `len` bytes must fit, `align` must
    /// divide the address).
    fn at(&self, offset: usize, len: usize, align: usize) -> *mut u8 {
        let end = offset.checked_add(len).expect("offset overflows");
        assert!(
            end <= self.size,
            "access of {len} bytes at {offset} outside a mapping of {} bytes",
            self.size
        );
        // SAFETY: start + offset + len <= start + size <= mapped, so the
        // pointer stays inside the mapping.
        let ptr = unsafe { self.base.add(self.start + offset) };
        assert!(
            (ptr as usize).is_multiple_of(align),
            "unaligned access at {offset}"
        );
        ptr
    }

    /// The `u32` at `offset` as an atomic.
    pub fn u32_at(&self, offset: usize) -> &AtomicU32 {
        let ptr = self.at(offset, 4, 4);
        // SAFETY: the pointer is inside the mapping, aligned for u32, and
        // the mapping lives as long as `self`; the memory is shared with
        // other processes, which is what atomics are for.
        unsafe { AtomicU32::from_ptr(ptr.cast::<u32>()) }
    }

    /// The `i32` at `offset` as an atomic.
    pub fn i32_at(&self, offset: usize) -> &AtomicI32 {
        let ptr = self.at(offset, 4, 4);
        // SAFETY: as in `u32_at`.
        unsafe { AtomicI32::from_ptr(ptr.cast::<i32>()) }
    }

    /// The `u64` at `offset` as an atomic.
    pub fn u64_at(&self, offset: usize) -> &AtomicU64 {
        let ptr = self.at(offset, 8, 8);
        // SAFETY: as in `u32_at`, aligned for u64.
        unsafe { AtomicU64::from_ptr(ptr.cast::<u64>()) }
    }

    /// Loads a `u32`.
    pub fn read_u32(&self, offset: usize) -> u32 {
        self.u32_at(offset).load(Ordering::SeqCst)
    }

    /// Stores a `u32`.
    pub fn write_u32(&self, offset: usize, value: u32) {
        self.u32_at(offset).store(value, Ordering::SeqCst);
    }

    /// Loads an `i32`.
    pub fn read_i32(&self, offset: usize) -> i32 {
        self.i32_at(offset).load(Ordering::SeqCst)
    }

    /// Stores an `i32`.
    pub fn write_i32(&self, offset: usize, value: i32) {
        self.i32_at(offset).store(value, Ordering::SeqCst);
    }

    /// Loads a `u64`.
    pub fn read_u64(&self, offset: usize) -> u64 {
        self.u64_at(offset).load(Ordering::SeqCst)
    }

    /// Stores a `u64`.
    pub fn write_u64(&self, offset: usize, value: u64) {
        self.u64_at(offset).store(value, Ordering::SeqCst);
    }

    /// Loads an `i64`.
    pub fn read_i64(&self, offset: usize) -> i64 {
        self.read_u64(offset) as i64
    }

    /// Stores an `i64`.
    pub fn write_i64(&self, offset: usize, value: i64) {
        self.write_u64(offset, value as u64);
    }

    /// Loads an `f32`.
    pub fn read_f32(&self, offset: usize) -> f32 {
        f32::from_bits(self.read_u32(offset))
    }

    /// Stores an `f32`.
    pub fn write_f32(&self, offset: usize, value: f32) {
        self.write_u32(offset, value.to_bits());
    }

    /// Loads an `f64`.
    pub fn read_f64(&self, offset: usize) -> f64 {
        f64::from_bits(self.read_u64(offset))
    }

    /// Stores an `f64`.
    pub fn write_f64(&self, offset: usize, value: f64) {
        self.write_u64(offset, value.to_bits());
    }

    /// Copies `len` bytes (a multiple of 4) from `from` to `to` in 32-bit
    /// steps (struct assignment of a shared struct).
    pub fn copy_words(&self, from: usize, to: usize, len: usize) {
        for index in (0..len).step_by(4) {
            self.write_u32(to + index, self.read_u32(from + index));
        }
    }
}

impl Drop for MemMap {
    fn drop(&mut self) {
        // SAFETY: base/mapped are what mmap returned; no reference into the
        // mapping outlives `self` (the accessors borrow `self`).
        if let Err(error) = unsafe { rustix::mm::munmap(self.base.cast(), self.mapped) } {
            log::warn!("failed to unmap PipeWire memory: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_range_rounds_to_pages() {
        // pw_map_range_init: offset rounded down, start the rest, size
        // rounded up from start + size.
        assert_eq!(
            map_range(5000, 100, 4096),
            Ok(MapRange {
                start: 904,
                offset: 4096,
                size: 4096
            })
        );
        assert_eq!(
            map_range(0, 4097, 4096),
            Ok(MapRange {
                start: 0,
                offset: 0,
                size: 8192
            })
        );
        assert_eq!(map_range(100, u32::MAX, 4096), Err(-errno::EOVERFLOW));
        assert_eq!(map_range(0, u32::MAX - 100, 4096), Err(-errno::EOVERFLOW));
    }

    #[test]
    fn mapping_reads_and_writes_the_file() {
        let fd = rustix::fs::memfd_create("test", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        rustix::fs::ftruncate(&fd, 8192).unwrap();
        let block = Rc::new(MemBlock {
            id: 3,
            mem_type: crate::spa::data::MEM_FD,
            flags: MEMBLOCK_FLAG_READABLE | MEMBLOCK_FLAG_WRITABLE,
            fd,
        });
        let first = MemMap::map(&block, 4104, 64).unwrap();
        let second = MemMap::map(&block, 4096, 128).unwrap();
        first.write_u64(8, 0x1122_3344_5566_7788);
        first.write_i32(0, -5);
        // The same bytes seen through the other mapping, 8 bytes earlier.
        assert_eq!(second.read_u64(16), 0x1122_3344_5566_7788);
        assert_eq!(second.read_i32(8), -5);
        assert_eq!(first.block_id(), 3);
        assert!(MemMap::map(&block, 4100, 8).is_err());
    }
}
