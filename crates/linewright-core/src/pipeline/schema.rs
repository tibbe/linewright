//! A stage's result schema among the pipeline's files: its shapes and their
//! outcomes, the files that it refers to, and the contract of a stage that
//! names it, with the definition of each key that the stage's actions read.

use std::collections::{BTreeMap, BTreeSet};

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use serde_json::{Map, Value, json};

use super::files::{FilesRead, under};
use super::{Operation, Problem, ResultKey};
use crate::prompts::listed;
use crate::store::schemas::{self, SCHEMAS};

/// A document that a schema's `$ref` can reach.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Doc {
    /// A file under `.linewright/`, by its path under it.
    File(String),
    /// One of the store's schemas, by its `$id`.
    Store(&'static str),
}

impl Doc {
    /// Its name in a problem: its path under `.linewright/`, or its `$id`.
    fn name(&self) -> &str {
        match self {
            Doc::File(path) => path,
            Doc::Store(id) => id,
        }
    }

    /// A `$ref` to its copy among the bundled schema's `definitions`.
    fn bundled_reference(&self) -> String {
        let key = format!("bundled:{}", self.name())
            .replace('~', "~0")
            .replace('/', "~1");
        format!("#/definitions/{}", utf8_percent_encode(&key, FRAGMENT))
    }
}

/// What a URI's fragment cannot hold as it is.
const FRAGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'<')
    .add(b'>')
    .add(b'`')
    .add(b'#')
    .add(b'%');

/// A result schema as read from the files: its problems and those of the
/// files that it refers to, or else the schema checked.
pub(super) struct Schema {
    pub(super) problems: Vec<Problem>,
    /// The files under `.linewright/` that it refers to, through others too.
    pub(super) refers_to: BTreeSet<String>,
    /// The schema, where it has no problem.
    pub(super) checked: Option<Checked>,
}

/// A result schema without problems.
pub(super) struct Checked {
    path: String,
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
            refers_to: BTreeSet::new(),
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
        let refs = references(path, &value, read);
        schema.refers_to = refs.files;
        if let Err(error) = jsonschema::draft7::meta::validator().validate(&value) {
            schema
                .problems
                .push(own(format!("is not a JSON Schema: {error}")));
            return schema;
        }
        let whole_refs = refs.problems.is_empty();
        match shapes(path, &value, read, whole_refs) {
            Ok(shapes) if whole_refs => {
                schema.checked = Some(Checked {
                    path: path.to_string(),
                    value,
                    shapes,
                });
            }
            Ok(_) => {}
            Err(problems) => schema.problems.extend(problems.into_iter().map(own)),
        }
        schema.problems.extend(refs.problems);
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

    /// The problems of a stage that names it, where `reads` gives the
    /// operations of each of the stage's outcomes: each key that an action
    /// reads that a shape gives with a keyword of the key's definition.
    pub(super) fn redefined_keys(&self, reads: &BTreeMap<String, Vec<Operation>>) -> Vec<Problem> {
        let mut problems = Vec::new();
        for shape in &self.shapes {
            for (key, outcomes) in keys_read(shape, reads) {
                let Some(given) = shape
                    .value
                    .get("properties")
                    .and_then(|properties| properties.get(key.name()))
                    .and_then(Value::as_object)
                else {
                    continue;
                };
                let definition = key
                    .definition()
                    .as_object()
                    .expect("a definition is an object");
                let keywords: Vec<&str> = given
                    .keys()
                    .filter(|keyword| {
                        *keyword != "description" && definition.contains_key(keyword.as_str())
                    })
                    .map(String::as_str)
                    .collect();
                if keywords.is_empty() {
                    continue;
                }
                problems.push(Problem {
                    file: self.path.clone(),
                    text: format!(
                        "gives the key `{key}`, which an action of the outcome {} reads, its {}: \
                         Linewright defines them, and a stage's schema does not repeat that \
                         definition",
                        listed(&outcomes),
                        listed(&keywords)
                    ),
                });
            }
        }
        problems
    }

