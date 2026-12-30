// Ported from PipeWire 1.6.12 (MIT):
//   spa/include/spa/buffer/buffer.h (struct spa_buffer, spa_chunk,
//   spa_buffer_find_meta, spa_buffer_find_meta_data)
//   spa/include/spa/buffer/meta.h (spa_meta_header, spa_meta_region,
//   spa_meta_videotransform, spa_meta_busy, spa_meta_check)
//   src/modules/module-client-node/remote-node.c
//   (client_node_port_use_buffers: where the metas and chunks of a buffer
//   lie in the memory the daemon shares)
// See LICENSES/pipewire-MIT.txt.
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// PORT: a buffer is the mapped memory with the offsets of its metas and
// PORT: chunks instead of a struct spa_buffer with pointers; the metadata
// PORT: is written through atomics (the memory is shared).
// PORT: the metadata the portal writes in enqueue and the chunks it fills in
// PORT: add_buffer are written by the stream from FrameMeta and the
// PORT: owner's planes (the contract hands those over instead of the
// PORT: spa_buffer).
//
// Owner (fleet Picture and tools): unit pipewire-stream; docs/PICTURE.md.

//! Buffers and their metadata as they travel to the node.

use std::rc::Rc;
use std::sync::atomic::Ordering;

use crate::client_node::BufferDesc;
use crate::mem::MemMap;
use crate::spa::{data, errno, meta};
use crate::{BufferMemory, DamageRect, FrameMeta, StreamBuffer};

/// `sizeof(struct spa_chunk)`: `u32 offset`, `u32 size`, `i32 stride`,
/// `i32 flags`.
pub const CHUNK_SIZE: usize = 16;

/// `SPA_ROUND_UP_N(size, 8)`.
fn round_up_8(size: u32) -> usize {
    (size as usize).div_ceil(8) * 8
}

/// A `struct spa_meta`: its type, size and place in the buffer's memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MetaArea {
    /// `enum spa_meta_type`.
    pub meta_type: u32,
    /// The size of the metadata.
    pub size: u32,
    /// Its offset in the mapping.
    pub offset: usize,
}

/// The shared part of a buffer (its metas and chunks), mapped.
#[derive(Debug)]
pub struct MappedBuffer {
    map: Rc<MemMap>,
    metas: Vec<MetaArea>,
    chunks: usize,
    n_datas: usize,
}

impl MappedBuffer {
    /// Lays out `desc` over `map` as `client_node_port_use_buffers` does:
    /// the metas one after another, each rounded up to 8 bytes, then one
    /// `spa_chunk` per data. Fails with `-EINVAL` when that does not fit
    /// the mapping.
    pub fn new(map: Rc<MemMap>, desc: &BufferDesc) -> Result<MappedBuffer, i32> {
        let mut offset = 0usize;
        let mut metas = Vec::with_capacity(desc.metas.len());
        for &(meta_type, size) in &desc.metas {
            metas.push(MetaArea {
                meta_type,
                size,
                offset,
            });
            offset += round_up_8(size);
        }
        let needed = offset + CHUNK_SIZE * desc.datas.len();
        if needed > map.size() {
            return Err(-errno::EINVAL);
        }
        Ok(MappedBuffer {
            map,
            metas,
            chunks: offset,
            n_datas: desc.datas.len(),
        })
    }

    /// The metas.
    pub fn metas(&self) -> &[MetaArea] {
        &self.metas
    }

    /// The number of datas (and chunks).
    pub fn n_datas(&self) -> usize {
        self.n_datas
    }

    /// The mapping.
    pub fn map(&self) -> &Rc<MemMap> {
        &self.map
    }

    /// `spa_buffer_find_meta`.
    pub fn find_meta(&self, meta_type: u32) -> Option<MetaArea> {
        self.metas
            .iter()
            .copied()
            .find(|m| m.meta_type == meta_type)
    }

    /// `spa_buffer_find_meta_data`: the meta when it is at least `size`
    /// bytes.
    pub fn find_meta_data(&self, meta_type: u32, size: u32) -> Option<MetaArea> {
        self.find_meta(meta_type).filter(|m| m.size >= size)
    }

