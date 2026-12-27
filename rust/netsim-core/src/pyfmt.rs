// SPDX-License-Identifier: Apache-2.0
//! How netsim writes numbers and strings in messages, the Trace and JSON: in
//! Python's forms, which its outputs have always had and their readers rely on.
//! They are `repr()` of a float and of a string, `format(x, ".10g")`, and how
//! `json.dumps` writes floats and strings.

/// A small stack buffer to format into without allocating.
struct Buf {
    bytes: [u8; 40],
    len: usize,
}

impl std::fmt::Write for Buf {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let end = self.len + s.len();
        if end > self.bytes.len() {
            return Err(std::fmt::Error);
        }
        self.bytes[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// Python's `repr()` of a float: the shortest digits that read back as the
/// same float; positional from 1e-4 up to 1e16 (with `.0` when integral),
/// otherwise scientific with a signed exponent of at least two digits.
pub(crate) fn float_repr(x: f64) -> String {
    let mut out = String::with_capacity(24);
    push_float_repr(&mut out, x);
    out
}

pub(crate) fn push_float_repr(out: &mut String, x: f64) {
    use std::fmt::Write;
    if x.is_nan() {
        return out.push_str("nan");
    }
    if x.is_infinite() {
        return out.push_str(if x > 0.0 { "inf" } else { "-inf" });
    }
    if x.is_sign_negative() {
        out.push('-');
    }
    let a = x.abs();
    if a == 0.0 {
        return out.push_str("0.0");
    }
    if a < 1e16 && a.fract() == 0.0 {
        // integral: its digits are the integer's (exact below 2^53, and
        // Rust's shortest digits agree up to 1e16)
        let _ = write!(out, "{}.0", a as u64);
        return;
    }
    // Rust's shortest round-trip digits, as "1.2345e3": their count is
    // Python's. Of the strings of that many digits that read back as `a`,
    // Python's repr() takes the one nearest `a`, the even one at a tie;
    // Rust's shortest may be the other one, so the digits are those of `a`
    // rounded (half to even) to that many.
    let mut buf = Buf { bytes: [0; 40], len: 0 };
    let _ = write!(buf, "{a:e}");
    let digits = buf.bytes[..buf.len]
        .iter()
        .take_while(|&&b| b != b'e')
        .filter(|b| b.is_ascii_digit())
        .count();
    buf.len = 0;
    let _ = write!(buf, "{a:.prec$e}", prec = digits - 1);
    let text = std::str::from_utf8(&buf.bytes[..buf.len]).expect("ASCII");
    let (mantissa, exponent) = text.split_once('e').expect("{:e} has an exponent");
    let e: i32 = exponent.parse().expect("an integer exponent");
    let (first, rest) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if (-4..16).contains(&e) {
        if e >= 0 {
            let int_len = e as usize; // digits of `rest` before the point
            if rest.len() <= int_len {
                out.push_str(first);
                out.push_str(rest);
                out.extend(std::iter::repeat_n('0', int_len - rest.len()));
                out.push_str(".0");
            } else {
                out.push_str(first);
                out.push_str(&rest[..int_len]);
                out.push('.');
                out.push_str(&rest[int_len..]);
            }
        } else {
            out.push_str("0.");
            out.extend(std::iter::repeat_n('0', (-e - 1) as usize));
            out.push_str(first);
            out.push_str(rest);
        }
    } else {
        out.push_str(first);
        if !rest.is_empty() {
            out.push('.');
            out.push_str(rest);
        }
        let _ = write!(out, "e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
}

/// Python's `repr()` of a string: in single quotes, or double quotes when it
/// holds a single quote and no double quote; backslashes, the quote and
/// control characters escaped.
pub(crate) fn str_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Python's `format(x, f".{precision}g")`: `precision` significant digits,
/// positional when the exponent is from -4 to `precision - 1`, otherwise
/// scientific; trailing zeros dropped.
pub(crate) fn format_g(x: f64, precision: usize) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    if x == 0.0 {
        return format!("{sign}0");
    }
    let precision = precision.max(1);
    let scientific = format!("{:.*e}", precision - 1, x.abs());
    let (mantissa, exponent) = scientific.split_once('e').expect("{:e} has an exponent");
    let e: i32 = exponent.parse().expect("an integer exponent");
    let trim = |s: &str| -> String {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s.to_string()
        }
    };
    if e >= -4 && e < precision as i32 {
        let decimals = (precision as i32 - 1 - e) as usize;
        format!("{sign}{}", trim(&format!("{:.*}", decimals, x.abs())))
    } else {
        format!("{sign}{}e{}{:02}", trim(mantissa), if e < 0 { '-' } else { '+' }, e.abs())
    }
}

/// A duration in seconds as Python's `f"{seconds}"` writes a float timeout.
pub(crate) fn seconds(d: std::time::Duration) -> String {
    float_repr(d.as_secs_f64())
}

/// How Python's `json.dumps` writes a float: its `repr()`, or `NaN`,
/// `Infinity`, `-Infinity`.
pub(crate) fn json_float(x: f64) -> String {
    let mut out = String::with_capacity(24);
    push_json_float(&mut out, x);
    out
}

pub(crate) fn push_json_float(out: &mut String, x: f64) {
    if x.is_nan() {
        out.push_str("NaN");
    } else if x.is_infinite() {
        out.push_str(if x > 0.0 { "Infinity" } else { "-Infinity" });
    } else {
        push_float_repr(out, x);
    }
}

/// How Python's `json.dumps` writes a string (`ensure_ascii`): in double
/// quotes, every character beyond ASCII as `\uXXXX` (two for one beyond the
/// Basic Multilingual Plane).
pub(crate) fn json_str(s: &str, out: &mut String) {
    out.push('"');
    if s.bytes().all(|b| (0x20..0x7f).contains(&b) && b != b'"' && b != b'\\') {
        out.push_str(s); // the usual name: nothing to escape
        out.push('"');
        return;
    }
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{:04x}", unit));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_as_python_shows_them() {
        for (x, python) in [
            (50.0, "50.0"),
            (0.1, "0.1"),
            (0.01 * 5000.0, "50.0"),
            (0.1 + 0.2, "0.30000000000000004"),
            (1e16, "1e+16"),
            (1.5e16, "1.5e+16"),
            (9999999999999998.0, "9999999999999998.0"),
            (9007199254740994.0, "9007199254740994.0"),
            (1e15, "1000000000000000.0"),
            (-42.0, "-42.0"),
            (1e16, "1e+16"),
            (12.5, "12.5"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.5e-7, "1.5e-07"),
            (-2.5, "-2.5"),
            (-0.0, "-0.0"),
            (1e300, "1e+300"),
            (123456.789, "123456.789"),
            (f64::NAN, "nan"),
            (f64::NEG_INFINITY, "-inf"),
        ] {
            assert_eq!(float_repr(x), python, "{x:?}");
        }
    }

    /// When the exact value lies halfway between two shortest digit strings,
    /// Python's repr() takes the even one; Rust's shortest digits may not.
    #[test]
    fn halfway_digits_go_to_the_even_one_as_python_repr() {
        for (x, python) in [
            (1961148765367208.2, "1961148765367208.2"),   // exactly ...208.25
            (151242445068937.62, "151242445068937.62"),   // exactly ...937.625
            (712052346078183.2, "712052346078183.2"),     // exactly ...183.25
            (-1010791494722.4062, "-1010791494722.4062"), // exactly ...722.40625
        ] {
            assert_eq!(float_repr(x), python, "{x:?}");
        }
    }

    #[test]
    fn strings_as_python_shows_them() {
        assert_eq!(str_repr("ajar"), "'ajar'");
        assert_eq!(str_repr("it's"), "\"it's\"");
        assert_eq!(str_repr("a'b\"c"), "'a\\'b\"c'");
        assert_eq!(str_repr("a\\b\n"), "'a\\\\b\\n'");
    }
}
