// HyperWM tests of the Xcursor reader (`hyperwm_xcursor`). The
// expectations come from the Xcursor(3) file format (header, table of
// contents, chunks, nominal sizes), the X11 cursor font glyph numbers
// (cursorfont.h) and the theme search rules of libXcursor documented in
// Xcursor(3) (search path, `~`, `Inherits` in index.theme, the "default" theme).
// Test files are assembled below byte by byte, independently of the writer.

use std::path::{Path, PathBuf};

use hyperwm_xcursor::*;

/// A fresh, empty directory `CARGO_TARGET_TMPDIR/<name>`.
fn tmp_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const IMAGE_TYPE: u32 = 0xfffd_0002;
const COMMENT_TYPE: u32 = 0xfffe_0001;

fn le(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// One image: nominal size, width, height, xhot, yhot, delay and the ARGB pixels.
struct Img {
    nominal: u32,
    w: u32,
    h: u32,
    xhot: u32,
    yhot: u32,
    delay: u32,
    px: Vec<u32>,
}

fn img(nominal: u32, w: u32, h: u32, xhot: u32, yhot: u32, delay: u32, fill: u32) -> Img {
    Img {
        nominal,
        w,
        h,
        xhot,
        yhot,
        delay,
        px: (0..w * h).map(|i| fill.wrapping_add(i)).collect(),
    }
}

/// A file with the given images and (kind, text) comments: header, TOC (comments first, then images), chunks.
fn build(images: &[Img], comments: &[(u32, &str)]) -> Vec<u8> {
    let ntoc = (images.len() + comments.len()) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"Xcur");
    le(&mut out, 16);
    le(&mut out, 0x10000);
    le(&mut out, ntoc);

    let mut pos = 16 + 12 * ntoc;
    for (kind, text) in comments {
        le(&mut out, COMMENT_TYPE);
        le(&mut out, *kind);
        le(&mut out, pos);
        pos += 20 + text.len() as u32;
    }
    for i in images {
        le(&mut out, IMAGE_TYPE);
        le(&mut out, i.nominal);
        le(&mut out, pos);
        pos += 36 + 4 * i.w * i.h;
    }

    for (kind, text) in comments {
        for v in [20, COMMENT_TYPE, *kind, 1, text.len() as u32] {
            le(&mut out, v);
        }
        out.extend_from_slice(text.as_bytes());
    }
    for i in images {
        for v in [
            36, IMAGE_TYPE, i.nominal, 1, i.w, i.h, i.xhot, i.yhot, i.delay,
        ] {
            le(&mut out, v);
        }
        for p in &i.px {
            le(&mut out, *p);
        }
    }
    out
}

#[test]
fn reads_header_toc_and_images() {
    let data = build(
        &[
            img(24, 2, 3, 1, 2, 50, 0xff00_0000),
            img(32, 4, 4, 0, 4, 0, 0x8000_0000),
        ],
        &[],
    );
    let all = file_load_all_images(&data).unwrap();

    assert_eq!(all.images.len(), 2);
    let a = &all.images[0];
    assert_eq!(
        (
            a.version, a.size, a.width, a.height, a.xhot, a.yhot, a.delay
        ),
        (1, 24, 2, 3, 1, 2, 50)
    );
    assert_eq!(
        a.pixels,
        [
            0xff00_0000,
            0xff00_0001,
            0xff00_0002,
            0xff00_0003,
            0xff00_0004,
            0xff00_0005
        ]
    );

    let b = &all.images[1];
    assert_eq!(
        (b.size, b.width, b.height, b.xhot, b.yhot, b.delay),
        (32, 4, 4, 0, 4, 0)
    );
    assert_eq!(b.pixels.len(), 16);
    assert_eq!(b.pixels[15], 0x8000_000f);
    assert_eq!(all.name, None);
}

