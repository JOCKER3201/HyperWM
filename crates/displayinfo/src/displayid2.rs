// Ported from libdisplay-info 0.3.0 (MIT):
//   displayid2.c
//   include/displayid2.h
//   include/libdisplay-info/displayid2.h
// with the data blocks and the CTA-861 data blocks of libdisplay-info 0.4.0
// (upstream commits 788c056e "displayid2: decode data blocks structure" and
// 7324cca0 "displayid2: add support for CTA-861 data blocks").
// See LICENSES/libdisplay-info-MIT.txt.
//
// Low-level DisplayID v2 API.
//
// PORT: the NULL-terminated pointer arrays of upstream are `Vec`s, and the
// `cta861` member of `struct di_displayid2_data_block` is the
// `cta861_data_blocks` field.

use crate::Error;
use crate::bits::get_bit_range;
use crate::cta;
use crate::displayid::Displayid;
use crate::log::Logger;

/// The size of a DisplayID v2 section header.
const DISPLAYID2_HEADER_SIZE: usize = 4;
/// The size of the mandatory fields in a DisplayID v2 section (header and
/// checksum).
const DISPLAYID2_MIN_SIZE: usize = DISPLAYID2_HEADER_SIZE + 1;
/// The maximum size of a DisplayID v2 section.
const DISPLAYID2_MAX_SIZE: usize = 256;
/// The size of a DisplayID v2 data block header (tag, revision and size).
const DISPLAYID2_DATA_BLOCK_HEADER_SIZE: usize = 3;
/// The maximum number of data blocks in a DisplayID v2 section.
///
/// A DisplayID v2 section has a maximum payload size of 251 bytes (256 bytes
/// maximum size, 5 bytes header), and each data block has a minimum size of
/// 3 bytes.
const DISPLAYID2_MAX_DATA_BLOCKS: usize = 83;
/// The maximum number of CTA data blocks in a DisplayID v2 CTA-861 data block.
///
/// A DisplayID v2 section has a maximum payload size of 251 bytes (256 bytes
/// maximum size, 5 bytes header), a DisplayID v2 data block has a maximum
/// payload size of 248 bytes (3 bytes header), and each CTA data block takes at
/// least 1 byte.
const DISPLAYID2_CTA861_MAX_DATA_BLOCKS: usize = 248;
/// The tag of a vendor-specific DisplayID v2 data block, which is skipped.
const DISPLAYID2_DATA_BLOCK_VENDOR_SPECIFIC: u8 = 0x7E;

open_enum! {
    /// `enum di_displayid2_product_primary_use_case`.
    pub struct ProductPrimaryUseCase {
        EXTENSION = 0x00,
        TEST = 0x01,
        GENERIC = 0x02,
        TV = 0x03,
        DESKTOP_PRODUCTIVITY = 0x04,
        DESKTOP_GAMING = 0x05,
        PRESENTATION = 0x06,
        HMD_VR = 0x07,
        HMD_AR = 0x08,
    }
}

open_enum! {
    /// `enum di_displayid2_data_block_tag`.
    pub struct DataBlockTag {
        /// Product Identification Data Block
        PRODUCT_ID = 0x20,
        /// Display Parameters Data Block
        DISPLAY_PARAMS = 0x21,
        /// Type VII Timing – Detailed Timing Data Block
        TYPE_VII_TIMING = 0x22,
        /// Type VIII Timing – Enumerated Timing Code Data Block
        TYPE_VIII_TIMING = 0x23,
        /// Type IX Timing – Formula-based Timing Data Block
        TYPE_IX_TIMING = 0x24,
        /// Dynamic Video Timing Range Limits Data Block
        DYN_TIMING_RANGE_LIMITS = 0x25,
        /// Display Interface Features Data Block
        DISPLAY_INTERFACE_FEATURES = 0x26,
        /// Stereo Display Interface Data Block
        STEREO_DISPLAY_INTERFACE = 0x27,
        /// Tiled Display Topology Data Block
        TILED_DISPLAY_TOPO = 0x28,
        /// ContainerID Data Block
        CONTAINERID = 0x29,
        /// Type X Timing – Formula-based Timing Data Block
        TYPE_X_TIMING = 0x2A,
        /// Adaptive-Sync Data Block
        ADAPTIVE_SYNC = 0x2B,
        /// ARVR_HMD Data Block
        ARVR_HMD = 0x2C,
        /// ARVR_Layer Data Block
        ARVR_LAYER = 0x2D,
        /// CTA-861 Data Block Encapsulation DisplayID Data Block
        CTA861 = 0x81,
    }
}

