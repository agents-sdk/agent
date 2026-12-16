# Anthropic

The profile, catalog entries and test data of `anthropic`, the reference of the
`anthropic-messages` protocol. Everything about this provider lives in this directory; see
[`../README.md`](../README.md) for the layout and how the suite reads it.

The key goes in the `x-api-key` header (`auth.scheme = "header"`); the protocol adds
`anthropic-version` (`2023-06-01`, the `api_version` quirk's default, so this profile sets no quirk). The Messages API requires `max_tokens`: a request that sets no output limit is
sent the model's own from `models.toml`, and a model the catalog does not list goes without one, so
the API's error says what is missing.

## Catalog sources

| Entries | What they say | Source |
| --- | --- | --- |
| `claude-fable-5-2`, `claude-opus-5-5`, `claude-sonnet-5-5`, `claude-haiku-5-5` | 1M-token context, 128K output, adaptive thinking, image input | Anthropic's models overview (platform.claude.com/docs/en/models/overview), read on 2026-12-16 |

Older models are left out: the page lists their limits but not their API IDs.

## Test data

### Streams (`.recorded.sse`)

Copies of recordings in `agent/testdata/anthropic/` (Rig's test data, recorded against the API; see
that directory's README): `text`, `tool-call`, `thinking` (a signed thinking block) and
`parallel-tool-calls`.

### Errors

Written from the error shapes in Anthropic's API documentation (`errors`): `invalid_request_error`
(400), `authentication_error` (401), `request_too_large` (413), `rate_limit_error` (429) and
`overloaded_error` (529), each with a `request_id`.
