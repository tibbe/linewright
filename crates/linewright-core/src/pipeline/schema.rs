//! A stage's result schema among the pipeline's files: its shapes and their
//! outcomes, and the contract of a stage that names it, with the `outputs`
//! that the stage's `can` allows.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fmt;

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

/// The problems of a result schema, at least one, in the order found.
pub(super) struct Problems(Vec<Problem>);

impl Problems {
    /// `texts`, each a problem of the file at `path`, `None` where there is
    /// none.
    fn in_file(path: &str, texts: Vec<String>) -> Option<Problems> {
        (!texts.is_empty()).then(|| {
            Problems(
                texts
                    .into_iter()
                    .map(|text| Problem {
                        file: path.to_string(),
                        text,
                    })
                    .collect(),
            )
        })
    }

    /// The problem `text` alone, of the file at `path`.
    fn one(path: &str, text: String) -> Problems {
        Problems(vec![Problem {
            file: path.to_string(),
            text,
        }])
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Problem> {
        self.0.iter()
    }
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

/// The problem of a result schema that gives the key `outputs`.
const GIVES_OUTPUTS: &str = "has the key `outputs`: Linewright defines it from the stage's `can`";

/// The file at `path` among `read`, a stage's result schema, checked: its
/// `$ref`s' problems with the first of its form's or else its shapes', or,
/// where it has none of those, the problem of giving `outputs`.
///
/// # Errors
///
/// Its problems: the one that makes it no JSON Schema alone, or else those
/// above, in that order.
pub(super) fn read(path: &str, read: &FilesRead) -> Result<Checked, Problems> {
    let document = Document::read(read.get(path).unwrap_or_default())
        .map_err(|problem| Problems::one(path, problem.to_string()))?;
    let bad_refs = reference_problems(&document);
    let mut texts: Vec<String> = bad_refs.iter().map(ToString::to_string).collect();
    let shapes = match form(&document) {
        Err(problem) => {
            texts.push(problem.to_string());
            Vec::new()
        }
        Ok(given) => shapes(&document, given).unwrap_or_else(|problems| {
            texts.extend(problems.iter().map(ToString::to_string));
            Vec::new()
        }),
    };
    if texts.is_empty() && gives_outputs(&document, &shapes) {
        texts.push(GIVES_OUTPUTS.to_string());
    }
    match Problems::in_file(path, texts) {
        Some(problems) => Err(problems),
        None => Ok(Checked {
            value: document.into_value(),
            shapes,
        }),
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

/// A file that is JSON and a JSON Schema.
struct Document {
    value: Value,
}

/// Why a file is no JSON Schema at all.
#[derive(Debug)]
enum NotASchema {
    /// It is not JSON, for the reason given.
    NotJson(String),
    /// It is JSON but no JSON Schema, for the reason given.
    NotSchema(String),
    /// The `$ref` given leads back to itself.
    RefLoop(String),
    /// A `$ref` that only a chain of `$ref`s reaches leads to no schema.
    RefLeadsNowhere,
}

impl fmt::Display for NotASchema {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotASchema::NotJson(error) => write!(f, "is not JSON: {error}"),
            NotASchema::NotSchema(error) => write!(f, "is not a JSON Schema: {error}"),
            NotASchema::RefLoop(reference) => write!(
                f,
                "is not a JSON Schema: the `$ref` `{reference}` leads back to itself"
            ),
            NotASchema::RefLeadsNowhere => {
                f.write_str("is not a JSON Schema: a `$ref` leads to no schema")
            }
        }
    }
}

impl Document {
    /// `bytes`, where they are JSON, a draft-07 JSON Schema, and each
    /// chain of its `$ref`s ends.
    ///
    /// # Errors
    ///
    /// The first of those that they are not: for the chains, the first
    /// `$ref` loop found, or a link that only a chain reaches and that
    /// leads to no schema.
    fn read(bytes: &[u8]) -> Result<Document, NotASchema> {
        let value = serde_json::from_slice::<Value>(bytes)
            .map_err(|error| NotASchema::NotJson(error.to_string()))?;
        jsonschema::draft7::meta::validator()
            .validate(&value)
            .map_err(|error| NotASchema::NotSchema(error.to_string()))?;
        follow_every_chain(&value)?;
        Ok(Document { value })
    }

    fn value(&self) -> &Value {
        &self.value
    }

    fn into_value(self) -> Value {
        self.value
    }

    /// `value` with its `$ref`s followed within the document, `None` where
    /// one on the way points outside the file or to no part of it. It ends
    /// where `value` is a schema that a walk of the document reaches, or
    /// one within a schema that a `$ref` leads to.
    fn follow(&self, value: &Value) -> Option<Value> {
        let mut value = value;
        while let Some(reference) = value.get("$ref").and_then(Value::as_str) {
            value = part(&self.value, reference.strip_prefix('#')?)?;
        }
        Some(value.clone())
    }
}

/// Follows each `$ref` of `root`, a JSON Schema, from link to link: each
/// that a walk of it reaches, and each in a schema that one leads to.
///
/// # Errors
///
/// The first `$ref` loop found, or a `$ref` that leads to no schema and
/// that a walk of `root` does not reach.
fn follow_every_chain(root: &Value) -> Result<(), NotASchema> {
    let references = references_in(root);
    let walked_refs: BTreeSet<String> = references.iter().cloned().collect();
    let mut queue: VecDeque<String> = references.into();
    let mut ending = BTreeSet::new();
    let mut walked_targets = HashSet::new();
    while let Some(start) = queue.pop_front() {
        let mut chain = Chain::default();
        let mut link = start;
        while !ending.contains(&link) {
            chain.add(link.clone())?;
            let Some(target) = link
                .strip_prefix('#')
                .and_then(|fragment| part(root, fragment))
            else {
                if walked_refs.contains(&link) {
                    break;
                }
                return Err(NotASchema::RefLeadsNowhere);
            };
            if target.is_object() && walked_targets.insert(std::ptr::from_ref(target)) {
                queue.extend(
                    references_in(target)
                        .into_iter()
                        .filter(|reference| !ending.contains(reference)),
                );
            }
            match target.get("$ref").and_then(Value::as_str) {
                Some(next) => link = next.to_string(),
                None => break,
            }
        }
        ending.extend(chain.links);
    }
    Ok(())
}

/// The links of a chain of `$ref`s so far, in order.
#[derive(Default)]
struct Chain {
    links: Vec<String>,
    positions: BTreeMap<String, usize>,
}

impl Chain {
    /// The chain with `link` after its last.
    ///
    /// # Errors
    ///
    /// Where the chain already holds `link`: the loop, named by its least
    /// `$ref`, so that its name does not hang on where the chain started.
    fn add(&mut self, link: String) -> Result<(), NotASchema> {
        if let Some(&at) = self.positions.get(&link) {
            let least = self.links[at..]
                .iter()
                .fold(&link, |least, other| least.min(other));
            return Err(NotASchema::RefLoop(least.clone()));
        }
        self.positions.insert(link.clone(), self.links.len());
        self.links.push(link);
        Ok(())
    }
}

/// The `$ref` of each schema in `value`, `value` itself included, in the
/// order found.
fn references_in(value: &Value) -> Vec<String> {
    let mut references = Vec::new();
    let mut walked = value.clone();
    each_schema(&mut walked, &mut |schema| {
        if let Some(Value::String(reference)) = schema.get("$ref") {
            references.push(reference.clone());
        }
    });
    references
}

/// A `$ref` of a result schema that points to no part of it.
#[derive(Debug, PartialEq, Eq)]
struct BadRef {
    reference: String,
    points: Points,
}

/// Where a [`BadRef`] points.
#[derive(Debug, PartialEq, Eq)]
enum Points {
    /// Outside the schema's file: it does not start with `#`.
    Outside,
    /// Within the file, to no part of it.
    Nowhere,
}

impl fmt::Display for BadRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reference = &self.reference;
        match self.points {
            Points::Outside => write!(
                f,
                "has the `$ref` `{reference}`, which points outside the schema's file"
            ),
            Points::Nowhere => write!(
                f,
                "has the `$ref` `{reference}`, which points to no part of the schema"
            ),
        }
    }
}

