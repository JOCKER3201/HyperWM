// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// The picker's data protocol: the lists the portal hands to the picker in
// its environment (screencopy_shared.rs writes them) and the
// `[SELECTION]...` line the picker prints. The picker program itself is
// HyperTK's (`hyperwm-share-picker`); this module is the protocol both sides
// share.
//
// Numbers are parsed by `parse_*` below (no sign, no whitespace, the whole field, no overflow).

/// A window in the picker's window list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowEntry {
    pub id: u32,
    pub window_class: String,
    pub title: String,
}

/// A workspace in the picker's workspace list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceEntry {
    pub id: u64,
    pub name: String,
    pub outputs: Vec<String>,
}

/// An output in the picker's output list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutputEntry {
    pub name: String,
    pub description: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub has_geometry: bool,
}

/// What the picker's selection names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum SelectionType {
    #[default]
    None = 0,
    Output,
    Window,
    Workspace,
    Region,
}

/// What the picker selected.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub type_: SelectionType,
    pub output: String,
    pub window_id: u32,
    pub workspace_id: u64,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

fn unsigned_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

/// Parses the whole field as a `u32` (digits only).
pub(crate) fn parse_u32(value: &str) -> Option<u32> {
    if !unsigned_digits(value) {
        return None;
    }
    value.parse().ok()
}

/// Parses the whole field as a `u64` (digits only).
pub(crate) fn parse_u64(value: &str) -> Option<u64> {
    if !unsigned_digits(value) {
        return None;
    }
    value.parse().ok()
}

/// Parses the whole field as an `i32` (a leading `-` is allowed, `+` is
/// not).
pub(crate) fn parse_i32(value: &str) -> Option<i32> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    if !unsigned_digits(digits) {
        return None;
    }
    value.parse().ok()
}

fn take_until<'a>(value: &mut &'a str, separator: &str) -> Option<&'a str> {
    let pos = value.find(separator)?;
    let result = &value[..pos];
    *value = &value[pos + separator.len()..];
    Some(result)
}

/// Parses the window list.
pub fn parse_window_list(mut list: &str) -> Vec<WindowEntry> {
    let mut result = Vec::new();

    while !list.is_empty() {
        let id = take_until(&mut list, "[HC>]");
        let class = take_until(&mut list, "[HT>]");
        let title = take_until(&mut list, "[HE>]");
        let addr = take_until(&mut list, "[HA>]");

        let (Some(id), Some(class), Some(title), Some(_addr)) = (id, class, title, addr) else {
            break;
        };

        let Some(parsed_id) = parse_u32(id) else {
            continue;
        };

        result.push(WindowEntry {
            id: parsed_id,
            window_class: class.to_owned(),
            title: title.to_owned(),
        });
    }

    result
}

/// Parses the workspace list of the first format: concatenated
/// `<label byte length>:<label>:<tracker ID>;` records.
pub fn parse_workspace_list(mut list: &[u8]) -> Vec<WorkspaceEntry> {
    let mut result = Vec::new();

    while !list.is_empty() {
        let Some(colon) = list.iter().position(|&b| b == b':') else {
            break;
        };
        let length = std::str::from_utf8(&list[..colon]).ok().and_then(parse_u32);
        list = &list[colon + 1..];
        let Some(name_length) = length else {
            break;
        };
        if name_length as usize > list.len() {
            break;
        }

        let name = &list[..name_length as usize];
        list = &list[name_length as usize..];
        if !list.starts_with(b":") {
            break;
        }
        list = &list[1..];

        let Some(semi) = list.iter().position(|&b| b == b';') else {
            break;
        };
        let id = &list[..semi];
        list = &list[semi + 1..];
        if id.is_empty() {
            continue;
        }

        let Some(id) = std::str::from_utf8(id).ok().and_then(parse_u64) else {
            continue;
        };
        if id == 0 {
            continue;
        }

        result.push(WorkspaceEntry {
            id,
            name: String::from_utf8_lossy(name).into_owned(),
            outputs: Vec::new(),
        });
    }

    result
}

fn take_until_bytes<'a>(value: &mut &'a [u8], separator: &[u8]) -> Option<&'a [u8]> {
    let pos = value
        .windows(separator.len())
        .position(|window| window == separator)?;
    let result = &value[..pos];
    *value = &value[pos + separator.len()..];
    Some(result)
}

fn take_length_prefixed<'a>(value: &mut &'a [u8]) -> Option<&'a [u8]> {
    let length = take_until_bytes(value, b":")?;
    let length = parse_u32(std::str::from_utf8(length).ok()?)?;
    if length as usize > value.len() {
        return None;
    }

    let result = &value[..length as usize];
    *value = &value[length as usize..];
    Some(result)
}

/// Concatenated
/// `<tracker ID>[HN>]<name length>:<name>[HM>]<output count>:<length>:<output>...[HE>]`
/// records, with byte lengths.
pub fn parse_workspace_list_v3(mut list: &[u8]) -> Vec<WorkspaceEntry> {
    let mut result = Vec::new();

    while !list.is_empty() {
        let Some(id) = take_until_bytes(&mut list, b"[HN>]") else {
            break;
        };
        if id.is_empty() {
            break;
        }

        let Some(id) = std::str::from_utf8(id).ok().and_then(parse_u64) else {
            break;
        };
        if id == 0 {
            break;
        }

        let Some(name) = take_length_prefixed(&mut list) else {
            break;
        };
        if !list.starts_with(b"[HM>]") {
            break;
        }
        list = &list[b"[HM>]".len()..];

        let Some(count) = take_until_bytes(&mut list, b":") else {
            break;
        };
        let Some(output_count) = std::str::from_utf8(count).ok().and_then(parse_u32) else {
            break;
        };

        let mut workspace = WorkspaceEntry {
            id,
            name: String::from_utf8_lossy(name).into_owned(),
            outputs: Vec::new(),
        };
        for _ in 0..output_count {
            let Some(output) = take_length_prefixed(&mut list) else {
                return result;
            };
            workspace
                .outputs
                .push(String::from_utf8_lossy(output).into_owned());
        }

        if !list.starts_with(b"[HE>]") {
            break;
        }
        list = &list[b"[HE>]".len()..];
        result.push(workspace);
    }

    result
}

