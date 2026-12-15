//! The model catalog: what is known about a model, read from the file compiled into the crate.
//!
//! Hides from users: where the facts about a model are kept, which of its names is the one it is
//! listed under and which are aliases, and what becomes of a key this version does not know.
//!
//! The catalog describes models; it decides nothing. A model that is not in it still runs, through
//! its profile. Reading it is pure.

#![allow(
    dead_code,
    reason = "the catalog is read by the capability accessors `Model` gains in plan step 1.5"
)]

use std::fmt::Display;

use crate::provider::{Error, ErrorKind, ModelId, ModelInfo};

/// The catalog format this version reads. A file written for another version is refused whole.
const SCHEMA: i64 = 1;

/// The catalog compiled in.
const BUILT_IN: &str = include_str!("../../catalog.toml");

/// The entries of a catalog, and what was left out while reading them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Catalog {
    models: Vec<Entry>,
    /// One line for each key this version does not know. It was left out.
    warnings: Vec<String>,
}

/// What is known about one model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    /// The model's ID under the name it is listed under: `deepseek/deepseek-v4-pro`.
    pub(crate) id: ModelId,
    /// Other model names that mean this model.
    pub(crate) aliases: Vec<String>,
    pub(crate) context_window: Option<u32>,
    pub(crate) max_output_tokens: Option<u32>,
    /// Whether the model reasons. `None`: not known.
    pub(crate) reasoning: Option<bool>,
    /// Whether the model takes images. `None`: not known.
    pub(crate) image: Option<bool>,
    /// The model is gone. Its entry and its names stay.
    pub(crate) retired: bool,
    /// The date (`YYYY-MM-DD`) the facts above were last checked.
    pub(crate) checked: String,
}

impl Entry {
    /// The entry as the spec's [`ModelInfo`]: the ID under the name it is listed under, and the
    /// limits. What is not known stays empty; nothing is guessed.
    pub(crate) fn info(&self) -> ModelInfo {
        let mut info = ModelInfo::new(self.id.clone());
        if let Some(tokens) = self.context_window {
            info = info.with_context_window(tokens);
        }
        if let Some(tokens) = self.max_output_tokens {
            info = info.with_max_output_tokens(tokens);
        }
        info
    }

    /// The names this entry answers to: the one it is listed under, then its aliases.
    fn names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.id.model()).chain(self.aliases.iter().map(String::as_str))
    }
}

/// Reads a catalog from its TOML text.
///
/// What the format cannot carry is an error: a file for another schema version, an entry without
/// its provider, its ID or the date it was checked, a value of the wrong shape, and two entries
/// of a provider that claim the same name. A key this version does not know is left out and
/// reported in the warnings.
pub(crate) fn parse(text: &str) -> Result<Catalog, Error> {
    let mut root: toml::Table = toml::from_str(text)
        .map_err(|e| malformed(format!("not valid toml: {}", e.to_string().trim_end())))?;
    let schema = integer(&mut root, "schema")
        .map_err(malformed)?
        .ok_or_else(|| malformed("`schema` is missing"))?;
    if schema != SCHEMA {
        return Err(malformed(format!(
            "schema version {schema}: this version reads {SCHEMA}"
        )));
    }
    let rows = match root.remove("model") {
        None => Vec::new(),
        Some(toml::Value::Array(rows)) => rows,
        Some(_) => return Err(malformed("`model` must be an array of tables")),
    };
    let mut warnings: Vec<String> = root
        .keys()
        .map(|key| format!("unknown key `{key}` left out"))
        .collect();

    let mut models = Vec::new();
    for row in rows {
        let entry = read_entry(row, &models, &mut warnings)?;
        models.push(entry);
    }
    Ok(Catalog { models, warnings })
}

/// The built-in catalog's entry for a model ID, by the name it is listed under or by an alias.
/// `None` when the catalog does not know the model.
pub(crate) fn lookup(id: &ModelId) -> Result<Option<Entry>, Error> {
    let catalog = parse(BUILT_IN)?;
    debug_assert!(
        catalog.warnings.is_empty(),
        "the built-in catalog carries a key this version does not know"
    );
    Ok(lookup_in(&catalog, id).cloned())
}