/// Each `$ref` of `document` that points outside its file or to no part of
/// it, each reference once, in the order found. A part is one of the
/// document without its `$id`s and `$schema`s, as the contract has it.
fn reference_problems(document: &Document) -> Vec<BadRef> {
    let mut bad = Vec::new();
    let mut held = document.value().clone();
    each_schema(&mut held, &mut without_ids);
    for reference in references_in(document.value()) {
        let points = match reference.strip_prefix('#') {
            None => Points::Outside,
            Some(fragment) if part(&held, fragment).is_none() => Points::Nowhere,
            Some(_) => continue,
        };
        let found = BadRef { reference, points };
        if !bad.contains(&found) {
            bad.push(found);
        }
    }
    bad
}

/// The first problem of a result schema's form.
#[derive(Debug)]
enum FormProblem {
    /// Neither its root nor each of its shapes is of an object.
    NotOfAnObject,
    /// Its `oneOf` holds an entry that is no object.
    OneOfNotShapes,
}

impl fmt::Display for FormProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FormProblem::NotOfAnObject => "is not a JSON Schema of an object",
            FormProblem::OneOfNotShapes => "has a `oneOf` that is not a list of shapes",
        })
    }
}

/// A shape of a result schema as its form gives it.
struct Given {
    /// Its index in `oneOf`, `None` for the root.
    index: Option<usize>,
    /// The shape with its `$ref`s followed, `None` where a bad `$ref` stops
    /// them.
    shape: Option<Value>,
}

