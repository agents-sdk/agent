//! Enforces the module rules in `docs/design/modules.md`:
//!
//! 1. every source file is classified as pure, shell or test — a new file fails until it is;
//! 2. modules depend only downward (`provider` ← `ai` ← `core`);
//! 3. pure files contain no effects (async, IO, clock, environment, randomness, shared mutability).
//!
//! The checks are textual on purpose: simple, fast, and good enough to catch an accidental import in
//! review. They skip everything after the first `#[cfg(test)]` in a file.

#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::fs;
use std::path::{Path, PathBuf};

/// Pure files (decisions only). `*` matches one path segment.
const PURE: &[&str] = &[
    "provider/error.rs",
    "provider/event.rs",
    "provider/ids.rs",
    "provider/message.rs",
    "provider/model.rs",
    "provider/request.rs",
    "provider/settings.rs",
    "provider/wire.rs",
    "ai/accumulate.rs",
    "ai/normalize.rs",
    "ai/think_split.rs",
    "ai/sse.rs",
    "ai/providers/mod.rs",
    "ai/providers/catalog.rs",
    "ai/providers/profile.rs",
    "ai/providers/registry.rs",
    "ai/protocols/mod.rs",
    "ai/protocols/endpoint.rs",
    "ai/protocols/quirk.rs",
    "ai/protocols/pipeline.rs",
    "core/snapshot.rs",
    "core/journal.rs",
    "core/resume.rs",
    "ai/schema.rs",
    "provider/order.rs",
    "conformance/registry.rs",
    "conformance/scenario.rs",
    "conformance/check.rs",
    "conformance/report.rs",
    "core/wire.rs",
    "testing/tape.rs",
    "testing/script.rs",
    "testing/rules.rs",
    "ai/protocols/*/quirks.rs",
    "ai/protocols/*/mod.rs",
    "ai/protocols/*/request.rs",
    "ai/protocols/*/response.rs",
    "ai/protocols/*/error.rs",
    "core/approval.rs",
    "core/layers.rs",
    "core/context.rs",
    "core/delivery.rs",
    "core/event.rs",
    "core/message.rs",
    "core/step.rs",
    "core/history.rs",
    "core/prepare.rs",
    "core/turn.rs",
];

/// Shell files (carry out decisions; may use async and IO).
const SHELL: &[&str] = &[
    "lib.rs",
    "provider/mod.rs",
    "provider/stream.rs",
    "ai/mod.rs",
    "ai/model.rs",
    "ai/prompt.rs",
    "ai/response.rs",
    "ai/http.rs",
    "ai/key.rs",
    "ai/protocols/shell.rs",
    "ai/profile.rs",
    "provider/pipe.rs",
    "ai/middleware/mod.rs",
    "ai/middleware/budget.rs",
    "ai/middleware/defaults.rs",
    "ai/middleware/think_tags.rs",
    "ai/middleware/cache.rs",
    "ai/middleware/fallback.rs",
    "ai/middleware/retry.rs",
    "ai/middleware/timeout.rs",
    "ai/time.rs",
    "provider/embed.rs",
    "core/mod.rs",
    "core/agent.rs",
    "core/drive.rs",
    "core/run_stream.rs",
    "core/control.rs",
    "core/steering.rs",
    "core/observe.rs",
    "core/sub_agent.rs",
    "core/tools.rs",
    "core/hooks.rs",
    "core/run.rs",
    "core/tool_cx.rs",
    "testing/mod.rs",
    "testing/cassette.rs",
    "testing/faux.rs",
    "testing/transcript.rs",
    "testing/call.rs",
    "conformance/mod.rs",
    "conformance/run.rs",
];

/// What a pure file may not contain.
const EFFECTS: &[&str] = &[
    "async ",
    ".await",
    "std::env",
    "std::fs",
    "std::net",
    "std::thread",
    "std::time::Instant",
    "Instant::now",
    // A `SystemTime` is a value; reading the clock is the effect.
    "SystemTime::now",
    "Mutex",
    "RwLock",
    "RefCell",
    "Cell<",
    "tokio::",
    "reqwest::",
    "rand::",
];