/// An entry of this catalog for a model ID.
pub(crate) fn lookup_in<'a>(catalog: &'a Catalog, id: &ModelId) -> Option<&'a Entry> {
    catalog.models.iter().find(|entry| {
        entry.id.provider() == id.provider() && entry.names().any(|name| name == id.model())
    })
}

fn read_entry(
    row: toml::Value,
    before: &[Entry],
    warnings: &mut Vec<String>,
) -> Result<Entry, Error> {
    let toml::Value::Table(mut table) = row else {
        return Err(malformed("`model` must be an array of tables"));
    };
    let provider = text(&mut table, "provider").map_err(malformed)?;
    let name = text(&mut table, "id").map_err(malformed)?;
    let listed = provider
        .filter(|p| is_provider(p))
        .zip(name.filter(|n| !n.is_empty()));
    let Some((provider, name)) = listed else {
        return Err(malformed(
            "an entry needs a `provider` of `a-z`, `0-9` and `-`, and an `id`",
        ));
    };
    let id = ModelId::parse(&format!("{provider}/{name}"))
        .map_err(|e| malformed(format!("`provider` and `id` do not make a model id: {e}")))?;
    let listed = format!("entry `{id}`");
    let invalid = |what: String| {
        Error::new(
            ErrorKind::InvalidRequest,
            format!("invalid catalog {listed}: {what}"),
        )
    };

    let aliases = strings(&mut table, "aliases")
        .map_err(invalid)?
        .unwrap_or_default();
    if aliases.iter().any(String::is_empty) {
        return Err(invalid("`aliases` may not hold an empty name".into()));
    }
    let checked = text(&mut table, "checked")
        .map_err(invalid)?
        .ok_or_else(|| {
            invalid("`checked` is missing: the date the facts were last checked".into())
        })?;
    if !is_date(&checked) {
        return Err(invalid(format!(
            "`checked` is `{checked}`; a date is written `YYYY-MM-DD`"
        )));
    }
    let context_window = tokens(&mut table, "context_window").map_err(invalid)?;
    let max_output_tokens = tokens(&mut table, "max_output_tokens").map_err(invalid)?;
    let reasoning = flag(&mut table, "reasoning").map_err(invalid)?;
    let image = flag(&mut table, "image").map_err(invalid)?;
    let retired = flag(&mut table, "retired")
        .map_err(invalid)?
        .unwrap_or(false);
    for key in table.keys() {
        warnings.push(format!("{listed}: unknown key `{key}` left out"));
    }

    let entry = Entry {
        id,
        aliases,
        context_window,
        max_output_tokens,
        reasoning,
        image,
        retired,
        checked,
    };
    for (at, alias) in entry.aliases.iter().enumerate() {
        if alias == entry.id.model() {
            return Err(invalid("an alias may not be the ID itself".into()));
        }
        if entry.aliases[..at].contains(alias) {
            return Err(invalid(format!("`{alias}` is named twice as an alias")));
        }
    }
    // A name is claimed once per provider: one that named two models would send for either.
    for name in entry.names() {
        let taken = before
            .iter()
            .filter(|other| other.id.provider() == entry.id.provider())
            .any(|other| other.names().any(|other| other == name));
        if taken {
            return Err(invalid(format!(
                "`{name}` is already the name of an earlier entry of the provider"
            )));
        }
    }
    Ok(entry)
}

