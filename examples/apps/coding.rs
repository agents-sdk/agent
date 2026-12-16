//! Reference app 3, a minimal coding agent: a workspace toolbox, approval for what changes things,
//! and compaction of a long history. Every policy here is the app's: which calls need approval, when
//! the history is too long, what a compacted history keeps.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use agent::provider::{Message, ToolCall};
use agent::{Agent, Approval, Model, tools};

/// The files the agent may touch: everything under `root`, nothing outside it.
pub struct Workspace {
    pub root: PathBuf,
}

impl Workspace {
    /// `path`, inside the workspace, or an error the model reads.
    fn resolve(&self, path: &str) -> Result<PathBuf, String> {
        let relative = Path::new(path);
        let escapes = relative.is_absolute()
            || relative
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)));
        if escapes {
            return Err(format!("`{path}` is outside the workspace"));
        }
        Ok(self.root.join(relative))
    }
}

#[tools]
impl Workspace {
    /// Read a text file of the workspace
    async fn read_file(
        &self,
        /// Path relative to the workspace root
        path: String,
    ) -> Result<String, String> {
        let file = self.resolve(&path)?;
        tokio::fs::read_to_string(&file)
            .await
            .map_err(|e| format!("cannot read `{path}`: {e}"))
    }

    /// Create or replace a text file of the workspace
    async fn write_file(
        &self,
        /// Path relative to the workspace root
        path: String,
        /// The whole new content
        content: String,
    ) -> Result<String, String> {
        let file = self.resolve(&path)?;
        if let Some(parent) = file.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| e.to_string())?;
        }
        tokio::fs::write(&file, &content)
            .await
            .map_err(|e| format!("cannot write `{path}`: {e}"))?;
        Ok(format!("wrote {} bytes to {path}", content.len()))
    }

    /// List a directory of the workspace
    async fn list_dir(
        &self,
        /// Path relative to the workspace root; empty for the root
        path: Option<String>,
    ) -> Result<Vec<String>, String> {
        let dir = self.resolve(path.as_deref().unwrap_or(""))?;
        let mut entries = tokio::fs::read_dir(&dir).await.map_err(|e| e.to_string())?;
        let mut names = Vec::new();
        while let Ok(Some(entry)) = entries.next_entry().await {
            let mut name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type().await.is_ok_and(|t| t.is_dir()) {
                name.push('/');
            }
            names.push(name);
        }
        names.sort();
        Ok(names)
    }
}

/// The tools that change something, which a person approves.
pub const NEEDS_APPROVAL: &[&str] = &["write_file"];

/// How many messages a history keeps before it is compacted, and how many recent ones survive it.
pub const COMPACT_AFTER: usize = 40;
pub const KEEP_RECENT: usize = 10;

/// The coding agent over `workspace`. `approve` decides each call that changes something.
pub fn coding_agent<F, Fut>(model: Model, workspace: Workspace, approve: F) -> Agent
where
    F: Fn(ToolCall) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Approval> + Send + 'static,
{
    let approve = Arc::new(approve);
    Agent::new(model)
        .system(
            "You are a careful coding assistant working in a workspace. Read before you write; \
             keep changes small; say what you changed.",
        )
        .tools(workspace)
        .approve(move |call: ToolCall| {
            let approve = Arc::clone(&approve);
            async move {
                if NEEDS_APPROVAL.contains(&call.name.as_str()) {
                    approve(call).await
                } else {
                    Approval::Allow
                }
            }
        })
        .compact(|history: Vec<Message>| async move { compact(history) })
        .max_turns(50)
}

/// Keeps the first message (the task) and the most recent ones, with a note of how many were left
/// out between. A real app might summarize them with a model call instead.
#[must_use]
pub fn compact(history: Vec<Message>) -> Option<Vec<Message>> {
    if history.len() <= COMPACT_AFTER {
        return None;
    }
    // Start the recent part at a user message, so no tool result is separated from its call.
    let mut start = history.len() - KEEP_RECENT;
    while start < history.len() && history[start].role != agent::provider::Role::User {
        start += 1;
    }
    let dropped = start - 1;
    let mut messages = history.into_iter();
    let mut kept: Vec<Message> = messages.next().into_iter().collect();
    kept.push(Message::user(format!(
        "({dropped} earlier messages were removed to save space.)"
    )));
    kept.extend(messages.skip(start - 1));
    Some(kept)
}
