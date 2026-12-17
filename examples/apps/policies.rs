//! Two policy libraries for any agent. Each is a function `fn(Agent) -> Agent` that adds one hook;
//! neither knows about the other or about the app. The agent runs their hooks as layers, in the
//! order they were installed, so installing one never removes another (or the app's own hooks).

/// Files the agent may never write, whatever else approves the call.
pub mod protect {
    use agent::{Agent, Approval};

    /// Adds an `approve` layer that denies calls whose `path` argument is one of `files`. It sees
    /// only the calls that reach approval: the tools the app marked `needs_approval`.
    pub fn install(agent: Agent, files: &[&str]) -> Agent {
        let files: Vec<String> = files.iter().map(|f| (*f).to_owned()).collect();
        agent.approve(move |call, _| {
            let protected = call.args["path"]
                .as_str()
                .is_some_and(|path| files.iter().any(|f| f == path));
            async move {
                if protected {
                    Approval::deny("this file is protected")
                } else {
                    Approval::Allow
                }
            }
        })
    }
}

/// Secrets never reach the model through a tool result.
pub mod redact {
    use agent::Agent;
    use agent::provider::ToolResult;

    /// Adds an `after_tool` layer that hides the value of every `NAME=value` line whose name ends in
    /// `_KEY`, `_TOKEN` or `_SECRET`.
    pub fn install(agent: Agent) -> Agent {
        agent.after_tool(|_, result, _| async move {
            let text = result.content_text();
            let clean = hide(&text);
            (clean != text).then(|| {
                let mut redacted = ToolResult::text(result.call_id.clone(), clean);
                redacted.is_error = result.is_error;
                redacted
            })
        })
    }

    fn hide(text: &str) -> String {
        text.lines()
            .map(|line| match line.split_once('=') {
                Some((name, _))
                    if ["_KEY", "_TOKEN", "_SECRET"]
                        .iter()
                        .any(|end| name.trim().ends_with(end)) =>
                {
                    format!("{name}=[redacted]")
                }
                _ => line.to_owned(),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}
