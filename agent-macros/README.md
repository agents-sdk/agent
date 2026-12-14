# agent-macros

Procedural macros (`#[tool]`, `#[tools]`) for the [`agent`](https://crates.io/crates/agent) crate.

Do not depend on this crate directly: use `agent`, which re-exports the macros and pins this crate to
an exact version. The code these macros generate refers to `agent`'s private internals, which have no
stability promise.

## License

MIT
