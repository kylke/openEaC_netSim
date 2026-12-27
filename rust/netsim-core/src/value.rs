// SPDX-License-Identifier: Apache-2.0
//! A network value as plain data (openEaC adr/0008): what a network file's
//! Starlark value holds, owned, in its order. `show --format json` writes it as
//! Python's `json.dumps(..., indent=2)` does; so are Simulation files written.

use std::fmt;

use crate::pyfmt::{float_repr, json_float, json_str, str_repr};

/// A Starlark value made of None, booleans, integers, floats, strings, lists
/// (and tuples) and dicts. Dicts keep their order; their keys may be any value
/// (a Conversion's `values` has integer keys).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    None,
    Bool(bool),
    Int(i128),
    Float(f64),
    /// A number of a JSON file, as it is written there: no digit is lost.
    JsonNumber(String),
    Str(String),
    List(Vec<Value>),
    Dict(Vec<(Value, Value)>),
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Str(s.into())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Str(s)
    }
}

impl From<&serde_json::Value> for Value {
    fn from(v: &serde_json::Value) -> Value {
        use serde_json::Value as Json;
        match v {
            Json::Null => Value::None,
            Json::Bool(b) => Value::Bool(*b),
            Json::Number(n) => Value::JsonNumber(n.to_string()),
            Json::String(s) => Value::from(s.as_str()),
            Json::Array(items) => Value::List(items.iter().map(Value::from).collect()),
            Json::Object(items) => Value::dict(items.iter().map(|(k, v)| (k.as_str(), Value::from(v)))),
        }
    }
}

impl Value {
    /// A dict with these keys, in this order.
    pub(crate) fn dict<'a>(items: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
        Value::Dict(items.into_iter().map(|(k, v)| (Value::from(k), v)).collect())
    }

    /// The value at `key` of a dict, if it is one and has it.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(items) => items
                .iter()
                .rev()
                .find(|(k, _)| matches!(k, Value::Str(s) if s == key))
                .map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i128> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_dict(&self) -> Option<&[(Value, Value)]> {
        match self {
            Value::Dict(items) => Some(items),
            _ => None,
        }
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Value::None)
    }

    /// The value as Python's `json.dumps(value, indent=indent)` writes it.
    pub fn to_json(&self, indent: usize) -> String {
        let mut out = String::new();
        self.write_json(&mut out, indent, 0);
        out
    }

    fn write_json(&self, out: &mut String, indent: usize, depth: usize) {
        let newline = |out: &mut String, depth: usize| {
            out.push('\n');
            out.push_str(&" ".repeat(indent * depth));
        };
        match self {
            Value::None => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Int(i) => out.push_str(&i.to_string()),
            Value::Float(x) => out.push_str(&json_float(*x)),
            Value::JsonNumber(text) => out.push_str(text),
            Value::Str(s) => json_str(s, out),
            Value::List(items) if items.is_empty() => out.push_str("[]"),
            Value::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    newline(out, depth + 1);
                    item.write_json(out, indent, depth + 1);
                }
                newline(out, depth);
                out.push(']');
            }
            Value::Dict(items) if items.is_empty() => out.push_str("{}"),
            Value::Dict(items) => {
                out.push('{');
                for (i, (key, item)) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    newline(out, depth + 1);
                    json_str(&key.json_key(), out);
                    out.push_str(": ");
                    item.write_json(out, indent, depth + 1);
                }
                newline(out, depth);
                out.push('}');
            }
        }
    }

    /// A dict key as `json.dumps` turns it into a string.
    fn json_key(&self) -> String {
        match self {
            Value::Str(s) => s.clone(),
            Value::None => "null".into(),
            Value::Bool(b) => (if *b { "true" } else { "false" }).into(),
            Value::Int(i) => i.to_string(),
            Value::Float(x) => json_float(*x),
            // json.dumps refuses these; network.star never makes them.
            other => other.to_string(),
        }
    }

    fn write_repr(&self, out: &mut String) {
        match self {
            Value::Str(s) => out.push_str(&str_repr(s)),
            other => out.push_str(&other.to_string()),
        }
    }
}

/// Python's `str()`: a string as it is, anything else as its `repr()`.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        match self {
            Value::None => out.push_str("None"),
            Value::Bool(b) => out.push_str(if *b { "True" } else { "False" }),
            Value::Int(i) => out.push_str(&i.to_string()),
            Value::Float(x) => out.push_str(&float_repr(*x)),
            Value::JsonNumber(text) => out.push_str(text),
            Value::Str(s) => out.push_str(s),
            Value::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item.write_repr(&mut out);
                }
                out.push(']');
            }
            Value::Dict(items) => {
                out.push('{');
                for (i, (key, item)) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    key.write_repr(&mut out);
                    out.push_str(": ");
                    item.write_repr(&mut out);
                }
                out.push('}');
            }
        }
        f.write_str(&out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_as_python_writes_it() {
        let v = Value::Dict(vec![
            (
                Value::Str("a".into()),
                Value::List(vec![Value::Int(1), Value::Float(0.1), Value::None]),
            ),
            (Value::Str("empty".into()), Value::List(vec![])),
            (
                Value::Str("values".into()),
                Value::Dict(vec![(Value::Int(0), Value::Str("é\"".into()))]),
            ),
            (Value::Str("none".into()), Value::Dict(vec![])),
            (Value::Str("t".into()), Value::Bool(true)),
        ]);
        assert_eq!(
            v.to_json(2),
            "{\n  \"a\": [\n    1,\n    0.1,\n    null\n  ],\n  \"empty\": [],\n  \"values\": {\n    \"0\": \"\\u00e9\\\"\"\n  },\n  \"none\": {},\n  \"t\": true\n}"
        );
    }

    #[test]
    fn str_as_python_writes_it() {
        assert_eq!(Value::Int(2).to_string(), "2");
        assert_eq!(
            Value::List(vec![Value::Str("a".into()), Value::Float(1.0)]).to_string(),
            "['a', 1.0]"
        );
    }

    #[test]
    fn a_dict_as_python_writes_it() {
        let dict = Value::Dict(vec![
            (Value::Str("timeout_ms".into()), Value::None),
            (Value::Int(1), Value::Bool(true)),
        ]);
        assert_eq!(dict.to_string(), "{'timeout_ms': None, 1: True}");
        assert_eq!(Value::Dict(vec![]).to_string(), "{}");
    }
}
