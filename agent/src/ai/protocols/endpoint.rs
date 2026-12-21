//! How protocols and providers meet. A profile names a [`Protocol`] from [`PROTOCOLS`]; the protocol
//! reads the profile's quirks into an [`Endpoint`]: the request it sends, how its body becomes
//! events, and how a failure reads. All of it pure: the HTTP shell (`protocols::shell`) runs it over
//! the network, the provider suite runs it over recordings.
//!
//! One part of a profile's `[quirks]` is read the same way by every protocol that knows it, the
//! [`Envelope`]: headers a provider expects that say nothing about the wire format.

#![cfg_attr(
    not(any(feature = "openai", feature = "anthropic")),
    allow(
        dead_code,
        reason = "the envelope is read by the protocols that know its quirks: `openai-chat` and `anthropic-messages`"
    )
)]

use std::fmt::Debug;
use std::time::Duration;

use std::sync::Arc;

use super::Decoder;
use super::quirk;
use crate::provider::{Content, Error, Json, ModelInfo, Request, Role, Warning};

/// A protocol with one provider's quirks.
pub(crate) trait Endpoint: Debug + Send + Sync {
    /// The provider's name: on errors, events and the `provider_options` it reads.
    fn provider(&self) -> &str;

    /// Where requests go, after the base URL: `/chat/completions`.
    fn path(&self) -> &'static str;

    /// The body of the request this provider is sent. `model` is the model's catalog entry, when
    /// the catalog has one: a protocol whose wire format requires a value the request may leave out
    /// (the Messages API's `max_tokens`) takes the model's own from it, never a number of its own.
    fn request_body(&self, req: &Request, model: Option<&ModelInfo>) -> Result<Json, Error>;

    /// The settings of `req` that `body` does not carry as asked (RFC 0010): sent in the stream
    /// right after `Start`. Pure; reads the request and the body it produced.
    fn warnings(&self, req: &Request, body: &Json) -> Vec<Warning> {
        let _ = (req, body);
        Vec::new()
    }

    /// Headers the protocol sends with every request (an API version), besides the content type
    /// and the key. `req` is the request they go with: a header may follow it, as the ones of an
    /// [`Envelope`] do. The key's header and the request's own replace one of the same name.
    fn headers(&self, _req: &Request) -> Vec<(String, String)> {
        Vec::new()
    }

    /// The response header carrying the provider's request ID, if its API sends one: read into
    /// `Meta::request_id` and onto errors.
    fn request_id_header(&self) -> Option<&'static str> {
        None
    }

    /// A fresh decoder of this provider's response body.
    fn decoder(&self) -> Box<dyn Decoder>;

    /// The error a non-success HTTP response stands for; `retry_after` is the response's header.
    fn status_error(&self, status: u16, body: &str, retry_after: Option<Duration>) -> Error;
}

/// The headers an endpoint sends because its profile asks for them: three quirks, read the same way
/// by every protocol that knows them. A protocol's quirks hold one, and the protocol's
/// [`Endpoint::headers`] is a call to [`Envelope::headers`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Envelope {
    /// `request_headers`: sent with every request.
    pub(crate) every: Vec<(String, String)>,
    /// `headers_with_image`: sent with a request that carries an image.
    pub(crate) with_image: Vec<(String, String)>,
    /// `initiator_header`: the header that says who initiated the request.
    pub(crate) initiator: Option<String>,
}

impl Envelope {
    /// Reads its three quirks out of a profile's `[quirks]` table, taking them with it: what is
    /// left is the protocol's own. None there reads as an envelope that sends nothing.
    pub(crate) fn read(id: &str, table: &mut toml::Table) -> Result<Self, Error> {
        let every = header_table(table.remove("request_headers"), "request_headers", id)?;
        let with_image =
            header_table(table.remove("headers_with_image"), "headers_with_image", id)?;
        let initiator = table
            .remove("initiator_header")
            .map(|value| {
                let key = "initiator_header";
                let name = quirk::text(&quirk::value_of(value, key, id)?, key, id)?;
                if !quirk::is_header_name(&name) {
                    return Err(quirk::invalid(
                        id,
                        format!("quirk `{key}` `{name}` is not a header name"),
                    ));
                }
                Ok(name)
            })
            .transpose()?;
        Ok(Self {
            every,
            with_image,
            initiator,
        })
    }

