// SPDX-License-Identifier: Apache-2.0
//! Numbers and strings written as the Python netsim wrote them: a float with
//! 10 significant digits (`%.10g`, docs/design/networks.md), a string in JSON
//! as `json.dumps` writes it (ASCII only), and as Python's `repr()` in messages.

use netsim_core::network::Number;
use netsim_core::show::number_text;
use netsim_core::value::Value;

#[test]
fn a_float_has_10_significant_digits_positional_from_1e_minus_4() {
    for (x, text) in [
        (0.0001, "0.0001"),
        (0.00012345, "0.00012345"),
        (0.00001, "1e-05"),
        (0.01 * 5000.0, "50"),
        (123456789.0, "123456789"),
        (1234567890.0, "1234567890"),
        (12345678901.0, "1.23456789e+10"),
        (-2.5, "-2.5"),
        (0.0, "0"),
    ] {
        assert_eq!(number_text(Number::Float(x)), text, "{x}");
    }
    assert_eq!(number_text(Number::Int(-40)), "-40");
}

#[test]
fn a_json_string_escapes_only_what_json_dumps_does() {
    let json = |s: &str| Value::Str(s.into()).to_json(0);
    assert_eq!(json("a b~"), "\"a b~\"");
    assert_eq!(json("a b~\n"), "\"a b~\\n\""); // past the fast path
    assert_eq!(json("\""), "\"\\\"\"");
    assert_eq!(json("\\"), "\"\\\\\"");
    assert_eq!(json("\u{7f}"), "\"\\u007f\"");
    assert_eq!(json("\u{1f}"), "\"\\u001f\"");
    assert_eq!(json("°C"), "\"\\u00b0C\"");
    assert_eq!(json("\u{1f600}"), "\"\\ud83d\\ude00\"");
}

#[test]
fn a_string_in_a_message_reads_as_python_repr() {
    let repr = |s: &str| Value::List(vec![Value::Str(s.into())]).to_string();
    assert_eq!(repr("a b~"), "['a b~']");
    assert_eq!(repr("it's"), "[\"it's\"]");
    assert_eq!(repr("\u{7f}\u{1f}"), "['\\x7f\\x1f']");
    assert_eq!(repr("a\tb\n"), "['a\\tb\\n']");
}