    /// The offset of chunk `index`.
    fn chunk(&self, index: usize) -> usize {
        assert!(index < self.n_datas, "chunk {index} of {}", self.n_datas);
        self.chunks + CHUNK_SIZE * index
    }

    /// Writes chunk `index` (`offset`, `size`, `stride`, `flags`).
    pub fn write_chunk(&self, index: usize, offset: u32, size: u32, stride: i32, flags: u32) {
        let at = self.chunk(index);
        self.map.write_u32(at, offset);
        self.map.write_u32(at + 4, size);
        self.map.write_i32(at + 8, stride);
        self.map.write_i32(at + 12, flags as i32);
    }

    /// `chunk->flags = flags`.
    pub fn set_chunk_flags(&self, index: usize, flags: u32) {
        let at = self.chunk(index);
        self.map.write_i32(at + 12, flags as i32);
    }

    /// Reads chunk `index`: `(offset, size, stride, flags)`.
    pub fn read_chunk(&self, index: usize) -> (u32, u32, i32, u32) {
        let at = self.chunk(index);
        (
            self.map.read_u32(at),
            self.map.read_u32(at + 4),
            self.map.read_i32(at + 8),
            self.map.read_i32(at + 12) as u32,
        )
    }

    /// `SPA_ATOMIC_INC(busy->count)` when the buffer has a `Busy` meta: the
    /// new count, or `None` without one.
    pub fn busy_inc(&self) -> Option<u32> {
        let busy = self.find_meta_data(meta::BUSY, meta::BUSY_SIZE)?;
        Some(
            self.map
                .u32_at(busy.offset + 4)
                .fetch_add(1, Ordering::SeqCst)
                + 1,
        )
    }