#[test]
fn the_best_nominal_size_is_the_nearest() {
    let data = build(
        &[
            img(24, 2, 2, 0, 0, 0, 0),
            img(32, 3, 3, 0, 0, 0, 0),
            img(48, 4, 4, 0, 0, 0, 0),
        ],
        &[],
    );
    let size_for = |wanted: i32| file_load_images(&data, wanted).map(|i| i.images[0].size);

    assert_eq!(size_for(24), Some(24));
    assert_eq!(size_for(30), Some(32)); // |32 - 30| = 2 < |24 - 30| = 6
    assert_eq!(size_for(28), Some(24)); // 4 vs 4: a tie keeps the first (the comparison is strict)
    assert_eq!(size_for(40), Some(32)); // 8 vs 8: a tie keeps the first
    assert_eq!(size_for(41), Some(48));
    assert_eq!(size_for(0), Some(24));
    assert_eq!(size_for(1000), Some(48));
    // a negative size is refused
    assert_eq!(size_for(-1), None);
}

#[test]
fn an_animation_is_every_image_of_the_best_size_in_file_order() {
    let data = build(
        &[
            img(24, 2, 2, 0, 0, 10, 0x1100_0000),
            img(48, 4, 4, 0, 0, 0, 0),
            img(24, 2, 2, 0, 0, 20, 0x2200_0000),
            img(24, 2, 2, 0, 0, 30, 0x3300_0000),
        ],
        &[],
    );

    let images = file_load_images(&data, 24).unwrap();
    assert_eq!(
        images.images.iter().map(|i| i.delay).collect::<Vec<_>>(),
        [10, 20, 30]
    );
    assert_eq!(
        images
            .images
            .iter()
            .map(|i| i.pixels[0])
            .collect::<Vec<_>>(),
        [0x1100_0000, 0x2200_0000, 0x3300_0000]
    );

    let images = file_load_images(&data, 48).unwrap();
    assert_eq!(images.images.len(), 1);

    // all images ignores sizes
    assert_eq!(file_load_all_images(&data).unwrap().images.len(), 4);
}

#[test]
fn comments_are_read_and_skipped_by_the_image_loaders() {
    let data = build(
        &[img(16, 1, 1, 0, 0, 0, 0xff00_00ff)],
        &[(1, "(c) someone"), (2, "MIT"), (3, "anything else \u{e9}")],
    );

    let file = file_load(&data).unwrap();
    assert_eq!(file.images.images.len(), 1);
    assert_eq!(
        file.comments,
        [
            XcursorComment {
                comment_type: 1,
                comment: "(c) someone".into()
            },
            XcursorComment {
                comment_type: 2,
                comment: "MIT".into()
            },
            XcursorComment {
                comment_type: 3,
                comment: "anything else \u{e9}".into()
            }
        ]
    );

    assert_eq!(file_load_images(&data, 16).unwrap().images.len(), 1);
    assert_eq!(
        file_load_all_images(&data).unwrap().images[0].pixels,
        [0xff00_00ff]
    );
}

#[test]
fn a_file_with_no_images() {
    let data = build(&[], &[(1, "only a comment")]);
    assert_eq!(file_load_images(&data, 24), None);
    // all images of a file without any is an empty set (not an error)
    assert_eq!(file_load_all_images(&data).unwrap().images.len(), 0);
}

#[test]
fn a_longer_file_header_is_skipped() {
    // the header length field says 20: four bytes of padding come before the table of contents
    let plain = build(&[img(24, 1, 1, 0, 0, 7, 0xff11_2233)], &[]);
    let mut v = plain[..4].to_vec();
    le(&mut v, 20);
    v.extend_from_slice(&plain[8..16]);
    le(&mut v, 0xdead_beef); // padding
    // the table entry's position and everything after it move by 4 bytes
    let (typ, sub, pos) = (
        u32::from_le_bytes(plain[16..20].try_into().unwrap()),
        u32::from_le_bytes(plain[20..24].try_into().unwrap()),
        u32::from_le_bytes(plain[24..28].try_into().unwrap()),
    );
    le(&mut v, typ);
    le(&mut v, sub);
    le(&mut v, pos + 4);
    v.extend_from_slice(&plain[28..]);

    let images = file_load_images(&v, 24).unwrap();
    assert_eq!(
        (images.images[0].delay, images.images[0].pixels[0]),
        (7, 0xff11_2233)
    );
}

