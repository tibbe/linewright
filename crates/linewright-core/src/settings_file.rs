//! The text of Linewright's config files, as the tree of values the
//! settings are read from.

use std::fmt;

use anyhow::{Result, anyhow};
use serde::de::{self, Deserialize, DeserializeOwned, Deserializer, MapAccess, SeqAccess, Visitor};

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

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Its keys, in order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(key, _)| key.as_str())
    }

    /// The value of `key`, `None` when it is not there.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0
            .iter()
            .find_map(|(given, value)| (given == key).then_some(value))
    }

    /// The value of `key`, to change, `None` when it is not there.
    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.0
            .iter_mut()
            .find_map(|(given, value)| (given == key).then_some(value))
    }

    /// Its values, in order, to change.
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut Value> {
        self.0.iter_mut().map(|(_, value)| value)
    }
}

impl IntoIterator for Mapping {
    type Item = (String, Value);
    type IntoIter = std::vec::IntoIter<(String, Value)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// `text`, the YAML that starts after the `lines_before` lines of the
/// file that holds it, as a `T`. YAML 1.2's booleans and numbers are read,
/// so `on`, `yes`, `1_000`, `007` and `0X1F` are text; a tag YAML does not
/// define and a key given twice are refused.
/// The error is one line, giving the line and column in the file where the
/// parser gives them.
pub fn from_str<T: DeserializeOwned>(text: &str, lines_before: u64) -> Result<T> {
    let options = serde_saphyr::options! {
        strict_booleans: true,
        allow_numeric_underscores: false,
        lowercase_radix_prefixes_only: true,
        leading_zero_numbers_as_strings: true,
        reject_unsupported_tags: true,
        duplicate_keys: serde_saphyr::DuplicateKeyPolicy::Error,
    };
    serde_saphyr::from_str_with_options(text, options).map_err(|error| {
        anyhow!(error.render_with_options(serde_saphyr::render_options! {
            formatter: &serde_saphyr::UserMessageFormatter,
            snippets: serde_saphyr::SnippetMode::Off,
            line_offset: lines_before,
        }))
    })
}

/// The text of a config file as its mapping. An empty document, or one of
/// comments alone, is an empty mapping. The error gives the line and
/// column where the text does not parse, holds a float, a null in a list
/// or a key given twice, or is not a mapping.
pub fn parse(text: &str) -> Result<Mapping> {
    Ok(from_str::<Option<Mapping>>(text, 0)?.unwrap_or_default())
}

/// The YAML mapping of `entries`, each value a string, in their order. A
/// value YAML would read as something other than its text, such as `on`,
/// `1.5` or `null`, is quoted.
pub fn write(entries: &[(&str, &str)]) -> String {
    struct Entries<'a>(&'a [(&'a str, &'a str)]);
    impl serde::Serialize for Entries<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.collect_map(self.0.iter().copied())
        }
    }
    serde_saphyr::to_string(&Entries(entries)).expect("a mapping of strings serializes")
}