    /// `SPA_ATOMIC_DEC(busy->count)` when the buffer has a `Busy` meta.
    pub fn busy_dec(&self) {
        if let Some(busy) = self.find_meta_data(meta::BUSY, meta::BUSY_SIZE) {
            self.map
                .u32_at(busy.offset + 4)
                .fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Writes the metadata of a frame as the portal's
    /// `enqueue` does: the header (`pts`, `CORRUPTED` flag, `seq`,
    /// `dts_offset` 0), the video transform, the damage regions (an empty
    /// region ends them; more rectangles than fit make the last region the
    /// whole `frame` size) and the chunks' corrupted flags.
    pub fn write_frame_meta(&self, frame_meta: &FrameMeta, frame: (u32, u32)) {
        if let Some(header) = self.find_meta_data(meta::HEADER, meta::HEADER_SIZE) {
            let at = header.offset;
            self.map.write_i64(at + 8, frame_meta.pts);
            self.map.write_u32(
                at,
                if frame_meta.corrupted {
                    meta::HEADER_FLAG_CORRUPTED
                } else {
                    0
                },
            );
            self.map.write_u64(at + 24, frame_meta.seq);
            self.map.write_i64(at + 16, 0);
        }
        if let Some(transform) =
            self.find_meta_data(meta::VIDEO_TRANSFORM, meta::VIDEO_TRANSFORM_SIZE)
        {
            self.map.write_u32(transform.offset, frame_meta.transform);
        }
        if let Some(damage) = self.find_meta(meta::VIDEO_DAMAGE) {
            let capacity = damage.size as usize / meta::REGION_SIZE as usize;
            if capacity > 0 {
                let write = |index: usize, rect: DamageRect| {
                    let at = damage.offset + index * meta::REGION_SIZE as usize;
                    self.map.write_i32(at, rect.x);
                    self.map.write_i32(at + 4, rect.y);
                    self.map.write_u32(at + 8, rect.width);
                    self.map.write_u32(at + 12, rect.height);
                };
                let mut index = 0;
                let mut counter = 0;
                loop {
                    if counter >= frame_meta.damage.len() {
                        write(index, DamageRect::default());
                        break;
                    }
                    write(index, frame_meta.damage[counter]);
                    counter += 1;
                    // spa_meta_check(region + 1, damage)
                    if index + 2 > capacity {
                        break;
                    }
                    index += 1;
                }
                if counter < frame_meta.damage.len() {
                    write(
                        index,
                        DamageRect {
                            x: 0,
                            y: 0,
                            width: frame.0,
                            height: frame.1,
                        },
                    );
                }
            }
        }
        let flags = if frame_meta.corrupted {
            data::CHUNK_FLAG_CORRUPTED
        } else {
            data::CHUNK_FLAG_NONE
        };
        for index in 0..self.n_datas {
            self.set_chunk_flags(index, flags);
        }
    }

    /// Reads the damage regions (tests and debugging).
    pub fn read_damage(&self) -> Vec<DamageRect> {
        let Some(damage) = self.find_meta(meta::VIDEO_DAMAGE) else {
            return Vec::new();
        };
        let capacity = damage.size as usize / meta::REGION_SIZE as usize;
        (0..capacity)
            .map(|index| {
                let at = damage.offset + index * meta::REGION_SIZE as usize;
                DamageRect {
                    x: self.map.read_i32(at),
                    y: self.map.read_i32(at + 4),
                    width: self.map.read_u32(at + 8),
                    height: self.map.read_u32(at + 12),
                }
            })
            .collect()
    }
}

/// The type of a buffer's memory from the mask of allowed types the daemon
/// sends (`pwStreamAddBuffer`: memfd is checked first).
pub fn memory_from_mask(mask: u32) -> Option<BufferMemory> {
    if mask & (1 << data::MEM_FD) != 0 {
        Some(BufferMemory::MemFd)
    } else if mask & (1 << data::DMA_BUF) != 0 {
        Some(BufferMemory::DmaBuf)
    } else {
        None
    }
}

/// `SPA_DATA_*` of a memory kind.
pub fn data_type(memory: BufferMemory) -> u32 {
    match memory {
        BufferMemory::MemFd => data::MEM_FD,
        BufferMemory::DmaBuf => data::DMA_BUF,
    }
}

/// The chunks of a buffer the owner filled (`pwStreamAddBuffer`): offset,
/// size and stride of every plane; a dmabuf plane without a size gets 9,
/// as the portal does for consumers that check the size to see a valid buffer.
pub fn write_plane_chunks(mapped: &MappedBuffer, buffer: &StreamBuffer) {
    let planes = mapped.n_datas().min(buffer.planes.len());
    for (index, plane) in buffer.planes.iter().take(planes).enumerate() {
        let size = if buffer.memory == BufferMemory::DmaBuf && plane.size == 0 {
            9
        } else {
            plane.size
        };
        mapped.write_chunk(
            index,
            plane.offset,
            size,
            plane.stride as i32,
            data::CHUNK_FLAG_NONE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_node::DataDesc;
    use crate::mem::MemBlock;

    fn mapped(metas: Vec<(u32, u32)>, n_datas: usize) -> MappedBuffer {
        let fd = rustix::fs::memfd_create("buffer", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        rustix::fs::ftruncate(&fd, 4096).unwrap();
        let block = Rc::new(MemBlock {
            id: 1,
            mem_type: data::MEM_FD,
            flags: 3,
            fd,
        });
        let map = Rc::new(MemMap::map(&block, 0, 4096).unwrap());
        let desc = BufferDesc {
            mem_id: 1,
            offset: 0,
            size: 4096,
            metas,
            datas: vec![
                DataDesc {
                    data_type: 1 << data::DMA_BUF,
                    data_id: 0,
                    flags: 0,
                    mapoffset: 0,
                    maxsize: 0,
                };
                n_datas
            ],
        };
        MappedBuffer::new(map, &desc).unwrap()
    }

    #[test]
    fn metas_are_rounded_to_eight_bytes() {
        // Header (32), VideoTransform (4 -> 8), VideoDamage (64), Busy (8):
        // offsets 0, 32, 40, 104; chunks after 112.
        let buffer = mapped(
            vec![
                (meta::HEADER, 32),
                (meta::VIDEO_TRANSFORM, 4),
                (meta::VIDEO_DAMAGE, 64),
                (meta::BUSY, 8),
            ],
            2,
        );
        let offsets: Vec<usize> = buffer.metas().iter().map(|m| m.offset).collect();
        assert_eq!(offsets, vec![0, 32, 40, 104]);
        buffer.write_chunk(1, 1, 2, 3, 4);
        assert_eq!(buffer.map().read_u32(112 + 16), 1);
        assert_eq!(buffer.read_chunk(1), (1, 2, 3, 4));
    }

    #[test]
    fn too_small_memory_is_refused() {
        let fd = rustix::fs::memfd_create("small", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        rustix::fs::ftruncate(&fd, 4096).unwrap();
        let block = Rc::new(MemBlock {
            id: 1,
            mem_type: data::MEM_FD,
            flags: 3,
            fd,
        });
        let map = Rc::new(MemMap::map(&block, 0, 40).unwrap());
        let desc = BufferDesc {
            mem_id: 1,
            offset: 0,
            size: 40,
            metas: vec![(meta::HEADER, 32)],
            datas: vec![DataDesc {
                data_type: 0,
                data_id: 0,
                flags: 0,
                mapoffset: 0,
                maxsize: 0,
            }],
        };
        assert_eq!(MappedBuffer::new(map, &desc).unwrap_err(), -errno::EINVAL);
    }

    #[test]
    fn frame_meta_like_enqueue() {
        let buffer = mapped(
            vec![
                (meta::HEADER, 32),
                (meta::VIDEO_TRANSFORM, 4),
                (meta::VIDEO_DAMAGE, 64),
            ],
            1,
        );
        let rect = |x| DamageRect {
            x,
            y: 1,
            width: 2,
            height: 3,
        };
        buffer.write_frame_meta(
            &FrameMeta {
                pts: 123,
                seq: 7,
                corrupted: true,
                transform: 3,
                damage: vec![rect(10), rect(20)],
            },
            (640, 480),
        );
        let map = buffer.map();
        assert_eq!(map.read_u32(0), meta::HEADER_FLAG_CORRUPTED);
        assert_eq!(map.read_i64(8), 123);
        assert_eq!(map.read_i64(16), 0);
        assert_eq!(map.read_u64(24), 7);
        assert_eq!(map.read_u32(32), 3);
        // Two rectangles, then the terminating empty region.
        assert_eq!(
            buffer.read_damage()[..3],
            [rect(10), rect(20), DamageRect::default()]
        );
        assert_eq!(buffer.read_chunk(0).3, data::CHUNK_FLAG_CORRUPTED);

        // Five rectangles into four slots: the fourth becomes the frame.
        buffer.write_frame_meta(
            &FrameMeta {
                damage: (0..5).map(rect).collect(),
                ..FrameMeta::default()
            },
            (640, 480),
        );
        assert_eq!(
            buffer.read_damage(),
            vec![
                rect(0),
                rect(1),
                rect(2),
                DamageRect {
                    x: 0,
                    y: 0,
                    width: 640,
                    height: 480
                }
            ]
        );
        assert_eq!(map.read_u32(0), 0);
        assert_eq!(buffer.read_chunk(0).3, data::CHUNK_FLAG_NONE);

        // Exactly four: they all fit, no terminator.
        buffer.write_frame_meta(
            &FrameMeta {
                damage: (0..4).map(rect).collect(),
                ..FrameMeta::default()
            },
            (640, 480),
        );
        assert_eq!(buffer.read_damage(), (0..4).map(rect).collect::<Vec<_>>());
    }

    #[test]
    fn busy_counts() {
        let buffer = mapped(vec![(meta::BUSY, 8)], 1);
        assert_eq!(buffer.busy_inc(), Some(1));
        assert_eq!(buffer.busy_inc(), Some(2));
        buffer.busy_dec();
        assert_eq!(buffer.busy_inc(), Some(2));
        let plain = mapped(vec![], 1);
        assert_eq!(plain.busy_inc(), None);
    }

    #[test]
    fn memory_kinds_from_masks() {
        assert_eq!(
            memory_from_mask(1 << data::MEM_FD),
            Some(BufferMemory::MemFd)
        );
        assert_eq!(
            memory_from_mask(1 << data::DMA_BUF),
            Some(BufferMemory::DmaBuf)
        );
        assert_eq!(
            memory_from_mask((1 << data::DMA_BUF) | (1 << data::MEM_FD)),
            Some(BufferMemory::MemFd)
        );
        assert_eq!(memory_from_mask(1 << data::MEM_PTR), None);
    }
}
