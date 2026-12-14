# Security policy

## Reporting a vulnerability

Please do not open a public issue. Report it privately through
[GitHub security advisories](https://github.com/agents-sdk/agent/security/advisories/new).
You will get an acknowledgement within a few days; fixes are released as patch versions and announced
in a GitHub security advisory and the RustSec database.

## Supported versions

Before 1.0, only the latest release receives fixes.

## Scope

In scope: the `agent` and `agent-macros` crates, for example leaking API keys into logs, `Debug`
output or recordings, or mishandling untrusted model output in ways the documentation does not warn
about. What a model or a tool decides to do is the application's responsibility (see the approval
hook).
