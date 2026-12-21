//! The provider suite: one set of tests, run over every directory of `agent/providers/`.
//!
//! A provider is data, so it is tested by data. For each directory the suite checks that its files
//! read clean and do not clash with another provider's, sends the standard requests through its
//! profile, replays every body in `tests/streams/` and reads every failure in `tests/errors/`. What
//! comes out is compared with the snapshots in `tests/snapshots/`, which the pull request that adds
//! the provider shows for review. Nothing here names a provider: `build.rs` writes one `#[test]` per
//! directory, which calls [`check`].
//!
//! | file | what the suite does with it |
//! | --- | --- |
//! | `provider.toml` | reads it: no warnings, its `id` is the directory's name, it says where requests go |
//! | `models.toml` | reads it: no warnings |
//! | `tests/cases.toml` | the model and the `provider_options` of the standard requests (`[full]`, `[plain]`) |
//! | `tests/streams/<name>.sse` | decodes the body whole and split at many points: the same events, in the order the spec asks for; snapshot `stream-<name>` |
//! | `tests/errors/<status>-<name>.<ext>` | the error a response with that status and body stands for; snapshot `error-<status>-<name>` |

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use super::catalog;
use super::profile::{self, Auth, KeyHeader, Profile};
use super::registry::{BUILT_IN, find};
use crate::ai::normalize::check_order;
use crate::provider::{
    Content, Error, JsonSchema, Media, Message, ModelId, Reasoning, Request, Role, StreamEvent,
    ToolCall, ToolResult, ToolSpec,
};

/// Runs the suite over one provider's directory.
fn check(id: &str) {
    let dir = providers_dir().join(id);
    let built_in = find(id).unwrap_or_else(|| panic!("`{id}` is not compiled in"));
    let profile = read_profile(id, built_in.profile);
    read_models(id, built_in.models);

    let mut settings = insta::Settings::clone_current();
    settings.set_snapshot_path(dir.join("tests/snapshots"));
    settings.set_prepend_module_to_snapshot(false);
    settings.set_omit_expression(true);
    settings.bind(|| {
        insta::assert_snapshot!("profile", describe(&profile));
        following_headers(&profile);
        requests(&dir, &profile);
        streams(&dir, &profile);
        errors(&dir, &profile);
    });
}

// One `#[test]` per directory of `agent/providers/`, written by `build.rs`.
include!(concat!(env!("OUT_DIR"), "/provider_tests.rs"));

#[test]
fn every_directory_is_compiled_in() {
    let mut on_disk: Vec<String> = fs::read_dir(providers_dir())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    on_disk.sort();
    let compiled: Vec<&str> = BUILT_IN.iter().map(|built_in| built_in.id).collect();
    assert_eq!(on_disk, compiled, "a directory without `provider.toml`?");
}

#[test]
fn no_two_providers_read_the_same_variable() {
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    for built_in in BUILT_IN {
        // A provider whose protocol is not compiled in has no suite to run in this build.
        let Ok(parsed) = profile::parse(built_in.profile) else {
            continue;
        };
        let profile = parsed.profile;
        let key = match profile.auth {
            Auth::Key { env, .. } => Some(env),
            Auth::None => None,
        };
        for variable in key.into_iter().chain(profile.base_url_env) {
            if let Some(other) = seen.insert(variable.clone(), built_in.id) {
                panic!("`{}` and `{other}` both read `{variable}`", built_in.id);
            }
        }
    }
}

fn providers_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("providers")
}

fn read_profile(id: &str, text: &str) -> Profile {
    let parsed = profile::parse(text).unwrap_or_else(|e| panic!("{id}/provider.toml: {e}"));
    assert!(
        parsed.warnings.is_empty(),
        "{id}/provider.toml: {:?}",
        parsed.warnings
    );
    let profile = parsed.profile;
    assert_eq!(
        profile.endpoint.provider(),
        id,
        "{id}/provider.toml: `id` is the directory's name"
    );
    assert!(
        profile.base_url.is_some() || profile.base_url_env.is_some(),
        "{id}/provider.toml: neither `base_url` nor `base_url_env`"
    );
    profile
}

