// Ported from libxkbcommon 1.13.2 (MIT):
//   src/rmlvo.h
//   src/rmlvo.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the builder is an owned value (`Clone` is `xkb_rmlvo_builder_ref`, `Drop` is `unref`);
// PORT: darray becomes Vec and strdup'ed strings become String.
// PORT: xkb_rmlvo_builder_to_rules_names returns a RuleNames (owned strings); `buf_size` keeps
// PORT: upstream's output-buffer capacity check (callers pass the size of upstream's text buffer).

//! The RMLVO builder (`xkb_rmlvo_builder`).

use std::rc::Rc;

use crate::context::Context;
use crate::keymap::XKB_MAX_GROUPS;
use crate::messages_codes::XKB_ERROR_UNSUPPORTED_GROUP_INDEX;
use crate::xkbcommon::xkbcommon::{LayoutIndex, RmlvoBuilderFlags, RuleNames, XKB_LAYOUT_INVALID};
use crate::xkbcomp::rules::OPTIONS_GROUP_SPECIFIER_PREFIX;

/// RMLVO components mask (`enum RMLVO`).
pub type Rmlvo = u32;
pub const RMLVO_RULES: Rmlvo = 1 << 0;
pub const RMLVO_MODEL: Rmlvo = 1 << 1;
pub const RMLVO_LAYOUT: Rmlvo = 1 << 2;
pub const RMLVO_VARIANT: Rmlvo = 1 << 3;
pub const RMLVO_OPTIONS: Rmlvo = 1 << 4;

/// `struct xkb_rmlvo_builder_layout`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RmlvoBuilderLayout {
    pub layout: String,
    pub variant: Option<String>,
}

/// `struct xkb_rmlvo_builder_option`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RmlvoBuilderOption {
    pub option: String,
    pub layout: LayoutIndex,
}

/// `struct xkb_rmlvo_builder`.
#[derive(Clone, Debug)]
pub struct RmlvoBuilder {
    pub rules: Option<String>,
    pub model: Option<String>,
    pub layouts: Vec<RmlvoBuilderLayout>,
    pub options: Vec<RmlvoBuilderOption>,
    pub ctx: Rc<Context>,
}

/// `xkb_rmlvo_builder_new`.
pub fn xkb_rmlvo_builder_new(
    context: &Rc<Context>,
    rules: Option<&str>,
    model: Option<&str>,
    _flags: RmlvoBuilderFlags,
) -> Option<RmlvoBuilder> {
    Some(RmlvoBuilder {
        ctx: context.clone(),
        rules: rules.map(str::to_owned),
        model: model.map(str::to_owned),
        layouts: Vec::new(),
        options: Vec::new(),
    })
}

/// `xkb_rmlvo_builder_append_layout`.
pub fn xkb_rmlvo_builder_append_layout(
    rmlvo: &mut RmlvoBuilder,
    layout: &str,
    variant: Option<&str>,
    options: Option<&[&str]>,
) -> bool {
    let idx = rmlvo.layouts.len() as LayoutIndex;

    if idx >= XKB_MAX_GROUPS {
        log_err!(
            rmlvo.ctx,
            XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
            "Maximum layout count reached: {}; cannot add layout \"{}({})\" to the RMLVO builder.\n",
            XKB_ERROR_UNSUPPORTED_GROUP_INDEX,
            layout,
            variant.unwrap_or("")
        );
        return false;
    }

    // Append layout entry
    rmlvo.layouts.push(RmlvoBuilderLayout {
        layout: layout.to_owned(),
        variant: variant.map(str::to_owned),
    });

    // Append layout-specific options entries
    for option in options.unwrap_or(&[]) {
        rmlvo.options.push(RmlvoBuilderOption {
            option: (*option).to_owned(),
            layout: idx,
        });
    }

    true
}

/// `xkb_rmlvo_builder_append_option`.
pub fn xkb_rmlvo_builder_append_option(rmlvo: &mut RmlvoBuilder, option: Option<&str>) -> bool {
    let Some(option) = option else {
        return false;
    };

    // Check for previous entry
    for prev in &rmlvo.options {
        if prev.layout == XKB_LAYOUT_INVALID && prev.option == option {
            return true;
        }
    }

    // Append new entry
    rmlvo.options.push(RmlvoBuilderOption {
        option: option.to_owned(),
        layout: XKB_LAYOUT_INVALID,
    });
    true
}

/// `xkb_rmlvo_builder_ref`.
pub fn xkb_rmlvo_builder_ref(rmlvo: &RmlvoBuilder) -> RmlvoBuilder {
    rmlvo.clone()
}

/// `xkb_rmlvo_builder_unref`.
pub fn xkb_rmlvo_builder_unref(rmlvo: RmlvoBuilder) {
    drop(rmlvo);
}

/// Append `text` to `out` while `buf_size` bytes remain, like `snprintf` into a buffer:
/// fails (`false`) when the text, including a terminating NUL, does not fit.
fn append_counted(out: &mut String, buf_size: &mut usize, text: &str) -> bool {
    if text.len() >= *buf_size {
        return false;
    }
    *buf_size -= text.len();
    out.push_str(text);
    true
}

/// `xkb_rmlvo_builder_to_rules_names`. `buf_size` is the capacity of upstream's output
/// buffer; `None` is returned when the strings do not fit.
///
/// NOTE: the converse function, `xkb_rules_names_to_rmlvo_builder`, is currently only used
/// in tests (see `tests/common`).
pub fn xkb_rmlvo_builder_to_rules_names(
    builder: &RmlvoBuilder,
    mut buf_size: usize,
) -> Option<RuleNames> {
    let mut layout = String::new();
    for (k, l) in builder.layouts.iter().enumerate() {
        if k > 0 && !append_counted(&mut layout, &mut buf_size, ",") {
            return None;
        }
        if !append_counted(&mut layout, &mut buf_size, &l.layout) {
            return None;
        }
    }
    if buf_size <= 1 {
        return None;
    }
    // Terminating NUL
    buf_size -= 1;

    let mut variant = String::new();
    for (k, l) in builder.layouts.iter().enumerate() {
        if k > 0 && !append_counted(&mut variant, &mut buf_size, ",") {
            return None;
        }
        if !append_counted(
            &mut variant,
            &mut buf_size,
            l.variant.as_deref().unwrap_or(""),
        ) {
            return None;
        }
    }
    if buf_size <= 1 {
        return None;
    }
    buf_size -= 1;

    let mut options = String::new();
    for (k, o) in builder.options.iter().enumerate() {
        if k > 0 && !append_counted(&mut options, &mut buf_size, ",") {
            return None;
        }
        if !append_counted(&mut options, &mut buf_size, &o.option) {
            return None;
        }
        if o.layout != XKB_LAYOUT_INVALID {
            let spec = format!("{}{}", OPTIONS_GROUP_SPECIFIER_PREFIX as char, o.layout);
            if !append_counted(&mut options, &mut buf_size, &spec) {
                return None;
            }
        }
    }
    if buf_size == 0 {
        return None;
    }

    Some(RuleNames {
        rules: builder.rules.clone(),
        model: builder.model.clone(),
        layout: Some(layout),
        variant: Some(variant),
        options: Some(options),
    })
}
