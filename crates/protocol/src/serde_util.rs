//! Serde helpers for members the schemas make both optional and nullable.

/// Keeps "absent" apart from "null" for a member that may be left out, may be null, and defaults
/// to null. The outer `Option` is presence; the inner one is the value.
///
/// Use as `#[serde(default, skip_serializing_if = "Option::is_none", with = "optional_nullable")]`.
pub mod optional_nullable {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn deserialize<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Option::<T>::deserialize(deserializer).map(Some)
    }

    pub fn serialize<S, T>(value: &Option<Option<T>>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: Serialize,
    {
        match value {
            Some(inner) => inner.serialize(serializer),
            None => serializer.serialize_none(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};
    use serde_json::json;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Holder {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "super::optional_nullable"
        )]
        member: Option<Option<u32>>,
    }

    #[test]
    fn keeps_absent_null_and_value_apart() {
        for (value, expected) in [
            (json!({}), None),
            (json!({"member": null}), Some(None)),
            (json!({"member": 3}), Some(Some(3))),
        ] {
            let holder: Holder = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(holder.member, expected);
            assert_eq!(serde_json::to_value(&holder).unwrap(), value);
        }
    }
}
