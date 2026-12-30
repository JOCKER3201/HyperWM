// Ported from libxkbcommon 1.13.2 (MIT):
//   test/filecomp.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the stdin cases call the API with no file (`None`) or an unreadable file handle.

use std::fs::File;
use std::path::PathBuf;
use std::rc::Rc;

use hyperwm_xkb::context::*;
use hyperwm_xkb::keymap::xkb_keymap_new_from_file;
use hyperwm_xkb::*;

fn test_get_path(rel: &str) -> PathBuf {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("tests");
    path.push("data");
    if !rel.is_empty() {
        path.push(rel);
    }
    path
}

fn test_get_context() -> Rc<Context> {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .expect("context");
    assert!(xkb_context_include_path_append(&ctx, &test_get_path("").to_string_lossy()) != 0);
    ctx
}

fn test_file(ctx: &Rc<Context>, path_rel: &str) -> bool {
    let Ok(mut file) = File::open(test_get_path(path_rel)) else {
        return false;
    };
    xkb_keymap_new_from_file(
        ctx,
        Some(&mut file),
        XKB_KEYMAP_FORMAT_TEXT_V1,
        XKB_KEYMAP_COMPILE_NO_FLAGS,
    )
    .is_some()
}

#[test]
fn filecomp() {
    let ctx = test_get_context();

    assert!(test_file(&ctx, "keymaps/basic.xkb"));
    assert!(test_file(&ctx, "keymaps/comprehensive-plus-geom.xkb"));
    assert!(test_file(&ctx, "keymaps/no-types.xkb"));
    assert!(test_file(&ctx, "keymaps/quartz.xkb"));
    assert!(test_file(&ctx, "keymaps/no-aliases.xkb"));
    assert!(test_file(&ctx, "keymaps/modmap-none.xkb"));
    assert!(test_file(&ctx, "keymaps/invalid-escape-sequence.xkb"));

    assert!(!test_file(&ctx, "keymaps/divide-by-zero.xkb"));
    assert!(!test_file(&ctx, "keymaps/syntax-error.xkb"));
    assert!(!test_file(&ctx, "keymaps/syntax-error2.xkb"));
    assert!(!test_file(&ctx, "keymaps/empty-symbol-decl.xkb"));
    assert!(!test_file(&ctx, "keymaps/invalid-qualified-type-field.xkb"));
    assert!(!test_file(
        &ctx,
        "keymaps/invalid-qualified-symbols-field.xkb"
    ));
    assert!(!test_file(&ctx, "does not exist"));

    // Test response to invalid flags and formats.
    assert!(xkb_keymap_new_from_file(&ctx, None, XKB_KEYMAP_FORMAT_TEXT_V1, 0).is_none());
    let mut file = File::open(test_get_path("keymaps/basic.xkb")).expect("file");
    assert!(xkb_keymap_new_from_file(&ctx, Some(&mut file), 0, 0).is_none());
    assert!(
        xkb_keymap_new_from_file(&ctx, Some(&mut file), XKB_KEYMAP_USE_ORIGINAL_FORMAT, 0)
            .is_none()
    );
    assert!(xkb_keymap_new_from_file(&ctx, Some(&mut file), 1234, 0).is_none());
    assert!(
        xkb_keymap_new_from_file(
            &ctx,
            Some(&mut file),
            XKB_KEYMAP_FORMAT_TEXT_V1,
            u32::MAX as _
        )
        .is_none()
    );
    assert!(
        xkb_keymap_new_from_file(&ctx, Some(&mut file), XKB_KEYMAP_FORMAT_TEXT_V1, 1234).is_none()
    );
}
