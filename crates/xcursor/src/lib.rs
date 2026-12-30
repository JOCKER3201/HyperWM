// Xcursor theme reader, written from the Xcursor file format description
// (Xcursor(3)): the file header, table of contents, image chunks, nominal
// sizes and the theme directory search with `Inherits`.
//
// The theme search path and the home directory are an explicit `ThemeSearch`
// value (`ThemeSearch::from_env` reads `XCURSOR_PATH` and `HOME` as libXcursor
// does), so tests never read the real ones.

//! Reading Xcursor files and themes.
//!
//! File format (all integers are 32-bit little-endian):
//!
//! ```text
//! header:  "Xcur", header length (16), version, number of TOC entries
//! TOC:     per entry: chunk type, chunk subtype, absolute position of the chunk
//! chunk:   chunk header length, type, subtype, version, then the body
//! image:   type 0xfffd0002, subtype = nominal size; body: width, height, xhot, yhot,
//!          delay (ms), then width * height premultiplied ARGB pixels
//! comment: type 0xfffe0001, subtype 1 copyright, 2 license, 3 other;
//!          body: length, then that many bytes of text
//! ```

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// `XCURSOR_MAGIC`: "Xcur".
pub const XCURSOR_MAGIC: u32 = 0x7275_6358;
/// `XCURSOR_FILE_VERSION`.
pub const XCURSOR_FILE_VERSION: u32 = 1 << 16;
/// `XCURSOR_FILE_HEADER_LEN`.
pub const XCURSOR_FILE_HEADER_LEN: u32 = 16;
/// Size of one table of contents entry.
pub const XCURSOR_TOC_LEN: u32 = 12;
/// `XCURSOR_CHUNK_HEADER_LEN`.
pub const XCURSOR_CHUNK_HEADER_LEN: u32 = 16;
/// `XCURSOR_COMMENT_TYPE`.
pub const XCURSOR_COMMENT_TYPE: u32 = 0xfffe_0001;
/// `XCURSOR_COMMENT_VERSION`.
pub const XCURSOR_COMMENT_VERSION: u32 = 1;
/// `XCURSOR_COMMENT_HEADER_LEN`.
pub const XCURSOR_COMMENT_HEADER_LEN: u32 = XCURSOR_CHUNK_HEADER_LEN + 4;
/// `XCURSOR_IMAGE_TYPE`.
pub const XCURSOR_IMAGE_TYPE: u32 = 0xfffd_0002;
/// `XCURSOR_IMAGE_VERSION`.
pub const XCURSOR_IMAGE_VERSION: u32 = 1;
/// `XCURSOR_IMAGE_HEADER_LEN`.
pub const XCURSOR_IMAGE_HEADER_LEN: u32 = XCURSOR_CHUNK_HEADER_LEN + 20;
/// `XCURSOR_IMAGE_MAX_SIZE`: 32767 x 32767 maximum cursor size.
pub const XCURSOR_IMAGE_MAX_SIZE: u32 = 0x7fff;
/// `XCURSOR_COMMENT_MAX_LEN`.
pub const XCURSOR_COMMENT_MAX_LEN: u32 = 0x10_0000;
/// The most table of contents entries a file may have.
pub const XCURSOR_TOC_MAX: u32 = 0x10000;

/// `XCURSORPATH`: the default search path.
pub const XCURSOR_PATH_DEFAULT: &str =
    "~/.local/share/icons:~/.icons:/usr/share/icons:/usr/share/pixmaps";

/// `XcursorImage`: one cursor image. `pixels` are premultiplied ARGB (`0xAARRGGBB`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XcursorImage {
    /// The image version (1).
    pub version: u32,
    /// The nominal size of the image (the TOC subtype).
    pub size: u32,
    pub width: u32,
    pub height: u32,
    pub xhot: u32,
    pub yhot: u32,
    /// Animation delay to the next frame in milliseconds.
    pub delay: u32,
    pub pixels: Vec<u32>,
}

