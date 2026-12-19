//! [`Cassette`]: recorded HTTP exchanges replayed in place of a provider's API.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[cfg(any(feature = "reqwest", all(test, feature = "openai")))]
use super::tape::Interaction;
use super::tape::{self, Tape};
use crate::ai::Model;
#[cfg(any(feature = "reqwest", all(test, feature = "openai")))]
use crate::ai::http::Header;
use crate::ai::http::{Body, BoxFuture, HttpRequest, HttpResponse, Transport};
use crate::ai::protocols::shell;
use crate::ai::providers::{self, Overrides};
use crate::provider::{Error, ModelId};

/// Recorded HTTP exchanges with a provider, replayed in tests in place of its API: no network, no
/// key, the same bytes every run. The request a model sends is checked against the recording, so a
/// test also fails when what is sent to the model changes.
///
/// Cassettes are JSON (cassette format v1, see `docs/design/protocol-v1.md`) and carry no secrets:
/// credentials are redacted while recording. A cassette is a cheap `Clone` handle; every model made
/// from it plays the interactions in order.
///
/// ```
/// use agent::testing::Cassette;
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> agent::Result<()> {
/// let cassette = Cassette::from_json(include_str!("../../testdata/cassette/v1/deepseek_text.json"))?;
/// let model = cassette.replay("deepseek/deepseek-chat")?;
/// let reply = model.prompt("Say hello.").await?;
/// assert_eq!(reply.text(), "Hello!");
/// assert_eq!(cassette.unplayed(), 0);
/// # Ok(()) }
/// ```
#[derive(Clone, Default)]
pub struct Cassette {
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    tape: Tape,
    /// How many interactions replays have taken.
    played: usize,
}

impl Cassette {
    /// An empty cassette, to record into.
    ///
    /// ```
    /// let cassette = agent::testing::Cassette::new();
    /// assert_eq!(cassette.unplayed(), 0);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads a cassette from its JSON text.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidRequest`](crate::ErrorKind::InvalidRequest) when the text is not a
    /// cassette of format v1.
    ///
    /// ```
    /// use agent::testing::Cassette;
    ///
    /// let cassette = Cassette::from_json(include_str!(
    ///     "../../testdata/cassette/v1/deepseek_text.json"
    /// ))?;
    /// assert_eq!(cassette.unplayed(), 1);
    /// assert!(Cassette::from_json("{}").is_err());
    /// # Ok::<(), agent::Error>(())
    /// ```
    pub fn from_json(text: &str) -> Result<Self, Error> {
        let tape = tape::parse(text)?;
        Ok(Self {
            state: Arc::new(Mutex::new(State { tape, played: 0 })),
        })
    }

    /// The cassette as JSON text, secrets redacted.
    ///
    /// ```
    /// use agent::testing::Cassette;
    ///
    /// let cassette = Cassette::from_json(include_str!(
    ///     "../../testdata/cassette/v1/deepseek_text.json"
    /// ))?;
    /// let again = Cassette::from_json(&cassette.to_json())?; // round-trips
    /// assert_eq!(again.unplayed(), cassette.unplayed());
    /// # Ok::<(), agent::Error>(())
    /// ```
    #[must_use]
    pub fn to_json(&self) -> String {
        tape::write(&self.lock().tape)
    }

    /// How many recorded interactions no replay has taken yet.
    ///
    /// ```
    /// use agent::testing::Cassette;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let json = include_str!("../../testdata/cassette/v1/deepseek_text.json");
    /// let cassette = Cassette::from_json(json)?;
    /// cassette.replay("deepseek/deepseek-chat")?.prompt("Say hello.").await?;
    /// assert_eq!(cassette.unplayed(), 0);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn unplayed(&self) -> usize {
        let state = self.lock();
        state.tape.interactions.len() - state.played
    }

    /// A model of a built-in provider whose calls are answered from this cassette. No key or base
    /// URL is needed. A request that differs from the recorded one, or one more than was recorded,
    /// fails with [`ErrorKind::InvalidRequest`](crate::ErrorKind::InvalidRequest).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidRequest`](crate::ErrorKind::InvalidRequest) for a malformed model ID or
    /// an unknown provider.
    ///
    /// ```
    /// use agent::testing::Cassette;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let json = include_str!("../../testdata/cassette/v1/deepseek_text.json");
    /// let cassette = Cassette::from_json(json)?;
    /// let model = cassette.replay("deepseek/deepseek-chat")?;
    /// assert_eq!(model.prompt("Say hello.").await?.text(), "Hello!");
    /// # Ok(()) }
    /// ```
    pub fn replay(&self, id: &str) -> Result<Model, Error> {
        let overrides = Overrides {
            base_url: Some("http://cassette.invalid".into()),
            key: Some("cassette".into()),
        };
        Self::connect(id, &|_| None, overrides, Arc::new(Replay(self.clone())))
    }

    /// A model of a built-in provider that calls the real API, as [`agent::model`](crate::model)
    /// does, and records every exchange into this cassette. Save it with
    /// [`to_json`](Self::to_json) once the calls have finished.
    ///
    /// # Errors
    ///
    /// As [`agent::model`](crate::model).
    ///
    /// ```no_run
    /// use agent::testing::Cassette;
    ///
    /// # #[tokio::main(flavor = "current_thread")] async fn main() -> agent::Result<()> {
    /// let cassette = Cassette::new();
    /// let model = cassette.record("deepseek/deepseek-chat")?; // needs DEEPSEEK_API_KEY
    /// model.prompt("Say hello.").await?;
    /// std::fs::write("tests/cassettes/hello.json", cassette.to_json()).expect("writable");
    /// # Ok(()) }
    /// ```
    #[cfg(feature = "reqwest")]
    pub fn record(&self, id: &str) -> Result<Model, Error> {
        let real = crate::ai::http::reqwest_transport::ReqwestTransport::shared()?;
        let recorder = Record {
            cassette: self.clone(),
            inner: Arc::new(real),
        };
        Self::connect(
            id,
            &|name| std::env::var(name).ok(),
            Overrides::default(),
            Arc::new(recorder),
        )
    }

    fn connect(
        id: &str,
        env: &dyn Fn(&str) -> Option<String>,
        overrides: Overrides,
        transport: Arc<dyn Transport>,
    ) -> Result<Model, Error> {
        let id = ModelId::parse(id)?;
        let resolved = providers::resolve_with(&id, env, overrides)?;
        let info = resolved.info.clone();
        let provider = shell::connect(resolved, transport);
        Ok(Model::catalogued(provider, id, info))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // Every critical section is a single push or index step: a poisoned lock is still whole.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl std::fmt::Debug for Cassette {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.lock();
        f.debug_struct("Cassette")
            .field("interactions", &state.tape.interactions.len())
            .field("played", &state.played)
            .finish()
    }
}

