//! Auto traits are API. These assertions fail to compile if a guarantee is lost.
//! See the stability contract in `docs/design/api.md`.

#![allow(clippy::unwrap_used, clippy::panic, reason = "test code")]

use std::fmt::Debug;

use agent::provider::*;

fn data<T: Clone + Debug + Send + Sync + 'static>() {}
fn stream<T: Send + Unpin + 'static>() {}
fn error<T: std::error::Error + Send + Sync + 'static>() {}
fn provider_object_safe(_: &dyn Provider) {}

#[test]
fn provider_spec_auto_traits() {
    data::<Message>();
    data::<Content>();
    data::<Text>();
    data::<Annotation>();
    data::<Media>();
    data::<MediaSource>();
    data::<Reasoning>();
    data::<ToolCall>();
    data::<ToolResult>();
    data::<Unknown>();
    data::<Meta>();
    data::<ProviderState>();
    data::<Role>();
    data::<Executor>();
    data::<StreamEvent>();
    data::<StopReason>();
    data::<Usage>();
    data::<Request>();
    data::<agent::provider::Effort>();
    data::<agent::provider::ToolChoice>();
    data::<agent::provider::Warning>();
    data::<ToolSpec>();
    data::<JsonSchema>();
    data::<ModelId>();
    data::<ToolCallId>();
    data::<ModelInfo>();
    data::<Level>();
    data::<ErrorKind>();

    data::<EmbedRequest>();
    data::<Embeddings>();
    stream::<EventStream>();
    stream::<EventSender>();
    stream::<EmbedFuture>();
    error::<Error>();
    error::<StreamClosed>();
    let _ = provider_object_safe;
    let _ = embedder_object_safe;
}

fn embedder_object_safe(_: &dyn Embedder) {}

#[cfg(feature = "ai")]
#[test]
fn model_api_auto_traits() {
    fn handle<T: Clone + Send + Sync + 'static>() {}
    fn value<T: Send + Sync + 'static>() {}
    handle::<agent::Model>();
    value::<agent::Prompt>();
    data::<agent::Response>();
    stream::<agent::ResponseStream>();
    stream::<agent::TextStream>();
    stream::<agent::PromptFuture>();
    error::<agent::Error>();
    handle::<agent::ai::middleware::Next>();
    data::<agent::ai::middleware::Retry>();
    data::<agent::ai::middleware::Budget>();
    data::<agent::ai::middleware::MemoryCache>();
    let _ = middleware_object_safe;
}

#[cfg(feature = "conformance")]
#[test]
fn conformance_auto_traits() {
    use agent::conformance::{Entry, Invariant, Report, Verdict};
    data::<Report>();
    data::<Entry>();
    data::<Verdict>();
    data::<Invariant>();
}

#[cfg(feature = "core")]
#[test]
fn snapshot_auto_traits() {
    data::<agent::Snapshot>();
}

#[cfg(all(feature = "testing", profiles))]
#[test]
fn cassette_auto_traits() {
    data::<agent::testing::Cassette>();
}

#[cfg(all(profiles, feature = "reqwest"))]
#[test]
fn profile_auto_traits() {
    data::<agent::Profile>();
    data::<agent::ApiKey>();
}

#[cfg(feature = "ai")]
fn middleware_object_safe(
    _: &dyn agent::ai::middleware::Middleware,
    _: &dyn agent::ai::middleware::Cache,
) {
}

#[cfg(feature = "tokio")]
#[test]
fn timer_middleware_auto_traits() {
    data::<agent::ai::middleware::Timeout>();
}

#[cfg(feature = "core")]
#[test]
fn run_channel_auto_traits() {
    fn handle<T: Clone + Send + Sync + 'static>() {}
    data::<agent::Event>();
    data::<agent::Summary>();
    data::<agent::core::Outcome>();
    data::<agent::core::Turn>();
    data::<agent::core::Decision>();
    data::<agent::core::Upcoming>();
    data::<agent::core::RunContext>();
    data::<agent::core::Delivery>();
    data::<agent::core::ModelCall>();
    data::<agent::provider::TransportInfo>();
    data::<agent::core::Undelivered>();
    data::<agent::core::Prepared>();
    stream::<agent::RunStream>();
    handle::<agent::core::ToolCx>();
}

#[cfg(feature = "core")]
#[test]
fn runtime_auto_traits() {
    fn handle<T: Clone + Send + Sync + 'static>() {}
    handle::<agent::Agent>();
    stream::<agent::Run>();
    stream::<agent::RunFuture>();
    stream::<agent::core::Steering>();
    data::<agent::Approval>();
    data::<agent::Output>();
    handle::<agent::Tools>();
    stream::<agent::Run<agent::Message>>();
    data::<agent::Event<agent::Message>>();
    // `Tool` and `Hooks` return `impl Future` and are not object-safe by design: the library stores
    // them behind its own erased wrappers (`extension-points.md`).
}