fn read_models(id: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    let read = catalog::parse(text, id).unwrap_or_else(|e| panic!("{id}/models.toml: {e}"));
    assert!(
        read.warnings.is_empty(),
        "{id}/models.toml: {:?}",
        read.warnings
    );
}

fn describe(profile: &Profile) -> String {
    // Written as the profile writes it, so the form of `Auth` can change without touching every
    // provider's snapshot.
    let auth = match &profile.auth {
        Auth::None => "None".to_owned(),
        Auth::Key {
            env,
            required,
            sent_as: KeyHeader::Bearer,
        } => format!("Bearer {{ env: {env:?}, required: {required} }}"),
        Auth::Key {
            env,
            required,
            sent_as: KeyHeader::Named(header),
        } => format!("Header {{ header: {header:?}, env: {env:?}, required: {required} }}"),
    };
    let headers = profile.endpoint.headers(&asked());
    let headers = if headers.is_empty() {
        String::new()
    } else {
        format!("headers: {headers:?}\n")
    };
    format!(
        "base_url: {:?}\nbase_url_env: {:?}\nauth: {auth}\npath: {}\n{headers}endpoint: {:#?}\n",
        profile.base_url,
        profile.base_url_env,
        profile.endpoint.path(),
        profile.endpoint
    )
}

// ----- headers that follow the request ------------------------------------------------------

/// A request of the provider's whose last message is the user's.
fn asked() -> Request {
    Request::new(ModelId::parse("x/test-model").unwrap()).with_message(Message::user("hi"))
}

/// The headers of a profile whose endpoint sends ones that follow the request — by who initiated
/// it, or by whether it carries an image — for the three requests that differ; snapshot `headers`.
/// A profile whose endpoint sends the same ones whatever the request has no such snapshot.
fn following_headers(profile: &Profile) {
    let user = asked();
    let agent = user.clone().with_message(Message::new(
        Role::Tool,
        vec![Content::ToolResult(ToolResult::text("call_1", "15°C"))],
    ));
    let image =
        user.clone().with_message(
            Message::user("What is in this picture?").with(Content::Image(Media::url(
                "image/png",
                "https://example.com/a.png",
            ))),
        );
    let headers = [
        profile.endpoint.headers(&user),
        profile.endpoint.headers(&agent),
        profile.endpoint.headers(&image),
    ];
    if headers[0] == headers[1] && headers[0] == headers[2] {
        return;
    }
    let mut shown = String::new();
    for (case, headers) in [
        ("the last message is the user's", &headers[0]),
        ("the model's turn goes on", &headers[1]),
        ("the request carries an image", &headers[2]),
    ] {
        writeln!(shown, "{case}: {headers:?}").unwrap();
    }
    insta::assert_snapshot!("headers", shown);
}

// ----- requests -----------------------------------------------------------------------------

/// The inputs `tests/cases.toml` gives one standard request.
struct Case {
    model: String,
    options: Option<serde_json::Value>,
}

fn cases(dir: &Path) -> BTreeMap<String, Case> {
    let path = dir.join("tests/cases.toml");
    let Ok(text) = fs::read_to_string(&path) else {
        return BTreeMap::new();
    };
    let table: toml::Table =
        toml::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    table
        .into_iter()
        .map(|(name, case)| {
            assert!(
                ["full", "plain"].contains(&name.as_str()),
                "{}: unknown case `{name}`",
                path.display()
            );
            let model = case
                .get("model")
                .and_then(toml::Value::as_str)
                .unwrap_or("test-model")
                .to_owned();
            let options = case
                .get("options")
                .map(|options| serde_json::to_value(options).unwrap());
            (name, Case { model, options })
        })
        .collect()
}

