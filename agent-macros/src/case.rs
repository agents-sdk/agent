//! serde's `rename_all` rules, so a derived schema names what deserializes.

/// `name` (a Rust identifier: `snake_case` for fields, `PascalCase` for variants) under `rule`.
/// `None` for a rule serde does not have.
pub(crate) fn rename(name: &str, rule: &str, variant: bool) -> Option<String> {
    let words = words(name, variant);
    let joined = |sep: &str, f: &dyn Fn(&str) -> String| {
        words.iter().map(|w| f(w)).collect::<Vec<_>>().join(sep)
    };
    let capital = |w: &str| {
        let mut chars = w.chars();
        chars
            .next()
            .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
            .unwrap_or_default()
    };
    Some(match rule {
        "lowercase" => joined("", &|w| w.to_owned()),
        "UPPERCASE" => joined("", &str::to_ascii_uppercase),
        "PascalCase" => joined("", &capital),
        "camelCase" => {
            let pascal = joined("", &capital);
            let mut chars = pascal.chars();
            chars
                .next()
                .map(|c| c.to_ascii_lowercase().to_string() + chars.as_str())
                .unwrap_or_default()
        }
        "snake_case" => joined("_", &|w| w.to_owned()),
        "SCREAMING_SNAKE_CASE" => joined("_", &str::to_ascii_uppercase),
        "kebab-case" => joined("-", &|w| w.to_owned()),
        "SCREAMING-KEBAB-CASE" => joined("-", &str::to_ascii_uppercase),
        _ => return None,
    })
}

/// The lowercase words of an identifier: split at `_` for fields, at capitals for variants.
fn words(name: &str, variant: bool) -> Vec<String> {
    if !variant {
        return name
            .split('_')
            .filter(|w| !w.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
    }
    let mut words = Vec::new();
    let mut word = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        word.push(c.to_ascii_lowercase());
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::rename;

    #[test]
    fn follows_serde() {
        assert_eq!(
            rename("DeepThought", "snake_case", true).as_deref(),
            Some("deep_thought")
        );
        assert_eq!(
            rename("DeepThought", "lowercase", true).as_deref(),
            Some("deepthought")
        );
        assert_eq!(
            rename("DeepThought", "kebab-case", true).as_deref(),
            Some("deep-thought")
        );
        assert_eq!(
            rename("max_tokens", "camelCase", false).as_deref(),
            Some("maxTokens")
        );
        assert_eq!(
            rename("max_tokens", "PascalCase", false).as_deref(),
            Some("MaxTokens")
        );
        assert_eq!(
            rename("max_tokens", "SCREAMING-KEBAB-CASE", false).as_deref(),
            Some("MAX-TOKENS")
        );
        assert_eq!(rename("x", "Title Case", false), None);
    }
}
