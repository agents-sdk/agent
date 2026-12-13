//! JSON encoding details shared by the protocol implementations. Pure.

/// `f64::from(0.7f32)` is `0.699999988…`; going through the shortest decimal form sends `0.7`.
pub(crate) fn f32_to_json(x: f32) -> serde_json::Value {
    x.to_string()
        .parse::<f64>()
        .map_or(serde_json::Value::Null, serde_json::Value::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temperature_is_sent_as_written() {
        assert_eq!(f32_to_json(0.7).to_string(), "0.7");
        assert_eq!(f32_to_json(1.0).to_string(), "1.0");
    }
}
