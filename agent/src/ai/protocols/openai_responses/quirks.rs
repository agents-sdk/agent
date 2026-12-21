//! How a Responses-compatible endpoint differs from OpenAI's own: the [`Quirks`], and how a
//! profile's `[quirks]` table is read into them. The vocabulary of quirks is this protocol's own;
//! how one is written is the shared rule of [`crate::ai::protocols::quirk`]. Pure.

use crate::ai::protocols::quirk;
use crate::provider::Error;

/// How a compatible endpoint differs from OpenAI's own. Loaded from a profile's `[quirks]` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Quirks {
    /// The profile ID: the `provider_options` namespace and the provider in message metadata.
    pub(crate) provider: String,
    /// What the `originator` header says on every request, when the endpoint expects its caller to
    /// name itself: a subscription backend that admits known clients.
    pub(crate) originator: Option<String>,
}

impl Quirks {
    /// The protocol as its reference implementation speaks it, under a profile's name: what a
    /// profile that declares no quirks gets.
    pub(crate) fn neutral(provider: &str) -> Self {
        Self {
            provider: provider.into(),
            originator: None,
        }
    }

    /// OpenAI's own endpoint.
    #[cfg(test)]
    pub(crate) fn openai() -> Self {
        Self::neutral("openai")
    }

    /// Reads a profile's `[quirks]` table (`None` when it has none) into the protocol's quirks.
    ///
    /// A quirk this protocol does not know is left out and reported in `warnings`, unless it is
    /// marked `required`, which refuses the profile: what it asks for would not be done.
    pub(crate) fn read(
        id: &str,
        table: Option<toml::Table>,
        warnings: &mut Vec<String>,
    ) -> Result<Self, Error> {
        let mut quirks = Self::neutral(id);
        for (key, value) in table.unwrap_or_default() {
            match key.as_str() {
                "originator" => {
                    quirks.originator =
                        Some(quirk::text(&quirk::value_of(value, &key, id)?, &key, id)?);
                }
                _ => quirk::unknown(id, &key, &value, warnings)?,
            }
        }
        Ok(quirks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(table: Option<toml::Table>) -> (Result<Quirks, Error>, Vec<String>) {
        let mut warnings = Vec::new();
        let quirks = Quirks::read("codex", table, &mut warnings);
        (quirks, warnings)
    }

    fn table(text: &str) -> Option<toml::Table> {
        toml::from_str::<toml::Table>(text).ok()
    }

    #[test]
    fn a_profile_without_quirks_speaks_the_protocol_under_its_name() {
        let (quirks, warnings) = read(None);
        assert_eq!(quirks.unwrap(), Quirks::neutral("codex"));
        assert!(warnings.is_empty());
        let (quirks, warnings) = read(Some(toml::Table::new()));
        assert_eq!(quirks.unwrap().originator, None);
        assert!(warnings.is_empty());
    }

    #[test]
    fn the_originator_is_read_in_both_forms() {
        for text in [
            "originator = \"agent\"\n",
            "originator = { value = \"agent\", required = true }\n",
        ] {
            let (quirks, warnings) = read(table(text));
            assert_eq!(
                quirks.unwrap().originator.as_deref(),
                Some("agent"),
                "{text}"
            );
            assert!(warnings.is_empty(), "{text}");
        }
    }

    #[test]
    fn an_originator_that_is_not_a_string_is_refused() {
        for text in [
            "originator = 7\n",
            "originator = true\n",
            "originator = { required = true }\n",
        ] {
            let (quirks, _) = read(table(text));
            let err = quirks.unwrap_err();
            assert_eq!(err.kind(), crate::provider::ErrorKind::InvalidRequest);
            assert_eq!(err.provider(), Some("codex"));
            assert!(!err.to_string().is_empty(), "{text}");
        }
    }

    #[test]
    fn an_unknown_quirk_is_left_out_or_refuses_the_profile() {
        let (_, warnings) = read(table("future_key = true\n"));
        assert_eq!(
            warnings,
            vec!["profile `codex`: unknown quirk `future_key` left out"]
        );
        let (quirks, _) = read(table("future_key = { value = true, required = true }\n"));
        assert!(
            quirks.unwrap_err().to_string().contains("marked required"),
            "a required quirk this version does not know refuses the profile"
        );
    }

    #[test]
    fn the_shared_rules_hold() {
        // A table without `value`, and one with keys besides `value` and `required`.
        for text in [
            "originator = { required = false }\n",
            "originator = { value = \"agent\", other = 1 }\n",
        ] {
            let (quirks, _) = read(table(text));
            assert!(quirks.is_err(), "{text}");
        }
    }
}
