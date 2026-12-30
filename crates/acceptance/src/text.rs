// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Helpers for the compositor's plain-text replies.

/// How often `needle` occurs in `hay` (non-overlapping).
pub fn count(hay: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    hay.matches(needle).count()
}

/// The value after `<attr>: ` up to the end of its line, or the text
/// `Wrong window attribute` when the attribute is missing (the reply then
/// fails any comparison with a real value).
pub fn attribute(reply: &str, attr: &str) -> String {
    let key = format!("{attr}: ");
    let Some(pos) = reply.find(&key) else {
        return "Wrong window attribute".to_string();
    };
    let rest = &reply[pos + key.len()..];
    rest.split('\n').next().unwrap_or("").to_string()
}

/// The window address of an `activewindow` reply (`Window <hex> -> ...`):
/// the hex digits after `Window `.
pub fn window_address(reply: &str) -> String {
    let Some(rest) = reply.strip_prefix("Window ") else {
        return String::new();
    };
    rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect()
}

/// Every window address of a `clients` reply, in order.
pub fn window_addresses(reply: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = reply;
    while let Some(pos) = rest.find("Window ") {
        let after = &rest[pos + 7..];
        if let Some(end) = after.find(" -> ") {
            let addr = &after[..end];
            if !addr.is_empty() && addr.chars().all(|c| c.is_ascii_hexdigit()) {
                out.push(addr.to_string());
            }
        }
        rest = &rest[pos + 5..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(count("a b a b a", "a"), 3);
        assert_eq!(attribute("x\nclass: kitty\nfoo: 1\n", "class"), "kitty");
        assert_eq!(attribute("x", "class"), "Wrong window attribute");
        assert_eq!(window_address("Window 5f2a9c -> kitty:\n"), "5f2a9c");
        assert_eq!(
            window_addresses("Window ab -> x:\n\nWindow cd -> y:\n"),
            vec!["ab".to_string(), "cd".to_string()]
        );
    }
}