/// The shapes of `document`, a result schema: its root, or each entry of its
/// `oneOf`.
///
/// # Errors
///
/// The first problem of its form.
fn form(document: &Document) -> Result<Vec<Given>, FormProblem> {
    let root = document.value();
    let top = root.as_object().ok_or(FormProblem::NotOfAnObject)?;
    let object_root = is_of_an_object(root);
    let Some(one_of) = top.get("oneOf") else {
        if !object_root {
            return Err(FormProblem::NotOfAnObject);
        }
        return Ok(vec![Given {
            index: None,
            shape: Some(root.clone()),
        }]);
    };
    let entries = one_of.as_array().map(Vec::as_slice).unwrap_or_default();
    let given: Vec<Given> = entries
        .iter()
        .enumerate()
        .map(|(i, entry)| Given {
            index: Some(i),
            shape: document.follow(entry),
        })
        .collect();
    let all_objects = given
        .iter()
        .all(|given| given.shape.as_ref().is_none_or(is_of_an_object));
    if !object_root && !all_objects {
        return Err(FormProblem::NotOfAnObject);
    }
    if !entries.iter().all(Value::is_object) {
        return Err(FormProblem::OneOfNotShapes);
    }
    Ok(given)
}

/// A problem of a result schema's shapes or their outcomes.
#[derive(Debug, PartialEq, Eq)]
enum ShapeProblem {
    /// A shape does not require `outcome`.
    NoRequiredOutcome,
    /// A shape's `outcome` is neither a `const` nor an `enum` of strings.
    OutcomeNotStrings,
    /// The outcome given is in two shapes.
    OutcomeInTwoShapes(String),
}

impl fmt::Display for ShapeProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShapeProblem::NoRequiredOutcome => {
                f.write_str("has a shape that does not require `outcome`")
            }
            ShapeProblem::OutcomeNotStrings => f.write_str(
                "has a shape whose `outcome` is neither a `const` nor an `enum` of strings",
            ),
            ShapeProblem::OutcomeInTwoShapes(outcome) => {
                write!(f, "has the outcome `{outcome}` in two shapes")
            }
        }
    }
}

/// The problems of a result schema's shapes, each once, in the order found.
#[derive(Default)]
struct ShapeProblems(Vec<ShapeProblem>);

impl ShapeProblems {
    fn add(&mut self, problem: ShapeProblem) {
        if !self.0.contains(&problem) {
            self.0.push(problem);
        }
    }

    /// `shapes`, where there is no problem.
    ///
    /// # Errors
    ///
    /// The problems, where there is one.
    fn or(self, shapes: Vec<Shape>) -> Result<Vec<Shape>, Vec<ShapeProblem>> {
        if self.0.is_empty() {
            Ok(shapes)
        } else {
            Err(self.0)
        }
    }
}

/// `given`, the shapes of `document` as its form gives them, with their
/// outcomes.
///
/// # Errors
///
/// Its problems, at least one, each once, in the order found.
fn shapes(document: &Document, given: Vec<Given>) -> Result<Vec<Shape>, Vec<ShapeProblem>> {
    let root = document.value();
    let mut problems = ShapeProblems::default();
    let root_required = requires_outcome(root);
    let root_outcome = root.get("properties").and_then(|p| p.get("outcome"));
    let mut shapes = Vec::new();
    for Given { index, shape } in given {
        let Some(shape) = shape else {
            continue;
        };
        if !root_required && !requires_outcome(&shape) {
            problems.add(ShapeProblem::NoRequiredOutcome);
            continue;
        }
        let outcomes = shape
            .get("properties")
            .and_then(|p| p.get("outcome"))
            .or(root_outcome)
            .and_then(|outcome| document.follow(outcome))
            .and_then(|outcome| outcomes_of(&outcome));
        let Some(outcomes) = outcomes else {
            problems.add(ShapeProblem::OutcomeNotStrings);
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
            problems.add(ShapeProblem::OutcomeInTwoShapes(outcome.clone()));
        }
    }
    problems.or(shapes)
}

/// Whether `document`, whose shapes are `shapes`, gives the key `outputs`
/// at its root or in a shape.
fn gives_outputs(document: &Document, shapes: &[Shape]) -> bool {
    has_outputs(document.value()) || shapes.iter().any(|shape| has_outputs(&shape.value))
}

/// Whether `shape` gives the key `outputs`.
fn has_outputs(shape: &Value) -> bool {
    shape
        .get("properties")
        .and_then(Value::as_object)
        .is_some_and(|properties| properties.contains_key("outputs"))
}

/// Whether `schema` gives `type: object`.
fn is_of_an_object(schema: &Value) -> bool {
    schema.get("type") == Some(&json!("object"))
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