/// In YAML's flow form, such as `["a", "b"]` and `{RUST_LOG: "info"}`, each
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
            Value::Mapping(mapping) => {
                f.write_str("{")?;
                for (i, (key, value)) in mapping.0.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    let plain = key.starts_with(|c: char| c.is_ascii_alphabetic())
                        && key
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                        && !["true", "false", "null"].contains(&key.to_ascii_lowercase().as_str());
                    if plain {
                        write!(f, "{key}: {value}")?;
                    } else {
                        write!(f, "{key:?}: {value}")?;
                    }
                }
                f.write_str("}")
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

    fn visit_f64<E: de::Error>(self, number: f64) -> Result<Value, E> {
        Err(E::custom(format!(
            "{number} is a float, which no setting takes"
        )))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut entries = Vec::new();
        while let Some(entry) = seq.next_element::<Option<Value>>()? {
            entries.push(entry.ok_or_else(|| de::Error::custom("a list holds no null"))?);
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
        for text in ["", "# nothing but a comment\n", "---\n"] {
            assert!(parse(text).unwrap().is_empty(), "{text:?}");
        }
    }

    #[test_log::test]
    fn a_file_reads_as_its_keys_each_scalar_as_its_text() {
        let file = parse(
            "auto-merge: true\nmax-runs: 3\nmodel: opus\n\
             secrets: [A, B]\nsetup:\n  command: make\n",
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
    fn yaml_1_1_booleans_read_as_text() {
        let file = parse("auto-merge: on\nmodel: no\neffort: yes\nrefresh: True\n").unwrap();

        assert_eq!(file.get("auto-merge"), Some(&scalar("on")));
        assert_eq!(file.get("model"), Some(&scalar("no")));
        assert_eq!(file.get("effort"), Some(&scalar("yes")));
        assert_eq!(file.get("refresh"), Some(&scalar("true")));
    }

    #[test_log::test]
    fn a_number_with_underscores_reads_as_its_text_as_yaml_1_2_reads_it() {
        let file = parse("a: 1_000\nb: 1000\n").unwrap();

        assert_eq!(file.get("a"), Some(&scalar("1_000")));
        assert_eq!(file.get("b"), Some(&scalar("1000")));
    }

    #[test_log::test]
    fn a_number_with_a_leading_zero_reads_as_its_text() {
        let file = parse("model: 007\nmode: 0755\n").unwrap();

        assert_eq!(file.get("model"), Some(&scalar("007")));
        assert_eq!(file.get("mode"), Some(&scalar("0755")));
    }

    #[test_log::test]
    fn a_number_with_an_uppercase_radix_prefix_reads_as_its_text() {
        let file = parse("a: 0X1F\nb: 0O17\nc: 0B101\n").unwrap();

        assert_eq!(file.get("a"), Some(&scalar("0X1F")));
        assert_eq!(file.get("b"), Some(&scalar("0O17")));
        assert_eq!(file.get("c"), Some(&scalar("0B101")));
    }

    #[test_log::test]
    fn an_integer_beyond_64_bits_reads_as_its_text() {
        let file = parse("a: 12345678901234567890123\n").unwrap();

        assert_eq!(file.get("a"), Some(&scalar("12345678901234567890123")));
    }

    #[test_log::test]
    fn a_local_tag_is_refused() {
        for text in ["a: !str opus\n", "a: !seq [x]\n"] {
            let error = format!("{:#}", parse(text).unwrap_err());

            assert!(error.contains("unsupported tag"), "{text}: {error}");
            assert!(error.contains("line 1, column"), "{text}: {error}");
        }
    }

    #[test_log::test]
    fn a_null_tag_on_a_value_that_is_not_null_is_refused() {
        let error = format!("{:#}", parse("a: !!null x\n").unwrap_err());

        assert!(error.contains("line 1, column"), "{error}");
    }

    #[test_log::test]
    fn an_error_speaks_of_the_file_not_of_the_parsers_interface() {
        for text in [
            "model: opus\nmodel: haiku\n",
            "model: opus\n---\nmodel: haiku\n",
            "~: opus\n",
            "model: !custom opus\n",
        ] {
            let error = format!("{:#}", parse(text).unwrap_err());

            for word in ["Options", "Option<", "from_str", "Policy"] {
                assert!(!error.contains(word), "{text}: {error}");
            }
        }
    }

    #[test_log::test]
    fn a_float_or_a_null_in_a_list_is_refused_saying_so() {
        let float = format!("{:#}", parse("effort: 1.5\n").unwrap_err());
        let null = format!("{:#}", parse("secrets: [A, ~]\n").unwrap_err());

        assert!(
            float.contains("1.5 is a float, which no setting takes"),
            "{float}"
        );
        assert!(null.contains("a list holds no null"), "{null}");
    }

    #[test_log::test]
    fn a_key_with_no_value_sets_nothing() {
        let file = parse("setup:\nmodel: opus\nstages:\n  implement:\n").unwrap();

        assert_eq!(file.get("setup"), None);
        assert_eq!(file.get("model"), Some(&scalar("opus")));
        assert_eq!(
            file.get("stages"),
            Some(&Value::Mapping(Mapping::default()))
        );
    }

    #[test_log::test]
    fn an_error_gives_its_line_and_column() {
        for (text, at) in [
            ("model: opus\nsecrets: [A, B\n", "line 2"),
            ("model: opus\nmodel: haiku\n", "line 2"),
            ("setup:\n  command: a\n  command: b\n", "line 3"),
            ("model: opus\neffort: 1.5\n", "line 2"),
        ] {
            let error = format!("{:#}", parse(text).unwrap_err());

            assert!(
                error.contains(at) && error.contains("column"),
                "{text}: {error}"
            );
        }
    }

    #[test_log::test]
    fn a_key_given_twice_is_refused() {
        for text in [
            "model: opus\nmodel: haiku\n",
            "{A: 1, A: 2}\n",
            "setup:\nsetup:\n",
            "model:\nmodel: opus\n",
        ] {
            let error = format!("{:#}", parse(text).unwrap_err());

            assert!(error.contains("duplicate mapping key"), "{text}: {error}");
        }
    }

    #[test_log::test]
    fn a_float_a_null_in_a_list_or_a_top_level_that_is_no_mapping_is_refused() {
        for text in [
            "effort: 1.5\n",
            "secrets: [1.5]\n",
            "secrets: [A, ~]\n",
            "- model\n",
            "opus\n",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test_log::test]
    fn a_value_is_written_as_yaml_in_flow_form() {
        let value = parse("v: [a, {RUST_LOG: info}]\n")
            .unwrap()
            .into_iter()
            .next()
            .unwrap()
            .1;

        assert_eq!(value.to_string(), r#"["a", {RUST_LOG: "info"}]"#);
        let keys = parse("v: {\"true\": a, \"1\": b, x-y: c}\n").unwrap();
        assert_eq!(
            keys.get("v").unwrap().to_string(),
            r#"{"true": "a", "1": "b", x-y: "c"}"#
        );
    }

    #[test_log::test]
    fn what_write_writes_reads_back_as_its_text() {
        let entries = [
            ("model", "opus"),
            ("effort", "on"),
            ("session-timeout", "1h"),
            ("a", "true"),
            ("b", "007"),
            ("c", "1.5"),
            ("d", "null"),
            ("e", ""),
            ("f", "x: y"),
            ("g", "# not a comment"),
            ("h", "- a"),
            ("i", "[a]"),
            ("j", "two\nlines"),
            ("k", " padded "),
            ("l", "~"),
            ("m", "12"),
        ];

        let text = write(&entries);

        let read = parse(&text).unwrap();
        for (key, given) in entries {
            assert_eq!(read.get(key), Some(&scalar(given)), "{key}: {text}");
        }
        assert!(text.starts_with("model: opus\n"), "{text}");
    }
}