    /// The headers of `req`: those of every request, then the one that says who initiated it, then
    /// those of a request that carries an image.
    pub(crate) fn headers(&self, req: &Request) -> Vec<(String, String)> {
        let mut headers = self.every.clone();
        if let Some(name) = &self.initiator {
            headers.push((name.clone(), initiator(req).to_owned()));
        }
        if carries_an_image(req) {
            headers.extend(self.with_image.iter().cloned());
        }
        headers
    }
}

/// A quirk that is a table of headers, `{ "X-Title" = "agent" }`, in the plain form or as the
/// `value` of one marked `required`; in the order the table sorts them.
fn header_table(
    value: Option<toml::Value>,
    key: &str,
    id: &str,
) -> Result<Vec<(String, String)>, Error> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    quirk::table_of(value, key, id)?
        .into_iter()
        .map(|(name, value)| {
            let at = format!("quirk `{key}.{name}`");
            if !quirk::is_header_name(&name) {
                return Err(quirk::invalid(id, format!("{at} is not a header name")));
            }
            let value = quirk::text(&value, &format!("{key}.{name}"), id)?;
            if !quirk::is_header_value(&value) {
                return Err(quirk::invalid(
                    id,
                    format!("{at} `{value}` is not a header value"),
                ));
            }
            Ok((name, value))
        })
        .collect()
}

/// Who a request says initiated it: `user` while the last message is the user's, `agent` once the
/// model's turn goes on — after an assistant message, or the result of a tool the model called.
fn initiator(req: &Request) -> &'static str {
    match req.messages.last().map(|message| message.role) {
        Some(Role::User) | None => "user",
        Some(_) => "agent",
    }
}

/// Whether a message of the request carries an image, in its own content or in a tool result's.
fn carries_an_image(req: &Request) -> bool {
    req.messages.iter().any(|message| {
        message.content.iter().any(|content| match content {
            Content::Image(_) => true,
            Content::ToolResult(result) => result
                .content
                .iter()
                .any(|content| matches!(content, Content::Image(_))),
            _ => false,
        })
    })
}

/// A protocol that providers can speak through a profile.
pub(crate) struct Protocol {
    /// The name a profile's `protocol` key gives.
    pub(crate) id: &'static str,
    /// Reads the profile's `[quirks]` (`None` when it has none) for the provider `id`. A quirk the
    /// protocol does not know goes into the warnings, or refuses the profile when marked
    /// `required`.
    pub(crate) configure: Configure,
}

/// How a protocol reads a profile's quirks: `(id, quirks, warnings) -> endpoint`.
pub(crate) type Configure =
    fn(&str, Option<toml::Table>, &mut Vec<String>) -> Result<Arc<dyn Endpoint>, Error>;

/// Every protocol that profiles can name. Adding a protocol adds an entry; adding a provider
/// adds none.
pub(crate) const PROTOCOLS: &[Protocol] = &[
    #[cfg(feature = "openai")]
    Protocol {
        id: "openai-chat",
        configure: super::openai_chat::configure,
    },
    #[cfg(feature = "openai")]
    Protocol {
        id: "openai-responses",
        configure: super::openai_responses::configure,
    },
    #[cfg(feature = "anthropic")]
    Protocol {
        id: "anthropic-messages",
        configure: super::anthropic::configure,
    },
    #[cfg(feature = "perplexity")]
    Protocol {
        id: "perplexity-agent",
        configure: super::perplexity::configure,
    },
    #[cfg(feature = "cohere")]
    Protocol {
        id: "cohere-chat",
        configure: super::cohere::configure,
    },
];

/// Every protocol a profile may name, compiled in or not, with the feature that compiles it in:
/// a profile naming one that is left out is refused with the feature to enable. `build.rs` keeps
/// the same list, to compile each provider's suite only with its protocol.
pub(crate) const FEATURES: &[(&str, &str)] = &[
    ("openai-chat", "openai"),
    ("openai-responses", "openai"),
    ("anthropic-messages", "anthropic"),
    ("perplexity-agent", "perplexity"),
    ("cohere-chat", "cohere"),
];