    /// The schema of a stage that names it, where `reads` gives the
    /// operations of each outcome, with a `$ref` to the definition of each
    /// key that an action of a shape's outcomes reads added to that shape's
    /// key, beside what the shape gives it, bundled so that each `$ref` is
    /// local and with `type: object` at its root.
    pub(super) fn contract(
        &self,
        reads: &BTreeMap<String, Vec<Operation>>,
        read: &FilesRead,
    ) -> Value {
        let mut merged = self.value.clone();
        for shape in &self.shapes {
            let keys: Vec<ResultKey> = keys_read(shape, reads).into_keys().collect();
            if keys.is_empty() {
                continue;
            }
            let at = match shape.index {
                None => &mut merged,
                Some(index) => &mut merged["oneOf"][index],
            };
            if at.get("$ref").is_some() {
                let properties: Map<String, Value> = keys
                    .iter()
                    .map(|key| (key.name().to_string(), json!({ "$ref": key.reference() })))
                    .collect();
                *at = json!({ "allOf": [at.take(), { "properties": properties }] });
                continue;
            }
            let properties = at
                .as_object_mut()
                .expect("a shape is an object")
                .entry("properties")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .expect("`properties` is a mapping in a JSON Schema");
            for key in keys {
                let definition = json!({ "$ref": key.reference() });
                match properties.get_mut(key.name()) {
                    None => {
                        properties.insert(key.name().to_string(), definition);
                    }
                    Some(Value::Object(given)) if !given.contains_key("$ref") => {
                        let all = given.entry("allOf").or_insert_with(|| json!([]));
                        all.as_array_mut()
                            .expect("`allOf` is a list in a JSON Schema")
                            .push(definition);
                    }
                    Some(given) => *given = json!({ "allOf": [given.take(), definition] }),
                }
            }
        }
        bundle(merged, &self.path, read)
    }
}

/// Each key that an action of `shape`'s outcomes reads, with those outcomes.
fn keys_read<'a>(
    shape: &'a Shape,
    reads: &BTreeMap<String, Vec<Operation>>,
) -> BTreeMap<ResultKey, Vec<&'a str>> {
    let mut keys: BTreeMap<ResultKey, Vec<&str>> = BTreeMap::new();
    for outcome in &shape.outcomes {
        for operation in reads.get(outcome).map(Vec::as_slice).unwrap_or_default() {
            if let Some(key) = operation.reads() {
                let outcomes = keys.entry(key).or_default();
                if !outcomes.contains(&outcome.as_str()) {
                    outcomes.push(outcome);
                }
            }
        }
    }
    keys
}

