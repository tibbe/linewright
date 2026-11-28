//! The text of Linewright's config files, as the tree of values the
//! settings are read from.

use std::fmt;

use anyhow::{Result, bail};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

/// A value in a config file. A scalar is held as the text a setting's flag
/// takes: a string as written, an integer and a boolean as their text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Scalar(String),
    List(Vec<Value>),
    Mapping(Mapping),
}

/// A mapping's entries, in order, each key unique, none without a value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mapping(Vec<(String, Value)>);

impl Mapping {
    /// The mapping of `entries`, in their order, leaving out each key with
    /// no value. The error names a key given twice, with a value or without.
    fn from_entries(
        entries: impl IntoIterator<Item = (String, Option<Value>)>,
    ) -> Result<Mapping, String> {
        let mut keys = Vec::new();
        let mut mapping = Vec::new();
        for (key, value) in entries {
            if keys.contains(&key) {
                return Err(format!("the key `{key}` is given twice"));
            }
            keys.push(key.clone());
            mapping.extend(value.map(|value| (key, value)));
        }
        Ok(Mapping(mapping))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The value of `key`, `None` when it is not there.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0
            .iter()
            .find_map(|(given, value)| (given == key).then_some(value))
    }
}

impl IntoIterator for Mapping {
    type Item = (String, Value);
    type IntoIter = std::vec::IntoIter<(String, Value)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// The text of a config file as its mapping. An empty document is an empty
/// mapping. The error says where the text does not parse, or names the key
/// of a float or a datetime, or of a key given twice.
pub fn parse(text: &str) -> Result<Mapping> {
    let table: toml::Table = text.parse()?;
    from_table(table, None)
}

fn from_table(table: toml::Table, at: Option<&str>) -> Result<Mapping> {
    let entries = table
        .into_iter()
        .map(|(key, value)| {
            let path = match at {
                Some(at) => format!("{at}.{key}"),
                None => key.clone(),
            };
            let value = from_toml(value, &path)?;
            Ok((key, Some(value)))
        })
        .collect::<Result<Vec<_>>>()?;
    Mapping::from_entries(entries).map_err(anyhow::Error::msg)
}

fn from_toml(value: toml::Value, at: &str) -> Result<Value> {
    Ok(match value {
        toml::Value::String(text) => Value::Scalar(text),
        toml::Value::Integer(number) => Value::Scalar(number.to_string()),
        toml::Value::Boolean(boolean) => Value::Scalar(boolean.to_string()),
        toml::Value::Array(entries) => Value::List(
            entries
                .into_iter()
                .map(|entry| from_toml(entry, at))
                .collect::<Result<_>>()?,
        ),
        toml::Value::Table(table) => Value::Mapping(from_table(table, Some(at))?),
        other @ (toml::Value::Float(_) | toml::Value::Datetime(_)) => {
            bail!("`{at}` is {other}, not a string, number or boolean")
        }
    })
}

/// In TOML's inline form, such as `["a", "b"]` and `{ A = "1" }`, each
/// scalar quoted as a string.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Scalar(text) => write!(f, "{text:?}"),
            Value::List(entries) => {
                f.write_str("[")?;
                for (i, entry) in entries.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{entry}")?;
                }
                f.write_str("]")
            }
            Value::Mapping(mapping) if mapping.is_empty() => f.write_str("{}"),
            Value::Mapping(mapping) => {
                f.write_str("{")?;
                for (i, (key, value)) in mapping.0.iter().enumerate() {
                    let comma = if i > 0 { "," } else { "" };
                    let bare = key
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
                    if bare && !key.is_empty() {
                        write!(f, "{comma} {key} = {value}")?;
                    } else {
                        write!(f, "{comma} {key:?} = {value}")?;
                    }
                }
                f.write_str(" }")
            }
        }
    }
}

/// A scalar is its text; a float and a null are refused, so a null inside
/// a list is too.
impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(ValueVisitor)
    }
}

