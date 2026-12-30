// HyperWM (vulkan-core).

//! Device memory: dedicated allocations and a block sub-allocator.
//!
//! Small resources share large memory blocks (one free list per block);
//! large resources, resources whose driver prefers or requires a dedicated
//! allocation, and all exportable or imported memory get a
//! `VkDeviceMemory` of their own. Blocks hold either linear resources
//! (buffers, linear images) or optimal-tiling images, never both, so
//! `bufferImageGranularity` never separates neighbours. Host-visible memory
//! that was requested for CPU access is mapped once, for its whole life.
//!
//! Render targets (optimal-tiling images with an attachment usage) have
//! blocks of their own, smaller ones ([`RENDER_TARGET_BLOCK_SIZE`]), so
//! render targets larger than 4 MiB get memory of their own: they are often
//! transient (a renderer's offscreen layers come and go with animations),
//! and one that shared a block with a long-lived texture would keep that
//! whole block alive. A block of device memory is freed as soon as its last
//! resource is, so video memory goes back to the driver when the resources
//! go away. Of the mapped blocks (staging buffers for uploads and readbacks,
//! which come and go every frame) one empty block per memory type and kind
//! stays for the next one, so that a frame does not allocate, map and free a
//! block each time; [`crate::Context::trim_memory`] frees it.
//! [`crate::Context::memory_stats`] reports what the allocator holds.
//!
//! Memory is handed out by [`crate::Context::allocate`] and returned by
//! [`crate::Context::free`]; images and buffers do both themselves.
//! Dedicated memory that another module allocated itself (dmabuf imports
//! and exports) is wrapped in an [`Allocation`] with `dedicated: true` and
//! released the same way.

use std::collections::HashMap;

use ash::vk;

use crate::error::{Error, Result};

/// One piece of device memory owned by an image or a buffer.
pub struct Allocation {
    /// The memory object (shared by sub-allocations of one block).
    pub memory: vk::DeviceMemory,
    /// Offset of this allocation inside `memory`.
    pub offset: vk::DeviceSize,
    /// Size of this allocation.
    pub size: vk::DeviceSize,
    /// Whether this is a dedicated allocation (exportable and imported memory always is).
    pub dedicated: bool,
}

/// What kind of resource memory is for; blocks never mix kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResourceKind {
    /// Buffers and linear images.
    Linear,
    /// Images with optimal (or DRM modifier) tiling.
    Optimal,
    /// Images with optimal (or DRM modifier) tiling and an attachment usage
    /// (render targets): blocks of [`RENDER_TARGET_BLOCK_SIZE`].
    RenderTarget,
}

/// The resource a dedicated allocation is bound to
/// (`VkMemoryDedicatedAllocateInfo`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DedicatedTo {
    /// Not bound to one resource.
    Nothing,
    /// The image.
    Image(vk::Image),
    /// The buffer.
    Buffer(vk::Buffer),
}

/// What a resource needs from its memory.
#[derive(Clone, Copy, Debug)]
pub struct MemoryRequest {
    /// `VkMemoryRequirements` of the resource.
    pub requirements: vk::MemoryRequirements,
    /// Property flags the memory type must have.
    pub required: vk::MemoryPropertyFlags,
    /// Property flags preferred on top of `required`.
    pub preferred: vk::MemoryPropertyFlags,
    /// The resource's kind.
    pub kind: ResourceKind,
    /// Whether the memory is mapped for CPU access (`required` then
    /// contains `HOST_VISIBLE`).
    pub mapped: bool,
    /// Whether the resource gets memory of its own
    /// (`VkMemoryDedicatedRequirements`, large resources).
    pub dedicated: bool,
    /// The resource a dedicated allocation names.
    pub dedicated_to: DedicatedTo,
}

/// The size of a shared block of device-local memory.
pub const BLOCK_SIZE: vk::DeviceSize = 64 << 20;
/// The size of a shared block of mapped memory.
pub const MAPPED_BLOCK_SIZE: vk::DeviceSize = 16 << 20;
/// The size of a shared block of render targets
/// ([`ResourceKind::RenderTarget`]); larger render targets than half of it
/// get memory of their own.
pub const RENDER_TARGET_BLOCK_SIZE: vk::DeviceSize = 8 << 20;

