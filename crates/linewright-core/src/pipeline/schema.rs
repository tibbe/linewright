//! A stage's result schema among the pipeline's files: its shapes and their
//! outcomes, and the contract of a stage that names it, with the `outputs`
//! that the stage's `can` allows.

use std::collections::{BTreeMap, BTreeSet};

use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde_json::{Map, Value, json};

use super::Problem;
use super::files::FilesRead;
use crate::outputs::{self, Can};
use crate::store::schemas::{self, OUTPUTS};

/// What a URI's fragment cannot hold as it is.
const FRAGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'<')
    .add(b'>')
    .add(b'`')
    .add(b'#')
    .add(b'%');

/// A result schema as read from the files: its problems, or else the schema
/// checked.
pub(super) struct Schema {
    pub(super) problems: Vec<Problem>,
    /// The schema, where it has no problem.
    pub(super) checked: Option<Checked>,
}

/// A result schema without problems.
pub(super) struct Checked {
    value: Value,
    shapes: Vec<Shape>,
}

/// A shape of a result schema: the root, or an entry of its `oneOf`.
struct Shape {
    /// Its index in `oneOf`, `None` for the root.
    index: Option<usize>,
    /// The shape, its `$ref`s followed.
    value: Value,
    /// Its outcomes, each once.
    outcomes: Vec<String>,
}

impl Schema {
    /// The file at `path` among `read`, a stage's result schema.
    pub(super) fn read(path: &str, read: &FilesRead) -> Schema {
        let mut schema = Schema {
            problems: Vec::new(),
            checked: None,
        };
        let own = |text: String| Problem {
            file: path.to_string(),
            text,
        };
        let value = match serde_json::from_slice::<Value>(read.get(path).unwrap_or_default()) {
            Ok(value) => value,
            Err(error) => {
                schema.problems.push(own(format!("is not JSON: {error}")));
                return schema;
            }
        };
        if let Err(error) = jsonschema::draft7::meta::validator().validate(&value) {
            schema
                .problems
                .push(own(format!("is not a JSON Schema: {error}")));
            return schema;
        }
        let ref_problems = reference_problems(&value);
        let whole_refs = ref_problems.is_empty();
        match shapes(&value, whole_refs) {
            Ok(shapes)
                if whole_refs
                    && (shapes.iter().any(|shape| has_outputs(&shape.value))
                        || has_outputs(&value)) =>
            {
                schema.problems.push(own(
                    "has the key `outputs`: Linewright defines it from the stage's `can`"
                        .to_string(),
                ));
            }
            Ok(shapes) if whole_refs => {
                schema.checked = Some(Checked { value, shapes });
            }
            Ok(_) => {}
            Err(problems) => schema.problems.extend(problems.into_iter().map(own)),
        }
        schema.problems.extend(ref_problems.into_iter().map(own));
        schema
    }
}

impl Checked {
    /// Each outcome that it allows, in the order of its shapes, with the
    /// index in `oneOf` of its shape: `None` for the root.
    pub(super) fn shape_of_outcomes(&self) -> Vec<(&str, Option<usize>)> {
        self.shapes
            .iter()
            .flat_map(|shape| shape.outcomes.iter().map(|o| (o.as_str(), shape.index)))
            .collect()
    }

    /// The outcomes that it allows, in the order of its shapes.
    pub(super) fn outcomes(&self) -> Vec<&str> {
        self.shapes
            .iter()
            .flat_map(|shape| shape.outcomes.iter().map(String::as_str))
            .collect()
    }

    /// The schema of a stage that names it and whose agent `can` ask for
    /// outputs, with the key `outputs` that `can` allows added to each
    /// shape, the parts of the store's outputs schema that those reach
    /// under its `definitions`, and `type: object` at its root.
    pub(super) fn contract(&self, can: &Can) -> Value {
        let mut merged = self.value.clone();
        if let Some(outputs) = outputs::schema(can) {
            for shape in &self.shapes {
                let at = match shape.index {
                    None => &mut merged,
                    Some(index) => &mut merged["oneOf"][index],
                };
                let at = at.as_object_mut().expect("a shape is an object");
                // Draft-07 ignores the keys beside a `$ref`:
                // https://datatracker.ietf.org/doc/html/draft-handrews-json-schema-01#section-8.3
                if let Some(reference) = at.remove("$ref") {
                    at.entry("allOf")
                        .or_insert_with(|| json!([]))
                        .as_array_mut()
                        .expect("`allOf` is a list in a JSON Schema")
                        .push(json!({ "$ref": reference }));
                }
                at.entry("properties")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .expect("`properties` is a mapping in a JSON Schema")
                    .insert("outputs".to_string(), outputs.clone());
            }
        }
        composed(merged)
    }
}

