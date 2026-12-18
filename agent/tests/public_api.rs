//! Checks on the public-API snapshot (`tests/public-api.txt`, written by `cargo public-api`; the CI job
//! `public-api` fails when it is out of date):
//!
//! - every type in a public signature comes from `std`, `serde` or `serde_json` (AGENTS.md, rules for
//!   public items, 3); `futures_core::Stream` only as a trait impl;
//! - the number of public items per module, as a reviewed snapshot: every new `pub` item shows up in
//!   the pull request and needs a reason in review.
//!
//! After regenerating `public-api.txt`, update the count with
//! `cargo insta test -p agent --test public_api --accept` and explain the change in the pull request.

#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::collections::BTreeMap;
use std::fmt::Write as _;

const SNAPSHOT: &str = include_str!("public-api.txt");

/// Crates whose types may appear in public signatures. `core` and `alloc` are `std`; `serde_core` is
/// where `serde` 1.x defines its traits.
const ALLOWED: &[&str] = &[
    "agent",
    "core",
    "alloc",
    "std",
    "serde",
    "serde_core",
    "serde_json",
];

/// The primitive types. `cargo public-api` writes the methods of their trait impls as
/// `pub fn bool::schema()`: a type before the `::`, not a crate.
const PRIMITIVES: &[&str] = &[
    "bool", "char", "str", "f32", "f64", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16",
    "u32", "u64", "u128", "usize",
];

/// The crate roots of every path in `line`: `serde_json` in `-> serde_json::Value`.
fn roots(line: &str) -> Vec<&str> {
    let bytes = line.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(offset) = line[at..].find("::") {
        let end = at + offset;
        let mut start = end;
        while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
            start -= 1;
        }
        // Only the first segment of a path: not preceded by `::`, and lowercase (not `Self::`).
        let first = start < 2 || &line[start - 2..start] != "::";
        if first
            && start < end
            && bytes[start].is_ascii_lowercase()
            && !PRIMITIVES.contains(&&line[start..end])
        {
            found.push(&line[start..end]);
        }
        at = end + 2;
    }
    found
}

#[test]
fn public_signatures_use_only_allowed_crates() {
    let mut offending = Vec::new();
    for line in SNAPSHOT.lines() {
        for root in roots(line) {
            let stream_impl = root == "futures_core"
                && line.starts_with("impl futures_core::stream::Stream for agent::");
            if !ALLOWED.contains(&root) && !stream_impl {
                offending.push(format!("{root}: {line}"));
            }
        }
    }
    assert!(
        offending.is_empty(),
        "types from crates outside std, serde and serde_json in the public API:\n{}",
        offending.join("\n")
    );
}

/// The module an item path belongs to, and whether it is a member of a type (a method, an
/// associated item or a variant) rather than an item of the module.
fn module_of(path: &str) -> (String, bool) {
    let segments: Vec<&str> = path.split("::").collect();
    let type_at = segments
        .iter()
        .position(|segment| segment.starts_with(|c: char| c.is_ascii_uppercase()));
    match type_at {
        // `agent::ai::Model::retry`: member of a type in `agent::ai`.
        Some(at) if at + 1 < segments.len() => (segments[..at].join("::"), true),
        // `agent::ai::Model`: an item of `agent::ai`.
        Some(at) => (segments[..at].join("::"), false),
        // `agent::model`, `agent::ai::middleware`: a function, module or re-export.
        None => (segments[..segments.len() - 1].join("::"), false),
    }
}

/// The path of the item a `pub` line declares, generics removed: `agent::Agent::new` from
/// `fn agent::Agent<M>::new(..) -> ..`.
fn item_path(rest: &str) -> String {
    let Some(start) = rest.find("agent") else {
        return String::new();
    };
    let mut path = String::new();
    let mut depth = 0;
    let mut chars = rest[start..].chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '<' => depth += 1,
            '>' if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            '(' | ' ' | ',' => break,
            ':' if chars.peek() != Some(&':') && !path.ends_with(':') => break,
            _ => path.push(c),
        }
    }
    path
}

#[test]
fn public_item_count_per_module() {
    let mut counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for line in SNAPSHOT.lines() {
        let Some(rest) = line.strip_prefix("pub ") else {
            continue;
        };
        // `pub fn agent::x(..)`, `pub struct agent::X`, `pub agent::X::field: T`, `pub use agent::y`.
        let path = item_path(rest);
        if path.is_empty() || path == "agent" {
            continue;
        }
        let (module, member) = module_of(&path);
        let entry = counts.entry(module).or_default();
        if member {
            entry.1 += 1;
        } else {
            entry.0 += 1;
        }
    }
    let mut report = String::from("module: items, members (methods, fields, variants)\n");
    for (module, (items, members)) in &counts {
        writeln!(report, "{module}: {items}, {members}").unwrap();
    }
    insta::assert_snapshot!(report);
}