/// What the allocator of a context holds ([`crate::Context::memory_stats`]):
/// the memory objects it allocated and how much of them resources use,
/// including an empty mapped block kept for reuse (see the module
/// documentation; [`crate::Context::trim_memory`] frees it). Memory that
/// other modules allocate themselves and hand over as dedicated (dmabuf
/// imports and exports) is not counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryStats {
    /// Shared blocks (memory objects that hold several resources).
    pub blocks: usize,
    /// The total size of the shared blocks.
    pub block_bytes: u64,
    /// Live resources placed in shared blocks.
    pub suballocations: usize,
    /// The bytes of the shared blocks those resources occupy.
    pub suballocated_bytes: u64,
    /// Live resources with a memory object of their own that the allocator
    /// allocated.
    pub dedicated: usize,
    /// The total size of those memory objects.
    pub dedicated_bytes: u64,
}

impl MemoryStats {
    /// The bytes of memory the allocator holds (`block_bytes` plus
    /// `dedicated_bytes`).
    pub fn total_bytes(&self) -> u64 {
        self.block_bytes + self.dedicated_bytes
    }
}

/// The free ranges of a block, sorted by offset, never adjacent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeList {
    size: u64,
    ranges: Vec<(u64, u64)>,
}

fn align_up(value: u64, alignment: u64) -> Option<u64> {
    let alignment = alignment.max(1);
    let rem = value % alignment;
    if rem == 0 {
        Some(value)
    } else {
        value.checked_add(alignment - rem)
    }
}

impl FreeList {
    /// An empty block of `size` bytes.
    pub fn new(size: u64) -> FreeList {
        FreeList {
            size,
            ranges: if size > 0 {
                vec![(0, size)]
            } else {
                Vec::new()
            },
        }
    }

    /// The block size.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Takes `size` bytes at an offset that is a multiple of `alignment`
    /// (first fit); `None` when no free range fits.
    pub fn allocate(&mut self, size: u64, alignment: u64) -> Option<u64> {
        if size == 0 {
            return None;
        }
        for i in 0..self.ranges.len() {
            let (start, len) = self.ranges[i];
            let end = start + len;
            let Some(offset) = align_up(start, alignment) else {
                continue;
            };
            let Some(alloc_end) = offset.checked_add(size) else {
                continue;
            };
            if alloc_end > end {
                continue;
            }
            self.ranges.remove(i);
            let mut at = i;
            if offset > start {
                self.ranges.insert(at, (start, offset - start));
                at += 1;
            }
            if alloc_end < end {
                self.ranges.insert(at, (alloc_end, end - alloc_end));
            }
            return Some(offset);
        }
        None
    }

    /// Returns `[offset, offset + size)`, merging it with free neighbours.
    ///
    /// # Panics
    ///
    /// When the range lies outside the block or overlaps a free range (a
    /// double free).
    pub fn free(&mut self, offset: u64, size: u64) {
        let end = offset.checked_add(size).expect("free range overflows");
        assert!(
            end <= self.size,
            "free range {offset}+{size} outside a block of {}",
            self.size
        );
        let i = self.ranges.partition_point(|&(start, _)| start < offset);
        if let Some(&(prev_start, prev_len)) = i.checked_sub(1).and_then(|p| self.ranges.get(p)) {
            assert!(prev_start + prev_len <= offset, "double free at {offset}");
        }
        if let Some(&(next_start, _)) = self.ranges.get(i) {
            assert!(end <= next_start, "double free at {offset}");
        }
        let merge_prev = i > 0 && {
            let (s, l) = self.ranges[i - 1];
            s + l == offset
        };
        let merge_next = self.ranges.get(i).is_some_and(|&(s, _)| s == end);
        match (merge_prev, merge_next) {
            (true, true) => {
                let (_, next_len) = self.ranges.remove(i);
                self.ranges[i - 1].1 += size + next_len;
            }
            (true, false) => self.ranges[i - 1].1 += size,
            (false, true) => {
                self.ranges[i].0 = offset;
                self.ranges[i].1 += size;
            }
            (false, false) => self.ranges.insert(i, (offset, size)),
        }
    }

    /// Whether nothing is allocated.
    pub fn is_unused(&self) -> bool {
        self.ranges.len() == 1 && self.ranges[0] == (0, self.size)
    }

    /// The free ranges `(offset, size)`.
    pub fn ranges(&self) -> &[(u64, u64)] {
        &self.ranges
    }
}

/// A shared memory block.
struct Block {
    memory: vk::DeviceMemory,
    type_index: u32,
    kind: ResourceKind,
    /// The mapping of the whole block (as an address), 0 when not mapped.
    mapped: usize,
    free: FreeList,
}