#[test]
fn broken_files_are_rejected() {
    let good = build(&[img(24, 2, 2, 1, 1, 0, 0)], &[(1, "c")]);
    assert!(file_load(&good).is_some());

    // not an Xcursor file
    assert!(file_load_images(b"", 24).is_none());
    assert!(file_load_images(b"Xcur", 24).is_none());
    let mut bad = good.clone();
    bad[0] = b'x';
    assert!(file_load(&bad).is_none());

    // a header shorter than the 16 bytes it must have
    let mut bad = good.clone();
    bad[4..8].copy_from_slice(&8u32.to_le_bytes());
    assert!(file_load(&bad).is_none());

    // more table entries than allowed, and a table that runs past the end
    let mut bad = good.clone();
    bad[12..16].copy_from_slice(&0x10001u32.to_le_bytes());
    assert!(file_load(&bad).is_none());
    let mut bad = good.clone();
    bad[12..16].copy_from_slice(&1000u32.to_le_bytes());
    assert!(file_load(&bad).is_none());

    // truncated pixel data
    assert!(file_load(&good[..good.len() - 1]).is_none());
    assert!(file_load_images(&good[..good.len() - 1], 24).is_none());

    // the TOC entry says one thing, the chunk another (type, subtype)
    let image_toc = 16 + 12; // second entry (the comment is first)
    let mut bad = good.clone();
    bad[image_toc + 4..image_toc + 8].copy_from_slice(&32u32.to_le_bytes());
    assert!(file_load(&bad).is_none());
    let mut bad = good.clone();
    let chunk =
        u32::from_le_bytes(good[image_toc + 8..image_toc + 12].try_into().unwrap()) as usize;
    bad[chunk + 4..chunk + 8].copy_from_slice(&COMMENT_TYPE.to_le_bytes());
    assert!(file_load(&bad).is_none());

    // image field checks: zero or oversized dimensions, hotspot outside the image, chunk header too short
    for (field, value) in [
        (16, 0u32),
        (20, 0),
        (16, 0x8000),
        (20, 0x8000),
        (24, 3),
        (28, 3),
        (0, 20),
    ] {
        let mut bad = good.clone();
        bad[chunk + field..chunk + field + 4].copy_from_slice(&value.to_le_bytes());
        assert!(file_load(&bad).is_none(), "field at +{field} = {value}");
    }
    // a hotspot on the border (== the size) is fine
    let mut ok = good.clone();
    ok[chunk + 24..chunk + 28].copy_from_slice(&2u32.to_le_bytes());
    assert_eq!(file_load(&ok).unwrap().images.images[0].xhot, 2);

    // a comment longer than allowed
    let mut bad = good.clone();
    let comment = u32::from_le_bytes(good[16 + 8..16 + 12].try_into().unwrap()) as usize;
    bad[comment + 16..comment + 20].copy_from_slice(&(0x10_0001u32).to_le_bytes());
    assert!(file_load(&bad).is_none());

    // one broken image fails loading the images of a size, others of that size notwithstanding
    let two = build(&[img(24, 2, 2, 0, 0, 0, 0), img(24, 2, 2, 0, 0, 0, 0)], &[]);
    assert!(file_load_images(&two, 24).is_some());
    assert!(file_load_images(&two[..two.len() - 4], 24).is_none());
}

#[test]
fn save_makes_the_documented_layout_and_round_trips() {
    let images = vec![
        XcursorImage {
            version: 1,
            size: 24,
            width: 2,
            height: 1,
            xhot: 1,
            yhot: 0,
            delay: 9,
            pixels: vec![0xff00_ff00, 0x1234_5678],
        },
        XcursorImage {
            version: 1,
            size: 48,
            width: 1,
            height: 2,
            xhot: 0,
            yhot: 1,
            delay: 0,
            pixels: vec![1, 2],
        },
    ];
    let comments = vec![XcursorComment {
        comment_type: 2,
        comment: "license text".into(),
    }];

    let bytes = file_save(&images, &comments).unwrap();

    // byte for byte what the format describes (built by the independent builder)
    let expected = build(
        &[
            Img {
                nominal: 24,
                w: 2,
                h: 1,
                xhot: 1,
                yhot: 0,
                delay: 9,
                px: vec![0xff00_ff00, 0x1234_5678],
            },
            Img {
                nominal: 48,
                w: 1,
                h: 2,
                xhot: 0,
                yhot: 1,
                delay: 0,
                px: vec![1, 2],
            },
        ],
        &[(2, "license text")],
    );
    assert_eq!(bytes, expected);

    let back = file_load(&bytes).unwrap();
    assert_eq!(back.images.images, images);
    assert_eq!(back.comments, comments);

    // refused: an image whose pixel count does not match, zero size, too big
    let mut bad = images[0].clone();
    bad.pixels.pop();
    assert!(file_save(&[bad], &[]).is_none());
    let mut bad = images[0].clone();
    bad.width = 0;
    bad.pixels.clear();
    assert!(file_save(&[bad], &[]).is_none());
    let mut bad = images[0].clone();
    bad.width = 0x8000;
    assert!(file_save(&[bad], &[]).is_none());
    assert!(
        file_save(
            &[],
            &[XcursorComment {
                comment_type: 1,
                comment: "x".repeat(0x10_0001)
            }]
        )
        .is_none()
    );
}

