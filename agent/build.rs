//! Finds the built-in providers: every directory under `providers/` that holds a `provider.toml`.
//!
//! No list in the source names them, so adding a provider is adding a directory. Three files are
//! written to `OUT_DIR`: `providers.rs`, the table `ai::providers::registry` compiles in;
//! `provider_tests.rs`, one test of the provider suite per directory; and `providers.md`, the table
//! of providers in the documentation of `agent::model`. Nothing here checks a profile: the library
//! reads them, and the provider suite tests every one.

#![allow(
    clippy::print_stdout,
    reason = "cargo reads a build script's instructions from its standard output"
)]

use std::error::Error;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() -> Result<(), Box<dyn Error>> {
    // `cfg(profiles)`: a protocol that providers speak through a profile is compiled in, so the
    // profile registry, `agent::model` and the HTTP shell are too.
    println!("cargo::rustc-check-cfg=cfg(profiles)");
    if env::var_os("CARGO_FEATURE_OPENAI").is_some()
        || env::var_os("CARGO_FEATURE_ANTHROPIC").is_some()
        || env::var_os("CARGO_FEATURE_PERPLEXITY").is_some()
        || env::var_os("CARGO_FEATURE_COHERE").is_some()
    {
        println!("cargo::rustc-cfg=profiles");
    }

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let root = manifest.join("providers");
    println!("cargo::rerun-if-changed=providers");

    let mut ids = Vec::new();
    for dir in fs::read_dir(&root)? {
        let dir = dir?.path();
        if dir.join("provider.toml").is_file() {
            if let Some(name) = dir.file_name().and_then(|name| name.to_str()) {
                ids.push(name.to_owned());
            }
        }
    }
    ids.sort();

    let mut table = String::from("&[\n");
    let mut tests = String::new();
    let mut docs = String::from("| provider | key | base URL (override) |\n| --- | --- | --- |\n");
    for id in &ids {
        let dir = root.join(id);
        let profile = dir.join("provider.toml");
        let models = dir.join("models.toml");
        let models = if models.is_file() {
            format!("include_str!({})", literal(&models))
        } else {
            "\"\"".to_owned()
        };
        writeln!(
            table,
            "    BuiltIn {{ id: {id:?}, profile: include_str!({}), models: {models} }},",
            literal(&profile)
        )?;
        let text = fs::read_to_string(&profile)?;
        docs.push_str(&doc_row(id, &text)?);
        // A provider's suite runs when its protocol is compiled in.
        let protocol = toml::from_str::<toml::Table>(&text)?
            .get("protocol")
            .and_then(toml::Value::as_str)
            .map(str::to_owned)
            .unwrap_or_default();
        let gate = match PROTOCOL_FEATURES.iter().find(|(name, _)| *name == protocol) {
            Some((_, feature)) => format!("#[cfg(feature = {feature:?})]\n"),
            None => String::new(),
        };
        writeln!(
            tests,
            "{gate}#[test]\nfn {}() {{\n    check({id:?});\n}}",
            id.replace('-', "_")
        )?;
    }
    table.push(']');

    let out = PathBuf::from(env::var("OUT_DIR")?);
    fs::write(out.join("providers.rs"), table)?;
    fs::write(out.join("provider_tests.rs"), tests)?;
    fs::write(out.join("providers.md"), docs)?;
    Ok(())
}

/// The feature that compiles in each protocol a profile may name: `protocols::FEATURES` in the crate.
const PROTOCOL_FEATURES: &[(&str, &str)] = &[
    ("openai-chat", "openai"),
    ("openai-responses", "openai"),
    ("anthropic-messages", "anthropic"),
    ("perplexity-agent", "perplexity"),
    ("cohere-chat", "cohere"),
];

/// A path as a string literal.
fn literal(path: &Path) -> String {
    format!("{:?}", path.display().to_string())
}

/// The documentation row of one provider: its key variable and its base-URL variable.
fn doc_row(id: &str, profile: &str) -> Result<String, Box<dyn Error>> {
    let profile: toml::Table = toml::from_str(profile)?;
    let text = |value: Option<&toml::Value>| value.and_then(toml::Value::as_str).map(str::to_owned);
    let auth = profile.get("auth");
    let key = match text(auth.and_then(|auth| auth.get("env"))) {
        Some(env) => {
            let required = auth
                .and_then(|auth| auth.get("required"))
                .and_then(toml::Value::as_bool)
                .unwrap_or(true);
            if required {
                format!("`{env}`")
            } else {
                format!("`{env}` (optional)")
            }
        }
        None => "—".to_owned(),
    };
    let url = match (
        text(profile.get("base_url")),
        text(profile.get("base_url_env")),
    ) {
        (Some(_), Some(env)) => format!("`{env}`"),
        (None, Some(env)) => format!("`{env}` (required)"),
        (_, None) => "—".to_owned(),
    };
    Ok(format!("| `{id}` | {key} | {url} |\n"))
}
