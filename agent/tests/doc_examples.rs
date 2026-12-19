//! Enforces the code-style rule "every public item has a runnable example" (AGENTS.md): each `pub`
//! function, type, trait, constant and method has a code block in its own doc comment, so it shows
//! up on its docs.rs page and runs as a doctest.
//!
//! Textual, like `architecture.rs`: it skips everything after the first `#[cfg(test)] mod tests`,
//! `#[doc(hidden)]` items and `__private`, and files that are only tests.

#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::fs;
use std::path::{Path, PathBuf};

const KINDS: &[&str] = &[
    "fn ",
    "async fn ",
    "struct ",
    "enum ",
    "trait ",
    "type ",
    "const ",
];

#[test]
fn every_public_item_has_an_example() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut missing = Vec::new();
    let mut checked = 0;
    for file in rust_files(&src) {
        let name = file
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if name.ends_with("tests.rs") {
            continue;
        }
        let text = fs::read_to_string(&file).unwrap();
        let text = cut_at_any(&text, &["#[cfg(test)]\nmod tests", "pub mod __private"]);
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            let Some(item) = public_item(line) else {
                continue;
            };
            let (has_example, hidden) = doc_above(&lines, i);
            if hidden {
                continue;
            }
            checked += 1;
            if !has_example {
                missing.push(format!("{name}:{} {item}", i + 1));
            }
        }
    }
    assert!(
        checked > 200,
        "the scan found only {checked} items; is it still reading the source?"
    );
    assert!(
        missing.is_empty(),
        "public items without an example in their doc comment:\n{}",
        missing.join("\n")
    );
}

/// The item's name when `line` declares a public item.
fn public_item(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("pub ")?;
    let kind = KINDS.iter().find(|k| rest.starts_with(**k))?;
    let name = &rest[kind.len()..];
    let end = name
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(name.len());
    Some(&name[..end])
}

/// Whether the doc comment right above line `i` holds a code block, and whether the item is
/// `#[doc(hidden)]`. Attribute lines between the comment and the item, single- or multi-line, are
/// skipped: anything that is neither a comment nor the end of a statement or block.
fn doc_above(lines: &[&str], i: usize) -> (bool, bool) {
    let (mut example, mut hidden) = (false, false);
    for line in lines[..i].iter().rev() {
        let line = line.trim();
        if let Some(doc) = line.strip_prefix("///") {
            example |= doc.trim_start().starts_with("```");
        } else if line.is_empty()
            || line.starts_with("//")
            || line.ends_with(';')
            || line.ends_with('{')
            || line.ends_with('}')
        {
            break;
        } else {
            hidden |= line.contains("doc(hidden)");
        }
    }
    (example, hidden)
}

fn cut_at_any<'a>(text: &'a str, markers: &[&str]) -> &'a str {
    let end = markers
        .iter()
        .filter_map(|m| text.find(m))
        .min()
        .unwrap_or(text.len());
    &text[..end]
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    files.sort();
    files
}
