use std::fmt;
use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::task::{Context, Poll};

use serde::de::DeserializeOwned;

use super::model::Model;
use super::response::{Response, ResponseStream, TextStream};
use super::schema::Schema;
use crate::provider::{Error, ErrorKind, Request};

/// One model call being configured. Pick how to receive it:
///
/// - `.await` → the complete [`Response`];
/// - [`stream`](Self::stream) → every event as it arrives;
/// - [`text_stream`](Self::text_stream) → only the text.
///
/// Nothing is sent until one of these is used.
///
/// ```no_run
/// # async fn run() -> agent::Result<()> {
/// let model = agent::model("openai/gpt-5")?;
///
/// let reply = model.prompt("Explain ownership in one sentence").await?;
/// println!("{}", reply.text());
///
/// let mut text = model.prompt("Write a haiku").system("Be brief").text_stream();
/// while let Some(piece) = text.next().await {
///     print!("{}", piece?);
/// }
/// # Ok(()) }
/// ```
#[must_use = "a prompt does nothing until it is awaited or streamed"]
pub struct Prompt {
    model: Model,
    request: Request,
}

impl Prompt {
    pub(crate) fn new(model: Model, request: Request) -> Self {
        Self { model, request }
    }

    /// Sets the system prompt.
    pub fn system(mut self, system: impl Into<String>) -> Self {
        self.request.system = Some(system.into());
        self
    }

    /// Limits the output tokens.
    pub fn max_output_tokens(mut self, max: u32) -> Self {
        self.request.max_output_tokens = Some(max);
        self
    }

    /// Sets the sampling temperature. When not set, the provider's default applies.
    pub fn temperature(mut self, temperature: f32) -> Self {
        self.request.temperature = Some(temperature);
        self
    }

    /// Sends the call and returns its events as they arrive.
    pub fn stream(self) -> ResponseStream {
        self.model.send(self.request)
    }

    /// Sends the call and returns only its text as it arrives.
    pub fn text_stream(self) -> TextStream {
        TextStream::new(self.stream())
    }

    /// Sends the call asking for an answer shaped as `T` (its [`Schema`], sent as the request's
    /// output schema, which each protocol maps to the vendor's structured-output mode), and parses
    /// the answer. The turbofish is the documented form: `.parse::<Invoice>()`.
    ///
    /// ```no_run
    /// # async fn run() -> agent::Result<()> {
    /// use agent::Schema;
    /// use serde::Deserialize;
    ///
    /// #[derive(Debug, Deserialize, Schema)]
    /// struct Invoice {
    ///     /// The invoice number, as printed
    ///     number: String,
    ///     total_cents: u64,
    /// }
    ///
    /// let model = agent::model("openai/gpt-5-mini")?;
    /// let invoice = model.prompt("Invoice 0042, total $12.50").parse::<Invoice>().await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// The call's own errors; and [`ErrorKind::Decode`] when the answer is not a `T`, with the
    /// answer in [`Error::partial`] so nothing the model wrote is lost.
    pub fn parse<T: DeserializeOwned + Schema>(
        mut self,
    ) -> impl Future<Output = Result<T, Error>> + Send + 'static {
        self.request.output_schema = Some(T::schema());
        let response = self.stream().collect();
        async move {
            let response = response.await?;
            let text = response.text();
            serde_json::from_str::<T>(&text).map_err(|e| {
                Error::new(
                    ErrorKind::Decode,
                    format!("the answer is not a `{}`: {e}", std::any::type_name::<T>()),
                )
                .with_partial(response.message.clone())
            })
        }
    }
}

impl IntoFuture for Prompt {
    type Output = Result<Response, Error>;
    type IntoFuture = PromptFuture;

    fn into_future(self) -> PromptFuture {
        PromptFuture(Box::pin(self.stream().collect()))
    }
}

impl fmt::Debug for Prompt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Prompt")
            .field("model", &self.model)
            .field("messages", &self.request.messages.len())
            .finish_non_exhaustive()
    }
}

/// The future of an awaited [`Prompt`]. Dropping it cancels the call.
#[must_use = "futures do nothing unless awaited"]
pub struct PromptFuture(Pin<Box<dyn Future<Output = Result<Response, Error>> + Send>>);

impl Future for PromptFuture {
    type Output = Result<Response, Error>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.0.as_mut().poll(cx)
    }
}

impl fmt::Debug for PromptFuture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PromptFuture")
    }
}
