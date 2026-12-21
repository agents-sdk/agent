//! OpenAI Responses API, and every endpoint that speaks it and is described by a profile.
//!
//! Hides from users: the Responses wire format — input and output items, stream events, reasoning
//! items and their encrypted content, usage details — behind the same
//! [`StreamEvent`](crate::provider::StreamEvent)s as every other protocol. Only translation happens
//! here; ordering is guaranteed by the normalizer and accumulation by the library. The HTTP shell
//! only feeds body bytes to [`ResponsesDecoder`] and forwards what comes out.
//!
//! Vendor differences are expressed only as [`Quirks`]; there is no vendor-specific code here. A new
//! difference becomes a new quirk with a neutral default.

#![cfg_attr(
    not(feature = "reqwest"),
    allow(
        dead_code,
        unused_imports,
        reason = "the pure core has no HTTP shell until the transport is public"
    )
)]

mod error;
mod quirks;
mod request;
mod response;

pub(crate) use error::status_error;
pub(crate) use quirks::Quirks;
pub(crate) use request::request_body;

use std::sync::Arc;
use std::time::Duration;

use super::pipeline::{Mapper, Pipeline};
use super::{Decoder, Endpoint};
use crate::ai::sse::{SseDecoder, SseEvent};
use crate::provider::{Error, Json, ModelInfo, Request, StreamEvent};
use response::ResponseMapper;

/// Response body bytes → spec-conformant events: this protocol's mapper in the shared pipeline
/// (`protocols::pipeline`), which owns framing errors, cut bodies and spec ordering.
pub(crate) type ResponsesDecoder = Pipeline<SseDecoder, ResponseMapper>;

impl ResponsesDecoder {
    /// A decoder for a new stream.
    pub(crate) fn new(quirks: &Quirks) -> Self {
        Self::of(SseDecoder::new(), ResponseMapper::new(quirks))
    }
}

impl Mapper for ResponseMapper {
    type Frame = SseEvent;

    fn map(self, frame: &SseEvent) -> (Self, Result<Vec<StreamEvent>, Error>) {
        ResponseMapper::map(self, frame)
    }

    fn finish(self) -> Result<Vec<StreamEvent>, Error> {
        ResponseMapper::finish(self)
    }
}

/// This protocol as a provider's profile configures it (`super::PROTOCOLS`).
pub(crate) fn configure(
    id: &str,
    quirks: Option<toml::Table>,
    warnings: &mut Vec<String>,
) -> Result<Arc<dyn Endpoint>, Error> {
    Ok(Arc::new(ResponsesEndpoint(Arc::new(Quirks::read(
        id, quirks, warnings,
    )?))))
}

/// The Responses API with one provider's quirks. The mapping is the pure core's, given the quirks;
/// what is the endpoint's own is where the request goes and which headers it carries.
#[derive(Debug)]
struct ResponsesEndpoint(Arc<Quirks>);

impl Endpoint for ResponsesEndpoint {
    fn provider(&self) -> &str {
        &self.0.provider
    }

