//! Reference durable executor (RFC 0014, 0015): what an application builds on `journal`,
//! `Checkpoint` and `resume`. Everything here is policy the framework leaves out, decided once
//! for this app:
//!
//! - **storage**: one JSON-lines file per run, the run's starting checkpoint on the first line, one
//!   journal entry per line after it, each flushed to disk before the run goes past it;
//! - **recovery**: pi's rule (calls that may not run again get an "interrupted" result the model
//!   reads; replay-safe calls run again, at most `restart_limit` attempts);
//! - **idempotency**: the run's ID in the run context, joined with the call's ID, is the key a tool
//!   hands to the system it changes.
//!
//! Not here, and still the app's: leases and fencing (two processes resuming one run), retention,
//! and where a person's decisions come from.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent::core::{Checkpoint, Entry};
use agent::provider::{ToolCall, ToolResult};
use agent::{Agent, Error, ErrorKind, Message, ToolCx};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::Mutex;

/// The identity of a durable run, chosen by the app and put in the run context, so tools can
/// build idempotency keys that stay the same across crashes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunId(pub String);

/// The key for this call of this run: the same on every attempt, different for every call.
pub fn idempotency_key(cx: &ToolCx) -> String {
    let run = cx.context().get::<RunId>().map_or("", |id| id.0.as_str());
    format!("{run}/{}", cx.call_id().as_str())
}

/// A run's journal on disk.
pub struct FileJournal {
    path: PathBuf,
    // Concurrent `Started` / `Finished` entries are written one at a time, whole lines.
    file: Mutex<tokio::fs::File>,
}

fn io(err: &std::io::Error, path: &Path) -> Error {
    Error::new(
        ErrorKind::Network,
        format!("journal {}: {err}", path.display()),
    )
}

impl FileJournal {
    /// Starts the journal of a new run on `history`; an existing file is replaced.
    pub async fn create(path: impl Into<PathBuf>, history: Vec<Message>) -> Result<Self, Error> {
        let path = path.into();
        let first = serde_json::to_string(&Checkpoint::new(history))
            .map_err(|e| Error::new(ErrorKind::Decode, e.to_string()))?;
        tokio::fs::write(&path, format!("{first}\n"))
            .await
            .map_err(|e| io(&e, &path))?;
        Self::open(path).await
    }

    /// Opens an existing journal to append to it (after [`load`]).
    pub async fn open(path: impl Into<PathBuf>) -> Result<Self, Error> {
        let path = path.into();
        let file = tokio::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .await
            .map_err(|e| io(&e, &path))?;
        Ok(Self {
            path,
            file: Mutex::new(file),
        })
    }

    /// Appends `entry` and waits until it is on disk: the write-ahead the run waits for.
    pub async fn append(&self, entry: &Entry) -> Result<(), Error> {
        let mut line =
            serde_json::to_vec(entry).map_err(|e| Error::new(ErrorKind::Decode, e.to_string()))?;
        line.push(b'\n');
        let mut file = self.file.lock().await;
        file.write_all(&line)
            .await
            .map_err(|e| io(&e, &self.path))?;
        file.sync_data().await.map_err(|e| io(&e, &self.path))
    }
}

/// `agent`, recording every durable boundary of its runs in `journal`.
pub fn install(agent: Agent, journal: Arc<FileJournal>) -> Agent {
    agent.journal(move |entry| {
        let journal = Arc::clone(&journal);
        async move { journal.append(&entry).await }
    })
}

/// The checkpoint a journal file holds: its first line folded with every entry after it. A last
/// line cut off by the crash is dropped: its write never finished, so the run never went past it.
pub async fn load(path: impl AsRef<Path>) -> Result<Checkpoint, Error> {
    let path = path.as_ref();
    let text = tokio::fs::read_to_string(path)
        .await
        .map_err(|e| io(&e, path))?;
    let mut lines = text.lines().filter(|l| !l.trim().is_empty()).peekable();
    let decode = |line: usize, e: serde_json::Error| {
        Error::new(
            ErrorKind::Decode,
            format!("journal {} line {line}: {e}", path.display()),
        )
    };
    let first = lines
        .next()
        .ok_or_else(|| decode(1, serde::de::Error::custom("empty")))?;
    let mut checkpoint: Checkpoint = serde_json::from_str(first).map_err(|e| decode(1, e))?;
    let mut number = 1;
    while let Some(line) = lines.next() {
        number += 1;
        match serde_json::from_str::<Entry>(line) {
            Ok(entry) => checkpoint = checkpoint.apply(entry),
            Err(_) if lines.peek().is_none() && !text.ends_with('\n') => break,
            Err(e) => return Err(decode(number, e)),
        }
    }
    Ok(checkpoint)
}

