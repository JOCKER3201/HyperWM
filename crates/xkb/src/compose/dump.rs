// Ported from libxkbcommon 1.13.2 (MIT):
//   src/compose/dump.h
//   src/compose/dump.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: FILE* becomes `&mut dyn Write`; an I/O error is reported as `false`.

//! Dump of a Compose table in the Compose file syntax.

use std::io::Write;

use crate::compose::escape::escape_utf8_string_literal;
use crate::compose::table::{
    ComposeTable, ComposeTableEntry, xkb_compose_table_entry_keysym,
    xkb_compose_table_entry_sequence, xkb_compose_table_entry_utf8, xkb_compose_table_iterator_new,
    xkb_compose_table_iterator_next,
};
use crate::keysym::xkb_keysym_get_name;
use crate::xkbcommon::xkbcommon_keysyms::XKB_KEY_NoSymbol;

/// `print_compose_table_entry`.
pub fn print_compose_table_entry(file: &mut dyn Write, entry: &ComposeTableEntry) -> bool {
    write_entry(file, entry).is_ok()
}

fn write_entry(file: &mut dyn Write, entry: &ComposeTableEntry) -> std::io::Result<()> {
    let syms = xkb_compose_table_entry_sequence(entry);
    let nsyms = syms.len();
    for (i, &sym) in syms.iter().enumerate() {
        write!(file, "<{}>", xkb_keysym_get_name(sym).unwrap_or_default())?;
        if i + 1 < nsyms {
            write!(file, " ")?;
        }
    }
    write!(file, " : ")?;
    let utf8 = xkb_compose_table_entry_utf8(entry);
    if !utf8.is_empty() {
        write!(file, " \"{}\"", escape_utf8_string_literal(utf8))?;
    }
    let keysym = xkb_compose_table_entry_keysym(entry);
    if keysym != XKB_KEY_NoSymbol {
        write!(file, " {}", xkb_keysym_get_name(keysym).unwrap_or_default())?;
    }
    writeln!(file)
}

/// `xkb_compose_table_dump`.
pub fn xkb_compose_table_dump(file: &mut dyn Write, table: &std::rc::Rc<ComposeTable>) -> bool {
    let Some(mut iter) = xkb_compose_table_iterator_new(table) else {
        return false;
    };

    let mut ok = true;
    while let Some(entry) = xkb_compose_table_iterator_next(&mut iter) {
        if !print_compose_table_entry(file, entry) {
            ok = false;
            break;
        }
    }
    ok
}
