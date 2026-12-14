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
    data::<ToolSpec>();
    data::<JsonSchema>();
    data::<ModelId>();
    data::<ToolCallId>();
    data::<ModelInfo>();
    data::<ErrorKind>();

    stream::<EventStream>();
    stream::<EventSender>();
    error::<Error>();
    error::<StreamClosed>();
    let _ = provider_object_safe;
}

#[cfg(feature = "ai")]
#[test]
fn model_api_auto_traits() {
    fn handle<T: Clone + Send + Sync + 'static>() {}
    fn value<T: Send + Sync + 'static>() {}
    fn response_items<T: futures_core::Stream<Item = agent::Result<StreamEvent>>>() {}
    fn text_items<T: futures_core::Stream<Item = agent::Result<String>>>() {}
    handle::<agent::Model>();
    value::<agent::Prompt>();
    data::<agent::Response>();
    stream::<agent::ResponseStream>();
    stream::<agent::TextStream>();
    response_items::<agent::ResponseStream>();
    text_items::<agent::TextStream>();
    stream::<agent::PromptFuture>();
    error::<agent::Error>();
    handle::<agent::ai::middleware::Next>();
}

#[cfg(feature = "core")]
#[test]
fn run_channel_auto_traits() {
    fn handle<T: Clone + Send + Sync + 'static>() {}
    fn run_items<T: futures_core::Stream<Item = agent::Result<agent::Event>>>() {}
    data::<agent::Event>();
    data::<agent::Summary>();
    data::<agent::core::Outcome>();
    stream::<agent::RunStream>();
    run_items::<agent::RunStream>();
    handle::<agent::core::ToolCx>();
}

#[cfg(feature = "core")]
#[test]
fn runtime_auto_traits() {
    fn handle<T: Clone + Send + Sync + 'static>() {}
    handle::<agent::Agent>();
    stream::<agent::Run>();
    stream::<agent::RunFuture>();
    data::<agent::Approval>();
    data::<agent::Output>();
}