/// What this app does with calls a crash cut off.
#[derive(Clone, Debug)]
pub struct Recovery {
    /// Attempts after which a replay-safe call is given up instead of run again.
    pub restart_limit: u32,
    /// The tools that may run again; the same names the agent marks `replay = "safe"`.
    pub safe: Vec<String>,
}

impl Recovery {
    /// `checkpoint` with every in-doubt call the app will not run again settled, ready for
    /// `Agent::resume`. The results are the app's words for the model.
    pub fn apply(&self, mut checkpoint: Checkpoint) -> Checkpoint {
        let cut_off: Vec<(ToolCall, u32)> = checkpoint
            .in_doubt()
            .into_iter()
            .map(|(call, attempt)| (call.clone(), attempt))
            .collect();
        for (call, attempt) in cut_off {
            let safe = self.safe.iter().any(|name| name == &call.name);
            let text = if !safe {
                "interrupted: this call may or may not have taken effect; check before trying again"
                    .to_owned()
            } else if attempt >= self.restart_limit {
                format!("interrupted {attempt} times; not run again")
            } else {
                continue;
            };
            checkpoint = checkpoint.settle(ToolResult::error(call.id, text));
        }
        checkpoint
    }
}

/// The demo's tools: one that may run again because the system it changes deduplicates, one that
/// may not. Their effects land in a directory, the [`Desk`] in the run context.
pub mod tools {
    use std::path::PathBuf;

    use agent::{ToolCx, tool};
    use tokio::io::AsyncWriteExt as _;

    use super::idempotency_key;

    /// Where the tools leave their effects.
    #[derive(Clone, Debug)]
    pub struct Desk(pub PathBuf);

    fn desk(cx: &ToolCx) -> Result<PathBuf, String> {
        cx.context()
            .get::<Desk>()
            .map(|d| d.0.clone())
            .ok_or_else(|| "no desk in the run context".to_owned())
    }

    /// Send a short message to someone
    // Safe to run again: the outbox keeps one message per idempotency key, so a second attempt
    // finds the first one's message instead of sending another.
    #[tool(replay = "safe")]
    pub async fn send(to: String, text: String, cx: ToolCx) -> Result<String, String> {
        let key = idempotency_key(&cx).replace(['/', '\\', ':'], "_");
        let outbox = desk(&cx)?.join("outbox");
        tokio::fs::create_dir_all(&outbox)
            .await
            .map_err(|e| e.to_string())?;
        let message = outbox.join(format!("{key}.txt"));
        let created = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&message)
            .await;
        match created {
            Ok(mut file) => {
                file.write_all(format!("to {to}: {text}\n").as_bytes())
                    .await
                    .map_err(|e| e.to_string())?;
                file.sync_data().await.map_err(|e| e.to_string())?;
                Ok(format!("sent to {to}"))
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Ok(format!("sent to {to} (by an earlier attempt)"))
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// Pay someone an amount in cents
    // Not safe to run again: the ledger has no idempotency key, so after a crash the app cannot
    // tell from here whether the payment went out.
    #[tool]
    pub async fn pay(to: String, cents: u64, cx: ToolCx) -> Result<String, String> {
        let mut ledger = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(desk(&cx)?.join("ledger.txt"))
            .await
            .map_err(|e| e.to_string())?;
        ledger
            .write_all(format!("paid {to} {cents}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        ledger.sync_data().await.map_err(|e| e.to_string())?;
        Ok(format!("paid {to} {cents} cents"))
    }
}

/// The demo agent: its tools, its journal, and the recovery rule that matches its tools.
pub fn agent(model: agent::Model, journal: Arc<FileJournal>) -> (Agent, Recovery) {
    let agent = Agent::new(model)
        .system("You run errands: send messages and make payments with your tools.")
        .tool(tools::SendTool)
        .tool(tools::PayTool);
    let recovery = Recovery {
        restart_limit: 3,
        safe: vec!["send".into()],
    };
    (install(agent, journal), recovery)
}
