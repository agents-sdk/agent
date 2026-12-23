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
- [x] google-vertex — Gemini and Anthropic on Vertex AI — #16, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06

## Stage 2 — compatible endpoints (profiles)

- [x] profile-infra — profile TOML (`schema = 1`) -> `Quirks`, generic profile for unknown models, catalog skeleton — #17, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06
- [x] deepseek — DeepSeek — its profile has been on main since #27 moved the profiles into directories (8ae31f1, `agent/providers/deepseek/`), 2026-12-19; main's checks pass at 54d0b06
- [x] qwen — Qwen (DashScope) — #18, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06
- [x] moonshot — Kimi (Moonshot) — #19, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06
- [x] zhipu — Zhipu GLM — #20, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06
- [x] minimax — MiniMax — #21, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06
- [x] doubao — Doubao (Volcano Ark) — #22, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06
- [x] qianfan — Baidu Qianfan — #23, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06
- [x] hunyuan — Tencent Hunyuan — #24, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06
- [x] mistral — Mistral — #25, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06
- [x] xai — xAI — #26 (the profile) and #66 (the catalog), an openai-chat profile, verified by recordings only, 2026-12-18
- [x] groq — Groq — #32, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06
- [x] cerebras — Cerebras — #35, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06
- [x] ollama — Ollama — #38, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06; the profile is the OpenAI-compatible API, the native `/api/chat` is not covered
- [x] openrouter — OpenRouter — its profile has been on main since #27 moved the profiles into directories (8ae31f1, `agent/providers/openrouter/`), 2026-12-19; main's checks pass at 54d0b06
- [x] fireworks — Fireworks — #37, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06
- [x] together — Together — #36, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06; no reply of the endpoint is recorded, the test data is written
- [-] ollama — Ollama — a second line for the unit of Stage 2 above it, which #38 completed, 2026-12-19
- [x] vllm — vLLM — #39, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06; the profile is the OpenAI-compatible Chat Completions API, verified against the source of vLLM v0.35.0 and not against recordings, for none is in the references
- [x] sglang — SGLang — #45, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06; the profile is the OpenAI-compatible Chat Completions API, verified against the source of SGLang v1.0.0 and not against recordings, for none is in the references
- [x] lm-studio — LM Studio — #50, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06; the profile is the OpenAI-compatible Chat Completions API, verified against LM Studio's documentation and not against recordings or the wire, for no reply is recorded anywhere
- [x] llama-cpp — llama.cpp server — #60, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06

## Stage 3 — long tail

The lines below are the inventory: every provider of the six references that offers a language-model
API and that Stage 1 and Stage 2 do not name, one line each, those with recordings first, then those
that more than one reference names, then those of a wire that is not OpenAI's, then those that one
reference alone names; a provider of the references without a language-model API is `[-]`, with the
reason. What each line says of its wire comes from the reference it names. A second endpoint of a
provider that is a unit of this ledger — another region, a coding or token plan, a compatible
route, as Moonshot's, Alibaba's, MiniMax's and SiliconFlow's China endpoints, Moonshot's and
Zhipu's coding plans, Qwen's and Xiaomi's token plans, OpenCode's Go plan and Bedrock's
OpenAI-compatible route — is that provider at another base URL and is not a line of its own.