/// Takes a string key out of a table; `None` when the key is not there.
fn text(table: &mut toml::Table, key: &str) -> Result<Option<String>, String> {
    match table.remove(key) {
        None => Ok(None),
        Some(toml::Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

fn integer(table: &mut toml::Table, key: &str) -> Result<Option<i64>, String> {
    match table.remove(key) {
        None => Ok(None),
        Some(toml::Value::Integer(value)) => Ok(Some(value)),
        Some(_) => Err(format!("`{key}` must be an integer")),
    }
}

fn strings(table: &mut toml::Table, key: &str) -> Result<Option<Vec<String>>, String> {
    match table.remove(key) {
        None => Ok(None),
        Some(toml::Value::Array(items)) => items
            .into_iter()
            .map(|item| match item {
                toml::Value::String(text) => Ok(text),
                _ => Err(format!("`{key}` must be an array of strings")),
            })
            .collect::<Result<Vec<String>, String>>()
            .map(Some),
        Some(_) => Err(format!("`{key}` must be an array of strings")),
    }
}

/// A number of tokens: not negative, and not more than the spec's counters hold.
fn tokens(table: &mut toml::Table, key: &str) -> Result<Option<u32>, String> {
    match table.remove(key) {
        None => Ok(None),
        Some(toml::Value::Integer(value)) => u32::try_from(value)
            .map(Some)
            .map_err(|_| format!("`{key}` must be a number of tokens up to {}", u32::MAX)),
        Some(_) => Err(format!("`{key}` must be a number of tokens")),
    }
}

fn flag(table: &mut toml::Table, key: &str) -> Result<Option<bool>, String> {
    match table.remove(key) {
        None => Ok(None),
        Some(toml::Value::Boolean(flag)) => Ok(Some(flag)),
        Some(_) => Err(format!("`{key}` must be a boolean")),
    }
}

/// The provider segment of a model ID: lowercase ASCII letters, digits and `-`.
fn is_provider(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A calendar date as `YYYY-MM-DD`, with a month and a day that exist.
fn is_date(value: &str) -> bool {
    let mut parts = value.split('-');
    let (Some(year), Some(month), Some(day), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if [(year, 4), (month, 2), (day, 2)]
        .iter()
        .any(|(part, width)| part.len() != *width || !part.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        year.parse::<u32>(),
        month.parse::<u32>(),
        day.parse::<u32>(),
    ) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => return false,
    };
    (1..=days).contains(&day)
}

fn malformed(what: impl Display) -> Error {
    Error::new(
        ErrorKind::InvalidRequest,
        format!("invalid catalog: {what}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Catalog {
        parse(text).unwrap()
    }

    fn refusal(text: &str) -> Error {
        parse(text).unwrap_err()
    }

    fn entry(provider: &str, id: &str) -> String {
        format!("[[model]]\nprovider = \"{provider}\"\nid = \"{id}\"\nchecked = \"2026-12-14\"\n")
    }

    /// An entry of provider `x` named `m`, with `extra` added to it.
    fn with(extra: &str) -> String {
        format!("schema = 1\n{}{extra}\n", entry("x", "m"))
    }

    fn id(s: &str) -> ModelId {
        ModelId::parse(s).unwrap()
    }

    #[test]
    fn the_built_in_catalog_reads_clean() {
        let catalog = read(BUILT_IN);
        assert!(catalog.warnings.is_empty(), "{:?}", catalog.warnings);
        assert_eq!(catalog.models.len(), 115);
        for entry in &catalog.models {
            assert!(
                [
                    "deepseek", "qwen", "moonshot", "zhipu", "hunyuan", "minimax", "doubao",
                    "qianfan", "mistral",
                ]
                .contains(&entry.id.provider()),
                "{entry:?}"
            );
            assert_eq!(
                entry.checked,
                if entry.id.provider() == "mistral" {
                    "2026-12-15"
                } else {
                    "2026-12-14"
                }
            );
            // The three models only rig names say whether they take images, not whether they reason.
            assert_eq!(
                entry.reasoning.is_none(),
                matches!(
                    entry.id.model(),
                    "glm-4.5-airx" | "glm-4.6-air" | "glm-4.6-x"
                ),
                "{entry:?}"
            );
            // Whether a model takes images is said for every model but Qwen's, and on Qianfan
            // for three of them alone.
            let said = match entry.id.provider() {
                "qwen" => false,
                "qianfan" => entry.id.model().starts_with("deepseek-v4.1-flash"),
                // For Codestral and Voxtral the references do not say, or disagree.
                "mistral" => !matches!(
                    entry.id.model(),
                    "codestral-latest" | "voxtral-small-latest"
                ),
                _ => true,
            };
            assert_eq!(entry.image.is_some(), said, "{entry:?}");
            // The M2 generation of MiniMax is gone from MiniMax's matrix, and Devstral is
            // deprecated on Mistral's model list: both stay retired.
            assert_eq!(
                entry.retired,
                entry.id.provider() == "minimax" && entry.id.model().starts_with("MiniMax-M2")
                    || entry.id.model() == "devstral-medium-latest",
                "{entry:?}"
            );
            // Both limits are stated for every model of TokenHub, of MiniMax, of Volcano Ark and
            // of Qianfan ModelBuilder, and for one GLM model: what one of pi's tests states.
            let limits = entry.id.provider() == "hunyuan"
                || entry.id.provider() == "minimax"
                || entry.id.provider() == "doubao"
                || entry.id.provider() == "qianfan"
                || entry.id.model() == "glm-5.3-flash";
            assert_eq!(entry.max_output_tokens.is_some(), limits, "{entry:?}");
            // A context window alone is stated for the models of Mistral that its model list
            // carries: that list states no output limit.
            let window = limits
                || entry.id.provider() == "mistral"
                    && entry.id.model() != "magistral-medium-latest";
            assert_eq!(entry.context_window.is_some(), window, "{entry:?}");
        }
        assert_eq!(
            lookup(&id("deepseek/deepseek-v4-flash-vision-exp"))
                .unwrap()
                .map(|entry| entry.image),
            Some(Some(true))
        );
        assert_eq!(
            lookup(&id("deepseek/deepseek-flash"))
                .unwrap()
                .map(|e| e.image),
            Some(Some(false))
        );
    }

    #[test]
    fn a_model_is_found_by_its_id_and_by_its_aliases() {
        let catalog = read(&format!(
            "schema = 1\n{}aliases = [\"deepseek-reasoner\", \"deepseek-v4\"]\n",
            entry("deepseek", "deepseek-v4-pro")
        ));
        assert_eq!(catalog.models.len(), 1);
        for name in ["deepseek-v4-pro", "deepseek-reasoner", "deepseek-v4"] {
            let found = lookup_in(&catalog, &id(&format!("deepseek/{name}"))).unwrap();
            assert_eq!(found.id.as_str(), "deepseek/deepseek-v4-pro");
            assert_eq!(found.info().id.as_str(), "deepseek/deepseek-v4-pro");
        }
        assert_eq!(lookup_in(&catalog, &id("openai/deepseek-v4-pro")), None);
        assert_eq!(lookup_in(&catalog, &id("deepseek/deepseek-chat")), None);
        assert_eq!(lookup(&id("deepseek/no-such-model")).unwrap(), None);
    }

    #[test]
    fn the_entry_becomes_the_model_info() {
        let catalog = read(&format!(
            "schema = 1\n{}context_window = 128000\nmax_output_tokens = 8192\n",
            entry("x", "m")
        ));
        let info = catalog.models[0].info();
        assert_eq!(info.id.as_str(), "x/m");
        assert_eq!(info.context_window, Some(128_000));
        assert_eq!(info.max_output_tokens, Some(8192));
        // What is not known stays empty; nothing is guessed.
        let bare = read(&format!("schema = 1\n{}", entry("x", "m"))).models[0].info();
        assert_eq!(bare, ModelInfo::new(id("x/m")));
    }

    #[test]
    fn a_model_that_is_gone_stays_listed() {
        let catalog = read(&with("retired = true"));
        assert!(catalog.models[0].retired);
        assert_eq!(
            lookup_in(&catalog, &id("x/m")).map(|entry| entry.retired),
            Some(true)
        );
    }

    #[test]
    fn a_file_for_another_version_is_refused_whole() {
        for (text, message) in [
            (
                "schema = 2\n",
                "invalid catalog: schema version 2: this version reads 1",
            ),
            ("", "invalid catalog: `schema` is missing"),
            (
                "schema = \"1\"\n",
                "invalid catalog: `schema` must be an integer",
            ),
            (
                "model = \"x\"\nschema = 1\n",
                "invalid catalog: `model` must be an array of tables",
            ),
            (
                "schema = 1\nmodel = [\"x\"]\n",
                "invalid catalog: `model` must be an array of tables",
            ),
            (
                "schema = 1\n[[model]]\nid = \"m\"\nchecked = \"2026-12-14\"\n",
                "invalid catalog: an entry needs a `provider` of `a-z`, `0-9` and `-`, and an `id`",
            ),
            (
                "schema = 1\n[[model]]\nprovider = \"X\"\nid = \"m\"\nchecked = \"2026-12-14\"\n",
                "invalid catalog: an entry needs a `provider` of `a-z`, `0-9` and `-`, and an `id`",
            ),
            (
                "schema = 1\n[[model]]\nprovider = \"x\"\nchecked = \"2026-12-14\"\n",
                "invalid catalog: an entry needs a `provider` of `a-z`, `0-9` and `-`, and an `id`",
            ),
            (
                "schema = 1\n[[model]]\nprovider = \"x\"\nid = \"m\"\n",
                "invalid catalog entry `x/m`: `checked` is missing: the date the facts were last checked",
            ),
            (
                "schema = 1\n[[model]]\nprovider = \"x\"\nid = \"m\"\nchecked = \"yesterday\"\n",
                "invalid catalog entry `x/m`: `checked` is `yesterday`; a date is written `YYYY-MM-DD`",
            ),
        ] {
            let err = refusal(text);
            assert_eq!(err.kind(), ErrorKind::InvalidRequest, "{text:?}");
            assert_eq!(err.to_string(), message, "{text:?}");
        }
    }

    #[test]
    fn a_value_this_version_does_not_read_is_refused() {
        for (extra, message) in [
            (
                "context_window = \"128000\"",
                "`context_window` must be a number of tokens",
            ),
            (
                "context_window = -1",
                "`context_window` must be a number of tokens up to 4294967295",
            ),
            (
                "context_window = 4294967296",
                "`context_window` must be a number of tokens up to 4294967295",
            ),
            (
                "max_output_tokens = true",
                "`max_output_tokens` must be a number of tokens",
            ),
            ("reasoning = \"yes\"", "`reasoning` must be a boolean"),
            ("image = 1", "`image` must be a boolean"),
            ("retired = \"no\"", "`retired` must be a boolean"),
            (
                "aliases = \"other\"",
                "`aliases` must be an array of strings",
            ),
            ("aliases = [1]", "`aliases` must be an array of strings"),
            ("aliases = [\"\"]", "`aliases` may not hold an empty name"),
            ("aliases = [\"m\"]", "an alias may not be the ID itself"),
        ] {
            // The key is written after the entry's own `checked`, so it replaces it or adds to it.
            let text = format!("schema = 1\n{}{extra}\n", entry("x", "m"));
            let err = refusal(&text);
            assert_eq!(
                err.to_string(),
                format!("invalid catalog entry `x/m`: {message}"),
                "{extra}"
            );
        }
    }

    #[test]
    fn the_date_is_a_calendar_date() {
        for (date, valid) in [
            ("2026-12-14", true),
            ("2024-02-29", true),
            ("2000-02-29", true),
            ("1900-02-29", false),
            ("2026-02-29", false),
            ("2026-02-28", true),
            ("2026-13-01", false),
            ("2026-00-10", false),
            ("2026-12-32", false),
            ("2026-12-00", false),
            ("2026-4-05", false),
            ("26-12-14", false),
            ("2026/12/14", false),
            ("2026-12-14\n", false),
            ("２０２６-12-14", false),
        ] {
            assert_eq!(is_date(date), valid, "{date:?}");
        }
        let leap =
            read("schema = 1\n[[model]]\nprovider = \"x\"\nid = \"m\"\nchecked = \"2024-02-29\"\n");
        assert_eq!(leap.models[0].checked, "2024-02-29");
    }

    #[test]
    fn a_name_is_claimed_once_per_provider() {
        let twice = format!("schema = 1\n{}{}", entry("x", "m"), entry("x", "m"));
        assert_eq!(
            refusal(&twice).to_string(),
            "invalid catalog entry `x/m`: `m` is already the name of an earlier entry of the provider"
        );
        let clash = format!(
            "schema = 1\n{}{}aliases = [\"first\"]\n",
            entry("x", "first"),
            entry("x", "second")
        );
        assert_eq!(
            refusal(&clash).to_string(),
            "invalid catalog entry `x/second`: `first` is already the name of an earlier entry of the provider"
        );
        // Nor may one entry name the same alias twice.
        assert_eq!(
            refusal(&with("aliases = [\"a\", \"a\"]")).to_string(),
            "invalid catalog entry `x/m`: `a` is named twice as an alias"
        );
        assert_eq!(
            refusal(&with("aliases = [\"m\"]")).to_string(),
            "invalid catalog entry `x/m`: an alias may not be the ID itself"
        );
        // Another provider may list the same names.
        let other = read(&format!(
            "schema = 1\n{}{}",
            entry("x", "m"),
            entry("y", "m")
        ));
        assert_eq!(other.models.len(), 2);
    }

    #[test]
    fn an_unknown_key_is_left_out_and_reported() {
        let catalog = read(&format!(
            "schema = 1\nsource = \"docs\"\n{}knowledge_cutoff = \"2026-01\"\n",
            entry("x", "m")
        ));
        assert_eq!(
            catalog.warnings,
            [
                "unknown key `source` left out",
                "entry `x/m`: unknown key `knowledge_cutoff` left out",
            ]
        );
    }

    #[test]
    fn an_empty_catalog_is_a_catalog() {
        let catalog = read("schema = 1\n");
        assert_eq!(catalog.models.len(), 0);
        assert_eq!(catalog.warnings, [] as [String; 0]);
        assert_eq!(lookup_in(&catalog, &id("x/m")), None);
    }

    #[test]
    fn every_built_in_entry_is_served_by_a_built_in_profile() {
        for entry in &read(BUILT_IN).models {
            let found = crate::ai::profiles::resolve(&entry.id, &|name| match name {
                "DEEPSEEK_API_KEY"
                | "DASHSCOPE_API_KEY"
                | "MOONSHOT_API_KEY"
                | "ZHIPU_API_KEY"
                | "TENCENT_TOKENHUB_API_KEY"
                | "MINIMAX_API_KEY"
                | "ARK_API_KEY"
                | "QIANFAN_API_KEY"
                | "MISTRAL_API_KEY" => Some("sk".into()),
                _ => None,
            });
            assert!(found.is_ok(), "{entry:?}: {:?}", found.err());
        }
        // A model the catalog does not know still resolves: the catalog decides nothing.
        assert_eq!(
            lookup(&id("qwen/qwen3-max")).unwrap().map(|e| e.reasoning),
            Some(Some(true))
        );
        // The `kimi` models reason and take images; the `moonshot-v1` family does not reason,
        // and only its vision previews take images.
        let facts = |model: &str| {
            lookup(&id(&format!("moonshot/{model}")))
                .unwrap()
                .map(|entry| (entry.reasoning, entry.image))
        };
        assert_eq!(facts("kimi-k2.5"), Some((Some(true), Some(true))));
        assert_eq!(facts("moonshot-v1-8k"), Some((Some(false), Some(false))));
        assert_eq!(
            facts("moonshot-v1-128k-vision-preview"),
            Some((Some(false), Some(true)))
        );
        // The GLM models reason; the vision ones, a `v` in their name, take images.
        let facts = |model: &str| {
            lookup(&id(&format!("zhipu/{model}")))
                .unwrap()
                .map(|entry| (entry.reasoning, entry.image))
        };
        assert_eq!(facts("glm-4.6"), Some((Some(true), Some(false))));
        assert_eq!(facts("glm-4.5v"), Some((Some(true), Some(true))));
        assert_eq!(facts("glm-4.6-air"), Some((None, Some(false))));
        let info = lookup(&id("zhipu/glm-5.3-flash")).unwrap().unwrap().info();
        assert_eq!(info.context_window, Some(1_000_000));
        assert_eq!(info.max_output_tokens, Some(131_072));
        // Hunyuan's models say whether they reason and take images, and how far they go.
        let hunyuan = |model: &str| {
            lookup(&id(&format!("hunyuan/{model}")))
                .unwrap()
                .map(|entry| (entry.reasoning, entry.image))
        };
        assert_eq!(hunyuan("hy4"), Some((Some(true), Some(true))));
        assert_eq!(hunyuan("hy3"), Some((Some(true), Some(false))));
        assert_eq!(hunyuan("hy-mt3-lite"), Some((Some(false), Some(false))));
        let info = lookup(&id("hunyuan/hy4")).unwrap().unwrap().info();
        assert_eq!(info.context_window, Some(1_048_576));
        assert_eq!(info.max_output_tokens, Some(65_536));
        // The translation models answer to the names of the generation before too.
        let by_alias = lookup(&id("hunyuan/hy-mt2-pro"))
            .unwrap()
            .map(|entry| entry.id.model().to_owned());
        assert_eq!(by_alias.as_deref(), Some("hy-mt3-pro"));
        // MiniMax's M3 and M4 models take images; its M2 generation did not, and is retired.
        let facts = |model: &str| {
            lookup(&id(&format!("minimax/{model}")))
                .unwrap()
                .map(|entry| (entry.reasoning, entry.image, entry.retired))
        };
        assert_eq!(facts("MiniMax-M4"), Some((Some(true), Some(true), false)));
        assert_eq!(facts("MiniMax-M2"), Some((Some(true), Some(false), true)));
        let info = lookup(&id("minimax/MiniMax-M4")).unwrap().unwrap().info();
        assert_eq!(info.context_window, Some(1_000_000));
        assert_eq!(info.max_output_tokens, Some(262_144));
        // The models of Volcano Ark say whether they reason and how far they go.
        let ark = |model: &str| {
            lookup(&id(&format!("doubao/{model}")))
                .unwrap()
                .map(|entry| (entry.reasoning, entry.image))
        };
        assert_eq!(
            ark("doubao-seed-2-1-lite-260915"),
            Some((Some(true), Some(true)))
        );
        assert_eq!(
            ark("doubao-seed-translation-250915"),
            Some((Some(false), Some(false)))
        );
        let info = lookup(&id("doubao/doubao-seed-2-1-pro-260915"))
            .unwrap()
            .unwrap()
            .info();
        assert_eq!(info.context_window, Some(1_048_576));
        assert_eq!(info.max_output_tokens, Some(262_144));
        assert_eq!(lookup(&id("deepseek/deepseek-chat")).unwrap(), None);
        let unknown =
            crate::ai::profiles::resolve(&id("deepseek/deepseek-chat"), &|_| Some("sk".into()));
        assert!(unknown.is_ok());
    }

    #[test]
    fn the_models_of_qianfan_say_whether_they_reason_and_how_far_they_go() {
        let qianfan = |model: &str| {
            lookup(&id(&format!("qianfan/{model}")))
                .unwrap()
                .map(|entry| (entry.reasoning, entry.image))
        };
        assert_eq!(qianfan("ernie-5.1"), Some((Some(true), None)));
        assert_eq!(
            qianfan("deepseek-v4.1-flash"),
            Some((Some(true), Some(true)))
        );
        let info = lookup(&id("qianfan/ernie-5.1")).unwrap().unwrap().info();
        assert_eq!(info.context_window, Some(131_072));
        assert_eq!(info.max_output_tokens, Some(65_536));
    }

    #[test]
    fn the_models_of_mistral_say_whether_they_reason_and_how_far_they_go() {
        let mistral = |model: &str| {
            lookup(&id(&format!("mistral/{model}")))
                .unwrap()
                .map(|entry| (entry.reasoning, entry.image, entry.retired))
        };
        assert_eq!(
            mistral("mistral-large-latest"),
            Some((Some(false), Some(true), false))
        );
        assert_eq!(
            mistral("magistral-medium-latest"),
            Some((Some(true), Some(true), false))
        );
        assert_eq!(mistral("codestral-latest"), Some((Some(true), None, false)));
        assert_eq!(
            mistral("devstral-medium-latest"),
            Some((Some(false), Some(false), true))
        );
        let info = lookup(&id("mistral/mistral-small-latest"))
            .unwrap()
            .unwrap()
            .info();
        assert_eq!(info.context_window, Some(262_144));
        assert_eq!(info.max_output_tokens, None);
        // The model list's aliases answer too.
        let by_alias = lookup(&id("mistral/magistral-small-latest"))
            .unwrap()
            .map(|entry| entry.id.model().to_owned());
        assert_eq!(by_alias.as_deref(), Some("mistral-small-latest"));
    }
}