/// A DisplayID v2 data block (`struct di_displayid2_data_block`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DataBlock {
    pub tag: DataBlockTag,
    /// The CTA data blocks of a [`DataBlockTag::CTA861`] data block, empty for
    /// the other tags.
    pub cta861_data_blocks: Vec<cta::DataBlock>,
}

impl DataBlock {
    /// `di_displayid2_data_block_get_tag()`.
    pub fn get_tag(&self) -> DataBlockTag {
        self.tag
    }

    /// `di_displayid2_data_block_get_cta_data_blocks()`: the CTA data blocks of
    /// a CTA-861 data block, `None` if the data block has another tag.
    pub fn get_cta_data_blocks(&self) -> Option<&[cta::DataBlock]> {
        if self.tag != DataBlockTag::CTA861 {
            return None;
        }
        Some(&self.cta861_data_blocks)
    }
}

/// A parsed DisplayID v2 section (`struct di_displayid2`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Displayid2 {
    pub revision: i32,
    pub product_primary_use_case: ProductPrimaryUseCase,
    pub data_blocks: Vec<DataBlock>,
}

/// Parses the CTA data blocks of a CTA-861 data block. `data` is the whole
/// data block, header included. Returns false on a failure that ends the parse
/// of the section.
fn parse_cta861_block(data_block: &mut DataBlock, logger: &mut Logger<'_>, data: &[u8]) -> bool {
    let size = data.len();
    let mut cx = cta::Ctx {
        // The DisplayID block doesn't specify the CTA revision. Use the latest
        // one to silence warnings.
        revision: 3,
        flags: None,
        logger,
    };

    let mut i = DISPLAYID2_DATA_BLOCK_HEADER_SIZE;
    while i < size {
        let data_block_size = usize::from(get_bit_range(data[i], 4, 0));
        let data_block_tag = get_bit_range(data[i], 7, 5);

        if data_block_size > size - i - 1 {
            add_failure!(
                cx.logger,
                "CTA data block size ({}) exceeds number of remaining bytes ({})",
                data_block_size,
                size - i - 1
            );
            break;
        }

        match cta::parse_data_block(
            &mut cx,
            data_block_tag,
            &data[i + 1..i + 1 + data_block_size],
        ) {
            Ok(Some(cta_data_block)) => {
                assert!(data_block.cta861_data_blocks.len() < DISPLAYID2_CTA861_MAX_DATA_BLOCKS);
                data_block.cta861_data_blocks.push(cta_data_block);
            }
            Ok(None) => {}
            Err(_) => return false,
        }

        i += 1 + data_block_size;
    }

    true
}

/// Parses the data block at the start of `data`, which holds the rest of the
/// section, and returns the size of the data block. `None` is a failure that
/// ends the parse of the section.
fn parse_data_block(
    displayid2: &mut Displayid2,
    logger: &mut Logger<'_>,
    data: &[u8],
) -> Option<usize> {
    let size = data.len();
    assert!(size >= DISPLAYID2_DATA_BLOCK_HEADER_SIZE);

    let tag = data[0x00];
    let data_block_size = usize::from(data[0x02]) + DISPLAYID2_DATA_BLOCK_HEADER_SIZE;
    if data_block_size > size {
        add_failure!(
            logger,
            "The length of this DisplayID data block ({}) exceeds the number of bytes remaining ({})",
            data_block_size,
            size
        );
        return Some(data_block_size);
    }

    let mut data_block = DataBlock {
        tag: DataBlockTag(u32::from(tag)),
        ..Default::default()
    };

    match data_block.tag {
        DataBlockTag::CTA861 => {
            if !parse_cta861_block(&mut data_block, logger, &data[..data_block_size]) {
                return None;
            }
        }
        DataBlockTag::PRODUCT_ID
        | DataBlockTag::DISPLAY_PARAMS
        | DataBlockTag::TYPE_VII_TIMING
        | DataBlockTag::TYPE_VIII_TIMING
        | DataBlockTag::TYPE_IX_TIMING
        | DataBlockTag::DYN_TIMING_RANGE_LIMITS
        | DataBlockTag::DISPLAY_INTERFACE_FEATURES
        | DataBlockTag::STEREO_DISPLAY_INTERFACE
        | DataBlockTag::TILED_DISPLAY_TOPO
        | DataBlockTag::CONTAINERID
        | DataBlockTag::TYPE_X_TIMING
        | DataBlockTag::ADAPTIVE_SYNC
        | DataBlockTag::ARVR_HMD
        | DataBlockTag::ARVR_LAYER => {
            // Supported
        }
        _ if tag == DISPLAYID2_DATA_BLOCK_VENDOR_SPECIFIC => {
            return Some(data_block_size);
        }
        _ => {
            add_failure!(
                logger,
                "Unknown DisplayID v2 Data Block (0x{:x}, length {})",
                tag,
                data_block_size - DISPLAYID2_DATA_BLOCK_HEADER_SIZE
            );
            return Some(data_block_size);
        }
    }

    assert!(displayid2.data_blocks.len() < DISPLAYID2_MAX_DATA_BLOCKS);
    displayid2.data_blocks.push(data_block);
    Some(data_block_size)
}

