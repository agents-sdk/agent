//! [`Schema`]: a Rust type's JSON Schema, for tool arguments and typed output. Pure.
//!
//! Hides from users: how each Rust type maps to JSON Schema, which fields are required, and where
//! descriptions come from. The library owns the trait, so tool arguments depend on no schema crate.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, json};

use crate::provider::{Json, JsonSchema};

/// A type described as JSON Schema for the model: what a tool takes as arguments, and what
/// [`Prompt::parse`](crate::Prompt::parse) asks the model to answer with.
///
/// Implemented for strings, booleans, numbers, `Option`, `Vec`, maps with string keys, `Box`,
/// `Arc`, `PathBuf` and [`Json`] (any value). For a struct of named fields or an enum of unit
/// variants, derive it: doc comments become descriptions, and serde's `rename`, `rename_all`,
/// `default` and `skip` attributes are followed, so the schema describes what deserializes.
///
/// ```
/// use agent::Schema;
/// use serde::Deserialize;
///
/// /// A temperature unit
/// #[derive(Deserialize, Schema)]
/// #[serde(rename_all = "lowercase")]
/// enum Unit { Celsius, Fahrenheit }
///
/// #[derive(Deserialize, Schema)]
/// struct Query {
///     /// City name, e.g. "Shanghai"
///     city: String,
///     unit: Option<Unit>,
/// }
///
/// let schema = Query::schema();
/// assert_eq!(schema.as_json()["required"], serde_json::json!(["city"]));
/// assert_eq!(schema.as_json()["properties"]["unit"]["enum"], serde_json::json!(["celsius", "fahrenheit"]));
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` has no `Schema`: the model cannot be told what it looks like",
    label = "a tool argument needs `agent::Schema`",
    note = "derive it with `#[derive(serde::Deserialize, agent::Schema)]`, or implement `agent::Schema` by hand"
)]
pub trait Schema {
    /// The JSON Schema of the type's values.
    fn schema() -> JsonSchema;

    /// Whether a field of this type may be left out: `true` for `Option`, which is then not
    /// `required`.
    #[must_use]
    fn optional() -> bool {
        false
    }
}

macro_rules! leaf {
    ($kind:literal: $($ty:ty),*) => {$(
        impl Schema for $ty {
            fn schema() -> JsonSchema {
                JsonSchema::new(json!({ "type": $kind }))
            }
        }
    )*};
}

leaf!("string": String, str, char, PathBuf);
leaf!("boolean": bool);
leaf!("integer": i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);
leaf!("number": f32, f64);

impl Schema for Json {
    /// Any JSON value: the empty schema.
    fn schema() -> JsonSchema {
        JsonSchema::new(json!({}))
    }
}

impl<T: Schema> Schema for Option<T> {
    fn schema() -> JsonSchema {
        T::schema()
    }

    fn optional() -> bool {
        true
    }
}

impl<T: Schema> Schema for Vec<T> {
    fn schema() -> JsonSchema {
        JsonSchema::new(json!({ "type": "array", "items": T::schema().as_json() }))
    }
}

impl<T: Schema, S> Schema for HashMap<String, T, S> {
    fn schema() -> JsonSchema {
        map::<T>()
    }
}

impl<T: Schema> Schema for BTreeMap<String, T> {
    fn schema() -> JsonSchema {
        map::<T>()
    }
}

impl<T: Schema + ?Sized> Schema for Box<T> {
    fn schema() -> JsonSchema {
        T::schema()
    }

    fn optional() -> bool {
        T::optional()
    }
}

impl<T: Schema + ?Sized> Schema for Arc<T> {
    fn schema() -> JsonSchema {
        T::schema()
    }

    fn optional() -> bool {
        T::optional()
    }
}

fn map<T: Schema>() -> JsonSchema {
    JsonSchema::new(json!({ "type": "object", "additionalProperties": T::schema().as_json() }))
}

/// One field of an object schema, as the derive and `#[tool]` describe it.
#[doc(hidden)]
#[cfg_attr(
    not(feature = "macros"),
    allow(dead_code, reason = "built by the code `agent-macros` generates")
)]
pub struct Field {
    /// The property name, as serialized.
    pub name: &'static str,
    /// The property's schema.
    pub schema: JsonSchema,
    /// Its description: the field's or parameter's doc comment.
    pub description: Option<&'static str>,
    /// Whether it is `required`.
    pub required: bool,
}

#[cfg_attr(
    not(feature = "macros"),
    allow(dead_code, reason = "called by the code `agent-macros` generates")
)]
/// The schema of an object with `fields`. `closed` forbids other properties (serde's
/// `deny_unknown_fields`); otherwise they are allowed, as serde allows them.
pub(crate) fn object(fields: Vec<Field>, description: Option<&str>, closed: bool) -> JsonSchema {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for field in fields {
        let mut schema = field.schema.as_json().clone();
        if let (Some(text), Json::Object(obj)) = (field.description, &mut schema) {
            obj.insert("description".into(), text.into());
        }
        if field.required {
            required.push(Json::from(field.name));
        }
        properties.insert(field.name.into(), schema);
    }
    let mut obj = Map::new();
    obj.insert("type".into(), "object".into());
    if let Some(text) = description {
        obj.insert("description".into(), text.into());
    }
    obj.insert("properties".into(), Json::Object(properties));
    obj.insert("required".into(), Json::Array(required));
    if closed {
        obj.insert("additionalProperties".into(), false.into());
    }
    JsonSchema::new(Json::Object(obj))
}

/// The schema of a string that is one of `values`: an enum of unit variants.
#[cfg_attr(
    not(feature = "macros"),
    allow(dead_code, reason = "called by the code `agent-macros` generates")
)]
pub(crate) fn one_of(values: &[&str], description: Option<&str>) -> JsonSchema {
    let mut obj = Map::new();
    obj.insert("type".into(), "string".into());
    if let Some(text) = description {
        obj.insert("description".into(), text.into());
    }
    obj.insert(
        "enum".into(),
        values.iter().map(|v| Json::from(*v)).collect(),
    );
    JsonSchema::new(Json::Object(obj))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_left_out_of_required_and_keep_their_inner_schema() {
        let schema = object(
            vec![
                Field {
                    name: "city",
                    schema: String::schema(),
                    description: Some("City name"),
                    required: !String::optional(),
                },
                Field {
                    name: "days",
                    schema: Option::<u8>::schema(),
                    description: None,
                    required: !Option::<u8>::optional(),
                },
            ],
            None,
            false,
        );
        assert_eq!(
            schema.as_json(),
            &json!({
                "type": "object",
                "properties": {
                    "city": { "type": "string", "description": "City name" },
                    "days": { "type": "integer" }
                },
                "required": ["city"]
            })
        );
    }

    #[test]
    fn containers_describe_their_items() {
        assert_eq!(
            Vec::<f64>::schema().as_json(),
            &json!({ "type": "array", "items": { "type": "number" } })
        );
        assert_eq!(
            BTreeMap::<String, bool>::schema().as_json(),
            &json!({ "type": "object", "additionalProperties": { "type": "boolean" } })
        );
        assert_eq!(Json::schema().as_json(), &json!({}));
        assert!(Box::<Option<String>>::optional());
    }
}