/// `XcursorImages`: the images of one cursor (the frames of an animation, or of one size).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XcursorImages {
    pub images: Vec<XcursorImage>,
    /// The name of the cursor (set by the library loaders).
    pub name: Option<String>,
}

/// `XcursorComment`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XcursorComment {
    /// 1 copyright, 2 license, 3 other.
    pub comment_type: u32,
    pub comment: String,
}

/// What `XcursorFileLoad` returns: every image and every comment of a file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XcursorFile {
    pub images: XcursorImages,
    pub comments: Vec<XcursorComment>,
}

#[derive(Clone, Copy, Debug)]
struct Toc {
    type_: u32,
    subtype: u32,
    position: u32,
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        d.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// `_XcursorReadFileHeader`: the table of contents of a file.
fn read_file_header(d: &[u8]) -> Option<Vec<Toc>> {
    if u32_at(d, 0)? != XCURSOR_MAGIC {
        return None;
    }

    let header = u32_at(d, 4)?;
    let _version = u32_at(d, 8)?;
    let ntoc = u32_at(d, 12)?;

    if header < XCURSOR_FILE_HEADER_LEN || ntoc > XCURSOR_TOC_MAX {
        return None;
    }

    let mut toc = Vec::with_capacity(ntoc as usize);
    for n in 0..ntoc as usize {
        let at = (header as usize).checked_add(n * XCURSOR_TOC_LEN as usize)?;
        toc.push(Toc {
            type_: u32_at(d, at)?,
            subtype: u32_at(d, at + 4)?,
            position: u32_at(d, at + 8)?,
        });
    }

    Some(toc)
}

/// `_XcursorReadChunkHeader`: (header length, version) of the chunk at a TOC entry; it must match the entry.
fn read_chunk_header(d: &[u8], toc: &Toc) -> Option<(u32, u32)> {
    let at = toc.position as usize;
    let header = u32_at(d, at)?;
    let type_ = u32_at(d, at + 4)?;
    let subtype = u32_at(d, at + 8)?;
    let version = u32_at(d, at + 12)?;

    if type_ != toc.type_ || subtype != toc.subtype {
        return None;
    }

    Some((header, version))
}

/// `_XcursorReadImage`.
fn read_image(d: &[u8], toc: &Toc) -> Option<XcursorImage> {
    let (header, version) = read_chunk_header(d, toc)?;
    if header < XCURSOR_IMAGE_HEADER_LEN {
        return None;
    }

    let at = toc.position as usize;
    let width = u32_at(d, at + 16)?;
    let height = u32_at(d, at + 20)?;
    let xhot = u32_at(d, at + 24)?;
    let yhot = u32_at(d, at + 28)?;
    let delay = u32_at(d, at + 32)?;

    // sanity check data
    if width > XCURSOR_IMAGE_MAX_SIZE || height > XCURSOR_IMAGE_MAX_SIZE {
        return None;
    }
    if width == 0 || height == 0 {
        return None;
    }
    if xhot > width || yhot > height {
        return None;
    }

    let count = width as usize * height as usize;
    let start = at.checked_add(header as usize)?;
    let bytes = d.get(start..start.checked_add(count * 4)?)?;

    let pixels = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u32::from_le_bytes(*p))
        .collect();

    Some(XcursorImage {
        version,
        size: toc.subtype,
        width,
        height,
        xhot,
        yhot,
        delay,
        pixels,
    })
}

/// `_XcursorReadComment`.
fn read_comment(d: &[u8], toc: &Toc) -> Option<XcursorComment> {
    let (header, _version) = read_chunk_header(d, toc)?;
    if header < XCURSOR_COMMENT_HEADER_LEN {
        return None;
    }

    let at = toc.position as usize;
    let length = u32_at(d, at + 16)?;
    if length > XCURSOR_COMMENT_MAX_LEN {
        return None;
    }

    let start = at.checked_add(header as usize)?;
    let bytes = d.get(start..start.checked_add(length as usize)?)?;

    Some(XcursorComment {
        comment_type: toc.subtype,
        comment: String::from_utf8_lossy(bytes).into_owned(),
    })
}

