---
name: G1 review
about: A written review of the public API for gate G1 (docs/review/g1.md)
title: "G1 review: <your name or handle>"
labels: ["g1-review"]
---

<!-- Thank you. The package is docs/review/g1.md. Answer what you have an opinion on; "fine as is" is
useful too. -->

## Context

- Crates you maintain, or projects where you would use this:
- How long you spent, and what you read:

## Questions (docs/review/g1.md § 5)

| # | Question | Your answer |
| --- | --- | --- |
| 1 | per-tool approval | |
| 2 | one struct parameter as the arguments | |
| 3 | `ErrorKind::Tool` | |
| 4 | nested events as `ToolProgress` data | |
| 5 | strict `parse::<T>()` | |
| 6 | owning `Schema` instead of `schemars` | |
| 7 | typed `as_tool` input | |
| 8 | no default stop, concurrency or timeout | |
| 9 | type-erased `Model` | |
| 10 | `IntoFuture` and `.stream()` | |
| 11 | `Agent<M = Message>` | |
| 12 | naming | |

## Rust API Guidelines

<!-- https://rust-lang.github.io/api-guidelines/checklist.html: items that fail, with where. -->

## Anything else

<!-- What you would not ship, what you would add, what surprised you. -->