#[test]
fn glyph_numbers_name_the_standard_cursors() {
    assert_eq!(STANDARD_NAMES.len(), 77);

    // glyph numbers of X11's cursorfont.h
    for (glyph, name) in [
        (0, "X_cursor"),
        (2, "arrow"),
        (30, "cross"),
        (34, "crosshair"),
        (52, "fleur"),
        (60, "hand2"),
        (68, "left_ptr"),
        (88, "pirate"),
        (90, "plus"),
        (92, "question_arrow"),
        (108, "sb_h_double_arrow"),
        (116, "sb_v_double_arrow"),
        (134, "top_left_corner"),
        (150, "watch"),
        (152, "xterm"),
    ] {
        assert_eq!(library_shape(glyph), Some(name), "glyph {glyph}");
    }

    // an odd number names the same cursor as the even one below it (the glyph's mask)
    assert_eq!(library_shape(69), Some("left_ptr"));
    // past the table and negative
    assert_eq!(library_shape(154), None);
    assert_eq!(library_shape(-2), None);

    // names are unique
    let mut names: Vec<_> = STANDARD_NAMES.to_vec();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 77);
}

#[test]
fn library_path_is_the_environment_or_the_default() {
    assert_eq!(
        library_path_with(None),
        "~/.local/share/icons:~/.icons:/usr/share/icons:/usr/share/pixmaps"
    );
    assert_eq!(library_path_with(Some("/a:/b")), "/a:/b");
    assert_eq!(library_path_with(Some("")), "");
}

// --- theme search ---

fn write_cursor(root: &Path, theme: &str, name: &str, data: &[u8]) {
    let dir = root.join(theme).join("cursors");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), data).unwrap();
}

fn tagged(tag: u32) -> Vec<u8> {
    build(&[img(24, 1, 1, 0, 0, tag, 0xff00_0000 | tag)], &[])
}

fn tag_of(images: Option<XcursorImages>) -> Option<u32> {
    images.map(|i| i.images[0].delay)
}

#[test]
fn a_theme_is_searched_in_every_directory_in_order() {
    let root = tmp_dir("xcursor_search_order");
    let (a, b) = (root.join("a"), root.join("b"));
    write_cursor(&b, "T", "left_ptr", &tagged(2));
    let search = ThemeSearch::new(format!("{}:{}", a.display(), b.display()), None);

    assert_eq!(
        tag_of(library_load_images(&search, "left_ptr", Some("T"), 24)),
        Some(2)
    );

    // the first directory that has the file wins
    write_cursor(&a, "T", "left_ptr", &tagged(1));
    assert_eq!(
        tag_of(library_load_images(&search, "left_ptr", Some("T"), 24)),
        Some(1)
    );

    // the result carries the cursor name
    assert_eq!(
        library_load_images(&search, "left_ptr", Some("T"), 24)
            .unwrap()
            .name
            .as_deref(),
        Some("left_ptr")
    );

    // a cursor the theme does not have
    assert!(library_load_images(&search, "nothing", Some("T"), 24).is_none());
    // empty entries in the path are skipped
    let search = ThemeSearch::new(format!(":{}::", a.display()), None);
    assert_eq!(
        tag_of(library_load_images(&search, "left_ptr", Some("T"), 24)),
        Some(1)
    );
}