/// The protocol a profile names.
pub(crate) fn find(id: &str) -> Option<&'static Protocol> {
    PROTOCOLS.iter().find(|protocol| protocol.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Media, Message, ModelId, ToolResult};

    /// The envelope of provider `x` read from the body of a `[quirks]` table, and what the table
    /// still holds.
    fn read(table: &str) -> Result<(Envelope, toml::Table), Error> {
        let mut table: toml::Table = toml::from_str(table).unwrap();
        let envelope = Envelope::read("x", &mut table)?;
        Ok((envelope, table))
    }

    fn refusal(table: &str) -> String {
        read(table).unwrap_err().to_string()
    }

    fn pair(headers: &[(&str, &str)]) -> Vec<(String, String)> {
        headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn request(messages: Vec<Message>) -> Request {
        let mut req = Request::new(ModelId::parse("x/m").unwrap());
        req.messages = messages;
        req
    }

    fn image() -> Content {
        Content::Image(Media::url("image/png", "https://example.com/a.png"))
    }

    /// The three quirks as a profile writes them, beside one of the protocol's own.
    const WRITTEN: &str = r#"
max_tokens_field = "max_tokens"
initiator_header = "X-Initiator"

[request_headers]
"Editor-Version" = "vscode/1.107.0"
"Copilot-Integration-Id" = "vscode-chat"

[headers_with_image]
"Copilot-Vision-Request" = "true"
"#;

    #[test]
    fn no_quirk_is_an_envelope_that_sends_nothing() {
        let (envelope, left) = read("").unwrap();
        assert_eq!(envelope, Envelope::default());
        assert!(left.is_empty());
        assert!(
            envelope
                .headers(&request(vec![Message::user("hi")]))
                .is_empty()
        );
    }

    #[test]
    fn the_three_quirks_are_taken_and_the_rest_is_left_to_the_protocol() {
        let (envelope, left) = read(WRITTEN).unwrap();
        assert_eq!(left.keys().collect::<Vec<_>>(), ["max_tokens_field"]);
        assert_eq!(
            envelope.every,
            // In the order the table sorts them.
            pair(&[
                ("Copilot-Integration-Id", "vscode-chat"),
                ("Editor-Version", "vscode/1.107.0"),
            ])
        );
        assert_eq!(
            envelope.with_image,
            pair(&[("Copilot-Vision-Request", "true")])
        );
        assert_eq!(envelope.initiator.as_deref(), Some("X-Initiator"));
    }

    #[test]
    fn the_marked_form_is_read_too() {
        let (envelope, _) = read(
            r#"
initiator_header = { value = "X-Initiator", required = true }
request_headers = { value = { "X-Title" = "agent" }, required = true }
headers_with_image = { value = { "X-Image" = "yes" } }
"#,
        )
        .unwrap();
        assert_eq!(envelope.initiator.as_deref(), Some("X-Initiator"));
        assert_eq!(envelope.every, pair(&[("X-Title", "agent")]));
        assert_eq!(envelope.with_image, pair(&[("X-Image", "yes")]));
    }

    #[test]
    fn what_is_not_a_header_is_refused() {
        for (table, message) in [
            (
                "initiator_header = \"X Initiator\"\n",
                "quirk `initiator_header` `X Initiator` is not a header name",
            ),
            (
                "initiator_header = \"content-type\"\n",
                "quirk `initiator_header` `content-type` is not a header name",
            ),
            (
                "initiator_header = 7\n",
                "quirk `initiator_header` must be a string",
            ),
            (
                "initiator_header = { required = true }\n",
                "quirk `initiator_header` is a table without `value`",
            ),
            (
                "request_headers = 7\n",
                "quirk `request_headers` must be a table",
            ),
            (
                "request_headers = \"X-Title\"\n",
                "quirk `request_headers` must be a table",
            ),
            (
                "request_headers = { value = 7 }\n",
                "quirk `request_headers` must be a table",
            ),
            (
                "request_headers = { \"X Title\" = \"agent\" }\n",
                "quirk `request_headers.X Title` is not a header name",
            ),
            (
                "request_headers = { \"Content-Type\" = \"text/plain\" }\n",
                "quirk `request_headers.Content-Type` is not a header name",
            ),
            (
                "request_headers = { \"X-Title\" = 7 }\n",
                "quirk `request_headers.X-Title` must be a string",
            ),
            (
                "request_headers = { \"X-Title\" = \"  \" }\n",
                "quirk `request_headers.X-Title` `  ` is not a header value",
            ),
            (
                "headers_with_image = { \"X-Image\" = \"a\\nb\" }\n",
                "quirk `headers_with_image.X-Image` `a\nb` is not a header value",
            ),
        ] {
            assert_eq!(
                refusal(table),
                format!("invalid profile `x`: {message} (provider: x)"),
                "{table}"
            );
        }
    }

    fn headers_of(envelope: &Envelope, messages: Vec<Message>) -> Vec<(String, String)> {
        envelope.headers(&request(messages))
    }

    fn tool_result(content: Vec<Content>) -> Message {
        Message::new(
            Role::Tool,
            vec![Content::ToolResult(ToolResult::new("call_1", content))],
        )
    }

    #[test]
    fn who_initiated_the_request_is_who_spoke_last() {
        let (envelope, _) = read("initiator_header = \"X-Initiator\"\n").unwrap();
        let of = |value: &str| pair(&[("X-Initiator", value)]);
        assert_eq!(headers_of(&envelope, vec![]), of("user"));
        assert_eq!(headers_of(&envelope, vec![Message::user("hi")]), of("user"));
        // The model's turn goes on after what it produced.
        assert_eq!(
            headers_of(
                &envelope,
                vec![Message::user("hi"), Message::assistant("hello")]
            ),
            of("agent")
        );
        assert_eq!(
            headers_of(
                &envelope,
                vec![
                    Message::user("weather?"),
                    Message::new(Role::Assistant, vec![]),
                    tool_result(vec![Content::text("15°C")]),
                ]
            ),
            of("agent")
        );
        // A user message after an answer makes the request the user's again.
        assert_eq!(
            headers_of(
                &envelope,
                vec![
                    Message::user("hi"),
                    Message::assistant("hello"),
                    Message::user("and now?")
                ]
            ),
            of("user")
        );
        // Anything but a user message last means the model's turn goes on.
        assert_eq!(
            headers_of(
                &envelope,
                vec![Message::new(Role::System, vec![Content::text("be brief")])]
            ),
            of("agent")
        );
    }

    #[test]
    fn the_headers_of_an_image_request_follow_an_image_wherever_it_is() {
        let (envelope, _) = read("headers_with_image = { \"X-Image\" = \"yes\" }\n").unwrap();
        assert_eq!(headers_of(&envelope, vec![Message::user("hi")]), vec![]);
        assert_eq!(
            headers_of(
                &envelope,
                vec![Message::user("what is this?").with(image())]
            ),
            pair(&[("X-Image", "yes")])
        );
        assert_eq!(
            headers_of(
                &envelope,
                vec![
                    Message::user("look"),
                    tool_result(vec![Content::text("a"), image()])
                ]
            ),
            pair(&[("X-Image", "yes")])
        );
        // Only an image asks for them.
        assert_eq!(
            headers_of(
                &envelope,
                vec![Message::user("read this").with(Content::text("a document"))]
            ),
            vec![]
        );
    }

    #[test]
    fn every_header_comes_in_its_turn() {
        let (envelope, _) = read(WRITTEN).unwrap();
        assert_eq!(
            envelope.headers(&request(vec![
                Message::user("look"),
                tool_result(vec![image()])
            ])),
            pair(&[
                ("Copilot-Integration-Id", "vscode-chat"),
                ("Editor-Version", "vscode/1.107.0"),
                ("X-Initiator", "agent"),
                ("Copilot-Vision-Request", "true"),
            ])
        );
    }
}
