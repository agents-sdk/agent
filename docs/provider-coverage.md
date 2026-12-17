# Provider coverage

The queue and status of the provider work, shared by every agent that implements providers.
One line per unit, top to bottom is the priority. Edit only the line of the unit you work on.

- Status: `[ ]` todo, `[~]` in progress, `[x]` done, `[!]` blocked, `[-]` excluded.
- A line reads: `- [status] slug — name — notes`. Notes carry the owner and start time while in
  progress, and the PR number, what was verified and the date when done.
- `[~]` is a claim. A claim whose branch has had no push for 3 hours and has no open pull request
  may be taken over on the same branch.
- A provider unit is done in its own directory, `agent/providers/<slug>/`, and touches no other file
  but its line here; [`agent/providers/README.md`](../agent/providers/README.md) says how.
- Coverage is "verified by recordings only" until the conformance suite runs against the real API.
  No level is claimed here.

## Stage 1 — core protocols (`agent::ai::protocols`)

- [x] openai-chat — OpenAI Chat Completions — #2, pure core, hand-written recordings only, 2026-12-13
- [x] anthropic — Anthropic Messages — #6, pure core, verified by recordings only, 2026-12-13
- [x] openai-responses — OpenAI Responses API — #9, pure core, verified by recordings only, 2026-12-13
- [x] google — Google Gemini generateContent — #11, pure core, verified by recordings only, 2026-12-13
- [x] azure-openai — OpenAI Chat Completions and Responses on Azure (api-version, deployments) — #12, pure core, verified by recordings only, 2026-12-13
- [x] amazon-bedrock — Converse API, and Anthropic and Gemini hosted on Bedrock — #13, pure core (Converse), verified by recordings only, 2026-12-13
- [~] google-vertex — Gemini and Anthropic on Vertex AI — hourly-provider, PR #16, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-14

## Stage 2 — compatible endpoints (profiles)

- [~] profile-infra — profile TOML (`schema = 1`) -> `Quirks`, generic profile for unknown models, catalog skeleton — hourly-provider, PR #17, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-14
- [ ] deepseek — DeepSeek
- [~] qwen — Qwen (DashScope) — hourly-provider, PR #18, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-14
- [~] moonshot — Kimi (Moonshot) — hourly-provider, PR #19, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-14
- [~] zhipu — Zhipu GLM — hourly-provider, PR #20, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-14
- [~] minimax — MiniMax — hourly-provider, PR #21, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-14
- [~] doubao — Doubao (Volcano Ark) — hourly-provider, PR #22, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-14
- [~] qianfan — Baidu Qianfan — hourly-provider, PR #23, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-14
- [~] hunyuan — Tencent Hunyuan — hourly-provider, PR #24, implemented; the pull request conflicts with main since #20 merged (catalog test, catalog, two READMEs), so GitHub runs no checks on it and the merge of main was aborted as the rule asks; next step is the merge of main with those four files resolved, 2026-12-14
- [~] mistral — Mistral — hourly-provider, PR #25, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-15
- [~] xai — xAI — hourly-provider, PR #26, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-15; the catalog entries of its models wait in 956f032 for a pull request of their own
- [~] groq — Groq — hourly-provider, PR #32, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-15; `cargo clippy` fails on `main` since #27 and #28, in five lines a provider's pull request does not touch
- [~] cerebras — Cerebras — hourly-provider, PR #35, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-15; `cargo clippy` fails on `main` since #27 and #28, in five lines a provider's pull request does not touch
- [~] ollama — Ollama — hourly-provider, PR #38, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-15; `cargo clippy` fails on `main` since #27 and #28, in five lines a provider's pull request does not touch; the profile is the OpenAI-compatible API, the native `/api/chat` is not covered
- [ ] openrouter — OpenRouter 
- [~] fireworks — Fireworks — hourly-provider, PR #37, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-15; `cargo clippy` fails on `main` since #27 and #28, in five lines a provider's pull request does not touch
- [~] together — Together — hourly-provider, PR #36, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-15; `cargo clippy` fails on `main` since #27 and #28, in five lines a provider's pull request does not touch; no reply of the endpoint is recorded, the test data is written
- [ ] ollama — Ollama
- [~] vllm — vLLM — hourly-provider, PR #39, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-15; `cargo clippy` fails on `main` since #27 and #28, in five lines a provider's pull request does not touch; the profile is the OpenAI-compatible Chat Completions API, verified against the source of vLLM v0.35.0 and not against recordings, for none is in the references
- [~] sglang — SGLang — hourly-provider, PR #45, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-16; `cargo clippy` fails on `main` in eight lines a provider's pull request does not touch (five since #27 and #28, three more since #40 to #43); the profile is the OpenAI-compatible Chat Completions API, verified against the source of SGLang v1.0.0 and not against recordings, for none is in the references
- [~] lm-studio — LM Studio — hourly-provider, PR #50, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-17; `cargo clippy` fails on `main` in eight lines a provider's pull request does not touch (five since #27 and #28, three more since #40 to #43); the profile is the OpenAI-compatible Chat Completions API, verified against LM Studio's documentation and not against recordings or the wire, for no reply is recorded anywhere
- [~] llama-cpp — llama.cpp server — hourly-provider, PR #60, CI failing: GitHub Actions did not start the jobs (account billing or spending limit), 2026-12-17; `cargo clippy` fails on `main` in fifteen lines a provider's pull request does not touch (eight since #27, #28 and #40 to #43, seven more since #49 to #59); the profile is the OpenAI-compatible Chat Completions API of `llama-server`, verified against rig's recordings of llama.cpp v0.4.1 and against the source of v0.4.1 and v1.2.0

## Stage 3 — long tail

- [ ] long-tail-inventory — list every remaining language-model provider in `references/` here, one line each; mark providers without a language-model API `[-]` with the reason