#[test]
fn a_leading_tilde_is_the_home_directory() {
    let root = tmp_dir("xcursor_tilde");
    let home = root.join("home");
    write_cursor(&home.join(".icons"), "T", "left_ptr", &tagged(5));

    let search = ThemeSearch::new("~/.local/share/icons:~/.icons", Some(home.clone()));
    assert_eq!(
        tag_of(library_load_images(&search, "left_ptr", Some("T"), 24)),
        Some(5)
    );

    // without a home the entries with "~" are skipped
    let search = ThemeSearch::new("~/.icons", None);
    assert!(library_load_images(&search, "left_ptr", Some("T"), 24).is_none());
}

#[test]
fn inherited_themes_are_searched_after_the_theme() {
    let root = tmp_dir("xcursor_inherits");
    let icons = root.join("icons");

    // Child inherits Parent and Other (separators: a comma and spaces); Parent inherits Grand
    std::fs::create_dir_all(icons.join("Child")).unwrap();
    std::fs::write(
        icons.join("Child/index.theme"),
        "[Icon Theme]\nName=Child\nInherits = Parent,  Other\n",
    )
    .unwrap();
    std::fs::create_dir_all(icons.join("Parent")).unwrap();
    std::fs::write(
        icons.join("Parent/index.theme"),
        "[Icon Theme]\nInherits=Grand;\n",
    )
    .unwrap();
    write_cursor(&icons, "Grand", "from_grand", &tagged(30));
    write_cursor(&icons, "Other", "from_other", &tagged(40));
    write_cursor(&icons, "Parent", "from_parent", &tagged(20));
    write_cursor(&icons, "Child", "own", &tagged(10));
    // a cursor in several: the theme itself wins, then its parents in order
    write_cursor(&icons, "Parent", "shared", &tagged(21));
    write_cursor(&icons, "Other", "shared", &tagged(41));
    write_cursor(&icons, "Grand", "shared", &tagged(31));

    let search = ThemeSearch::new(icons.to_str().unwrap(), None);
    let load = |name: &str| tag_of(library_load_images(&search, name, Some("Child"), 24));

    assert_eq!(load("own"), Some(10));
    assert_eq!(load("from_parent"), Some(20));
    assert_eq!(load("from_other"), Some(40));
    assert_eq!(load("from_grand"), Some(30));
    // the parent (and its ancestors) are searched before the next inherited theme
    assert_eq!(load("shared"), Some(21));
    assert_eq!(load("nothing"), None);
}

#[test]
fn the_default_theme_is_the_last_resort() {
    let root = tmp_dir("xcursor_default");
    let icons = root.join("icons");
    write_cursor(&icons, "default", "left_ptr", &tagged(8));
    write_cursor(&icons, "Mine", "hand2", &tagged(9));
    let search = ThemeSearch::new(icons.to_str().unwrap(), None);

    // missing in the theme, found in "default"
    assert_eq!(
        tag_of(library_load_images(&search, "left_ptr", Some("Mine"), 24)),
        Some(8)
    );
    assert_eq!(
        tag_of(library_load_images(&search, "left_ptr", None, 24)),
        Some(8)
    );
    assert_eq!(
        tag_of(library_load_images(
            &search,
            "left_ptr",
            Some("Unknown theme"),
            24
        )),
        Some(8)
    );
    // the theme's own file is preferred
    assert_eq!(
        tag_of(library_load_images(&search, "hand2", Some("Mine"), 24)),
        Some(9)
    );
    assert_eq!(
        tag_of(library_load_images(&search, "hand2", None, 24)),
        None
    );
}

#[test]
fn inheritance_cycles_end() {
    let root = tmp_dir("xcursor_cycle");
    let icons = root.join("icons");
    std::fs::create_dir_all(icons.join("A")).unwrap();
    std::fs::create_dir_all(icons.join("B")).unwrap();
    std::fs::write(icons.join("A/index.theme"), "Inherits=B\n").unwrap();
    std::fs::write(icons.join("B/index.theme"), "Inherits=A\n").unwrap();
    write_cursor(&icons, "B", "x", &tagged(3));

    let search = ThemeSearch::new(icons.to_str().unwrap(), None);
    assert_eq!(
        tag_of(library_load_images(&search, "x", Some("A"), 24)),
        Some(3)
    );
    assert!(library_load_images(&search, "y", Some("A"), 24).is_none());
}

