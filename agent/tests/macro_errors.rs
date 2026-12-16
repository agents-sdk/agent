//! The errors of `#[tool]`, `#[tools]` and `#[derive(Schema)]` say what is wrong and point at the
//! user's code. Each case is a file in `tests/ui/` with the compiler's output next to it; update
//! them with `TRYBUILD=overwrite cargo test -p agent --test macro_errors` and review the diff.

#![cfg(feature = "macros")]

#[test]
fn macro_errors_point_at_user_code() {
    trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
}