/// Whether `shape` gives the key `outputs`.
fn has_outputs(shape: &Value) -> bool {
    shape
        .get("properties")
        .and_then(Value::as_object)
        .is_some_and(|properties| properties.contains_key("outputs"))
}

/// The shapes of `root`, a result schema, with their outcomes, where
/// `whole_refs` says whether each of its `$ref`s leads somewhere.
///
/// # Errors
///
/// Its problems: the first of those of its form, or else those of its
/// shapes, each once.
fn shapes(root: &Value, whole_refs: bool) -> Result<Vec<Shape>, Vec<String>> {
    let not_of_an_object = || Err(vec!["is not a JSON Schema of an object".to_string()]);
    let Some(top) = root.as_object() else {
        return not_of_an_object();
    };
    let object_root = top.get("type") == Some(&json!("object"));
    let mut problems = Vec::new();
    let given: Vec<(Option<usize>, Option<Value>)> = match top.get("oneOf") {
        None => {
            if !object_root {
                return not_of_an_object();
            }
            vec![(None, Some(root.clone()))]
        }
        Some(one_of) => {
            let entries = one_of.as_array().map(Vec::as_slice).unwrap_or_default();
            let mut followed = Vec::new();
            for (i, entry) in entries.iter().enumerate() {
                match follow(root, entry) {
                    Ok(shape) => followed.push((Some(i), Some(shape))),
                    Err(fault) => {
                        problems.extend(fault.problem(whole_refs));
                        followed.push((Some(i), None));
                    }
                }
            }
            let all_objects = followed.iter().all(|(_, shape)| {
                shape
                    .as_ref()
                    .is_none_or(|shape| shape.get("type") == Some(&json!("object")))
            });
            if !object_root && !all_objects {
                return not_of_an_object();
            }
            if !entries.iter().all(Value::is_object) {
                return Err(vec![
                    "has a `oneOf` that is not a list of shapes".to_string(),
                ]);
            }
            followed
        }
    };
    let root_required = requires_outcome(root);
    let mut shapes = Vec::new();
    for (index, shape) in given {
        let Some(shape) = shape else {
            continue;
        };
        if !root_required && !requires_outcome(&shape) {
            problems.push("has a shape that does not require `outcome`".to_string());
            continue;
        }
        let outcome = match shape.get("properties").and_then(|p| p.get("outcome")) {
            Some(outcome) => follow(root, outcome),
            None => match root.get("properties").and_then(|p| p.get("outcome")) {
                Some(outcome) => follow(root, outcome),
                None => Err(Unfollowed::Nowhere),
            },
        };
        let outcomes = match outcome {
            Ok(outcome) => outcomes_of(&outcome),
            Err(fault @ Unfollowed::Circle(_)) => {
                problems.extend(fault.problem(whole_refs));
                continue;
            }
            Err(Unfollowed::Nowhere) => None,
        };
        let Some(outcomes) = outcomes else {
            problems.push(
                "has a shape whose `outcome` is neither a `const` nor an `enum` of strings"
                    .to_string(),
            );
            continue;
        };
        shapes.push(Shape {
            index,
            value: shape,
            outcomes,
        });
    }
    let mut seen = BTreeSet::new();
    for outcome in shapes.iter().flat_map(|shape| &shape.outcomes) {
        if !seen.insert(outcome) {
            problems.push(format!("has the outcome `{outcome}` in two shapes"));
        }
    }
    let mut unique = Vec::new();
    for problem in problems {
        if !unique.contains(&problem) {
            unique.push(problem);
        }
    }
    if unique.is_empty() {
        Ok(shapes)
    } else {
        Err(unique)
    }
}

fn requires_outcome(schema: &Value) -> bool {
    schema
        .get("required")
        .and_then(Value::as_array)
        .is_some_and(|required| required.contains(&json!("outcome")))
}

/// The strings that `outcome`, the schema of the key `outcome`, allows as
/// a `const` or an `enum`, each once, `None` where it gives neither.
fn outcomes_of(outcome: &Value) -> Option<Vec<String>> {
    if let Some(Value::String(value)) = outcome.get("const") {
        return Some(vec![value.clone()]);
    }
    let mut outcomes = Vec::new();
    for value in outcome.get("enum")?.as_array()? {
        let value = value.as_str()?.to_string();
        if !outcomes.contains(&value) {
            outcomes.push(value);
        }
    }
    (!outcomes.is_empty()).then_some(outcomes)
}

