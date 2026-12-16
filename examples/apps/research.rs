//! Reference app 5, multi-agent research: a lead agent splits a question among researcher
//! sub-agents (`as_tool`), each with a lookup tool over the app's own sources, and writes the
//! answer. The researchers' events arrive nested in the lead's run.

use std::collections::BTreeMap;
use std::sync::Arc;

use agent::{Agent, Event, Model, tools};

/// The sources the researchers may consult: the app's choice (here a fixed set of notes; a real app
/// plugs in search, a database, a vector store).
pub struct Library {
    pub notes: Arc<BTreeMap<String, String>>,
}

#[tools]
impl Library {
    /// Look up notes about a topic; returns every note whose title mentions it
    #[allow(
        clippy::needless_pass_by_value,
        reason = "tool parameters are owned: the arguments are deserialized for each call (FRICTION.md)"
    )]
    fn lookup(
        &self,
        /// A word or two, e.g. "borrow checker"
        topic: String,
    ) -> Vec<String> {
        let topic = topic.to_lowercase();
        self.notes
            .iter()
            .filter(|(title, _)| title.to_lowercase().contains(&topic))
            .map(|(title, note)| format!("{title}: {note}"))
            .collect()
    }
}

/// The lead agent: it delegates to `researcher` (an agent with the library) and answers.
pub fn research_team(
    lead: Model,
    researcher: Model,
    notes: Arc<BTreeMap<String, String>>,
) -> Agent {
    let researcher = Agent::new(researcher)
        .system("You research one question with the lookup tool and report what the notes say, citing their titles.")
        .tools(Library { notes })
        .max_turns(10);
    Agent::new(lead)
        .system("You answer research questions. Split a question into parts, give each part to a researcher, then write a short answer from what they report.")
        .tool(researcher.as_tool(
            "research",
            "Hand one focused question to a researcher, who looks it up in the library and reports back",
        ))
        .max_turns(10)
}

/// One line of the nested view: a sub-agent's event, decoded from the lead's `ToolProgress`.
#[must_use]
pub fn nested(event: &Event) -> Option<(String, Event)> {
    match event {
        Event::ToolProgress { id, data, .. } => serde_json::from_value::<Event>(data.clone())
            .ok()
            .map(|inner| (id.as_str().to_owned(), inner)),
        _ => None,
    }
}
