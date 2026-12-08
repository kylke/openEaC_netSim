// SPDX-License-Identifier: Apache-2.0
//! Paths as the Python netsim handles them (`os.path`): lexical, never
//! resolving links, so that the paths in messages and saved files are the
//! same.

use std::io;
use std::path::{Component, Path, PathBuf};

/// `os.path.normpath`: `.` dropped, `..` taken off the path before it (at the
/// root it stays at the root), without looking at the file system.
pub fn normpath(path: &Path) -> PathBuf {
    let mut parts: Vec<Component> = Vec::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                Some(Component::RootDir) => {}
                _ => parts.push(c),
            },
            c => parts.push(c),
        }
    }
    if parts.is_empty() {
        return PathBuf::from(".");
    }
    parts.iter().collect()
}

/// `os.path.abspath`: from the current folder, then [`normpath`].
pub fn abspath(path: &Path) -> PathBuf {
    if path.is_absolute() {
        normpath(path)
    } else {
        normpath(&std::env::current_dir().unwrap_or_default().join(path))
    }
}

/// `os.path.relpath(path, start)`, both absolute and normalized.
pub fn relpath(path: &Path, start: &Path) -> PathBuf {
    let p: Vec<_> = path.components().collect();
    let s: Vec<_> = start.components().collect();
    let common = p.iter().zip(&s).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..s.len() {
        out.push("..");
    }
    for c in &p[common..] {
        out.push(c);
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

/// Whether two absolute paths share only the root (`os.path.commonpath` is `/`).
pub fn share_only_the_root(a: &Path, b: &Path) -> bool {
    fn first(p: &Path) -> Option<Component<'_>> {
        p.components().find(|c| matches!(c, Component::Normal(_)))
    }
    match (first(a), first(b)) {
        (Some(x), Some(y)) => x != y,
        _ => true,
    }
}

/// The OS's reason for an error, as Python's `strerror` gives it: without
/// Rust's " (os error N)".
pub fn strerror(error: &io::Error) -> String {
    let text = error.to_string();
    match (error.raw_os_error(), text.rfind(" (os error ")) {
        (Some(_), Some(i)) => text[..i].to_string(),
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_os_path_does() {
        assert_eq!(normpath(Path::new("/a/b/../c/./d")), PathBuf::from("/a/c/d"));
        assert_eq!(normpath(Path::new("/../a")), PathBuf::from("/a"));
        assert_eq!(normpath(Path::new("../a/..")), PathBuf::from(".."));
        assert_eq!(
            relpath(Path::new("/x/net/body.star"), Path::new("/x/sims")),
            PathBuf::from("../net/body.star")
        );
        assert_eq!(relpath(Path::new("/x/a.json"), Path::new("/x")), PathBuf::from("a.json"));
        assert!(share_only_the_root(Path::new("/opt/a"), Path::new("/tmp/b")));
        assert!(!share_only_the_root(Path::new("/tmp/a"), Path::new("/tmp/b")));
        // The root itself shares only the root with any path (os.path.commonpath gives "/").
        assert!(share_only_the_root(Path::new("/"), Path::new("/tmp/b")));
        // Nothing left is the current folder, as os.path gives it.
        assert_eq!(normpath(Path::new("a/..")), PathBuf::from("."));
        assert_eq!(normpath(Path::new("")), PathBuf::from("."));
        assert_eq!(relpath(Path::new("/x/sims"), Path::new("/x/sims")), PathBuf::from("."));
        // A relative path is taken from the current folder; an absolute one as it is.
        let here = std::env::current_dir().unwrap();
        assert_eq!(abspath(Path::new("a/../b.json")), normpath(&here.join("b.json")));
        assert_eq!(abspath(Path::new("/x/./y")), PathBuf::from("/x/y"));
        let missing = std::fs::read("/nowhere/at/all").unwrap_err();
        assert_eq!(strerror(&missing), "No such file or directory");
    }
}
