# Conformance cassettes (spec v1)

Cassettes (format v1) of the conformance scenarios, in the order the suite runs them. Each must
keep reaching the level `agent/tests/conformance.rs` states for it. Never deleted.

- `openai_chat.json`: the `openai-chat` protocol through the `deepseek` profile. The responses are
  written in DeepSeek's wire format to exercise the framework, not recorded from the live API; a
  provider proves its own level with a live recording in its directory (`tests/conformance.json`).