/// The sub-allocator of one device; lives in the context behind a mutex.
pub(crate) struct Allocator {
    properties: vk::PhysicalDeviceMemoryProperties,
    blocks: Vec<Block>,
    /// Mappings (as addresses) of mapped dedicated allocations.
    dedicated_mappings: HashMap<vk::DeviceMemory, usize>,
    /// The sizes of the dedicated allocations this allocator made (not the
    /// ones other modules hand over).
    dedicated_sizes: HashMap<vk::DeviceMemory, u64>,
    /// Live sub-allocations and their bytes.
    suballocations: usize,
    suballocated_bytes: u64,
}

/// The index of a memory type in `type_bits` that has all of `flags`.
pub fn find_memory_type(
    properties: &vk::PhysicalDeviceMemoryProperties,
    type_bits: u32,
    flags: vk::MemoryPropertyFlags,
) -> Option<u32> {
    (0..properties
        .memory_type_count
        .min(vk::MAX_MEMORY_TYPES as u32))
        .find(|&i| {
            type_bits & (1 << i) != 0
                && properties.memory_types[i as usize]
                    .property_flags
                    .contains(flags)
        })
}

impl Allocator {
    pub(crate) fn new(properties: vk::PhysicalDeviceMemoryProperties) -> Allocator {
        Allocator {
            properties,
            blocks: Vec::new(),
            dedicated_mappings: HashMap::new(),
            dedicated_sizes: HashMap::new(),
            suballocations: 0,
            suballocated_bytes: 0,
        }
    }

    pub(crate) fn properties(&self) -> &vk::PhysicalDeviceMemoryProperties {
        &self.properties
    }

    /// The memory type for a request: required plus preferred flags, else
    /// required flags only.
    fn choose_type(&self, request: &MemoryRequest) -> Result<u32> {
        let bits = request.requirements.memory_type_bits;
        find_memory_type(&self.properties, bits, request.required | request.preferred)
            .or_else(|| find_memory_type(&self.properties, bits, request.required))
            .ok_or_else(|| {
                Error::Unsupported(format!(
                    "no memory type with {:?} among the types {bits:#b}",
                    request.required
                ))
            })
    }

    fn heap_size(&self, type_index: u32) -> u64 {
        let heap = self.properties.memory_types[type_index as usize].heap_index as usize;
        self.properties.memory_heaps[heap.min(vk::MAX_MEMORY_HEAPS - 1)].size
    }