/// Why a schema's `$ref`s could not be followed.
enum Unfollowed {
    /// A `$ref` leads to no schema, which [`reference_problems`] tells.
    Nowhere,
    /// The `$ref` leads back to itself through others.
    Circle(String),
}

impl Unfollowed {
    /// Its problem, where [`reference_problems`] does not give it already:
    /// where `whole_refs` says that it found no problem.
    fn problem(&self, whole_refs: bool) -> Option<String> {
        match self {
            Unfollowed::Circle(reference) => Some(format!(
                "is not a JSON Schema: the `$ref` `{reference}` leads back to itself"
            )),
            Unfollowed::Nowhere if whole_refs => {
                Some("is not a JSON Schema: a `$ref` of a shape leads to no schema".to_string())
            }
            Unfollowed::Nowhere => None,
        }
    }
}

/// `value`, a schema in `root`, with its `$ref`s followed within `root`.
fn follow(root: &Value, value: &Value) -> Result<Value, Unfollowed> {
    let mut value = value.clone();
    let mut seen = BTreeSet::new();
    while let Some(reference) = value.get("$ref").and_then(Value::as_str) {
        let reference = reference.to_string();
        let fragment = reference.strip_prefix('#').ok_or(Unfollowed::Nowhere)?;
        if !seen.insert(fragment.to_string()) {
            return Err(Unfollowed::Circle(reference));
        }
        value = part(root, fragment).ok_or(Unfollowed::Nowhere)?.clone();
    }
    Ok(value)
}

/// The part of `document` that `fragment`, a URI's fragment, points to as
/// a JSON Pointer, percent-encoded or not; `None` where it points to no
/// part, or is no JSON Pointer once strictly decoded.
fn part<'v>(document: &'v Value, fragment: &str) -> Option<&'v Value> {
    let mut at = document;
    for token in tokens(fragment)? {
        at = match at {
            Value::Object(map) => map.get(&token)?,
            Value::Array(entries) => entries.get(index(&token)?)?,
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => return None,
        };
    }
    Some(at)
}

/// The reference tokens of the JSON Pointer that `fragment`, a URI's
/// fragment, is, each decoded, `None` where it is none once strictly
/// decoded.
fn tokens(fragment: &str) -> Option<Vec<String>> {
    let pointer = strictly_decoded(fragment)?;
    if pointer.is_empty() {
        return Some(Vec::new());
    }
    pointer
        .strip_prefix('/')?
        .split('/')
        .map(unescaped)
        .collect()
}

/// `text` with each `%XX` decoded, `None` where a `%` is not followed by two
/// hex digits or the bytes are not UTF-8: unlike `percent_decode_str`,
/// which keeps such a `%` as it is.
fn strictly_decoded(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

/// A JSON Pointer's reference token, `token`, with `~1` and `~0` undone,
/// `None` where a `~` is followed by neither.
fn unescaped(token: &str) -> Option<String> {
    let mut text = String::with_capacity(token.len());
    let mut chars = token.chars();
    while let Some(c) = chars.next() {
        if c == '~' {
            match chars.next()? {
                '0' => text.push('~'),
                '1' => text.push('/'),
                _ => return None,
            }
        } else {
            text.push(c);
        }
    }
    Some(text)
}

/// The array index that `token` is, `None` where it is none: `0`, or
/// digits that do not start with `0`.
fn index(token: &str) -> Option<usize> {
    let digits = !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit());
    if !digits || (token.len() > 1 && token.starts_with('0')) {
        return None;
    }
    token.parse().ok()
}

/// The problem of each `$ref` of `root` that points outside its file or to
/// no part of it, in the order found. A part is one of `root` without its
/// `$id`s and `$schema`s, as the contract has it.
fn reference_problems(root: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    let mut held = root.clone();
    each_schema(&mut held, &mut without_ids);
    let mut walked = root.clone();
    each_schema(&mut walked, &mut |schema| {
        let Some(Value::String(reference)) = schema.get("$ref") else {
            return;
        };
        let problem = match reference.strip_prefix('#') {
            None => format!("has the `$ref` `{reference}`, which points outside the schema's file"),
            Some(fragment) if part(&held, fragment).is_none() => {
                format!("has the `$ref` `{reference}`, which points to no part of the schema")
            }
            Some(_) => return,
        };
        if !problems.contains(&problem) {
            problems.push(problem);
        }
    });
    problems
}