/// The shapes of `root`, the schema at `path`, with their outcomes, where
/// `whole_refs` says whether each of its `$ref`s leads somewhere.
///
/// # Errors
///
/// Its problems: the first of those of its form, or else those of its
/// shapes, each once.
fn shapes(
    path: &str,
    root: &Value,
    read: &FilesRead,
    whole_refs: bool,
) -> Result<Vec<Shape>, Vec<String>> {
    let not_of_an_object = || Err(vec!["is not a JSON Schema of an object".to_string()]);
    let Some(top) = root.as_object() else {
        return not_of_an_object();
    };
    let object_root = top.get("type") == Some(&json!("object"));
    let at = Place {
        doc: Doc::File(path.to_string()),
        document: root.clone(),
    };
    let mut problems = Vec::new();
    let given: Vec<(Option<usize>, Option<Followed>)> = match top.get("oneOf") {
        None => {
            if !object_root {
                return not_of_an_object();
            }
            vec![(None, Some((at.clone(), root.clone())))]
        }
        Some(one_of) => {
            let entries = one_of.as_array().map(Vec::as_slice).unwrap_or_default();
            let mut followed = Vec::new();
            for (i, entry) in entries.iter().enumerate() {
                match follow(&at, entry, read) {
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
                    .is_none_or(|(_, shape)| shape.get("type") == Some(&json!("object")))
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
        let Some((place, shape)) = shape else {
            continue;
        };
        if !root_required && !requires_outcome(&shape) {
            problems.push("has a shape that does not require `outcome`".to_string());
            continue;
        }
        let outcome = match shape.get("properties").and_then(|p| p.get("outcome")) {
            Some(outcome) => follow(&place, outcome, read),
            None => match root.get("properties").and_then(|p| p.get("outcome")) {
                Some(outcome) => follow(&at, outcome, read),
                None => Err(Unfollowed::Nowhere),
            },
        };
        let outcomes = match outcome {
            Ok((_, outcome)) => outcomes_of(&outcome),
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

/// A schema with its `$ref`s followed, and the place where it is.
type Followed = (Place, Value);

/// A document and its contents, where a schema in it is.
#[derive(Clone)]
struct Place {
    doc: Doc,
    document: Value,
}

/// Why a schema's `$ref`s could not be followed.
enum Unfollowed {
    /// A `$ref` leads to no schema, which [`references`] tells.
    Nowhere,
    /// The `$ref` leads back to itself through others.
    Circle(String),
}

impl Unfollowed {
    /// Its problem, where [`references`] does not give it already: where
    /// `whole_refs` says that it found no problem.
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

/// `value`, a schema at `at`, with its `$ref`s followed, and the place of
/// the schema it leads to.
fn follow(at: &Place, value: &Value, read: &FilesRead) -> Result<Followed, Unfollowed> {
    let mut place = at.clone();
    let mut value = value.clone();
    let mut seen = BTreeSet::new();
    while let Some(reference) = value.get("$ref").and_then(Value::as_str) {
        let reference = reference.to_string();
        let (doc, fragment) = target(&place.doc, &reference).map_err(|()| Unfollowed::Nowhere)?;
        if !seen.insert((doc.clone(), fragment.to_string())) {
            return Err(Unfollowed::Circle(reference));
        }
        if doc != place.doc {
            place = Place {
                document: load(&doc, read).ok_or(Unfollowed::Nowhere)?,
                doc,
            };
        }
        value = held(&place.document, fragment)
            .ok_or(Unfollowed::Nowhere)?
            .clone();
    }
    Ok((place, value))
}

/// What `document` holds at `fragment`, a URI's fragment that is a JSON
/// Pointer, percent-encoded or not.
fn held<'v>(document: &'v Value, fragment: &str) -> Option<&'v Value> {
    let pointer = percent_decode_str(fragment).decode_utf8().ok()?;
    if pointer.is_empty() {
        return Some(document);
    }
    document.pointer(&pointer)
}

/// The document `doc` as JSON, `None` where it is no file or not JSON.
fn load(doc: &Doc, read: &FilesRead) -> Option<Value> {
    match doc {
        Doc::Store(id) => Some(schemas::schema(id).clone()),
        Doc::File(path) => serde_json::from_slice(read.get(path)?).ok(),
    }
}

/// The document that `reference`, in the document `at`, names, and the
/// fragment of `reference`, as written.
///
/// # Errors
///
/// Where it names a place outside `.linewright/` or the store's schemas.
fn target<'r>(at: &Doc, reference: &'r str) -> Result<(Doc, &'r str), ()> {
    let (uri, fragment) = reference.split_once('#').unwrap_or((reference, ""));
    if uri.is_empty() {
        return Ok((at.clone(), fragment));
    }
    if uri.starts_with("linewright:") {
        return SCHEMAS
            .iter()
            .find(|(id, _)| *id == uri)
            .map(|(id, _)| (Doc::Store(id), fragment))
            .ok_or(());
    }
    if uri.contains(':') || uri.starts_with('/') {
        return Err(());
    }
    let Doc::File(from) = at else {
        return Err(());
    };
    let path = percent_decode_str(uri).decode_utf8().map_err(|_| ())?;
    under(from, &path)
        .map(|path| (Doc::File(path), fragment))
        .ok_or(())
}

/// The `$ref`s of a schema, through each file that it refers to.
struct References {
    files: BTreeSet<String>,
    problems: Vec<Problem>,
}

/// The `$ref`s of `root`, the schema at `path`, and of each file under
/// `.linewright/` that it refers to, with the problem of each that leads
/// nowhere, in the file that holds it, and the problem of each file that it
/// refers to that is no JSON Schema.
fn references(path: &str, root: &Value, read: &FilesRead) -> References {
    let mut found = References {
        files: BTreeSet::new(),
        problems: Vec::new(),
    };
    let mut queue = vec![(path.to_string(), root.clone())];
    let mut walked = BTreeSet::from([path.to_string()]);
    while let Some((file, mut value)) = queue.pop() {
        let at = Doc::File(file.clone());
        let mut refs = Vec::new();
        each_schema(&mut value, &mut |schema| {
            if let Some(Value::String(reference)) = schema.get("$ref") {
                refs.push(reference.clone());
            }
        });
        for reference in refs {
            let problem = |text: String| Problem {
                file: file.clone(),
                text,
            };
            let Ok((doc, fragment)) = target(&at, &reference) else {
                found.problems.push(problem(format!(
                    "refers to `{reference}`, outside `.linewright/`"
                )));
                continue;
            };
            if let Doc::File(to) = &doc
                && to != path
            {
                if read.get(to).is_none() {
                    found.problems.push(problem(format!(
                        "refers to `{reference}`, and `{to}` is not a file under `.linewright/`"
                    )));
                    continue;
                }
                found.files.insert(to.clone());
            }
            let document = if doc == at {
                Some(value.clone())
            } else {
                load(&doc, read)
            };
            let Some(document) = document else {
                found.problems.push(problem(format!(
                    "refers to `{reference}`, and `{}` is not JSON",
                    doc.name()
                )));
                continue;
            };
            if held(&document, fragment).is_none() {
                found.problems.push(problem(format!(
                    "refers to `{reference}`, which `{}` does not hold",
                    doc.name()
                )));
            }
            if let Doc::File(to) = doc
                && walked.insert(to.clone())
            {
                if let Err(error) = jsonschema::draft7::meta::validator().validate(&document) {
                    found.problems.push(Problem {
                        file: to.clone(),
                        text: format!("is not a JSON Schema: {error}"),
                    });
                }
                queue.push((to, document));
            }
        }
    }
    found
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

/// `root`, the schema at `path`, with every document that it refers to
/// under its `definitions`, each `$ref` local, and `type: object` at its
/// root.
///
/// # Panics
///
/// Where a `$ref` leads outside `.linewright/` or to a file that is no
/// JSON, as no `$ref` of a checked schema does.
fn bundle(mut root: Value, path: &str, read: &FilesRead) -> Value {
    let root_doc = Doc::File(path.to_string());
    let mut queue = Vec::new();
    localized(&mut root, &root_doc, &root_doc, &mut queue);
    let mut embedded: BTreeMap<Doc, Value> = BTreeMap::new();
    while let Some(doc) = queue.pop() {
        if embedded.contains_key(&doc) {
            continue;
        }
        let mut value = load(&doc, read).expect("a checked schema refers to JSON");
        localized(&mut value, &doc, &root_doc, &mut queue);
        embedded.insert(doc, value);
    }
    let top = root
        .as_object_mut()
        .expect("a schema of an object is an object");
    top.entry("type").or_insert_with(|| json!("object"));
    if !embedded.is_empty() {
        let definitions = top
            .entry("definitions")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .expect("`definitions` is a mapping in a JSON Schema");
        for (doc, value) in embedded {
            definitions.insert(format!("bundled:{}", doc.name()), value);
        }
    }
    root
}

/// `value`, of the document `at`, as part of the bundle of `root`: each
/// `$ref` made local to the bundle, with each other document that it
/// reaches added to `queue`, and without the `$id`s and `$schema`s that
/// would change what its `$ref`s resolve against.
fn localized(value: &mut Value, at: &Doc, root: &Doc, queue: &mut Vec<Doc>) {
    each_schema(value, &mut |schema| {
        for keyword in ["$id", "$schema"] {
            if schema.get(keyword).is_some_and(Value::is_string) {
                schema.remove(keyword);
            }
        }
        if let Some(Value::String(reference)) = schema.get_mut("$ref") {
            let (doc, fragment) = target(at, reference).expect("a checked schema's `$ref`");
            let fragment = fragment.to_string();
            *reference = if doc == *root {
                format!("#{fragment}")
            } else {
                let to = doc.bundled_reference();
                queue.push(doc);
                format!("{to}{fragment}")
            };
        }
    });
}
