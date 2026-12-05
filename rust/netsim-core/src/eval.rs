// SPDX-License-Identifier: Apache-2.0
//! Evaluating a Starlark file with the Config Generator's engine, the
//! `starlark` crate at openEaC's version (adr/0001): the extended dialect, the
//! standard globals, and `load()` paths relative to the loading file.

use std::path::{Path, PathBuf};

use starlark::environment::{FrozenModule, Globals, Module as StarlarkModule};
use starlark::eval::{Evaluator, FileLoader};
use starlark::syntax::{AstModule, Dialect};
use starlark::values::dict::DictRef;
use starlark::values::float::StarlarkFloat;
use starlark::values::list::ListRef;
use starlark::values::tuple::TupleRef;
use starlark::values::{UnpackValue, Value as StarlarkValue};

use crate::paths::{normpath, strerror};
use crate::value::Value;

/// Why a file could not be evaluated.
#[derive(Debug)]
pub(crate) enum EvalError {
    /// The file itself cannot be read: the OS's reason.
    Io(String),
    /// An error in the file or a file it loads, with its traceback.
    Starlark(String),
}

/// An evaluated Starlark file.
pub struct Module {
    frozen: FrozenModule,
    source: String,
}

impl Module {
    /// The value the file gives `name`, as plain data. `None` when it gives
    /// none, or one that is not plain data (a function).
    pub fn get(&self, name: &str) -> Option<Value> {
        let value = self.frozen.get_option(name).ok()??;
        to_value(value.value())
    }

    /// Whether the file gives `name` a dict that has all these keys, without
    /// converting it.
    pub(crate) fn is_dict_with(&self, name: &str, keys: &[&str]) -> bool {
        let Ok(Some(value)) = self.frozen.get_option(name) else {
            return false;
        };
        let Some(dict) = DictRef::from_value(value.value()) else {
            return false;
        };
        keys.iter().all(|k| dict.iter().any(|(key, _)| key.unpack_str() == Some(*k)))
    }

    /// The names the file assigns at its top level, in order, once each: those
    /// a line starts with, followed by `=` (the module lists no names of its
    /// own). Python's `re.findall(r"^([A-Za-z]\w*)\s*=", source, re.MULTILINE)`.
    pub fn top_level_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        let source = self.source.as_str();
        let mut line_starts = vec![0];
        line_starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
        for start in line_starts {
            let rest = &source[start..];
            let mut chars = rest.char_indices();
            match chars.next() {
                Some((_, c)) if c.is_ascii_alphabetic() => {}
                _ => continue,
            }
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
            let after = rest[end..].trim_start_matches(char::is_whitespace);
            if after.starts_with('=') {
                let name = &rest[..end];
                if !names.iter().any(|n| n == name) {
                    names.push(name.to_string());
                }
            }
        }
        names
    }
}

fn dialect() -> Dialect {
    Dialect {
        enable_load: true,
        ..Dialect::Extended
    }
}

/// `load()` from a file: a path relative to that file's folder.
struct Loader {
    folder: PathBuf,
    /// The files being evaluated, the loading one last: a load cycle is an error.
    loading: Vec<PathBuf>,
}

impl FileLoader for Loader {
    fn load(&self, path: &str) -> starlark::Result<FrozenModule> {
        let path = normpath(&self.folder.join(path));
        if self.loading.contains(&path) {
            return Err(starlark::Error::new_other(std::io::Error::other(format!(
                "load cycle through {}",
                path.display()
            ))));
        }
        let source = std::fs::read_to_string(&path)
            .map_err(|e| starlark::Error::new_other(std::io::Error::new(e.kind(), format!("{}: {}", path.display(), strerror(&e)))))?;
        Ok(evaluate_source(&path, source, &self.loading)?.frozen)
    }
}

/// Evaluates the file at `path`, loaded from the files of `loading`.
fn evaluate_source(path: &Path, source: String, loading: &[PathBuf]) -> starlark::Result<Module> {
    let ast = AstModule::parse(&path.display().to_string(), source.clone(), &dialect())?;
    let loader = Loader {
        folder: path.parent().map(Path::to_path_buf).unwrap_or_default(),
        loading: loading.iter().cloned().chain([path.to_path_buf()]).collect(),
    };
    let globals = Globals::standard();
    let frozen = StarlarkModule::with_temp_heap(|module| -> starlark::Result<FrozenModule> {
        {
            let mut eval = Evaluator::new(&module);
            eval.set_loader(&loader);
            eval.eval_module(ast, &globals)?;
        }
        Ok(module.freeze()?)
    })?;
    Ok(Module { frozen, source })
}

/// Evaluates the Starlark file at `path`.
pub(crate) fn evaluate(path: &Path) -> Result<Module, EvalError> {
    let path = normpath(path);
    let source = std::fs::read_to_string(&path).map_err(|e| EvalError::Io(strerror(&e)))?;
    evaluate_source(&path, source, &[]).map_err(|e| EvalError::Starlark(e.to_string()))
}

/// A Starlark value as plain data, or `None` for anything else.
fn to_value(v: StarlarkValue) -> Option<Value> {
    if v.is_none() {
        return Some(Value::None);
    }
    if let Some(b) = v.unpack_bool() {
        return Some(Value::Bool(b));
    }
    if let Some(s) = v.unpack_str() {
        return Some(Value::Str(s.to_string()));
    }
    match v.get_type() {
        "int" => return v.to_str().parse().ok().map(Value::Int),
        "float" => return StarlarkFloat::unpack_value_opt(v).map(|f| Value::Float(f.0)),
        _ => {}
    }
    if let Some(list) = ListRef::from_value(v) {
        return list.iter().map(to_value).collect::<Option<_>>().map(Value::List);
    }
    if let Some(tuple) = TupleRef::from_value(v) {
        return tuple.iter().map(to_value).collect::<Option<_>>().map(Value::List);
    }
    if let Some(dict) = DictRef::from_value(v) {
        return dict
            .iter()
            .map(|(k, x)| Some((to_value(k)?, to_value(x)?)))
            .collect::<Option<_>>()
            .map(Value::Dict);
    }
    None
}
