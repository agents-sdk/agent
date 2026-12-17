use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use super::{Error, ErrorKind};

/// A model identifier: `<provider or profile>/<model>`.
///
/// Everything before the first `/` is the provider (`[a-z0-9-]+`); everything after it is the model
/// name, which may itself contain `/` (`openrouter/meta-llama/llama-4`). There is no other syntax.
///
/// ```
/// use agent::provider::ModelId;
///
/// let id: ModelId = "openrouter/meta-llama/llama-4".parse()?;
/// assert_eq!(id.provider(), "openrouter");
/// assert_eq!(id.model(), "meta-llama/llama-4");
/// assert_eq!(id.to_string(), "openrouter/meta-llama/llama-4");
/// # Ok::<(), agent::provider::Error>(())
/// ```
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModelId {
    full: Arc<str>,
    split: usize,
}

impl ModelId {
    /// Parses a model ID, failing with [`ErrorKind::InvalidRequest`] if it is not
    /// `<provider>/<model>`.
    ///
    /// # Errors
    ///
    /// Returns an error when the provider segment is empty or contains characters other than
    /// lowercase ASCII letters, digits and `-`, or when the model segment is empty.
    ///
    /// ```
    /// use agent::provider::ModelId;
    ///
    /// let id = ModelId::parse("openrouter/meta-llama/llama-4")?;
    /// assert_eq!(id.provider(), "openrouter");
    /// assert_eq!(id.model(), "meta-llama/llama-4"); // everything after the first `/`
    /// assert!(ModelId::parse("no-provider").is_err());
    /// # Ok::<(), agent::Error>(())
    /// ```
    pub fn parse(s: &str) -> Result<Self, Error> {
        let invalid = |why: &str| {
            Error::new(
                ErrorKind::InvalidRequest,
                format!("invalid model id `{s}`: {why}; expected `<provider>/<model>`"),
            )
        };
        let (provider, model) = s.split_once('/').ok_or_else(|| invalid("missing `/`"))?;
        if provider.is_empty() {
            return Err(invalid("empty provider"));
        }
        if !provider
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(invalid("provider may only contain `a-z`, `0-9` and `-`"));
        }
        if model.is_empty() {
            return Err(invalid("empty model name"));
        }
        Ok(Self {
            full: Arc::from(s),
            split: provider.len(),
        })
    }

    /// An ID the library names itself (`faux/scripted`): `provider` is already a valid provider
    /// segment and `model` is not empty, so there is nothing to parse.
    #[cfg_attr(
        not(feature = "testing"),
        allow(dead_code, reason = "named by the test doubles")
    )]
    pub(crate) fn known(provider: &'static str, model: &'static str) -> Self {
        Self {
            full: Arc::from(format!("{provider}/{model}")),
            split: provider.len(),
        }
    }

    /// The provider or profile part, before the first `/`.
    ///
    /// ```
    /// assert_eq!(agent::provider::ModelId::parse("openai/gpt-5")?.provider(), "openai");
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn provider(&self) -> &str {
        &self.full[..self.split]
    }

    /// The model name, everything after the first `/`.
    ///
    /// ```
    /// assert_eq!(agent::provider::ModelId::parse("openai/gpt-5")?.model(), "gpt-5");
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn model(&self) -> &str {
        &self.full[self.split + 1..]
    }

    /// The full ID as written.
    ///
    /// ```
    /// assert_eq!(agent::provider::ModelId::parse("openai/gpt-5")?.as_str(), "openai/gpt-5");
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.full
    }
}

impl FromStr for ModelId {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Error> {
        Self::parse(s)
    }
}

impl fmt::Display for ModelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.full)
    }
}

impl fmt::Debug for ModelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ModelId({:?})", &*self.full)
    }
}

/// The identifier of one tool call, assigned by the provider (or by the library when the provider
/// assigns none).
///
/// ```
/// use agent::provider::ToolCallId;
///
/// let id = ToolCallId::new("call_1");
/// assert_eq!(id.as_str(), "call_1");
/// ```
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ToolCallId(Arc<str>);

impl ToolCallId {
    /// Wraps a provider-assigned ID.
    ///
    /// ```
    /// let id = agent::provider::ToolCallId::new("call_1");
    /// assert_eq!(id.as_str(), "call_1");
    /// ```
    #[must_use]
    pub fn new(id: impl Into<Arc<str>>) -> Self {
        Self(id.into())
    }

    /// The ID as a string.
    ///
    /// ```
    /// assert_eq!(agent::provider::ToolCallId::from("call_1").as_str(), "call_1");
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ToolCallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for ToolCallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ToolCallId({:?})", &*self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_ids() {
        for (s, p, m) in [
            (
                "anthropic/claude-sonnet-4-5",
                "anthropic",
                "claude-sonnet-4-5",
            ),
            ("openai-chat/my-model", "openai-chat", "my-model"),
            (
                "openrouter/meta-llama/llama-4",
                "openrouter",
                "meta-llama/llama-4",
            ),
            ("a1/x", "a1", "x"),
        ] {
            let id = ModelId::parse(s).unwrap();
            assert_eq!((id.provider(), id.model(), id.as_str()), (p, m, s));
        }
    }

    #[test]
    fn rejects_invalid_ids() {
        for s in [
            "",
            "gpt-5",
            "/gpt-5",
            "openai/",
            "OpenAI/gpt-5",
            "open_ai/gpt-5",
            "openai:gpt-5",
        ] {
            let err = ModelId::parse(s).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidRequest, "{s}");
        }
    }
}
