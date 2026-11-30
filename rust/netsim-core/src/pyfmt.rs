// SPDX-License-Identifier: Apache-2.0
//! Values shown as the Python netsim shows them, so that messages and the
//! Trace's text read the same: Python's `repr()` of a float and of a string.

/// The shortest decimal digits of a finite, nonzero `x` and its decimal
/// exponent: x = 0.d1d2d3... * 10^(exponent + 1), that is d1.d2d3... * 10^exponent.
fn shortest(x: f64) -> (String, i32) {
    let s = format!("{:e}", x.abs()); // Rust's shortest round-trip digits, as "1.2345e3"
    let (mantissa, exponent) = s.split_once('e').expect("{:e} has an exponent");
    (mantissa.replace('.', ""), exponent.parse().expect("an integer exponent"))
}

/// Python's `repr()` of a float: the shortest digits that read back as the
/// same float; positional from 1e-4 up to 1e16 (with `.0` when integral),
/// otherwise scientific with a signed exponent of at least two digits.
pub(crate) fn float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    if x == 0.0 {
        return format!("{sign}0.0");
    }
    let (digits, e) = shortest(x);
    let n = digits.len() as i32;
    let body = if (-4..16).contains(&e) {
        if e >= 0 {
            let int_len = (e + 1) as usize;
            if digits.len() <= int_len {
                format!("{}{}.0", digits, "0".repeat(int_len - digits.len()))
            } else {
                format!("{}.{}", &digits[..int_len], &digits[int_len..])
            }
        } else {
            format!("0.{}{}", "0".repeat((-e - 1) as usize), digits)
        }
    } else {
        let mantissa = if n > 1 {
            format!("{}.{}", &digits[..1], &digits[1..])
        } else {
            digits.clone()
        };
        format!("{}e{}{:02}", mantissa, if e < 0 { '-' } else { '+' }, e.abs())
    };
    format!("{sign}{body}")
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

    #[test]
    fn strings_as_python_shows_them() {
        assert_eq!(str_repr("ajar"), "'ajar'");
        assert_eq!(str_repr("it's"), "\"it's\"");
        assert_eq!(str_repr("a'b\"c"), "'a\\'b\"c'");
        assert_eq!(str_repr("a\\b\n"), "'a\\\\b\\n'");
    }
}