struct ValueVisitor;

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string, number, boolean, list or mapping")
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<Value, E> {
        Ok(Value::Scalar(text.to_string()))
    }

    fn visit_string<E: de::Error>(self, text: String) -> Result<Value, E> {
        Ok(Value::Scalar(text))
    }

    fn visit_bool<E: de::Error>(self, boolean: bool) -> Result<Value, E> {
        Ok(Value::Scalar(boolean.to_string()))
    }

    fn visit_i64<E: de::Error>(self, number: i64) -> Result<Value, E> {
        Ok(Value::Scalar(number.to_string()))
    }

    fn visit_u64<E: de::Error>(self, number: u64) -> Result<Value, E> {
        Ok(Value::Scalar(number.to_string()))
    }

    fn visit_i128<E: de::Error>(self, number: i128) -> Result<Value, E> {
        Ok(Value::Scalar(number.to_string()))
    }

    fn visit_u128<E: de::Error>(self, number: u128) -> Result<Value, E> {
        Ok(Value::Scalar(number.to_string()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut entries = Vec::new();
        while let Some(entry) = seq.next_element()? {
            entries.push(entry);
        }
        Ok(Value::List(entries))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Value, A::Error> {
        MappingVisitor.visit_map(map).map(Value::Mapping)
    }
}

/// A key with no value is left out, and a key given twice is refused.
impl<'de> Deserialize<'de> for Mapping {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Mapping, D::Error> {
        deserializer.deserialize_map(MappingVisitor)
    }
}

struct MappingVisitor;

impl<'de> Visitor<'de> for MappingVisitor {
    type Value = Mapping;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a mapping")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Mapping, A::Error> {
        let mut entries = Vec::new();
        while let Some(entry) = map.next_entry::<String, Option<Value>>()? {
            entries.push(entry);
        }
        Mapping::from_entries(entries).map_err(de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scalar(text: &str) -> Value {
        Value::Scalar(text.to_string())
    }

    #[test_log::test]
    fn an_empty_document_is_an_empty_mapping() {
        for text in ["", "# nothing but a comment\n"] {
            assert!(parse(text).unwrap().is_empty(), "{text:?}");
        }
    }

    #[test_log::test]
    fn a_file_reads_as_its_keys_each_scalar_as_its_text() {
        let file = parse(
            "auto-merge = true\nmax-runs = 3\nmodel = \"opus\"\n\
             secrets = [\"A\", \"B\"]\n[setup]\ncommand = \"make\"\n",
        )
        .unwrap();

        assert_eq!(
            file.into_iter().collect::<Vec<_>>(),
            [
                ("auto-merge".to_string(), scalar("true")),
                ("max-runs".to_string(), scalar("3")),
                ("model".to_string(), scalar("opus")),
                (
                    "secrets".to_string(),
                    Value::List(vec![scalar("A"), scalar("B")])
                ),
                (
                    "setup".to_string(),
                    Value::Mapping(
                        Mapping::from_entries([("command".to_string(), Some(scalar("make")))])
                            .unwrap()
                    )
                ),
            ]
        );
    }

    #[test_log::test]
    fn a_float_or_a_datetime_is_refused_naming_its_key() {
        for (text, key) in [
            ("effort = 1.5\n", "`effort`"),
            (
                "[stage.implement]\nmodel = 1979-05-27\n",
                "`stage.implement.model`",
            ),
            ("secrets = [1.5]\n", "`secrets`"),
        ] {
            let error = format!("{:#}", parse(text).unwrap_err());

            assert!(error.contains(key), "{text}: {error}");
            assert!(
                error.contains("not a string, number or boolean"),
                "{text}: {error}"
            );
        }
    }

    #[test_log::test]
    fn a_key_given_twice_in_a_mapping_is_refused() {
        let error = serde_json::from_str::<Mapping>(r#"{"a": "1", "b": {"c": "2", "c": "3"}}"#)
            .unwrap_err()
            .to_string();

        assert!(error.contains("`c` is given twice"), "{error}");
        for json in [r#"{"a": null, "a": "1"}"#, r#"{"a": "1", "a": null}"#] {
            assert!(serde_json::from_str::<Mapping>(json).is_err(), "{json}");
        }
    }

    #[test_log::test]
    fn a_key_with_no_value_is_not_there() {
        let mapping: Mapping = serde_json::from_str(r#"{"a": null, "b": "1"}"#).unwrap();

        assert_eq!(mapping.get("a"), None);
        assert_eq!(mapping.get("b"), Some(&scalar("1")));
    }

    #[test_log::test]
    fn a_float_or_a_null_in_a_list_is_refused_by_the_value() {
        for json in [r#"{"a": 1.5}"#, r#"{"a": [null]}"#, r#"{"a": [1.5]}"#] {
            assert!(serde_json::from_str::<Mapping>(json).is_err(), "{json}");
        }
    }

    #[test_log::test]
    fn a_value_deserializes_each_scalar_as_its_text() {
        let value: Value = serde_json::from_str(r#"["x", 7, -2, false, {"k": "v"}]"#).unwrap();

        assert_eq!(
            value,
            Value::List(vec![
                scalar("x"),
                scalar("7"),
                scalar("-2"),
                scalar("false"),
                Value::Mapping(
                    Mapping::from_entries([("k".to_string(), Some(scalar("v")))]).unwrap()
                ),
            ])
        );
    }
}