/// `_XcursorFindBestSize`: the nominal size nearest to `size` and how many images have it.
fn find_best_size(toc: &[Toc], size: i32) -> (u32, usize) {
    let mut best_size: i32 = 0;
    let mut nsizes = 0usize;

    for t in toc {
        if t.type_ != XCURSOR_IMAGE_TYPE {
            continue;
        }

        let this_size = t.subtype as i32;

        if best_size == 0 || (this_size - size).abs() < (best_size - size).abs() {
            best_size = this_size;
            nsizes = 1;
        } else if this_size == best_size {
            nsizes += 1;
        }
    }

    (best_size as u32, nsizes)
}

/// `XcursorFileLoadImages`: the images of the nominal size nearest to `size` (an animation has several, one per frame).
/// `None` when the file is not a valid Xcursor file, has no image, or one of the images is broken.
pub fn file_load_images(data: &[u8], size: i32) -> Option<XcursorImages> {
    if size < 0 {
        return None;
    }

    let toc = read_file_header(data)?;
    let (best_size, nsize) = find_best_size(&toc, size);
    if best_size == 0 {
        return None;
    }

    let mut images = Vec::with_capacity(nsize);
    for t in toc
        .iter()
        .filter(|t| t.type_ == XCURSOR_IMAGE_TYPE && t.subtype == best_size)
    {
        images.push(read_image(data, t)?);
    }

    if images.len() != nsize {
        return None;
    }

    Some(XcursorImages { images, name: None })
}

/// `XcursorFileLoadAllImages`: every image of the file, in table of contents order.
pub fn file_load_all_images(data: &[u8]) -> Option<XcursorImages> {
    let toc = read_file_header(data)?;

    let mut images = Vec::new();
    for t in toc.iter().filter(|t| t.type_ == XCURSOR_IMAGE_TYPE) {
        images.push(read_image(data, t)?);
    }

    Some(XcursorImages { images, name: None })
}

/// `XcursorFileLoad`: every image and every comment of the file.
pub fn file_load(data: &[u8]) -> Option<XcursorFile> {
    let toc = read_file_header(data)?;

    let mut file = XcursorFile::default();
    for t in &toc {
        match t.type_ {
            XCURSOR_IMAGE_TYPE => file.images.images.push(read_image(data, t)?),
            XCURSOR_COMMENT_TYPE => file.comments.push(read_comment(data, t)?),
            _ => {}
        }
    }

    Some(file)
}

/// `XcursorFilenameLoadImages`.
pub fn filename_load_images(path: impl AsRef<Path>, size: i32) -> Option<XcursorImages> {
    file_load_images(&std::fs::read(path.as_ref()).ok()?, size)
}

/// `XcursorFilenameLoadAllImages`.
pub fn filename_load_all_images(path: impl AsRef<Path>) -> Option<XcursorImages> {
    file_load_all_images(&std::fs::read(path.as_ref()).ok()?)
}

/// `XcursorFilenameLoad`.
pub fn filename_load(path: impl AsRef<Path>) -> Option<XcursorFile> {
    file_load(&std::fs::read(path.as_ref()).ok()?)
}