/// Answers each request with the next recorded interaction.
struct Replay(Cassette);

impl Transport for Replay {
    fn post(&self, request: HttpRequest) -> BoxFuture<'static, Result<HttpResponse, Error>> {
        let next = {
            let mut state = self.0.lock();
            let at = state.played;
            match state.tape.interactions.get(at).cloned() {
                None => Err(tape::mismatch(format!(
                    "request {} was not recorded ({at} were)",
                    at + 1
                ))),
                Some(interaction) => {
                    tape::check(at, &interaction.request, &request.body).map(|()| {
                        state.played += 1;
                        interaction.response
                    })
                }
            }
        };
        Box::pin(async move {
            let response = next?;
            Ok(HttpResponse {
                status: response.status,
                retry_after: response.retry_after,
                // Cassettes keep no response headers: they may name accounts or organizations.
                headers: Vec::new(),
                body: Box::new(Chunks(response.chunks.into_iter())),
            })
        })
    }
}

/// A recorded body, chunk by chunk.
struct Chunks(std::vec::IntoIter<Vec<u8>>);

impl Body for Chunks {
    fn chunk(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>> {
        let next = self.0.next();
        Box::pin(async move { Ok(next) })
    }
}

/// Sends through `inner` and appends each exchange to the cassette as it happens.
#[cfg(any(feature = "reqwest", all(test, feature = "openai")))]
struct Record {
    cassette: Cassette,
    inner: Arc<dyn Transport>,
}

#[cfg(any(feature = "reqwest", all(test, feature = "openai")))]
impl Transport for Record {
    fn post(&self, request: HttpRequest) -> BoxFuture<'static, Result<HttpResponse, Error>> {
        let recorded = tape::Request::redacted(
            &request.url,
            request.headers.iter().map(|(name, value)| {
                (
                    name.clone(),
                    value.as_str().to_owned(),
                    matches!(value, Header::Secret(_)),
                )
            }),
            &request.body,
        );
        let cassette = self.cassette.clone();
        let sent = self.inner.post(request);
        Box::pin(async move {
            let response = sent.await?;
            let at = {
                let mut state = cassette.lock();
                state.tape.interactions.push(Interaction {
                    request: recorded,
                    response: tape::Response {
                        status: response.status,
                        retry_after: response.retry_after,
                        chunks: Vec::new(),
                    },
                });
                state.tape.interactions.len() - 1
            };
            Ok(HttpResponse {
                status: response.status,
                retry_after: response.retry_after,
                headers: response.headers,
                body: Box::new(Recording {
                    cassette,
                    at,
                    inner: response.body,
                }),
            })
        })
    }
}

/// A body whose chunks are copied into interaction `at` as they are read.
#[cfg(any(feature = "reqwest", all(test, feature = "openai")))]
struct Recording {
    cassette: Cassette,
    at: usize,
    inner: Box<dyn Body>,
}

#[cfg(any(feature = "reqwest", all(test, feature = "openai")))]
impl Body for Recording {
    fn chunk(&mut self) -> BoxFuture<'_, Result<Option<Vec<u8>>, Error>> {
        Box::pin(async move {
            let chunk = self.inner.chunk().await?;
            if let Some(bytes) = &chunk {
                let mut state = self.cassette.lock();
                if let Some(interaction) = state.tape.interactions.get_mut(self.at) {
                    interaction.response.chunks.push(bytes.clone());
                }
            }
            Ok(chunk)
        })
    }
}

#[cfg(test)]
// The cassette is a DeepSeek one, an `openai-chat` provider.
#[cfg(feature = "openai")]
mod tests {

    use super::*;

    const TEXT: &str = include_str!("../../testdata/cassette/v1/deepseek_text.json");

    /// Recording through a transport writes down exactly what crossed it: recording a replay of a
    /// cassette reproduces the cassette.
    #[tokio::test]
    async fn recording_writes_down_what_crossed_the_transport() {
        let source = Cassette::from_json(TEXT).unwrap();
        let copy = Cassette::new();
        let recorder = Record {
            cassette: copy.clone(),
            inner: Arc::new(Replay(source.clone())),
        };
        let overrides = Overrides {
            base_url: Some("https://api.deepseek.com/v1".into()),
            key: Some("sk-must-not-be-written".into()),
        };
        let model = Cassette::connect(
            "deepseek/deepseek-chat",
            &|_| None,
            overrides,
            Arc::new(recorder),
        )
        .unwrap();
        assert_eq!(model.prompt("Say hello.").await.unwrap().text(), "Hello!");
        assert_eq!(copy.to_json(), source.to_json());
        assert!(!copy.to_json().contains("sk-must-not-be-written"));
    }
}
