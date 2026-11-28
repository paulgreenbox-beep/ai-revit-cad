use serde::de::{self, MapAccess, Visitor};
use serde::Deserializer;
use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;

pub const MAX_ENTRIES: usize = 256;

/// Deserialize a map while refusing repeated keys instead of silently keeping
/// the last value. This is used for persistent ID-indexed DTO maps.
pub fn deserialize<'de, D, K, V>(deserializer: D) -> Result<BTreeMap<K, V>, D::Error>
where
    D: Deserializer<'de>,
    K: Ord + serde::Deserialize<'de>,
    V: serde::Deserialize<'de>,
{
    struct UniqueMapVisitor<K, V>(PhantomData<fn() -> (K, V)>);

    impl<'de, K, V> Visitor<'de> for UniqueMapVisitor<K, V>
    where
        K: Ord + serde::Deserialize<'de>,
        V: serde::Deserialize<'de>,
    {
        type Value = BTreeMap<K, V>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a map with unique keys")
        }

        fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
        where
            A: MapAccess<'de>,
        {
            let mut values: BTreeMap<K, V> = BTreeMap::new();
            while let Some(key) = access.next_key::<K>()? {
                if values.contains_key(&key) {
                    return Err(de::Error::custom("duplicate map key"));
                }
                if values.len() >= MAX_ENTRIES {
                    return Err(de::Error::custom("map entry limit exceeded"));
                }
                let value = access.next_value::<V>()?;
                values.insert(key, value);
            }
            Ok(values)
        }
    }

    deserializer.deserialize_map(UniqueMapVisitor(PhantomData))
}

#[cfg(test)]
mod tests {
    use super::{deserialize, MAX_ENTRIES};
    use serde::Deserialize;
    use std::collections::BTreeMap;

    #[derive(Debug, Deserialize)]
    struct Input {
        #[serde(deserialize_with = "deserialize")]
        values: BTreeMap<u64, u64>,
    }

    #[test]
    fn duplicate_keys_are_rejected() {
        let result = serde_json::from_str::<Input>(r#"{"values":{"1":10,"1":20}}"#);
        assert!(result.is_err());
    }

    #[test]
    fn unique_keys_are_preserved() {
        let parsed = serde_json::from_str::<Input>(r#"{"values":{"1":10,"2":20}}"#)
            .expect("unique map keys should deserialize");
        assert_eq!(parsed.values.get(&1), Some(&10));
        assert_eq!(parsed.values.get(&2), Some(&20));
    }

    #[test]
    fn entry_limit_accepts_256_and_rejects_257() {
        fn input_with_entries(count: usize) -> String {
            let entries = (0..count)
                .map(|value| format!("\"{value}\":{value}"))
                .collect::<Vec<_>>()
                .join(",");
            format!(r#"{{"values":{{{entries}}}}}"#)
        }

        assert!(serde_json::from_str::<Input>(&input_with_entries(MAX_ENTRIES)).is_ok());
        assert!(serde_json::from_str::<Input>(&input_with_entries(MAX_ENTRIES + 1)).is_err());
    }

    #[test]
    fn duplicate_key_is_rejected_before_its_invalid_value_is_deserialized() {
        let error = serde_json::from_str::<Input>(r#"{"values":{"1":10,"1":"invalid"}}"#)
            .expect_err("a duplicate must be detected at the key");
        assert!(error.to_string().contains("duplicate map key"));
    }
}