fn put(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// `XcursorFileSave`: writes images and comments as an Xcursor file (comments first in the table, then the images).
pub fn file_save(images: &[XcursorImage], comments: &[XcursorComment]) -> Option<Vec<u8>> {
    let ntoc = images.len() + comments.len();
    if ntoc as u32 > XCURSOR_TOC_MAX {
        return None;
    }

    // Validate and compute the chunk positions.
    let mut position = XCURSOR_FILE_HEADER_LEN as usize + ntoc * XCURSOR_TOC_LEN as usize;
    let mut toc: Vec<(u32, u32, usize)> = Vec::new();

    for c in comments {
        if c.comment.len() as u32 > XCURSOR_COMMENT_MAX_LEN {
            return None;
        }
        toc.push((XCURSOR_COMMENT_TYPE, c.comment_type, position));
        position += XCURSOR_COMMENT_HEADER_LEN as usize + c.comment.len();
    }

    for i in images {
        if i.width == 0
            || i.height == 0
            || i.width > XCURSOR_IMAGE_MAX_SIZE
            || i.height > XCURSOR_IMAGE_MAX_SIZE
            || i.pixels.len() != i.width as usize * i.height as usize
        {
            return None;
        }
        toc.push((XCURSOR_IMAGE_TYPE, i.size, position));
        position += XCURSOR_IMAGE_HEADER_LEN as usize + i.pixels.len() * 4;
    }

    if position > u32::MAX as usize {
        return None;
    }

    let mut out = Vec::with_capacity(position);

    put(&mut out, XCURSOR_MAGIC);
    put(&mut out, XCURSOR_FILE_HEADER_LEN);
    put(&mut out, XCURSOR_FILE_VERSION);
    put(&mut out, ntoc as u32);

    for (type_, subtype, pos) in &toc {
        put(&mut out, *type_);
        put(&mut out, *subtype);
        put(&mut out, *pos as u32);
    }

    for c in comments {
        put(&mut out, XCURSOR_COMMENT_HEADER_LEN);
        put(&mut out, XCURSOR_COMMENT_TYPE);
        put(&mut out, c.comment_type);
        put(&mut out, XCURSOR_COMMENT_VERSION);
        put(&mut out, c.comment.len() as u32);
        out.extend_from_slice(c.comment.as_bytes());
    }

    for i in images {
        put(&mut out, XCURSOR_IMAGE_HEADER_LEN);
        put(&mut out, XCURSOR_IMAGE_TYPE);
        put(&mut out, i.size);
        put(&mut out, XCURSOR_IMAGE_VERSION);
        put(&mut out, i.width);
        put(&mut out, i.height);
        put(&mut out, i.xhot);
        put(&mut out, i.yhot);
        put(&mut out, i.delay);
        for p in &i.pixels {
            put(&mut out, *p);
        }
    }

    Some(out)
}

// ---------------------------------------------------------------------------
// Themes

/// `XCURSOR_PATH` or the default search path (`XcursorLibraryPath`).
pub fn library_path() -> String {
    library_path_with(std::env::var("XCURSOR_PATH").ok().as_deref())
}

/// `XcursorLibraryPath` with the value of `XCURSOR_PATH` given: unset means the default.
pub fn library_path_with(xcursor_path: Option<&str>) -> String {
    xcursor_path.unwrap_or(XCURSOR_PATH_DEFAULT).to_string()
}

/// Where themes are searched: a colon-separated list of directories, `~` standing for `home`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeSearch {
    /// Directories separated by `:` (the format of `XCURSOR_PATH`).
    pub path: String,
    /// What a leading `~` in a directory stands for; directories with a `~` are skipped without it.
    pub home: Option<PathBuf>,
}

impl ThemeSearch {
    pub fn new(path: impl Into<String>, home: Option<PathBuf>) -> ThemeSearch {
        ThemeSearch {
            path: path.into(),
            home,
        }
    }

    /// The search of this process: `XcursorLibraryPath()` and `$HOME`.
    pub fn from_env() -> ThemeSearch {
        ThemeSearch {
            path: library_path(),
            home: std::env::var_os("HOME").map(PathBuf::from),
        }
    }

    /// `_XcursorBuildThemeDir`: `<dir>/<theme>` for a search path entry.
    fn theme_dir(&self, dir: &str, theme: &str) -> Option<PathBuf> {
        let base = if let Some(rest) = dir.strip_prefix('~') {
            let mut p = self.home.clone()?.into_os_string();
            p.push(rest);
            PathBuf::from(p)
        } else {
            PathBuf::from(dir)
        };

        Some(base.join(theme))
    }

