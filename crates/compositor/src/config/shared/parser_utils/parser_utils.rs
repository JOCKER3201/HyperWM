// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::string::numeric::str_to_number;
use hyperwm_utils::string::string::{is_number2, trim};

fn parse_hex(value: &str) -> Result<u64, String> {
    let res = if value.starts_with("0x") {
        str_to_number::<u64>(value)
    } else {
        str_to_number::<u64>(&format!("0x{value}"))
    };
    res.map_err(|_| format!("invalid hex \"{value}\""))
}

/// Parses the color.
pub fn parse_color(val: &str) -> Result<i64, String> {
    let mut val = val;
    if let Some(rest) = val.strip_prefix('#') {
        // parse either rgb or rgba
        val = rest;

        if val.len() != 6 && val.len() != 8 && val.len() != 3 {
            return Err(format!("couldn't parse \"{val}\" as a color"));
        }

        let sub = |from: usize, len: usize| val.get(from..from + len).unwrap_or("");

        if val.len() == 3 {
            let r = parse_hex(sub(0, 1));
            let g = parse_hex(sub(1, 1));
            let b = parse_hex(sub(2, 1));

            let (Ok(r), Ok(g), Ok(b)) = (r, g, b) else {
                return Err(format!("couldn't parse \"{val}\" as a color (bad hex)"));
            };

            return Ok(
                (0xFF000000 | ((r | (r << 4)) << 16) | ((g | (g << 4)) << 8) | (b | (b << 4)))
                    as i64,
            );
        }

        if val.len() == 6 {
            let r = parse_hex(sub(0, 2));
            let g = parse_hex(sub(2, 2));
            let b = parse_hex(sub(4, 2));

            let (Ok(r), Ok(g), Ok(b)) = (r, g, b) else {
                return Err(format!("couldn't parse \"{val}\" as a color (bad hex)"));
            };

            return Ok((0xFF000000 | (r << 16) | (g << 8) | b) as i64);
        }

        if val.len() == 8 {
            let r = parse_hex(sub(0, 2));
            let g = parse_hex(sub(2, 2));
            let b = parse_hex(sub(4, 2));
            let a = parse_hex(sub(6, 2));

            let (Ok(r), Ok(g), Ok(b), Ok(a)) = (r, g, b, a) else {
                return Err(format!("couldn't parse \"{val}\" as a color (bad hex)"));
            };

            return Ok(((a << 24) | (r << 16) | (g << 8) | b) as i64);
        }
    }

    if val.starts_with("0x") {
        return parse_hex(val).map(|v| v as i64);
    }

    if val.starts_with("rgba(") && val.ends_with(')') {
        let valuewithoutfunc = trim(&val[5..val.len() - 1]);

        // try doing it the comma way first
        if valuewithoutfunc.matches(',').count() == 3 {
            // cool
            let mut rolling = valuewithoutfunc;
            let mut next = || {
                let (head, tail) = match rolling.find(',') {
                    Some(i) => (&rolling[..i], &rolling[i + 1..]),
                    None => (rolling, ""),
                };
                rolling = tail;
                trim(head)
            };
            let r = str_to_number::<u8>(next());
            let g = str_to_number::<u8>(next());
            let b = str_to_number::<u8>(next());
            let a = str_to_number::<f32>(next());

            let (Ok(r), Ok(g), Ok(b), Ok(a)) = (r, g, b, a) else {
                return Err(format!("failed parsing \"{val}\" as a color"));
            };

            return Ok((((a * 255.0).floor() as u64) << 24
                | (r as u64) << 16
                | (g as u64) << 8
                | b as u64) as i64);
        } else if valuewithoutfunc.len() == 8 {
            let rgba = parse_hex(valuewithoutfunc)?;
            // now we need to RGBA -> ARGB. The config holds ARGB only.
            return Ok(((rgba >> 8).wrapping_add(0x1000000u64.wrapping_mul(rgba & 0xFF))) as i64);
        }

        return Err(
            "rgba() expects length of 8 characters (4 bytes) or 4 comma separated values".into(),
        );
    }

    if val.starts_with("rgb(") && val.ends_with(')') {
        let valuewithoutfunc = trim(&val[4..val.len() - 1]);

        // try doing it the comma way first
        if valuewithoutfunc.matches(',').count() == 2 {
            // cool
            let mut rolling = valuewithoutfunc;
            let mut next = || {
                let (head, tail) = match rolling.find(',') {
                    Some(i) => (&rolling[..i], &rolling[i + 1..]),
                    None => (rolling, ""),
                };
                rolling = tail;
                trim(head)
            };
            let r = str_to_number::<u8>(next());
            let g = str_to_number::<u8>(next());
            let b = str_to_number::<u8>(next());

            let (Ok(r), Ok(g), Ok(b)) = (r, g, b) else {
                return Err(format!("failed parsing \"{val}\" as a color"));
            };

            return Ok((0xFF000000u64 | (r as u64) << 16 | (g as u64) << 8 | b as u64) as i64);
        } else if valuewithoutfunc.len() == 6 {
            let r = parse_hex(valuewithoutfunc)?;
            return Ok((r + 0xFF000000) as i64);
        }

        return Err(
            "rgb() expects length of 6 characters (3 bytes) or 3 comma separated values".into(),
        );
    }

    if is_number2(val, false) {
        if let Ok(v) = str_to_number::<u32>(val) {
            return Ok(v as i64);
        }
    }

    Err(format!("cannot parse \"{val}\" as a color"))
}

/// Parses the int.
pub fn parse_int(val: &str) -> Result<i64, String> {
    if val.starts_with("0x") {
        return parse_hex(val).map(|v| v as i64);
    }

    if val.starts_with("true") || val.starts_with("on") || val.starts_with("yes") {
        return Ok(1);
    }

    if val.starts_with("false") || val.starts_with("off") || val.starts_with("no") {
        return Ok(0);
    }

    str_to_number::<i64>(val).map_err(|_| format!("Failed to parse \"{val}\" as an integer"))
}