/// The standard requests: each one exercises part of what a profile changes on the wire.
fn requests(dir: &Path, profile: &Profile) {
    let cases = cases(dir);
    let provider = profile.endpoint.provider();
    let request = |case: &str| {
        let model = cases.get(case).map_or("test-model", |c| c.model.as_str());
        let req = Request::new(ModelId::parse(&format!("{provider}/{model}")).unwrap());
        match cases.get(case).and_then(|c| c.options.clone()) {
            Some(options) => req.with_provider_options(provider, options),
            None => req,
        }
    };

    let full = request("full")
        .with_system("You are a weather assistant")
        .with_messages(two_turns_of_tools())
        .with_tool(ToolSpec::new(
            "weather",
            "Look up the weather for a city",
            JsonSchema::new(serde_json::json!({
                "type": "object",
                "properties": { "city": { "type": "string" } },
                "required": ["city"]
            })),
        ))
        .with_max_output_tokens(1024);
    let plain = request("plain")
        .with_message(Message::user("Which is larger, 9.9 or 9.11?"))
        .with_max_output_tokens(256);
    let image = request("plain").with_message(Message::user("What is in this picture?").with(
        Content::Image(Media::url("image/png", "https://example.com/a.png")),
    ));
    let call = |id: &str, name: &str, args: serde_json::Value| {
        Content::ToolCall(ToolCall::new(id, name, args))
    };
    let parallel = request("plain")
        .with_message(Message::user("Paris and UTC"))
        .with_message(Message::new(
            Role::Assistant,
            vec![
                call("call_1", "weather", serde_json::json!({ "city": "Paris" })),
                call("call_2", "get_time", serde_json::json!({ "zone": "UTC" })),
            ],
        ))
        .with_message(Message::new(
            Role::Tool,
            vec![
                Content::ToolResult(ToolResult::text("call_1", "15°C")),
                Content::ToolResult(ToolResult::error("call_2", "no clock")),
            ],
        ));
    let structured = request("plain")
        .with_message(Message::user("hi"))
        .with_output_schema(JsonSchema::new(serde_json::json!({ "type": "object" })));

    for (name, req) in [
        ("request-full", full),
        ("request-plain", plain),
        ("request-image", image),
        ("request-parallel-tool-results", parallel),
        ("request-structured-output", structured),
    ] {
        let shown = match profile.endpoint.request_body(&req, None) {
            Ok(body) => serde_json::to_string_pretty(&body).unwrap(),
            Err(err) => format!("refused: {}", show_error(&err)),
        };
        insta::assert_snapshot!(name, shown);
    }
}

/// Two turns of tool calls, with reasoning in every assistant message: what goes back of it is a
/// profile's to say.
fn two_turns_of_tools() -> Vec<Message> {
    let weather = |city: &str| {
        Content::ToolCall(ToolCall::new(
            format!("call_{city}"),
            "weather",
            serde_json::json!({ "city": city }),
        ))
    };
    let assistant = |reasoning: &str, then: Content| {
        Message::new(
            Role::Assistant,
            vec![Content::Reasoning(Reasoning::new(reasoning)), then],
        )
    };
    let result = |id: &str, text: &str| {
        Message::new(
            Role::Tool,
            vec![Content::ToolResult(ToolResult::text(id, text))],
        )
    };
    vec![
        Message::user("Weather in Paris?"),
        assistant("Paris first", weather("Paris")),
        result("call_Paris", "15°C"),
        Message::user("And in Shanghai?"),
        assistant("look up Shanghai", weather("Shanghai")),
        result("call_Shanghai", "22°C"),
        assistant(
            "the answer is in hand",
            Content::text("Shanghai is at 22°C."),
        ),
    ]
}

// ----- streams ------------------------------------------------------------------------------

/// Every file of a directory, in name order; none when the directory is not there.
fn files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    files
}

fn stem(path: &Path) -> String {
    let name = path.file_name().unwrap().to_string_lossy();
    name.split('.').next().unwrap().to_owned()
}