/// Modules each layer may not reach into.
const UPWARD: &[(&str, &[&str])] = &[
    (
        "provider/",
        &[
            "crate::ai",
            "crate::core",
            "crate::testing",
            "crate::conformance",
        ],
    ),
    (
        "ai/",
        &["crate::core", "crate::testing", "crate::conformance"],
    ),
    ("core/", &["crate::testing", "crate::conformance"]),
];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn relative(path: &Path) -> String {
    path.strip_prefix(src())
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

fn matches(pattern: &str, path: &str) -> bool {
    let p: Vec<_> = pattern.split('/').collect();
    let f: Vec<_> = path.split('/').collect();
    p.len() == f.len() && p.iter().zip(&f).all(|(p, f)| *p == "*" || p == f)
}

fn is_test_file(path: &str) -> bool {
    path.ends_with("_tests.rs")
}

/// The code a rule applies to: everything before the first `#[cfg(test)]`, without comments.
fn production_code(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap();
    let code = text.split("#[cfg(test)]").next().unwrap_or_default();
    code.lines()
        .map(|line| match line.find("//") {
            Some(i) => &line[..i],
            None => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn every_file_is_classified() {
    let mut all = Vec::new();
    files(&src(), &mut all);
    let unclassified: Vec<_> = all
        .iter()
        .map(|p| relative(p))
        .filter(|f| {
            !is_test_file(f)
                && !PURE.iter().any(|p| matches(p, f))
                && !SHELL.iter().any(|p| matches(p, f))
        })
        .collect();
    assert!(
        unclassified.is_empty(),
        "classify these files as pure or shell in tests/architecture.rs and docs/design/modules.md: {unclassified:?}"
    );
}

/// Whether `code` contains `effect` not followed by more of an identifier: `.await` matches
/// `x.await` and `x.await?`, not a field called `awaiting`.
fn contains_token(code: &str, effect: &str) -> bool {
    code.match_indices(effect).any(|(at, _)| {
        let ends_in_ident = effect.ends_with(|c: char| c.is_alphanumeric() || c == '_');
        let next = code[at + effect.len()..].chars().next();
        !ends_in_ident || !next.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

#[test]
fn the_effect_check_matches_whole_tokens() {
    assert!(contains_token("let x = f().await;", ".await"));
    assert!(contains_token("f().await?", ".await"));
    assert!(!contains_token("open.awaiting.remove(&id)", ".await"));
    assert!(contains_token("Mutex<u8>", "Mutex"));
    assert!(contains_token("use tokio::sync", "tokio::"));
}

#[test]
fn pure_files_have_no_effects() {
    let mut all = Vec::new();
    files(&src(), &mut all);
    let mut violations = Vec::new();
    for path in &all {
        let file = relative(path);
        if is_test_file(&file) || !PURE.iter().any(|p| matches(p, &file)) {
            continue;
        }
        let code = production_code(path);
        for effect in EFFECTS {
            if contains_token(&code, effect) {
                violations.push(format!("{file}: `{effect}`"));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "effects in pure files (move them to a shell file): {violations:?}"
    );
}

#[test]
fn modules_depend_only_downward() {
    let mut all = Vec::new();
    files(&src(), &mut all);
    let mut violations = Vec::new();
    for path in &all {
        let file = relative(path);
        if is_test_file(&file) {
            continue;
        }
        let code = production_code(path);
        for (layer, forbidden) in UPWARD {
            if !file.starts_with(layer) {
                continue;
            }
            for target in *forbidden {
                if code.contains(target) {
                    violations.push(format!("{file} uses `{target}`"));
                }
            }
        }
    }
    assert!(violations.is_empty(), "upward dependencies: {violations:?}");
}

#[test]
fn the_rules_themselves_work() {
    assert!(matches(
        "ai/protocols/*/request.rs",
        "ai/protocols/openai_chat/request.rs"
    ));
    assert!(!matches(
        "ai/protocols/*/request.rs",
        "ai/protocols/request.rs"
    ));
    assert!(is_test_file("ai/protocols/openai_chat/http_tests.rs"));
}