    /// The directories of the search path, with `~` expanded; `None` for entries that cannot be.
    fn dirs(&self) -> impl Iterator<Item = &str> {
        self.path.split(':').filter(|d| !d.is_empty())
    }
}

/// `_XcursorThemeInherits`: the themes named by the `Inherits` line of an `index.theme` file.
/// Names are separated by whitespace, `;` or `,`.
pub fn theme_inherits(index_theme: impl AsRef<Path>) -> Vec<String> {
    let Ok(bytes) = std::fs::read(index_theme.as_ref()) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);

    for line in text.lines() {
        let Some(rest) = line.strip_prefix("Inherits") else {
            continue;
        };

        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };

        return rest
            .split(|c: char| c.is_whitespace() || c == ';' || c == ',')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
    }

    Vec::new()
}

/// `XcursorScanTheme`: the file `<dir>/<theme>/cursors/<name>` of the first search directory that has it,
/// then of the themes the theme inherits (the `Inherits` of its first `index.theme`), recursively.
pub fn scan_theme(search: &ThemeSearch, theme: &str, name: &str) -> Option<PathBuf> {
    scan_theme_inner(search, theme, name, &mut HashSet::new())
}

fn scan_theme_inner(
    search: &ThemeSearch,
    theme: &str,
    name: &str,
    visited: &mut HashSet<String>,
) -> Option<PathBuf> {
    // A theme is scanned once, which guards against inheritance cycles.
    if !visited.insert(theme.to_string()) {
        return None;
    }

    let mut inherits: Option<Vec<String>> = None;

    // Scan this theme
    for dir in search.dirs() {
        let Some(theme_dir) = search.theme_dir(dir, theme) else {
            continue;
        };

        let full = theme_dir.join("cursors").join(name);
        if std::fs::File::open(&full).is_ok() {
            return Some(full);
        }

        if inherits.is_none() {
            let index = theme_dir.join("index.theme");
            if index.is_file() {
                inherits = Some(theme_inherits(&index));
            }
        }
    }

    // Recurse
    for i in inherits.unwrap_or_default() {
        if let Some(found) = scan_theme_inner(search, &i, name, visited) {
            return Some(found);
        }
    }

    None
}

/// `XcursorLibraryLoadImages`: the images of the cursor `file` of `theme` (inheriting themes included), then of
/// the theme "default"; the name of the result is `file`.
pub fn library_load_images(
    search: &ThemeSearch,
    file: &str,
    theme: Option<&str>,
    size: i32,
) -> Option<XcursorImages> {
    let mut path = theme.and_then(|t| scan_theme(search, t, file));
    if path.is_none() {
        path = scan_theme(search, "default", file);
    }

    let mut images = filename_load_images(path?, size)?;
    images.name = Some(file.to_string());
    Some(images)
}

/// `XcursorLibraryLoadImage`: the single image of the cursor nearest to `size`.
pub fn library_load_image(
    search: &ThemeSearch,
    file: &str,
    theme: Option<&str>,
    size: i32,
) -> Option<XcursorImage> {
    library_load_images(search, file, theme, size)?
        .images
        .into_iter()
        .next()
}

/// The names of the X11 cursor font shapes, in the order of their glyph numbers (each glyph number is twice the index).
pub const STANDARD_NAMES: [&str; 77] = [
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

/// `XcursorLibraryShape`: the name of a cursor font glyph number (`2 * index` in [`STANDARD_NAMES`]).
pub fn library_shape(shape: i32) -> Option<&'static str> {
    if shape < 0 {
        return None;
    }

    STANDARD_NAMES.get((shape >> 1) as usize).copied()
}

/// `XcursorShapeLoadImages`: the images of a cursor font shape of `theme`.
pub fn shape_load_images(
    search: &ThemeSearch,
    shape: i32,
    theme: Option<&str>,
    size: i32,
) -> Option<XcursorImages> {
    let name = library_shape(shape)?;
    library_load_images(search, name, theme, size)
}