#[test]
fn theme_inherits_parsing() {
    let dir = tmp_dir("xcursor_inherits_parsing");
    let f = |text: &str| {
        std::fs::write(dir.join("index.theme"), text).unwrap();
        theme_inherits(dir.join("index.theme"))
    };

    assert_eq!(f("Inherits=a"), ["a"]);
    assert_eq!(f("Inherits = a,b;c d\te"), ["a", "b", "c", "d", "e"]);
    assert_eq!(
        f("[Icon Theme]\nName=x\nInherits=one\nInherits=two\n"),
        ["one"]
    );
    assert_eq!(f("Inherits=\n"), Vec::<String>::new());
    // the key has to start the line and be followed by '='
    assert_eq!(f(" Inherits=a\n"), Vec::<String>::new());
    assert_eq!(f("InheritsFrom=a\nInherits a\n"), Vec::<String>::new());
    assert_eq!(f("# Inherits=a\n"), Vec::<String>::new());
    assert_eq!(f("Inherits=a\r\n"), ["a"]);

    assert_eq!(theme_inherits(dir.join("missing")), Vec::<String>::new());
}

#[test]
fn shape_numbers_load_by_name() {
    let root = tmp_dir("xcursor_shape");
    let icons = root.join("icons");
    write_cursor(&icons, "T", "left_ptr", &tagged(68));
    write_cursor(&icons, "T", "watch", &tagged(150));
    let search = ThemeSearch::new(icons.to_str().unwrap(), None);

    assert_eq!(
        tag_of(shape_load_images(&search, 68, Some("T"), 24)),
        Some(68)
    );
    assert_eq!(
        tag_of(shape_load_images(&search, 150, Some("T"), 24)),
        Some(150)
    );
    assert!(
        shape_load_images(&search, 2, Some("T"), 24).is_none(),
        "arrow is not in the theme"
    );
    assert!(shape_load_images(&search, 1000, Some("T"), 24).is_none());
    assert!(shape_load_images(&search, -4, Some("T"), 24).is_none());
}

#[test]
fn loading_by_file_name_and_the_size_choice() {
    let root = tmp_dir("xcursor_files");
    let data = build(
        &[
            img(24, 2, 2, 0, 0, 0, 0xff00_0000),
            img(48, 4, 4, 0, 0, 0, 0xff00_0000),
        ],
        &[(1, "c")],
    );
    let path = root.join("cursor");
    std::fs::write(&path, &data).unwrap();

    assert_eq!(filename_load_images(&path, 30).unwrap().images[0].size, 24);
    assert_eq!(filename_load_images(&path, 40).unwrap().images[0].size, 48);
    assert_eq!(filename_load_images(&path, 36).unwrap().images[0].size, 24); // 12 vs 12: the tie keeps the first
    assert_eq!(filename_load_all_images(&path).unwrap().images.len(), 2);
    assert_eq!(filename_load(&path).unwrap().comments.len(), 1);
    assert!(filename_load_images(root.join("missing"), 24).is_none());

    // a directory or an unreadable thing is not a cursor
    assert!(filename_load_images(&root, 24).is_none());
}

#[test]
fn a_theme_directory_that_is_a_file_stops_the_search_for_that_name() {
    // fopen of a directory succeeds on Linux but cannot be read: the theme "has" the cursor and
    // loading it fails (libXcursor does not go on searching)
    let root = tmp_dir("xcursor_dir_cursor");
    let icons = root.join("icons");
    std::fs::create_dir_all(icons.join("T/cursors/left_ptr")).unwrap();
    write_cursor(&icons, "default", "left_ptr", &tagged(1));
    let search = ThemeSearch::new(icons.to_str().unwrap(), None);

    assert!(library_load_images(&search, "left_ptr", Some("T"), 24).is_none());
}

#[test]
fn library_load_image_returns_one_image() {
    let root = tmp_dir("xcursor_one_image");
    let icons = root.join("icons");
    let data = build(
        &[
            img(24, 1, 1, 0, 0, 1, 0xff00_0001),
            img(24, 1, 1, 0, 0, 2, 0xff00_0002),
        ],
        &[],
    );
    write_cursor(&icons, "T", "anim", &data);
    let search = ThemeSearch::new(icons.to_str().unwrap(), None);

    assert_eq!(
        library_load_image(&search, "anim", Some("T"), 24)
            .unwrap()
            .delay,
        1
    );
    assert!(library_load_image(&search, "none", Some("T"), 24).is_none());
}