    /// `POST {base_url}/responses`.
    fn path(&self) -> &'static str {
        "/responses"
    }

    fn request_body(&self, req: &Request, _model: Option<&ModelInfo>) -> Result<Json, Error> {
        request_body(req, &self.0)
    }

    fn headers(&self, _req: &Request) -> Vec<(String, String)> {
        self.0
            .originator
            .iter()
            .map(|value| ("originator".to_owned(), value.clone()))
            .collect()
    }

    /// The API names the request in `x-request-id`, as Chat Completions does.
    fn request_id_header(&self) -> Option<&'static str> {
        Some("x-request-id")
    }

    fn decoder(&self) -> Box<dyn Decoder> {
        let decoder: Box<dyn Decoder> = Box::new(Some(ResponsesDecoder::new(&self.0)));
        decoder
    }

    fn status_error(&self, status: u16, body: &str, retry_after: Option<Duration>) -> Error {
        status_error(status, body, retry_after, &self.0.provider)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::protocols::{FEATURES, PROTOCOLS};
    use crate::provider::{Content, ErrorKind, Message, ModelId, StopReason};

    /// One whole reply as the `ChatGPT` backend sends it: created, an item done, then a terminal
    /// event whose response lists no output.
    const REPLY: &str = "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"m\"}}\n\nevent: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"id\":\"msg_1\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hi\"}]}}\n\nevent: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[]}}\n\n";

    fn configure_with(quirks: &str) -> (Arc<dyn Endpoint>, Vec<String>) {
        let mut warnings = Vec::new();
        let endpoint = configure(
            "codex",
            toml::from_str::<toml::Table>(quirks).ok(),
            &mut warnings,
        )
        .unwrap();
        (endpoint, warnings)
    }

    fn request() -> Request {
        Request::new(ModelId::parse("codex/m").unwrap()).with_message("hi".into())
    }

    /// Everything the endpoint's decoder makes of `body`.
    fn events(endpoint: &Arc<dyn Endpoint>, body: &str) -> Vec<StreamEvent> {
        let mut decoder = endpoint.decoder();
        let mut items = decoder.feed(body.as_bytes());
        items.extend(decoder.finish());
        items
            .into_iter()
            .map(|item| item.expect("the body is a whole reply"))
            .collect()
    }

    /// A request of the provider's whose last message is the user's.
    fn asked() -> Request {
        Request::new(ModelId::parse("x/m").unwrap()).with_message(Message::user("hi"))
    }

    #[test]
    fn a_profile_without_quirks_is_the_protocol_under_its_name() {
        let (endpoint, warnings) = configure_with("");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(endpoint.provider(), "codex");
        assert_eq!(endpoint.path(), "/responses");
        assert_eq!(endpoint.headers(&asked()), Vec::new());
        assert_eq!(endpoint.request_id_header(), Some("x-request-id"));
    }

    #[test]
    fn the_originator_is_a_header_of_every_request() {
        let (endpoint, warnings) = configure_with("originator = \"agent\"\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            endpoint.headers(&asked()),
            vec![("originator".to_owned(), "agent".to_owned())]
        );
    }

    #[test]
    fn the_body_is_the_protocol_mapping_under_the_profile() {
        let (endpoint, _) = configure_with("");
        let body = endpoint.request_body(&request(), None).unwrap();
        assert_eq!(
            body,
            request_body(&request(), &Quirks::neutral("codex")).unwrap()
        );
        // The catalog entry changes nothing: the API takes no field from it.
        let info = ModelInfo::new(ModelId::parse("codex/m").unwrap());
        assert_eq!(
            endpoint.request_body(&request(), Some(&info)).unwrap(),
            body
        );
        assert_eq!(body["stream"], true);
        assert_eq!(body["store"], false);
        assert_eq!(
            body["include"],
            serde_json::json!(["reasoning.encrypted_content"])
        );
    }

    #[test]
    fn an_unknown_quirk_is_reported_and_a_required_one_refuses_the_profile() {
        let (_, warnings) = configure_with("later = true\n");
        assert_eq!(
            warnings,
            vec!["profile `codex`: unknown quirk `later` left out"]
        );
        let mut warnings = Vec::new();
        let err = configure(
            "codex",
            toml::from_str("later = { value = true, required = true }").ok(),
            &mut warnings,
        )
        .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidRequest);
        assert_eq!(err.provider(), Some("codex"));
    }

    #[test]
    fn a_failure_is_classified_as_the_api_does_it_under_the_profile() {
        let (endpoint, _) = configure_with("");
        let err = endpoint.status_error(
            401,
            r#"{"error":{"message":"Incorrect API key","type":"invalid_api_key"}}"#,
            None,
        );
        assert_eq!(err.kind(), ErrorKind::Auth);
        assert_eq!(err.provider(), Some("codex"));
        let err = endpoint.status_error(429, "", Some(Duration::from_secs(3)));
        assert_eq!(err.kind(), ErrorKind::RateLimited);
        assert_eq!(err.retry_after(), Some(Duration::from_secs(3)));
    }

    #[test]
    fn the_decoder_is_the_protocol_one_under_the_profile() {
        let (endpoint, _) = configure_with("originator = \"agent\"\n");
        let events = events(&endpoint, REPLY);
        let names: Vec<&str> = events
            .iter()
            .map(|event| match event {
                StreamEvent::Start { .. } => "Start",
                StreamEvent::BlockDone { .. } => "BlockDone",
                StreamEvent::Stop { .. } => "Stop",
                StreamEvent::Unknown(_) => "Unknown",
                _ => "other",
            })
            .collect();
        assert_eq!(names, ["Start", "BlockDone", "Stop"]);
        let StreamEvent::Start { meta } = &events[0] else {
            unreachable!("the first event is the start")
        };
        assert_eq!(meta.provider.as_deref(), Some("codex"));
        assert_eq!(meta.response_id.as_deref(), Some("resp_1"));
        assert_eq!(
            events[1],
            StreamEvent::BlockDone {
                index: 0,
                content: Content::text("Hi"),
            }
        );
        let StreamEvent::Stop { reason, state } = &events[2] else {
            unreachable!("the last event is the stop")
        };
        assert_eq!(*reason, StopReason::EndTurn);
        assert!(
            state.is_none(),
            "nothing is stored, so there is nothing to continue"
        );
    }

    #[test]
    fn every_protocol_a_profile_can_name_is_listed_with_its_feature() {
        // `FEATURES` names every protocol, compiled in or not; this build may hold a few of them.
        for protocol in PROTOCOLS {
            assert!(
                FEATURES.iter().any(|(id, _)| *id == protocol.id),
                "protocol `{}` is missing from `FEATURES`",
                protocol.id
            );
        }
        assert!(FEATURES.iter().any(|(id, _)| *id == "openai-responses"));
        assert!(crate::ai::protocols::find("openai-responses").is_some());
    }
}

#[cfg(test)]
mod replay_tests;
