# Conformance cassettes (spec v1)

Cassettes (format v1) of the conformance scenarios, in the order the suite runs them. Each must
keep reaching the level `agent/tests/conformance.rs` states for it. Never deleted.

- `openai_chat.json`: the `openai-chat` protocol through the `deepseek` profile. The responses are
  written in DeepSeek's wire format to exercise the framework, not recorded from the live API; a
  provider proves its own level with a live recording in its directory (`tests/conformance.json`).
- `anthropic_messages.json`: the `anthropic-messages` protocol through the `anthropic` profile and
  `claude-sonnet-5-5`, whose output limit comes from the catalog (the Messages API requires one).
  Written in the Messages API's event format, not recorded live, like the one above.