- [x] long-tail-inventory — the lines below, one per provider of the six references that Stage 1 and Stage 2 do not name, and one per provider of them without a language-model API — #62, 2026-12-19; merged before its checks ran; main's checks pass at 54d0b06; 86 lines in Stage 3
- [x] perplexity — Perplexity — #71, the Agent API as a protocol (`perplexity-agent`), its OpenAI-compatible chat endpoint having been retired on 2026-09-27, verified by recordings only, 2026-12-18; the references: OpenAI-compatible Chat Completions at `https://api.perplexity.ai` to rig; vercel-ai's language model calls the Agent API there (`POST /v1/agent`, recorded under `src/__fixtures__/`), beside embeddings and a decision model; rig (`crates/rig-core/src/providers/perplexity.rs`, 8 cassettes), vercel-ai (`packages/perplexity`)
- [~] cohere — Cohere — hourly-provider, PR #75, CI pending, stacked on #74, 2026-12-19; #72 merged with all fourteen checks green: the native Chat v2 API as a protocol (`cohere-chat`) and a profile, verified by recordings only; in progress: the OpenAI-compatible route `https://api.cohere.ai/compatibility/v1` as an `openai-chat` profile (`cohere-compat`), on #74, which reads the route's failure body; two APIs: its own Chat v2 (`https://api.cohere.com/v2` to vercel-ai, `/v2/chat` in rig's recordings) and that route; rig (`crates/rig-core/src/providers/cohere`, 23 cassettes: 16 of the route, 3 of the native API, 3 of embeddings, 1 of both routes), vercel-ai (`packages/cohere`, recorded replies of the native API under `src/__fixtures__/`)
- [ ] openai-codex — OpenAI Codex — OpenAI's Responses API on the ChatGPT backend (`https://chatgpt.com/backend-api/codex/responses`), reached with a ChatGPT login; rig names the dialect ChatGPT; rig (`crates/rig-core/src/providers/chatgpt`, 10 cassettes), pi (`providers/openai-codex.ts`, `api/openai-codex-responses.ts`)
- [x] github-copilot — GitHub Copilot — #84 and #85, verified by recordings only, 2026-12-21; #84 (merged at b0e0d33) is the Chat Completions route as an `openai-chat` profile (`agent/providers/github-copilot/`, with the six streaming replies rig recorded), whose request envelope (the editor-identity headers, `X-Initiator` and `Copilot-Vision-Request`) is three quirks every protocol reads the same way (`request_headers`, `initiator_header`, `headers_with_image`); #85 is the fix of the `features` check #84 failed on main (with `cohere` alone the envelope's re-export was an unused import), with all fourteen checks green at 12ef9f0 and open for the owner to merge, until when `main`'s `features` is red; not covered: the Responses route of the `codex` models, of which rig recorded nine replies, and the Messages route of the Claude models, which pi alone speaks; OpenAI's Chat Completions and Responses behind a subscription login and a token exchange of its own, with headers of its own (`X-Initiator`, `Openai-Intent`, `Copilot-Vision-Request`): `https://api.githubcopilot.com` to rig and aisdk, `https://api.individual.githubcopilot.com` to pi, which reads Anthropic's Messages there too; rig (`crates/rig-core/src/providers/copilot`, 17 cassettes), pi (`providers/github-copilot.ts`, `api/github-copilot-headers.ts`), aisdk (`src/providers/github-copilot/`)
- [x] doubleword — Doubleword — #86, verified by recordings only, 2026-12-22; #86: the Chat Completions route as an `openai-chat` profile (`agent/providers/doubleword/`: rig's nine recorded streams and three recorded failures, the reasoning sent back in closed turns too); not covered: the Responses route, which waits for #82, and embeddings; open question: two recorded replies of `Qwen/Qwen3.5-9B` report `reasoning_tokens` above `completion_tokens`, read as sent where rig leaves the count out; OpenAI-compatible Chat Completions and OpenAI's Responses at `https://api.doubleword.ai/v1`; rig (`crates/rig-core/src/providers/doubleword.rs`, 41 cassettes)
- [x] venice — Venice AI — #87, verified by recordings only, 2026-12-22; #87 (merged at a1eb1c4 with all fourteen checks green): the OpenAI-compatible Chat Completions route as an `openai-chat` profile (`agent/providers/venice/`: rig's nine recorded streams and one recorded failure, the reasoning sent back in closed turns too, the cost the route reports read into `Usage.cost`); not covered: the image, audio and embeddings routes; OpenAI-compatible Chat Completions at `https://api.venice.ai/api/v1`, beside embeddings, image and audio routes that rig records; rig (`crates/rig-core/src/providers/venice`, 43 cassettes)
- [~] mistralrs — mistral.rs server — hourly-provider, PR #88, CI pending, 2026-12-22; PR #88: the OpenAI-compatible Chat Completions of a local mistral.rs server as an `openai-chat` profile (`agent/providers/mistralrs/`: rig's one recorded stream, one tool-call stream written where none was recorded); not covered: the Responses route, which waits for #82; next: the checks of PR #88, then `[x]`; the OpenAI-compatible Chat Completions and Responses of a local mistral.rs server; rig (`crates/rig-cassette/fixtures/cassettes/mistralrs/`, 4 cassettes, no provider module), adk-rust (`adk-mistralrs/`, in-process; `docs/official_docs/models/mistralrs.md`)
- [ ] subquadratic — Subquadratic — OpenAI-compatible Chat Completions at `https://api.subq.ai/v1`, beside a System One decisions route; vercel-ai recorded four replies of the live API, the reasoning as plain text and as an encrypted trace; vercel-ai (`packages/subquadratic/src/__fixtures__/`)
- [~] huggingface — Hugging Face — hourly-provider, PR #90, CI pending, 2026-12-23; PR #90: the OpenAI-compatible Chat Completions of the Inference Providers router as an `openai-chat` profile (`agent/providers/huggingface/`: the 111 language models of models.dev's entry, seven bodies written where no reply is recorded); not covered: the Responses API, which the AI SDK speaks with a dialect of its own, and the embeddings and speech routes; next: the checks of PR #90, then `[x]`; the Inference Providers router, OpenAI-compatible Chat Completions at `https://router.huggingface.co/v1`; vercel-ai reads OpenAI's Responses there too; rig (`crates/rig-core/src/providers/huggingface.rs`), vercel-ai (`packages/huggingface`), pi (`providers/huggingface.ts`), aisdk (`src/providers/huggingface/`)
- [ ] opencode — OpenCode Zen and Go — a gateway whose models speak four wires, OpenAI-compatible Chat Completions, OpenAI's Responses, Anthropic's Messages and Google's generateContent, by model: `https://opencode.ai/zen/v1` to adk-rust and aisdk (`/zen/go/v1` on the Go plan), `/inference` to rig, on Anthropic's wire as `/inference/anthropic`; pi sends `x-opencode-session`; rig (`crates/rig-core/src/providers/opencode/tests.rs`, its `OPENCODE` dialect in `crates/rig-core/src/providers/openai/wire/dialects.rs` and `crates/rig-core/src/providers/anthropic/wire.rs`), pi (`providers/opencode.ts`, `providers/opencode-go.ts`, `providers/opencode-headers.ts`), aisdk (`src/providers/opencode/`), adk-rust (`adk-model/src/opencode/`)
- [ ] xiaomi-mimo — Xiaomi MiMo — OpenAI-compatible Chat Completions at `https://api.xiaomimimo.com/v1`, and Anthropic's Messages API, both with typed reply keys in rig; rig (`crates/rig-core/src/providers/xiaomimimo/extension.rs`), pi (`providers/xiaomi.ts` and its token plans), aisdk (`src/providers/xiaomi/`)
- [ ] baseten — Baseten — its Model APIs, OpenAI-compatible Chat Completions at `https://inference.baseten.co/v1`, beside a System One decisions route; vercel-ai (`packages/baseten`), pi (`providers/baseten.ts`), aisdk (`src/providers/baseten/`)
- [ ] nvidia — NVIDIA NIM — OpenAI-compatible Chat Completions at `https://integrate.api.nvidia.com/v1`; to pi `max_tokens` there, and neither `reasoning_effort` nor `store`; pi (`providers/nvidia.ts`), aisdk (`src/providers/nvidia/`)
- [ ] vercel-ai-gateway — Vercel AI Gateway — a gateway in front of other providers: vercel-ai calls a route of its own, `POST https://ai-gateway.vercel.sh/v4/ai/language-model`, pi Anthropic's Messages at `https://ai-gateway.vercel.sh`, aisdk OpenAI-compatible Chat Completions at `https://ai-gateway.vercel.sh/v1`; vercel-ai (`packages/gateway`), pi (`providers/vercel-ai-gateway.ts`), aisdk (`src/providers/vercel/`)
- [ ] cloudflare-ai-gateway — Cloudflare AI Gateway — a gateway in front of other providers: pi sends Anthropic's Messages, OpenAI's Chat Completions and OpenAI's Responses through it (`max_tokens` there, no `reasoning_effort`), aisdk OpenAI-compatible Chat Completions at `https://gateway.ai.cloudflare.com/v1/{account}/{gateway}/compat`; pi (`providers/cloudflare-ai-gateway.ts`, `api/cloudflare.ts`), aisdk (`src/providers/cloudflare-ai-gateway/`)
- [ ] cloudflare-workers-ai — Cloudflare Workers AI — OpenAI-compatible Chat Completions at `https://api.cloudflare.com/client/v4/accounts/{account}/ai/v1`, beside a System One classifier route, and no `store` to pi; pi (`providers/cloudflare-workers-ai.ts`, `api/cloudflare.ts`), aisdk (`src/providers/cloudflare-workers-ai/`)
- [ ] meta — Meta — the Meta Model API at `https://api.meta.ai/v1`: OpenAI's Responses to vercel-ai and pi, "drop-in compatible with the OpenAI Chat Completions format" to adk-rust, which calls Responses there too; the Llama API at `https://api.llama.com/compat/v1` to aisdk; vercel-ai (`packages/meta`, recorded Responses under `src/__fixtures__/`), pi (`providers/meta.ts`), aisdk (`src/providers/llama/`), adk-rust (`adk-model/src/muse/`)
- [ ] radius — Radius — pi's gateway, with a wire of pi's own (one POST of `{ model, context, options }` to `/messages`, an SSE stream of assistant-message events), reached with a pi login; pi (`providers/radius.ts`, `api/pi-messages.ts`)
- [ ] google-ai-ultra — Google AI Ultra — Google's Interactions API on the AI Ultra plan (`POST https://generativelanguage.googleapis.com/v1beta/interactions:createPerUserQuota`), a wire of its own; pi (`providers/google-ai-ultra.ts`, `api/google-interactions.ts`)
- [ ] hyperbolic — Hyperbolic — OpenAI-compatible Chat Completions at `https://api.hyperbolic.xyz`; rig (`crates/rig-core/src/providers/hyperbolic.rs`)
- [ ] mira — Mira — OpenAI-compatible Chat Completions at `https://api.mira.network`; rig (`crates/rig-core/src/providers/mira.rs`)
- [ ] ant-ling — Ant Ling — OpenAI-compatible Chat Completions at `https://api.ant-ling.com/v1`; to pi `max_tokens` there, neither `reasoning_effort` nor `store`, and DeepSeek's thinking format; pi (`providers/ant-ling.ts`)
- [ ] deepinfra — DeepInfra — OpenAI-compatible Chat Completions at `https://api.deepinfra.com/v1/openai`; vercel-ai (`packages/deepinfra`)
- [ ] gmicloud — GMI Cloud — OpenAI-compatible Chat Completions at `https://api.gmi-serving.com/v1`; vercel-ai (`packages/gmicloud`)
- [ ] 302ai — 302.AI — OpenAI-compatible Chat Completions at `https://api.302.ai/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/302ai/`)
- [ ] abacus — Abacus — OpenAI-compatible Chat Completions at `https://routellm.abacus.ai/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/abacus/`)
- [ ] aihubmix — AIHubMix — OpenAI-compatible Chat Completions at `https://aihubmix.com/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/aihubmix/`)
- [ ] bailing — Bailing — OpenAI-compatible Chat Completions at `https://api.tbox.cn/api/llm/v1/chat/completions`; aisdk alone, no recording, no second reference; aisdk (`src/providers/bailing/`)
- [ ] berget — Berget — OpenAI-compatible Chat Completions at `https://api.berget.ai/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/berget/`)
- [ ] chutes — Chutes — OpenAI-compatible Chat Completions at `https://llm.chutes.ai/v1`; to pi `max_tokens` there, and no `store`; aisdk alone, no recording, no second reference; aisdk (`src/providers/chutes/`)
- [ ] cortecs — Cortecs — OpenAI-compatible Chat Completions at `https://api.cortecs.ai/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/cortecs/`)
- [ ] fastrouter — FastRouter — OpenAI-compatible Chat Completions at `https://go.fastrouter.ai/api/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/fastrouter/`)
- [ ] firmware — Firmware — OpenAI-compatible Chat Completions at `https://app.firmware.ai/api/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/firmware/`)
- [ ] friendli — Friendli — OpenAI-compatible Chat Completions at `https://api.friendli.ai/serverless/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/friendli/`)
- [ ] github-models — GitHub Models — OpenAI-compatible Chat Completions at `https://models.github.ai/inference`; aisdk alone, no recording, no second reference; aisdk (`src/providers/github-models/`)
- [ ] helicone — Helicone AI Gateway — OpenAI-compatible Chat Completions at `https://ai-gateway.helicone.ai/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/helicone/`)
- [ ] iflowcn — iFlow — OpenAI-compatible Chat Completions at `https://apis.iflow.cn/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/iflowcn/`)
- [ ] inception — Inception — OpenAI-compatible Chat Completions at `https://api.inceptionlabs.ai/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/inception/`)
- [ ] inference — Inference.net — OpenAI-compatible Chat Completions at `https://inference.net/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/inference/`)
- [ ] io-net — IO Intelligence — OpenAI-compatible Chat Completions at `https://api.intelligence.io.solutions/api/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/io-net/`)
- [ ] jiekou — JieKou — OpenAI-compatible Chat Completions at `https://api.jiekou.ai/openai`; aisdk alone, no recording, no second reference; aisdk (`src/providers/jiekou/`)
- [ ] kuae-cloud-coding-plan — Kuae Cloud Coding Plan — OpenAI-compatible Chat Completions at `https://coding-plan-endpoint.kuaecloud.net/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/kuae-cloud-coding-plan/`)
- [ ] lucidquery — LucidQuery — OpenAI-compatible Chat Completions at `https://lucidquery.com/api/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/lucidquery/`)
- [ ] moark — Moark — OpenAI-compatible Chat Completions at `https://moark.com/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/moark/`)
- [ ] modelscope — ModelScope — OpenAI-compatible Chat Completions at `https://api-inference.modelscope.cn/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/modelscope/`)
- [ ] morph — Morph — OpenAI-compatible Chat Completions at `https://api.morphllm.com/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/morph/`)
- [ ] nano-gpt — NanoGPT — OpenAI-compatible Chat Completions at `https://nano-gpt.com/api/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/nano-gpt/`)
- [ ] nebius — Nebius AI Studio — OpenAI-compatible Chat Completions at `https://api.tokenfactory.nebius.com/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/nebius/`)
- [ ] nova — Amazon Nova — OpenAI-compatible Chat Completions at `https://api.nova.amazon.com/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/nova/`)
- [ ] novita-ai — Novita AI — OpenAI-compatible Chat Completions at `https://api.novita.ai/openai`; aisdk alone, no recording, no second reference; aisdk (`src/providers/novita-ai/`)
- [ ] ollama-cloud — Ollama Cloud — OpenAI-compatible Chat Completions at `https://ollama.com/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/ollama-cloud/`)
- [ ] ovhcloud — OVHcloud — OpenAI-compatible Chat Completions at `https://oai.endpoints.kepler.ai.cloud.ovh.net/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/ovhcloud/`)
- [ ] poe — Poe — OpenAI-compatible Chat Completions at `https://api.poe.com/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/poe/`)
- [ ] requesty — Requesty — OpenAI-compatible Chat Completions at `https://router.requesty.ai/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/requesty/`)
- [ ] scaleway — Scaleway — OpenAI-compatible Chat Completions at `https://api.scaleway.ai/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/scaleway/`)
- [ ] siliconflow — SiliconFlow — OpenAI-compatible Chat Completions at `https://api.siliconflow.com/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/siliconflow/`)
- [ ] stackit — STACKIT — OpenAI-compatible Chat Completions at `https://api.openai-compat.model-serving.eu01.onstackit.cloud`; aisdk alone, no recording, no second reference; aisdk (`src/providers/stackit/`)
- [ ] stepfun — StepFun — OpenAI-compatible Chat Completions at `https://api.stepfun.com/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/stepfun/`)
- [ ] submodel — Submodel — OpenAI-compatible Chat Completions at `https://llm.submodel.ai/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/submodel/`)
- [ ] synthetic — Synthetic — OpenAI-compatible Chat Completions at `https://api.synthetic.new/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/synthetic/`)
- [ ] upstage — Upstage — OpenAI-compatible Chat Completions at `https://api.upstage.ai/v1/solar`; aisdk alone, no recording, no second reference; aisdk (`src/providers/upstage/`)
- [ ] vultr — Vultr — OpenAI-compatible Chat Completions at `https://api.vultrinference.com/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/vultr/`)
- [ ] wandb — Weights & Biases Inference — OpenAI-compatible Chat Completions at `https://api.inference.wandb.ai/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/wandb/`)
- [ ] zenmux — ZenMux — OpenAI-compatible Chat Completions at `https://zenmux.ai/api/v1`; aisdk alone, no recording, no second reference; aisdk (`src/providers/zenmux/`)
- [-] voyage — Voyage AI — embeddings and reranking only; rig (`crates/rig-core/src/providers/voyageai.rs`), vercel-ai (`packages/voyage`)
- [-] typesafe — TypeSafe — decision models only (its System One API); rig (`rig-typesafeai`), vercel-ai (`packages/typesafe-ai`), pi (`providers/typesafe.ts`)
- [-] liquid — Liquid AI — decision models only; vercel-ai (`packages/liquid`)
- [-] parallel — Parallel — a decision API only; vercel-ai (`packages/parallel`)
- [-] assemblyai — AssemblyAI — speech and transcription only; vercel-ai (`packages/assemblyai`)
- [-] revai — Rev.ai — transcription only; vercel-ai (`packages/revai`)
- [-] deepgram — Deepgram — speech and transcription only; vercel-ai (`packages/deepgram`)
- [-] gladia — Gladia — transcription only; vercel-ai (`packages/gladia`)
- [-] elevenlabs — ElevenLabs — speech and transcription only; vercel-ai (`packages/elevenlabs`)
- [-] cartesia — Cartesia — speech, transcription and realtime audio only; vercel-ai (`packages/cartesia`)
- [-] fish-audio — Fish Audio — speech and transcription only; vercel-ai (`packages/fish-audio`)
- [-] inworld — Inworld — speech and transcription only; vercel-ai (`packages/inworld`)
- [-] hume — Hume — speech only; vercel-ai (`packages/hume`)
- [-] fal — fal — image, video, speech and transcription only; vercel-ai (`packages/fal`)
- [-] black-forest-labs — Black Forest Labs — image and video only; vercel-ai (`packages/black-forest-labs`)
- [-] replicate — Replicate — image and video only; vercel-ai (`packages/replicate`)
- [-] topaz — Topaz — image and video only; vercel-ai (`packages/topaz`)
- [-] luma — Luma AI — image only; vercel-ai (`packages/luma`)
- [-] klingai — Kling AI — image and video only; vercel-ai (`packages/klingai`)
- [-] heygen — HeyGen — video and decision models only; vercel-ai (`packages/heygen`)
- [-] prodia — Prodia — image and video only; its language-model file is an image call; vercel-ai (`packages/prodia`)
- [-] quiverai — Quiver — image only; its language-model file is an image call; vercel-ai (`packages/quiverai`)
