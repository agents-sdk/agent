# Contributing

Thanks for helping. This file covers the mechanics; [AGENTS.md](AGENTS.md) holds the rules for the code
itself and applies to humans and AI agents alike.

## Before you start

- Read the design document for the area you touch ([docs/design](docs/design/README.md)). The design is
  the source of truth: change it first if the code should behave differently.
- Changes to the public API or the provider spec need an RFC in [rfcs/](rfcs/README.md).
- Large changes: open an issue first so the approach can be agreed before the code is written.

## Workflow

```sh
cargo fmt --all
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo deny check            # licenses, advisories, banned crates
```

- One pull request does one thing. Commit messages follow
  [Conventional Commits](https://www.conventionalcommits.org/) (`feat(core): ...`, `fix(ai): ...`);
  the changelog is generated from them.
- Sign off every commit (`git commit -s`) to certify the
  [Developer Certificate of Origin](https://developercertificate.org/). There is no CLA.
- If the public API changes, CI's `public-api` job shows the diff of `agent/tests/public-api.txt`;
  update the file in the same pull request (`cargo +nightly public-api -p agent --all-features -ss >
  agent/tests/public-api.txt`), then the pub-item counts
  (`cargo insta test -p agent --test public_api --accept`), and give each new `pub` item a reason.
- The toolchain is pinned in `rust-toolchain.toml`; bump it in a pull request of its own.
- Snapshot changes (`insta`) must be explained in the pull request.

## Repository layout

| Path | What |
| --- | --- |
| `agent/` | the framework crate; `src/` code, `tests/` integration tests, `testdata/` recordings and wire fixtures |
| `agent-macros/` | proc macros, re-exported by `agent` |
| `examples/` | reference apps (a workspace member, never published) |
| `docs/design/` | the design |
| `rfcs/` | proposed changes to the public API and the provider spec |

## License

By contributing you agree that your contributions are licensed under the [MIT License](LICENSE).