/// The label the picker shows for a workspace.
pub fn workspace_label(workspace: &WorkspaceEntry) -> String {
    let mut result = format!("Workspace {}", workspace.name);
    if workspace.outputs.is_empty() {
        return result;
    }

    result += if workspace.outputs.len() == 1 {
        " on monitor "
    } else {
        " on monitors "
    };
    for (i, output) in workspace.outputs.iter().enumerate() {
        if i != 0 {
            result += ", ";
        }
        result += output;
    }

    result
}

/// Parses the output list.
pub fn parse_output_list(mut list: &[u8]) -> Vec<OutputEntry> {
    let mut result = Vec::new();

    while !list.is_empty() {
        let Some(length_end) = list.iter().position(|&b| b == b':') else {
            break;
        };

        let Some(name_length) = std::str::from_utf8(&list[..length_end])
            .ok()
            .and_then(parse_u32)
        else {
            break;
        };

        list = &list[length_end + 1..];
        if name_length as usize > list.len() {
            break;
        }

        let mut output = OutputEntry {
            name: String::from_utf8_lossy(&list[..name_length as usize]).into_owned(),
            description: String::new(),
            ..Default::default()
        };
        list = &list[name_length as usize..];

        if list.first() != Some(&b':') {
            break;
        }
        list = &list[1..];

        let x = take_until_bytes(&mut list, b":");
        let y = take_until_bytes(&mut list, b":");
        let width = take_until_bytes(&mut list, b":");
        let height = take_until_bytes(&mut list, b";");
        let (Some(x), Some(y), Some(width), Some(height)) = (x, y, width, height) else {
            break;
        };

        let field = |v: &[u8]| std::str::from_utf8(v).ok().and_then(parse_i32);
        let (Some(x), Some(y), Some(width), Some(height)) =
            (field(x), field(y), field(width), field(height))
        else {
            continue;
        };
        if width <= 0 || height <= 0 {
            continue;
        }
        output.x = x;
        output.y = y;
        output.width = width;
        output.height = height;

        output.has_geometry = true;
        result.push(output);
    }

    result
}

/// Slurp's `"%o %X %Y %W %H"`.
pub fn parse_region(mut result: &str, outputs: &[OutputEntry]) -> Option<Selection> {
    while result.ends_with('\n') || result.ends_with('\r') {
        result = &result[..result.len() - 1];
    }

    let mut fields: [&str; 5] = [""; 5];
    for field in fields.iter_mut().take(4) {
        let value = take_until(&mut result, " ")?;
        if value.is_empty() {
            return None;
        }
        *field = value;
    }
    fields[4] = result;

    if fields[4].is_empty() || fields[4].contains(' ') {
        return None;
    }

    let x = parse_i32(fields[1])?;
    let y = parse_i32(fields[2])?;
    let width = parse_i32(fields[3])?;
    let height = parse_i32(fields[4])?;
    if x < 0 || y < 0 || width <= 0 || height <= 0 {
        return None;
    }

    let output = outputs.iter().find(|output| output.name == fields[0])?;

    Some(Selection {
        type_: SelectionType::Region,
        output: output.name.clone(),
        x,
        y,
        width,
        height,
        ..Default::default()
    })
}

/// Formats the selection.
pub fn format_selection(selection: &Selection, allow_token: bool) -> String {
    let result = format!("[SELECTION]{}", if allow_token { "r/" } else { "/" });

    match selection.type_ {
        SelectionType::Output => format!("{result}screen:{}\n", selection.output),
        SelectionType::Window => format!("{result}window:{}\n", selection.window_id),
        SelectionType::Workspace => {
            if selection.workspace_id == 0 {
                return String::new();
            }
            format!("{result}workspace-id:{}\n", selection.workspace_id)
        }
        SelectionType::Region => format!(
            "{result}region:{}@{},{},{},{}\n",
            selection.output, selection.x, selection.y, selection.width, selection.height
        ),
        SelectionType::None => String::new(),
    }
}

/// Escapes text for the picker's markup.
pub fn escape_markup(text: &[u8]) -> String {
    let mut result: Vec<u8> = Vec::with_capacity(text.len());

    for &character in text {
        if character < 0x20 {
            result.push(b' ');
            continue;
        }

        match character {
            b'&' => result.extend_from_slice(b"&amp;"),
            b'<' => result.extend_from_slice(b"&lt;"),
            b'>' => result.extend_from_slice(b"&gt;"),
            b'\'' => result.extend_from_slice(b"&apos;"),
            b'"' => result.extend_from_slice(b"&quot;"),
            _ => result.push(character),
        }
    }

    String::from_utf8_lossy(&result).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_fields_follow_from_chars() {
        assert_eq!(parse_u32("4294967295"), Some(u32::MAX));
        assert_eq!(parse_u32("4294967296"), None);
        assert_eq!(parse_u32("+1"), None);
        assert_eq!(parse_u32(" 1"), None);
        assert_eq!(parse_u32(""), None);
        assert_eq!(parse_i32("-1920"), Some(-1920));
        assert_eq!(parse_i32("+1"), None);
        assert_eq!(parse_i32("-"), None);
        assert_eq!(parse_u64("18446744073709551615"), Some(u64::MAX));
        assert_eq!(parse_u64("18446744073709551616"), None);
    }
}
