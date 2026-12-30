// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/xkbcomp.c
//   src/xkbcomp/xkbcomp-priv.h
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the text-buffer copies of the RMLVO names used for logging are owned strings.

//! Entry points of the text keymap format.

use std::fs::File;
use std::rc::Rc;

use crate::atom::Atom;
use crate::context::{Context, xkb_atom_text, xkb_context_sanitize_rule_names};
use crate::keymap::{Keymap, KeymapFormatOps, format_max_groups};
use crate::messages_codes::*;
use crate::rmlvo::RmlvoBuilder;
use crate::xkbcommon::xkbcommon::{RuleNames, XKB_LOG_LEVEL_DEBUG};
use crate::xkbcomp::ast::{FILE_TYPE_KEYMAP, XkbFile};
use crate::xkbcomp::ast_build::{XkbFileFromComponents, xkb_file_type_to_string};
use crate::xkbcomp::keymap::CompileKeymap;
use crate::xkbcomp::keymap_dump::text_v1_keymap_get_as_string;
use crate::xkbcomp::rules::{
    ComponentNames, xkb_components_from_rmlvo_builder, xkb_components_from_rules_names,
};
use crate::xkbcomp::scanner::{XkbParseFile, XkbParseString};

/// `xkb_atom_text` formatted for messages: `(null)` for an unknown atom, as printf prints a
/// NULL string.
pub fn atext(ctx: &Context, atom: Atom) -> Rc<str> {
    xkb_atom_text(ctx, atom).unwrap_or_else(|| Rc::from("(null)"))
}

#[allow(non_snake_case)]
pub fn ReportNotArray(ctx: &Context, type_: &str, field: &str, name: &str) -> bool {
    log_err!(
        ctx,
        XKB_ERROR_WRONG_FIELD_TYPE,
        "The {} {} field is not an array; Ignoring illegal assignment in {}\n",
        type_,
        field,
        name
    );
    false
}

#[allow(non_snake_case)]
pub fn ReportShouldBeArray(ctx: &Context, type_: &str, field: &str, name: &str) -> bool {
    log_err!(
        ctx,
        XKB_ERROR_EXPECTED_ARRAY_ENTRY,
        "Missing subscript for {} {}; Ignoring illegal assignment in {}\n",
        type_,
        field,
        name
    );
    false
}

#[allow(non_snake_case)]
pub fn ReportBadType(
    ctx: &Context,
    code: u32,
    type_: &str,
    field: &str,
    name: &str,
    wanted: &str,
) -> bool {
    log_err!(
        ctx,
        code,
        "The {} {} field must be a {}; Ignoring illegal assignment in {}\n",
        type_,
        field,
        wanted,
        name
    );
    false
}

#[allow(non_snake_case)]
pub fn ReportBadField(ctx: &Context, type_: &str, field: &str, name: &str) -> bool {
    log_err!(
        ctx,
        XKB_LOG_MESSAGE_NO_ID,
        "Unknown {} field \"{}\" in {}; Ignoring assignment to unknown field in {}\n",
        type_,
        field,
        name,
        name
    );
    false
}

pub fn safe_map_name(file: &XkbFile) -> &str {
    file.name.as_deref().unwrap_or("(unnamed map)")
}

fn s(o: &Option<String>) -> &str {
    o.as_deref().unwrap_or("(null)")
}

/// `xkb_components_names_from_rules`.
pub fn xkb_components_names_from_rules(
    ctx: &Rc<Context>,
    rmlvo_in: &RuleNames,
    rmlvo_out: Option<&mut RuleNames>,
    components_out: Option<&mut ComponentNames>,
) -> bool {
    // Resolve default RMLVO values. We need a mutable copy of the input.
    let mut rmlvo = rmlvo_in.clone();
    xkb_context_sanitize_rule_names(ctx, &mut rmlvo);

    let has_out = rmlvo_out.is_some();
    if let Some(out) = rmlvo_out {
        // Copy the sanitized RMLVO, if required.
        *out = rmlvo.clone();
    }
    let Some(components_out) = components_out else {
        // KcCGST not required.
        // While RMLVO and KcCGST outputs are both optional, at least one must
        // be provided.
        return has_out;
    };

    // Resolve the RMLVO names to KcCGST components
    *components_out = ComponentNames::default();
    xkb_components_from_rules_names(ctx, &rmlvo, components_out, None)
}

fn compile_keymap_file(keymap: &mut Keymap, file: &XkbFile) -> bool {
    if file.file_type != FILE_TYPE_KEYMAP {
        log_err!(
            keymap.ctx,
            XKB_ERROR_KEYMAP_COMPILATION_FAILED,
            "Cannot compile a {} file alone into a keymap\n",
            xkb_file_type_to_string(file.file_type)
        );
        return false;
    }

    if !CompileKeymap(file, keymap) {
        log_err!(
            keymap.ctx,
            XKB_ERROR_KEYMAP_COMPILATION_FAILED,
            "Failed to compile keymap\n"
        );
        return false;
    }

    true
}