    /// Allocates and (when asked) maps `size` bytes of `type_index`.
    fn allocate_memory(
        &self,
        device: &ash::Device,
        size: u64,
        type_index: u32,
        dedicated_to: DedicatedTo,
        mapped: bool,
    ) -> Result<(vk::DeviceMemory, usize)> {
        let mut dedicated_info = match dedicated_to {
            DedicatedTo::Image(image) => {
                Some(vk::MemoryDedicatedAllocateInfo::default().image(image))
            }
            DedicatedTo::Buffer(buffer) => {
                Some(vk::MemoryDedicatedAllocateInfo::default().buffer(buffer))
            }
            DedicatedTo::Nothing => None,
        };
        let mut info = vk::MemoryAllocateInfo::default()
            .allocation_size(size)
            .memory_type_index(type_index);
        if let Some(dedicated_info) = dedicated_info.as_mut() {
            info = info.push_next(dedicated_info);
        }
        // SAFETY: valid allocation info for this device; the dedicated
        // resource (if any) belongs to it and has no memory bound yet.
        let memory = unsafe { device.allocate_memory(&info, None)? };
        if !mapped {
            return Ok((memory, 0));
        }
        // SAFETY: the type is host visible (the request required it); the
        // whole object is mapped once and unmapped by vkFreeMemory.
        match unsafe { device.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()) } {
            Ok(ptr) => Ok((memory, ptr as usize)),
            Err(e) => {
                // SAFETY: the memory was just allocated and is unused.
                unsafe { device.free_memory(memory, None) };
                Err(e.into())
            }
        }
    }

    pub(crate) fn allocate(
        &mut self,
        device: &ash::Device,
        request: &MemoryRequest,
    ) -> Result<Allocation> {
        let size = request.requirements.size;
        if size == 0 {
            return Err(Error::Unsupported("zero-sized memory request".to_owned()));
        }
        let type_index = self.choose_type(request)?;
        let mapped = request.mapped;
        let block_size = match request.kind {
            ResourceKind::RenderTarget => RENDER_TARGET_BLOCK_SIZE,
            _ if mapped => MAPPED_BLOCK_SIZE,
            _ => BLOCK_SIZE,
        };
        // Never let one block take more than an eighth of a (small) heap.
        let block_size = block_size.min((self.heap_size(type_index) / 8).max(1));

        if request.dedicated || size > block_size / 2 {
            let (memory, address) =
                self.allocate_memory(device, size, type_index, request.dedicated_to, mapped)?;
            if address != 0 {
                self.dedicated_mappings.insert(memory, address);
            }
            self.dedicated_sizes.insert(memory, size);
            return Ok(Allocation {
                memory,
                offset: 0,
                size,
                dedicated: true,
            });
        }

        let alignment = request.requirements.alignment.max(1);
        for block in &mut self.blocks {
            if block.type_index != type_index
                || block.kind != request.kind
                || (block.mapped != 0) != mapped
            {
                continue;
            }
            if let Some(offset) = block.free.allocate(size, alignment) {
                self.suballocations += 1;
                self.suballocated_bytes += size;
                return Ok(Allocation {
                    memory: block.memory,
                    offset,
                    size,
                    dedicated: false,
                });
            }
        }
        let (memory, address) =
            self.allocate_memory(device, block_size, type_index, DedicatedTo::Nothing, mapped)?;
        let mut free = FreeList::new(block_size);
        let offset = free
            .allocate(size, alignment)
            .expect("a fresh block holds a request of at most half its size");
        self.blocks.push(Block {
            memory,
            type_index,
            kind: request.kind,
            mapped: address,
            free,
        });
        self.suballocations += 1;
        self.suballocated_bytes += size;
        Ok(Allocation {
            memory,
            offset,
            size,
            dedicated: false,
        })
    }

    pub(crate) fn free(&mut self, device: &ash::Device, allocation: Allocation) {
        if allocation.dedicated {
            self.dedicated_mappings.remove(&allocation.memory);
            self.dedicated_sizes.remove(&allocation.memory);
            // SAFETY: the owner of a dedicated allocation gives it back once,
            // after the resource using it is destroyed; freeing unmaps it.
            unsafe { device.free_memory(allocation.memory, None) };
            return;
        }
        let Some(index) = self
            .blocks
            .iter()
            .position(|block| block.memory == allocation.memory)
        else {
            panic!("freeing memory {:?} that no block owns", allocation.memory);
        };
        let block = &mut self.blocks[index];
        block.free.free(allocation.offset, allocation.size);
        self.suballocations = self.suballocations.saturating_sub(1);
        self.suballocated_bytes = self.suballocated_bytes.saturating_sub(allocation.size);
        if block.free.is_unused() {
            // A block of device memory goes back to the driver at once: a
            // spare one would keep video memory that nothing uses. One empty
            // mapped block per memory type and kind stays for the next
            // staging buffer.
            let (mapped, type_index, kind) = (block.mapped != 0, block.type_index, block.kind);
            let spare_exists = self.blocks.iter().enumerate().any(|(i, other)| {
                i != index
                    && other.mapped != 0
                    && other.type_index == type_index
                    && other.kind == kind
                    && other.free.is_unused()
            });
            if !mapped || spare_exists {
                let block = self.blocks.swap_remove(index);
                // SAFETY: nothing is allocated from the block any more.
                unsafe { device.free_memory(block.memory, None) };
            }
        }
    }

    /// Frees every block nothing is allocated from (the kept mapped ones).
    pub(crate) fn trim(&mut self, device: &ash::Device) {
        self.blocks.retain(|block| {
            if !block.free.is_unused() {
                return true;
            }
            // SAFETY: nothing is allocated from the block.
            unsafe { device.free_memory(block.memory, None) };
            false
        });
    }

    /// The CPU address of a mapped allocation.
    pub(crate) fn mapped_address(&self, allocation: &Allocation) -> Option<usize> {
        if allocation.dedicated {
            return self.dedicated_mappings.get(&allocation.memory).copied();
        }
        let block = self
            .blocks
            .iter()
            .find(|block| block.memory == allocation.memory)?;
        (block.mapped != 0).then(|| block.mapped + allocation.offset as usize)
    }

    /// The number of shared blocks (for tests).
    pub(crate) fn block_count(&self) -> usize {
        self.blocks.len()
    }

    /// What the allocator holds.
    pub(crate) fn stats(&self) -> MemoryStats {
        MemoryStats {
            blocks: self.blocks.len(),
            block_bytes: self.blocks.iter().map(|block| block.free.size()).sum(),
            suballocations: self.suballocations,
            suballocated_bytes: self.suballocated_bytes,
            dedicated: self.dedicated_sizes.len(),
            dedicated_bytes: self.dedicated_sizes.values().sum(),
        }
    }

    /// Frees every block; the device is about to be destroyed.
    pub(crate) fn destroy(&mut self, device: &ash::Device) {
        for block in self.blocks.drain(..) {
            // SAFETY: every resource of the device is gone.
            unsafe { device.free_memory(block.memory, None) };
        }
        self.dedicated_mappings.clear();
        self.dedicated_sizes.clear();
        self.suballocations = 0;
        self.suballocated_bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_fit_with_alignment() {
        let mut list = FreeList::new(1024);
        assert_eq!(list.allocate(100, 1), Some(0));
        assert_eq!(list.allocate(100, 256), Some(256));
        assert_eq!(list.ranges(), &[(100, 156), (356, 668)]);
        assert_eq!(list.allocate(150, 1), Some(100));
        assert_eq!(list.ranges(), &[(250, 6), (356, 668)]);
        assert_eq!(list.allocate(1000, 1), None);
        assert_eq!(list.allocate(0, 1), None);
    }

    #[test]
    fn freeing_merges_neighbours() {
        let mut list = FreeList::new(300);
        let a = list.allocate(100, 1).unwrap();
        let b = list.allocate(100, 1).unwrap();
        let c = list.allocate(100, 1).unwrap();
        assert!(list.ranges().is_empty());
        list.free(a, 100);
        list.free(c, 100);
        assert_eq!(list.ranges(), &[(0, 100), (200, 100)]);
        list.free(b, 100);
        assert_eq!(list.ranges(), &[(0, 300)]);
        assert!(list.is_unused());
    }

    #[test]
    fn freeing_merges_with_the_previous_or_next_range_only() {
        let mut list = FreeList::new(400);
        let offsets: Vec<u64> = (0..4).map(|_| list.allocate(100, 1).unwrap()).collect();
        list.free(offsets[0], 100);
        list.free(offsets[1], 100);
        assert_eq!(list.ranges(), &[(0, 200)]);
        list.free(offsets[3], 100);
        list.free(offsets[2], 100);
        assert_eq!(list.ranges(), &[(0, 400)]);
    }

    #[test]
    #[should_panic(expected = "double free")]
    fn double_free_panics() {
        let mut list = FreeList::new(100);
        let a = list.allocate(10, 1).unwrap();
        list.free(a, 10);
        list.free(a, 10);
    }

    #[test]
    fn memory_type_selection() {
        let mut properties = vk::PhysicalDeviceMemoryProperties {
            memory_type_count: 3,
            ..Default::default()
        };
        properties.memory_types[0].property_flags = vk::MemoryPropertyFlags::DEVICE_LOCAL;
        properties.memory_types[1].property_flags =
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        properties.memory_types[2].property_flags = vk::MemoryPropertyFlags::DEVICE_LOCAL
            | vk::MemoryPropertyFlags::HOST_VISIBLE
            | vk::MemoryPropertyFlags::HOST_COHERENT;
        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        assert_eq!(
            find_memory_type(&properties, 0b111, vk::MemoryPropertyFlags::DEVICE_LOCAL),
            Some(0)
        );
        assert_eq!(find_memory_type(&properties, 0b111, host), Some(1));
        assert_eq!(find_memory_type(&properties, 0b100, host), Some(2));
        assert_eq!(find_memory_type(&properties, 0b001, host), None);
        assert_eq!(
            find_memory_type(&properties, 0, vk::MemoryPropertyFlags::empty()),
            None
        );
        // Types beyond memory_type_count never match.
        assert_eq!(
            find_memory_type(&properties, 0b1000, vk::MemoryPropertyFlags::empty()),
            None
        );

        let allocator = Allocator::new(properties);
        let request = MemoryRequest {
            requirements: vk::MemoryRequirements {
                size: 1,
                alignment: 1,
                memory_type_bits: 0b111,
            },
            required: host,
            preferred: vk::MemoryPropertyFlags::DEVICE_LOCAL,
            kind: ResourceKind::Linear,
            mapped: true,
            dedicated: false,
            dedicated_to: DedicatedTo::Nothing,
        };
        assert_eq!(
            allocator.choose_type(&request).unwrap(),
            2,
            "preferred flags win when available"
        );
        let request = MemoryRequest {
            requirements: vk::MemoryRequirements {
                memory_type_bits: 0b011,
                ..request.requirements
            },
            ..request
        };
        assert_eq!(
            allocator.choose_type(&request).unwrap(),
            1,
            "required flags only otherwise"
        );
        let request = MemoryRequest {
            requirements: vk::MemoryRequirements {
                memory_type_bits: 0b001,
                ..request.requirements
            },
            ..request
        };
        assert!(allocator.choose_type(&request).is_err());
    }
}
