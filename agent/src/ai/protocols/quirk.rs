//! Reading one quirk out of a profile's `[quirks]` table: the rules every protocol's quirks follow.
//!
//! A protocol owns its vocabulary of quirks; this module owns how any quirk is written: a plain
//! value, or `{ value = .., required = true }` for one a version that does not know it must refuse.
//! Pure.

use std::collections::BTreeMap;
use std::fmt::Display;

use crate::provider::{Error, ErrorKind};

/// The error of a profile that cannot be read, naming the profile.
pub(crate) fn invalid(id: &str, what: impl Display) -> Error {
    Error::new(
        ErrorKind::InvalidRequest,
        format!("invalid profile `{id}`: {what}"),
    )
    .with_provider(id)
}

/// What to do with a quirk the protocol does not know: refuse the profile when it is marked
/// `required`, otherwise leave it out and say so.
pub(crate) fn unknown(
    id: &str,
    key: &str,
    value: &toml::Value,
    warnings: &mut Vec<String>,
) -> Result<(), Error> {
    if marked_required(value, key, id)? {
        return Err(invalid(
            id,
            format!("quirk `{key}` is marked required, and this version does not know it"),
        ));
    }
    warnings.push(format!("profile `{id}`: unknown quirk `{key}` left out"));
    Ok(())
}

/// Whether a quirk's entry is marked `required`: a version that does not know the quirk must then
/// refuse the profile instead of going without it.
fn marked_required(value: &toml::Value, key: &str, id: &str) -> Result<bool, Error> {
    match value.get("required") {
        None => Ok(false),
        Some(toml::Value::Boolean(required)) => Ok(*required),
        Some(_) => Err(invalid(
            id,
            format!("quirk `{key}`: `required` must be a boolean"),
        )),
    }
}

/// The value of a quirk's entry: itself, or the `value` of its table.
pub(crate) fn value_of(value: toml::Value, key: &str, id: &str) -> Result<toml::Value, Error> {
    marked_required(&value, key, id)?;
    let table = match value {
        toml::Value::Table(table) => table,
        plain => return Ok(plain),
    };
    let other: Vec<String> = table
        .keys()
        .filter(|name| name.as_str() != "value" && name.as_str() != "required")
        .cloned()
        .collect();
    if !other.is_empty() {
        return Err(invalid(
            id,
            format!(
                "quirk `{key}`: unknown keys in its table: {}",
                other.join(", ")
            ),
        ));
    }
    table
        .get("value")
        .cloned()
        .ok_or_else(|| invalid(id, format!("quirk `{key}` is a table without `value`")))
}

/// A string quirk.
pub(crate) fn text(value: &toml::Value, key: &str, id: &str) -> Result<String, Error> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid(id, format!("quirk `{key}` must be a string")))
}

/// A boolean quirk.
pub(crate) fn flag(value: &toml::Value, key: &str, id: &str) -> Result<bool, Error> {
    value
        .as_bool()
        .ok_or_else(|| invalid(id, format!("quirk `{key}` must be a boolean")))
}

/// A quirk that names one of a closed set of choices.
pub(crate) fn one_of<T: Clone>(
    value: &toml::Value,
    key: &str,
    id: &str,
    choices: &[(&str, T)],
) -> Result<T, Error> {
    let written = text(value, key, id)?;
    choices
        .iter()
        .find(|(name, _)| *name == written)
        .map(|(_, choice)| choice.clone())
        .ok_or_else(|| {
            let names: Vec<&str> = choices.iter().map(|(name, _)| *name).collect();
            invalid(
                id,
                format!("quirk `{key}` is `{written}`; one of {}", names.join(", ")),
            )
        })
}

/// A quirk that is a table, in the plain form or as the `value` of one marked `required`: `{ value
/// = { .. }, required = true }`.
pub(crate) fn table_of(value: toml::Value, key: &str, id: &str) -> Result<toml::Table, Error> {
    let table = match value {
        toml::Value::Table(table)
            if table.contains_key("value") || table.contains_key("required") =>
        {
            value_of(toml::Value::Table(table), key, id)?
        }
        table @ toml::Value::Table(_) => table,
        _ => return Err(invalid(id, format!("quirk `{key}` must be a table"))),
    };
    table
        .as_table()
        .cloned()
        .ok_or_else(|| invalid(id, format!("quirk `{key}` must be a table")))
}

/// An HTTP header name (RFC 9110 token), and not one the shell sets itself.
pub(crate) fn is_header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        && !name.eq_ignore_ascii_case("content-type")
}

/// What may go in an HTTP header's value: not empty, and no line break.
pub(crate) fn is_header_value(value: &str) -> bool {
    !value.trim().is_empty() && !value.contains(['\r', '\n'])
}

/// A quirk that is a table of what the endpoint writes to what it means here: `{ sensitive =
/// "content_filter" }`, in the plain form or as the `value` of a quirk marked `required`. A word
/// the protocol already reads (`shared`) is refused: it would be written for nothing.
pub(crate) fn vocabulary<T: Clone>(
    value: toml::Value,
    key: &str,
    id: &str,
    choices: &[(&str, T)],
    shared: &[&str],
) -> Result<BTreeMap<String, T>, Error> {
    let table = table_of(value, key, id)?;
    table
        .iter()
        .map(|(written, meaning)| {
            if shared.contains(&written.as_str()) {
                return Err(invalid(
                    id,
                    format!("quirk `{key}.{written}`: the protocol already reads `{written}`"),
                ));
            }
            let meaning = one_of(meaning, &format!("{key}.{written}"), id, choices)?;
            Ok((written.clone(), meaning))
        })
        .collect()
}
