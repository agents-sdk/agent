use std::fmt;
use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::task::{Context, Poll};

use serde::de::DeserializeOwned;

use super::model::Model;
use super::response::{Response, ResponseStream, TextStream};
use super::schema::Schema;
use crate::provider::{Effort, Error, ErrorKind, Request, ToolChoice};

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
    ///
    /// ```
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().say("Bonjour");
    /// faux.model().prompt("Greet me").system("Answer in French").await?;
    /// assert_eq!(faux.requests()[0].system.as_deref(), Some("Answer in French"));
    /// # Ok(()) }
    /// ```
    pub fn system(mut self, system: impl Into<String>) -> Self {
        self.request.system = Some(system.into());
        self
    }

    /// Limits the output tokens.
    ///
    /// ```
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().say("Short");
    /// faux.model().prompt("Summarize").max_output_tokens(256).await?;
    /// assert_eq!(faux.requests()[0].max_output_tokens, Some(256));
    /// # Ok(()) }
    /// ```
    pub fn max_output_tokens(mut self, max: u32) -> Self {
        self.request.max_output_tokens = Some(max);
        self
    }

    /// Sets the sampling temperature. When not set, the provider's default applies.
    ///
    /// ```
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().say("Deterministic");
    /// faux.model().prompt("Classify").temperature(0.0).await?;
    /// assert_eq!(faux.requests()[0].temperature, Some(0.0));
    /// # Ok(()) }
    /// ```
    pub fn temperature(mut self, temperature: f32) -> Self {
        self.request.temperature = Some(temperature);
        self
    }

    /// Sets nucleus sampling. When not set, the provider's default applies.
    ///
    /// ```
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().say("ok");
    /// faux.model().prompt("hi").top_p(0.9).await?;
    /// assert_eq!(faux.requests()[0].top_p, Some(0.9));
    /// # Ok(()) }
    /// ```
    pub fn top_p(mut self, top_p: f32) -> Self {
        self.request.top_p = Some(top_p);
        self
    }

    /// Sets the sampling seed, for providers that offer repeatable sampling; others report a
    /// warning in [`Response::warnings`].
    ///
    /// ```
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().say("ok");
    /// faux.model().prompt("hi").seed(42).await?;
    /// assert_eq!(faux.requests()[0].seed, Some(42));
    /// # Ok(()) }
    /// ```
    pub fn seed(mut self, seed: u64) -> Self {
        self.request.seed = Some(seed);
        self
    }

    /// Sets how much the model reasons. When not set, the model's default applies.
    ///
    /// ```
    /// use agent::provider::Effort;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().say("ok");
    /// faux.model().prompt("Prove it").reasoning(Effort::High).await?;
    /// assert_eq!(faux.requests()[0].reasoning, Some(Effort::High));
    /// # Ok(()) }
    /// ```
    pub fn reasoning(mut self, effort: Effort) -> Self {
        self.request.reasoning = Some(effort);
        self
    }

    /// Sets whether, and which, tools the model must call.
    ///
    /// ```
    /// use agent::provider::ToolChoice;
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().say("ok");
    /// faux.model().prompt("hi").tool_choice(ToolChoice::None).await?;
    /// assert_eq!(faux.requests()[0].tool_choice, Some(ToolChoice::None));
    /// # Ok(()) }
    /// ```
    pub fn tool_choice(mut self, choice: ToolChoice) -> Self {
        self.request.tool_choice = Some(choice);
        self
    }

    /// Adds an HTTP header to this call.
    ///
    /// ```
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let faux = Faux::new().say("ok");
    /// faux.model().prompt("hi").header("x-trace-id", "abc").await?;
    /// assert_eq!(faux.requests()[0].headers, [("x-trace-id".to_owned(), "abc".to_owned())]);
    /// # Ok(()) }
    /// ```
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.request.headers.push((name.into(), value.into()));
        self
    }

    /// Sends the call and returns its events as they arrive.
    ///
    /// ```
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let mut stream = Faux::new().say("Hi").model().prompt("hi").stream();
    /// let mut events = 0;
    /// while let Some(event) = stream.next().await {
    ///     event?;
    ///     events += 1;
    /// }
    /// assert!(events >= 3); // Start, the text, Stop
    /// # Ok(()) }
    /// ```
    pub fn stream(self) -> ResponseStream {
        self.model.send(self.request)
    }

    /// Sends the call and returns only its text as it arrives.
    ///
    /// ```
    /// use agent::testing::Faux;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let mut text = Faux::new().say("Hi").model().prompt("hi").text_stream();
    /// while let Some(piece) = text.next().await {
    ///     print!("{}", piece?);
    /// }
    /// # Ok(()) }
    /// ```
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
///
/// ```
/// use std::future::IntoFuture;
///
/// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
/// // `.await` on a `Prompt` goes through `PromptFuture`; it can be stored and awaited later.
/// let pending = agent::testing::Faux::new().say("later").model().prompt("hi").into_future();
/// assert_eq!(pending.await?.text(), "later");
/// # Ok(()) }
/// ```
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