fn is_all_zeroes(data: &[u8]) -> bool {
    data.iter().all(|&b| b == 0)
}

fn is_data_block_end(data: &[u8]) -> bool {
    if data.len() < DISPLAYID2_DATA_BLOCK_HEADER_SIZE {
        return true;
    }
    is_all_zeroes(&data[..DISPLAYID2_DATA_BLOCK_HEADER_SIZE])
}

fn validate_checksum(data: &[u8]) -> bool {
    data.iter().fold(0u8, |sum, &b| sum.wrapping_add(b)) == 0
}

impl Displayid2 {
    /// `_di_displayid2_parse()`.
    pub fn parse(data: &[u8], logger: &mut Logger<'_>) -> Result<Self, Error> {
        let size = data.len();
        if size < DISPLAYID2_MIN_SIZE {
            return Err(Error::Invalid);
        }

        let version = Displayid::parse_version(data);
        let mut displayid2 = Self {
            revision: i32::from(get_bit_range(data[0x00], 3, 0)),
            ..Default::default()
        };

        if version != 2 {
            return Err(Error::NotSupported);
        }

        let section_size = usize::from(data[0x01]) + DISPLAYID2_MIN_SIZE;
        if section_size > DISPLAYID2_MAX_SIZE || section_size > size {
            return Err(Error::Invalid);
        }

        if !validate_checksum(&data[..section_size]) {
            return Err(Error::Invalid);
        }

        let product_primary_use_case = data[0x02];
        match ProductPrimaryUseCase(u32::from(product_primary_use_case)) {
            u @ (ProductPrimaryUseCase::EXTENSION
            | ProductPrimaryUseCase::TEST
            | ProductPrimaryUseCase::GENERIC
            | ProductPrimaryUseCase::TV
            | ProductPrimaryUseCase::DESKTOP_PRODUCTIVITY
            | ProductPrimaryUseCase::DESKTOP_GAMING
            | ProductPrimaryUseCase::PRESENTATION
            | ProductPrimaryUseCase::HMD_VR
            | ProductPrimaryUseCase::HMD_AR) => displayid2.product_primary_use_case = u,
            _ => return Err(Error::Invalid),
        }

        let mut i = DISPLAYID2_HEADER_SIZE;
        let mut max_data_block_size = 0;
        while i < section_size - 1 {
            max_data_block_size = section_size - 1 - i;
            if is_data_block_end(&data[i..i + max_data_block_size]) {
                break;
            }

            let Some(data_block_size) =
                parse_data_block(&mut displayid2, logger, &data[i..i + max_data_block_size])
            else {
                // PORT: upstream fails without errno, see the note in edid.rs.
                return Err(Error::Invalid);
            };
            assert!(data_block_size > 0);
            i += data_block_size;
        }

        // PORT: after an oversized data block upstream reads past the end of
        // the section here; the padding is checked up to the end of the data.
        let padding = data.get(i..).unwrap_or(&[]);
        let padding = &padding[..padding.len().min(max_data_block_size)];
        if !is_all_zeroes(padding) {
            if max_data_block_size < DISPLAYID2_DATA_BLOCK_HEADER_SIZE {
                add_failure!(
                    logger,
                    "Not enough bytes remain ({}) for a DisplayID data block and the DisplayID filler is non-0.",
                    max_data_block_size
                );
            } else {
                add_failure!(logger, "Padding: Contains non-zero bytes.");
            }
        }

        Ok(displayid2)
    }

    /// `di_displayid2_get_revision()`.
    pub fn get_revision(&self) -> i32 {
        self.revision
    }

    /// `di_displayid2_get_data_blocks()`.
    pub fn get_data_blocks(&self) -> &[DataBlock] {
        &self.data_blocks
    }

    /// `di_displayid2_get_product_primary_use_case()`.
    pub fn get_product_primary_use_case(&self) -> ProductPrimaryUseCase {
        self.product_primary_use_case
    }
}