/// Calls `f` on each schema in `value`, `value` itself included, but for
/// the values that keywords such as `const` and `enum` hold.
fn each_schema(value: &mut Value, f: &mut impl FnMut(&mut Map<String, Value>)) {
    match value {
        Value::Object(map) => {
            f(map);
            for (keyword, entry) in map.iter_mut() {
                match (keyword.as_str(), entry) {
                    ("const" | "enum" | "default" | "examples", _) => {}
                    (
                        "properties" | "patternProperties" | "definitions" | "dependencies",
                        Value::Object(named),
                    ) => {
                        for schema in named.values_mut() {
                            each_schema(schema, f);
                        }
                    }
                    (_, entry) => each_schema(entry, f),
                }
            }
        }
        Value::Array(entries) => {
            for entry in entries {
                each_schema(entry, f);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// `root`, a result schema with `outputs` added, with each part of the
/// store's outputs schema that its `$ref`s reach, through each other, under
/// its `definitions`, each `$ref` to one pointing there, without `$id`s
/// and `$schema`s, and with `type: object` at its root.
///
/// # Panics
///
/// Where a `$ref` of the store's outputs schema points to no definition of
/// it, as none does.
fn composed(mut root: Value) -> Value {
    let mut parts = Parts {
        taken: root
            .get("definitions")
            .and_then(Value::as_object)
            .map(|definitions| definitions.keys().cloned().collect())
            .unwrap_or_default(),
        keys: BTreeMap::new(),
        queue: Vec::new(),
    };
    parts.localize(&mut root, &format!("{OUTPUTS}#"));
    let store = &schemas::schema(OUTPUTS)["definitions"];
    let mut embedded = Map::new();
    while let Some(name) = parts.queue.pop() {
        let mut value = store
            .get(&name)
            .unwrap_or_else(|| panic!("the store's outputs schema defines {name}"))
            .clone();
        parts.localize(&mut value, "#");
        embedded.insert(parts.keys[&name].clone(), value);
    }
    let top = root
        .as_object_mut()
        .expect("a schema of an object is an object");
    top.entry("type").or_insert_with(|| json!("object"));
    if !embedded.is_empty() {
        top.entry("definitions")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .expect("`definitions` is a mapping in a JSON Schema")
            .extend(embedded);
    }
    root
}

/// `schema` without the `$id` and `$schema` that would change what its
/// `$ref`s resolve against.
fn without_ids(schema: &mut Map<String, Value>) {
    for keyword in ["$id", "$schema"] {
        if schema.get(keyword).is_some_and(Value::is_string) {
            schema.remove(keyword);
        }
    }
}

/// The parts of the store's outputs schema that a composed schema holds.
struct Parts {
    /// The keys of the composed schema's `definitions` so far.
    taken: BTreeSet<String>,
    /// The key of each part reached, by its name in the store's schema.
    keys: BTreeMap<String, String>,
    /// The parts reached that are yet to be added, by name.
    queue: Vec<String>,
}

impl Parts {
    /// `value` without `$id`s and `$schema`s, and with each `$ref` that
    /// starts with `prefix`, into the store's outputs schema, pointing to
    /// the composed schema's copy.
    fn localize(&mut self, value: &mut Value, prefix: &str) {
        each_schema(value, &mut |schema| {
            without_ids(schema);
            if let Some(Value::String(reference)) = schema.get_mut("$ref")
                && let Some(fragment) = reference.strip_prefix(prefix)
            {
                *reference = self.reference(fragment);
            }
        });
    }

    /// The `$ref` in the composed schema to what `fragment` points to in the
    /// store's outputs schema: a definition, or a part of one.
    ///
    /// # Panics
    ///
    /// Where `fragment` points outside the store's `definitions`.
    fn reference(&mut self, fragment: &str) -> String {
        let tokens = tokens(fragment).unwrap_or_default();
        let [definitions, name, rest @ ..] = tokens.as_slice() else {
            panic!("`{fragment}` points into the store's definitions");
        };
        assert_eq!(
            definitions, "definitions",
            "`{fragment}` points into the store's definitions"
        );
        let key = self.key(name.clone());
        let mut reference = "#/definitions".to_string();
        for token in std::iter::once(&key).chain(rest) {
            let escaped = token.replace('~', "~0").replace('/', "~1");
            reference.push('/');
            reference.extend(utf8_percent_encode(&escaped, FRAGMENT));
        }
        reference
    }

    /// The key of the part `name`, the first of `linewright:NAME`,
    /// `linewright:NAME-2`, … that is not taken, where it has none yet.
    fn key(&mut self, name: String) -> String {
        if let Some(key) = self.keys.get(&name) {
            return key.clone();
        }
        let mut key = format!("linewright:{name}");
        let mut n = 1;
        while self.taken.contains(&key) {
            n += 1;
            key = format!("linewright:{name}-{n}");
        }
        self.taken.insert(key.clone());
        self.keys.insert(name.clone(), key.clone());
        self.queue.push(name);
        key
    }
}
