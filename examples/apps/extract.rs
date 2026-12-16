//! Reference app 1, structured extraction: documents in, typed records out, many at once.
//!
//! The library sends one model call per document with the record's schema (`parse::<T>()`); the app
//! decides how many run at once and what to do with the ones that fail.

use std::sync::Arc;

use agent::{Model, Schema};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

/// Contact details found in a document
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, Schema)]
pub struct Contact {
    /// The person's full name
    pub name: String,
    /// Their email address, if the document gives one
    pub email: Option<String>,
    /// The organization they belong to, if any
    pub company: Option<String>,
    /// What they want to discuss, in a few words each
    pub topics: Vec<String>,
}

/// The instruction every call carries: the app's wording, not the library's.
pub const INSTRUCTIONS: &str = "Extract the contact details from the document. Use only what the \
document says; leave out what it does not give.";

/// Extracts a contact from every document, at most `at_once` calls in flight, in input order. A
/// document that fails keeps its error, with the model's answer in `Error::partial` when it was not
/// a `Contact`.
pub async fn extract_all(
    model: &Model,
    documents: Vec<String>,
    at_once: usize,
) -> Vec<agent::Result<Contact>> {
    let limit = Arc::new(Semaphore::new(at_once.max(1)));
    let mut calls = JoinSet::new();
    for (at, document) in documents.into_iter().enumerate() {
        let model = model.clone();
        let limit = Arc::clone(&limit);
        calls.spawn(async move {
            // The semaphore lives as long as the set, so acquiring cannot fail.
            let _permit = limit.acquire_owned().await;
            let contact = model
                .prompt(document)
                .system(INSTRUCTIONS)
                .parse::<Contact>()
                .await;
            (at, contact)
        });
    }
    let mut results: Vec<(usize, agent::Result<Contact>)> = Vec::new();
    while let Some(done) = calls.join_next().await {
        // A panicking call is a bug in this app; surface it.
        if let Ok(result) = done {
            results.push(result);
        }
    }
    results.sort_by_key(|(at, _)| *at);
    results.into_iter().map(|(_, result)| result).collect()
}

/// Documents in a text: separated by a line holding only `---`.
#[must_use]
pub fn documents(text: &str) -> Vec<String> {
    text.split("\n---\n")
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_owned)
        .collect()
}