fn streams(dir: &Path, profile: &Profile) {
    for path in files(&dir.join("tests/streams")) {
        let body = fs::read(&path).unwrap();
        let whole = decode(profile, &body, &[body.len()]);
        if whole.1.is_none() {
            check_order(&whole.0).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
        let shown = |(events, failure): &(Vec<StreamEvent>, Option<Error>)| {
            (events.clone(), failure.as_ref().map(show_error))
        };
        for sizes in splits(body.len()) {
            assert_eq!(
                shown(&decode(profile, &body, &sizes)),
                shown(&whole),
                "{}: the body reads differently when the network splits it {sizes:?}",
                path.display()
            );
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let name = name.strip_suffix(".sse").unwrap_or(&name).replace('.', "-");
        insta::assert_snapshot!(format!("stream-{name}"), render(&whole.0, whole.1.as_ref()));
    }
}

/// Feeds a body in chunks of the given sizes; the events, and the error it ended with.
fn decode(profile: &Profile, body: &[u8], sizes: &[usize]) -> (Vec<StreamEvent>, Option<Error>) {
    let mut decoder = profile.endpoint.decoder();
    let mut events = Vec::new();
    let mut failure = None;
    let mut keep = |items: Vec<Result<StreamEvent, Error>>| {
        for item in items {
            match item {
                Ok(event) => events.push(event),
                Err(err) => {
                    failure.get_or_insert(err);
                }
            }
        }
    };
    let mut at = 0;
    for size in sizes {
        let end = (at + size).min(body.len());
        keep(decoder.feed(&body[at..end]));
        at = end;
    }
    keep(decoder.feed(&body[at..]));
    keep(decoder.finish());
    (events, failure)
}

/// Ways the network may split a body: byte by byte, in small uneven pieces, and in two at many
/// points.
fn splits(len: usize) -> Vec<Vec<usize>> {
    let mut splits = vec![
        vec![1; len],
        (0..len).map(|i| [1, 2, 3, 5, 8, 13][i % 6]).collect(),
    ];
    let step = (len / 64).max(1);
    splits.extend((1..len).step_by(step).map(|at| vec![at, len - at]));
    splits
}

/// Events one per line, with runs of deltas of one block joined into one line.
fn render(events: &[StreamEvent], failure: Option<&Error>) -> String {
    let mut out = String::new();
    let mut run: Option<(&'static str, u32, usize, String)> = None;
    let flush = |out: &mut String, run: &mut Option<(&'static str, u32, usize, String)>| {
        if let Some((kind, index, count, text)) = run.take() {
            writeln!(out, "{kind}[{index}] ×{count}: {text:?}").unwrap();
        }
    };
    for event in events {
        let delta = match event {
            StreamEvent::TextDelta { index, text } => Some(("Text", *index, text)),
            StreamEvent::ReasoningDelta { index, text } => Some(("Reasoning", *index, text)),
            StreamEvent::ToolCallDelta { index, json } => Some(("ToolCallArgs", *index, json)),
            _ => None,
        };
        match (delta, &mut run) {
            (Some((kind, index, text)), Some((k, i, count, joined)))
                if *k == kind && *i == index =>
            {
                *count += 1;
                joined.push_str(text);
            }
            (Some((kind, index, text)), _) => {
                flush(&mut out, &mut run);
                run = Some((kind, index, 1, text.clone()));
            }
            (None, _) => {
                flush(&mut out, &mut run);
                writeln!(out, "{event:?}").unwrap();
            }
        }
    }
    flush(&mut out, &mut run);
    match failure {
        Some(err) => writeln!(out, "failed: {}", show_error(err)).unwrap(),
        None => writeln!(out, "ended").unwrap(),
    }
    out
}

// ----- errors -------------------------------------------------------------------------------

fn errors(dir: &Path, profile: &Profile) {
    for path in files(&dir.join("tests/errors")) {
        let name = stem(&path);
        let status: u16 = name
            .split('-')
            .next()
            .and_then(|status| status.parse().ok())
            .unwrap_or_else(|| panic!("{}: the name starts with the HTTP status", path.display()));
        let body = fs::read_to_string(&path).unwrap();
        let err = profile.endpoint.status_error(status, &body, None);
        insta::assert_snapshot!(format!("error-{name}"), show_error(&err));
    }
}

fn show_error(err: &Error) -> String {
    format!(
        "{:?}: {} (retry after: {:?})",
        err.kind(),
        err,
        err.retry_after()
    )
}