fn compile_components(keymap: &mut Keymap, kccgst: &ComponentNames) -> bool {
    let max_groups = format_max_groups(keymap.format);
    if keymap.num_groups > max_groups {
        keymap.num_groups = max_groups;
    }

    log_dbg!(
        keymap.ctx,
        XKB_LOG_MESSAGE_NO_ID,
        "Compiling from KcCGST: keycodes '{}', types '{}', compat '{}', symbols '{}'\n",
        s(&kccgst.keycodes),
        s(&kccgst.types),
        s(&kccgst.compatibility),
        s(&kccgst.symbols)
    );

    let ctx = keymap.ctx.clone();
    let Some(file) = XkbFileFromComponents(&ctx, kccgst) else {
        log_err!(
            keymap.ctx,
            XKB_ERROR_KEYMAP_COMPILATION_FAILED,
            "Failed to generate parsed XKB file from components\n"
        );
        return false;
    };

    compile_keymap_file(keymap, &file)
}

/// `sizeof(ctx->text_buffer)`.
const TEXT_BUFFER_SIZE: usize = 2048;

fn text_v1_keymap_new_from_rmlvo(keymap: &mut Keymap, rmlvo: &RmlvoBuilder) -> bool {
    if crate::context::xkb_context_get_log_level(&keymap.ctx) >= XKB_LOG_LEVEL_DEBUG {
        let Some(names) =
            crate::rmlvo::xkb_rmlvo_builder_to_rules_names(rmlvo, TEXT_BUFFER_SIZE - 1)
        else {
            return false;
        };
        log_dbg!(
            keymap.ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "Compiling from RMLVO builder: rules '{}', model '{}', layout '{}', variant '{}', options '{}'\n",
            s(&names.rules),
            s(&names.model),
            s(&names.layout),
            s(&names.variant),
            s(&names.options)
        );
    }

    // Resolve the RMLVO components to KcCGST components and get the
    // expected number of layouts
    let mut kccgst = ComponentNames::default();
    let ok = xkb_components_from_rmlvo_builder(rmlvo, &mut kccgst, Some(&mut keymap.num_groups));
    if !ok {
        let Some(names) = crate::rmlvo::xkb_rmlvo_builder_to_rules_names(rmlvo, TEXT_BUFFER_SIZE)
        else {
            return false;
        };
        log_err!(
            keymap.ctx,
            XKB_ERROR_KEYMAP_COMPILATION_FAILED,
            "Couldn't look up rules '{}', model '{}', layout '{}', variant '{}', options '{}'\n",
            s(&names.rules),
            s(&names.model),
            s(&names.layout),
            s(&names.variant),
            s(&names.options)
        );
        return false;
    }

    compile_components(keymap, &kccgst)
}

fn text_v1_keymap_new_from_names(keymap: &mut Keymap, rmlvo: &RuleNames) -> bool {
    log_dbg!(
        keymap.ctx,
        XKB_LOG_MESSAGE_NO_ID,
        "Compiling from RMLVO: rules '{}', model '{}', layout '{}', variant '{}', options '{}'\n",
        s(&rmlvo.rules),
        s(&rmlvo.model),
        s(&rmlvo.layout),
        s(&rmlvo.variant),
        s(&rmlvo.options)
    );

    // Resolve the RMLVO components to KcCGST components and get the
    // expected number of layouts
    let mut kccgst = ComponentNames::default();
    let ctx = keymap.ctx.clone();
    let ok =
        xkb_components_from_rules_names(&ctx, rmlvo, &mut kccgst, Some(&mut keymap.num_groups));
    if !ok {
        log_err!(
            keymap.ctx,
            XKB_ERROR_KEYMAP_COMPILATION_FAILED,
            "Couldn't look up rules '{}', model '{}', layout '{}', variant '{}', options '{}'\n",
            s(&rmlvo.rules),
            s(&rmlvo.model),
            s(&rmlvo.layout),
            s(&rmlvo.variant),
            s(&rmlvo.options)
        );
        return false;
    }

    compile_components(keymap, &kccgst)
}

fn text_v1_keymap_new_from_string(keymap: &mut Keymap, string: &[u8]) -> bool {
    let ctx = keymap.ctx.clone();
    let Some(xkb_file) = XkbParseString(&ctx, string, "(input string)", None) else {
        log_err!(
            keymap.ctx,
            XKB_ERROR_KEYMAP_COMPILATION_FAILED,
            "Failed to parse input xkb string\n"
        );
        return false;
    };

    compile_keymap_file(keymap, &xkb_file)
}

fn text_v1_keymap_new_from_file(keymap: &mut Keymap, file: &mut File) -> bool {
    let ctx = keymap.ctx.clone();
    let Some(xkb_file) = XkbParseFile(&ctx, file, "(unknown file)", None) else {
        log_err!(
            keymap.ctx,
            XKB_ERROR_KEYMAP_COMPILATION_FAILED,
            "Failed to parse input xkb file\n"
        );
        return false;
    };

    compile_keymap_file(keymap, &xkb_file)
}

/// `text_v1_keymap_format_ops`.
pub static TEXT_V1_KEYMAP_FORMAT_OPS: KeymapFormatOps = KeymapFormatOps {
    keymap_new_from_rmlvo: Some(text_v1_keymap_new_from_rmlvo),
    keymap_new_from_names: Some(text_v1_keymap_new_from_names),
    keymap_new_from_string: Some(text_v1_keymap_new_from_string),
    keymap_new_from_file: Some(text_v1_keymap_new_from_file),
    keymap_get_as_string: Some(text_v1_keymap_get_as_string),
};
