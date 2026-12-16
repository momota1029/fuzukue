use std::collections::HashMap;
use std::fmt;
use std::mem::size_of;
use std::rc::Rc;

use anyhow::{bail, ensure, Context, Result};
use serde_yaml::value::{Tag, TaggedValue};
use serde_yaml::{Mapping, Value};
use sha2::{Digest, Sha256};

use crate::translation::python_yaml::{float_value, implicit_type, integer};
use crate::translation::yaml::{self, Event, Scalar};

#[derive(Default)]
pub(super) struct Fingerprint(Sha256);

impl Fingerprint {
    pub(super) fn finish(self) -> String {
        format!("{:x}", self.0.finalize())[..8].to_owned()
    }
}

impl fmt::Write for Fingerprint {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.update(text.as_bytes());
        Ok(())
    }
}

pub(super) fn space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

enum Collection {
    Map(Mapping, Option<String>),
    List(Vec<Value>),
}

const EVENT_LIMIT: usize = 200_000;
const DEPTH_LIMIT: usize = 64;
const DOCUMENT_BYTES: usize = 128 * 1024 * 1024;
const CORPUS_BYTES: usize = 512 * 1024 * 1024;
const VALUE_BYTES: usize = size_of::<Value>();
// Small allocation and alignment allowance, separate from container slots.
const ALLOCATION_OVERHEAD: usize = 16;

fn buffer_bytes(capacity: usize) -> usize {
    if capacity == 0 {
        0
    } else {
        capacity + ALLOCATION_OVERHEAD
    }
}

// This follows the hashbrown layout used by std::HashMap and the locked
// IndexMap dependency. Insert-only tables use four buckets for up to three
// entries and power-of-two tables at up to 7/8 load after that.
fn buckets_for(len: usize) -> usize {
    if len <= 3 {
        4
    } else {
        (len * 8).div_ceil(7).next_power_of_two()
    }
}

fn table_bytes(buckets: usize, entry_bytes: usize) -> usize {
    // Each bucket has a control byte, with a trailing control group and padding.
    buckets * (entry_bytes + 1) + 32 + ALLOCATION_OVERHEAD
}

fn mapping_bytes(buckets: usize) -> usize {
    // serde_yaml's IndexMap has both a dense Vec of (hash, key, value) and
    // a hash table of usize indices. Use the bucket count as a bound on slots.
    buffer_bytes(buckets * (size_of::<usize>() + 2 * VALUE_BYTES))
        + table_bytes(buckets, size_of::<usize>())
}

#[derive(Clone, Copy)]
struct Cost {
    events: usize,
    bytes: usize,
    container_bytes: usize,
    depth: usize,
}

impl Cost {
    fn new(collection: bool) -> Self {
        Self {
            events: if collection { 2 } else { 1 },
            // The parent container already accounts for its inline Value slot.
            bytes: 0,
            container_bytes: 0,
            depth: usize::from(collection),
        }
    }

    fn add_child(&mut self, child: Self) {
        self.events += child.events;
        self.bytes += child.bytes;
        self.depth = self.depth.max(child.depth + 1);
    }
}

pub(super) struct YamlBudget {
    retained: usize,
    document_limit: usize,
    corpus_limit: usize,
}

impl Default for YamlBudget {
    fn default() -> Self {
        Self {
            retained: 0,
            document_limit: DOCUMENT_BYTES,
            corpus_limit: CORPUS_BYTES,
        }
    }
}

impl YamlBudget {
    pub(super) fn fingerprint_scratch(&self) -> usize {
        self.document_limit.min(self.corpus_limit - self.retained)
    }

    pub(super) fn release_container(&mut self, bytes: usize) {
        self.retained -= bytes;
    }
}

struct DocumentBudget<'a> {
    corpus: &'a YamlBudget,
    events: usize,
    tree: usize,
    temporary: usize,
    decoded: usize,
}

impl DocumentBudget<'_> {
    fn charge_events(&mut self, cost: Cost, nesting: usize) -> Result<()> {
        ensure!(
            nesting + cost.depth <= DEPTH_LIMIT,
            "expanded YAML nesting exceeds {DEPTH_LIMIT} levels"
        );
        self.events += cost.events;
        ensure!(
            self.events <= EVENT_LIMIT,
            "too many expanded YAML events (limit {EVENT_LIMIT})"
        );
        Ok(())
    }

    fn check(&self, additional: usize) -> Result<()> {
        let live = self.tree + self.temporary + self.decoded + additional;
        ensure!(
            live <= self.corpus.document_limit,
            "YAML allocation budget exceeded (128 MiB per document)"
        );
        ensure!(
            self.corpus.retained + live <= self.corpus.corpus_limit,
            "YAML allocation budget exceeded (512 MiB per corpus)"
        );
        Ok(())
    }

    fn allocate(&mut self, bytes: usize) -> Result<()> {
        self.check(bytes)?;
        self.tree += bytes;
        Ok(())
    }

    fn allocate_temporary(&mut self, bytes: usize) -> Result<()> {
        self.check(bytes)?;
        self.temporary += bytes;
        Ok(())
    }
}

struct Frame {
    collection: Collection,
    cost: Cost,
    anchor: Option<Rc<str>>,
}

struct Anchor {
    value: Value,
    cost: Cost,
    plain_merge: bool,
}

type Anchors = HashMap<Rc<str>, Option<Anchor>>;

fn reserve_anchor(
    anchors: &mut Anchors,
    budget: &mut DocumentBudget<'_>,
    name: Option<&str>,
) -> Result<Option<Rc<str>>> {
    let Some(name) = name else { return Ok(None) };
    ensure!(!anchors.contains_key(name), "duplicate YAML anchor &{name}");
    budget.allocate_temporary(buffer_bytes(name.len() + 2 * size_of::<usize>()))?;
    if anchors.len() == anchors.capacity() {
        let entry_bytes = size_of::<(Rc<str>, Option<Anchor>)>();
        budget.allocate_temporary(table_bytes(buckets_for(anchors.len() + 1), entry_bytes))?;
        if !anchors.is_empty() {
            budget.temporary -= table_bytes(buckets_for(anchors.len()), entry_bytes);
        }
        anchors.reserve(1);
    }
    let name: Rc<str> = name.into();
    anchors.insert(Rc::clone(&name), None);
    Ok(Some(name))
}

#[derive(Debug)]
pub(super) struct ParsedYaml {
    pub(super) value: Value,
    // The record list and review map are consumed by the loader. Their
    // children survive in the corpus, and their outer buffers can be released.
    pub(super) container_bytes: usize,
}

/// Check peak live storage before allocating, then commit only the expanded tree.
pub(super) fn parse_yaml(text: &str, corpus: &mut YamlBudget) -> Result<ParsedYaml> {
    let mut root = None;
    let mut anchors = Anchors::new();
    let mut budget = DocumentBudget {
        corpus,
        events: 0,
        tree: VALUE_BYTES,
        temporary: buffer_bytes(DEPTH_LIMIT * size_of::<Frame>()),
        decoded: 0,
    };
    budget.check(0)?;
    let mut stack: Vec<Frame> = Vec::with_capacity(DEPTH_LIMIT);
    let mut document_started = false;
    yaml::visit(text, |event, _| {
        // libyaml owns the decoded event buffers through this callback. Its
        // strings start small and double, including room for the terminator.
        let decoded = |len: usize| buffer_bytes(2 * len + 32);
        budget.decoded = match event {
            Event::Scalar(ref scalar) => {
                decoded(scalar.value.len()) + scalar.anchor.map_or(0, |name| decoded(name.len()))
            }
            Event::Alias(name) => decoded(name.len()),
            Event::Mapping { anchor, .. } | Event::Sequence { anchor, .. } => {
                anchor.map_or(0, |name| decoded(name.len()))
            }
            _ => 0,
        };
        let key = matches!(
            stack.last().map(|frame| &frame.collection),
            Some(Collection::Map(_, None))
        );
        let (value, cost, anchor, plain_merge) = match event {
            Event::DocumentStart => {
                ensure!(!document_started, "multiple YAML documents");
                document_started = true;
                return Ok(());
            }
            Event::Alias(name) => {
                let anchor = anchors
                    .get(name)
                    .with_context(|| format!("unknown YAML alias *{name}"))?
                    .as_ref()
                    .with_context(|| format!("cyclic YAML alias *{name}"))?;
                if key {
                    validate_key(&anchor.value, anchor.plain_merge)?;
                }
                budget.charge_events(anchor.cost, stack.len())?;
                budget.allocate(anchor.cost.bytes)?;
                (anchor.value.clone(), anchor.cost, None, anchor.plain_merge)
            }
            Event::Mapping { anchor, tagged, .. } | Event::Sequence { anchor, tagged } => {
                ensure!(!tagged, "unsupported explicit YAML tag");
                ensure!(!key, "unsupported non-string YAML mapping key");
                let cost = Cost::new(true);
                budget.charge_events(cost, stack.len())?;
                budget.check(0)?;
                let anchor = reserve_anchor(&mut anchors, &mut budget, anchor)?;
                let collection = match event {
                    Event::Mapping { .. } => Collection::Map(Mapping::new(), None),
                    _ => Collection::List(Vec::new()),
                };
                stack.push(Frame {
                    collection,
                    cost,
                    anchor,
                });
                return Ok(());
            }
            Event::End => {
                let Frame {
                    collection,
                    cost,
                    anchor,
                } = stack.pop().context("unexpected YAML collection end")?;
                let value = match collection {
                    Collection::Map(map, None) => Value::Mapping(map),
                    Collection::Map(_, Some(_)) => bail!("missing YAML mapping value"),
                    Collection::List(list) => Value::Sequence(list),
                };
                (value, cost, anchor, false)
            }
            Event::Scalar(scalar) => {
                ensure!(scalar.tag.is_none(), "unsupported explicit YAML tag");
                let mut cost = Cost::new(false);
                budget.charge_events(cost, stack.len())?;
                budget.check(0)?;
                let anchor = reserve_anchor(&mut anchors, &mut budget, scalar.anchor)?;
                let plain_merge = scalar.plain && scalar.value == "<<";
                let value = scalar_value(scalar, key, &mut budget, &mut cost)?;
                (value, cost, anchor, plain_merge)
            }
        };
        if let Some(name) = anchor {
            budget.allocate_temporary(cost.bytes)?;
            *anchors.get_mut(&name).expect("reserved anchor") = Some(Anchor {
                value: value.clone(),
                cost,
                plain_merge,
            });
        }
        match stack.last_mut() {
            Some(frame) => {
                frame.cost.add_child(cost);
                match &mut frame.collection {
                    Collection::List(list) => {
                        if list.len() == list.capacity() {
                            let capacity = (2 * list.capacity()).max(1);
                            let bytes = buffer_bytes(capacity * VALUE_BYTES);
                            budget.allocate(bytes)?;
                            list.reserve_exact(capacity - list.len());
                            replace_container(&mut frame.cost, &mut budget, bytes);
                        }
                        list.push(value);
                    }
                    Collection::Map(map, pending) => {
                        if let Some(name) = pending.take() {
                            if map.len() == map.capacity() {
                                let bytes = mapping_bytes(buckets_for(map.len() + 1));
                                budget.allocate(bytes)?;
                                map.reserve(1);
                                replace_container(&mut frame.cost, &mut budget, bytes);
                            }
                            map.insert(Value::String(name), value);
                        } else {
                            validate_key(&value, plain_merge)?;
                            let Value::String(name) = value else {
                                unreachable!()
                            };
                            ensure!(
                                !map.contains_key(name.as_str()),
                                "duplicate YAML key {name:?}"
                            );
                            *pending = Some(name);
                        }
                    }
                }
            }
            None => {
                debug_assert_eq!(budget.tree, VALUE_BYTES + cost.bytes);
                root = Some(ParsedYaml {
                    value,
                    container_bytes: cost.container_bytes,
                })
            }
        }
        Ok(())
    })?;
    let root = root.context("empty YAML document")?;
    let retained = budget.tree;
    drop(anchors);
    drop(stack);
    corpus.retained += retained;
    Ok(root)
}

fn replace_container(cost: &mut Cost, budget: &mut DocumentBudget<'_>, bytes: usize) {
    // The previous buffer may still be live during growth.
    budget.tree -= cost.container_bytes;
    cost.bytes += bytes - cost.container_bytes;
    cost.container_bytes = bytes;
}

fn validate_key(value: &Value, plain_merge: bool) -> Result<()> {
    ensure!(!plain_merge, "unsupported YAML merge key");
    ensure!(value.is_string(), "unsupported non-string YAML mapping key");
    Ok(())
}

fn scalar_value(
    scalar: Scalar<'_>,
    key: bool,
    budget: &mut DocumentBudget<'_>,
    cost: &mut Cost,
) -> Result<Value> {
    let text = scalar.value;
    let kind = if !scalar.plain || (key && text == "null") {
        "str"
    } else {
        implicit_type(text)
    };
    if key {
        ensure!(!scalar.plain || text != "<<", "unsupported YAML merge key");
        ensure!(kind == "str", "unsupported non-string YAML mapping key");
    }
    let mut charge = |bytes| {
        cost.bytes += bytes;
        budget.allocate(bytes)
    };
    let tagged_bytes = |tag: &str| buffer_bytes(size_of::<TaggedValue>()) + buffer_bytes(tag.len());
    Ok(match kind {
        "null" => Value::Null,
        "bool" => Value::Bool(matches!(
            text,
            "true" | "True" | "TRUE" | "yes" | "Yes" | "YES" | "on" | "On" | "ON"
        )),
        "int" => {
            ensure!(text.len() <= 4300, "YAML integer exceeds 4300 input bytes");
            // Bound normalization, BigInt arithmetic and decimal formatting
            // scratch by a multiple of the already limited input length.
            budget.check(32 * text.len() + 256)?;
            let number = integer(text)?;
            if let Ok(number) = i64::try_from(&number) {
                Value::Number(number.into())
            } else if let Ok(number) = u64::try_from(&number) {
                Value::Number(number.into())
            } else {
                let number = number.to_string();
                ensure!(
                    number.trim_start_matches('-').len() <= 4300,
                    "YAML integer exceeds 4300 decimal digits"
                );
                let bytes = tagged_bytes("integer") + buffer_bytes(number.capacity());
                cost.bytes += bytes;
                budget.allocate(bytes)?;
                tagged("integer", number)
            }
        }
        "float" => {
            // Normalization strips underscores and lowercases into owned strings.
            budget.check(2 * buffer_bytes(text.len()))?;
            Value::Number(float_value(text)?.into())
        }
        // Keep the raw timestamp available in metadata. Python's default JSON
        // encoder does not serialize dates or datetimes.
        "timestamp" => {
            charge(tagged_bytes("timestamp") + buffer_bytes(text.len()))?;
            tagged("timestamp", text.to_owned())
        }
        _ => {
            charge(buffer_bytes(text.len()))?;
            text.into()
        }
    })
}

fn tagged(tag: &str, value: String) -> Value {
    Value::Tagged(Box::new(TaggedValue {
        tag: Tag::new(tag),
        value: value.into(),
    }))
}

fn python_json(
    value: &Value,
    ascii: bool,
    output: &mut impl fmt::Write,
    scratch: usize,
) -> Result<()> {
    match value {
        Value::Null => output.write_str("null")?,
        Value::Bool(v) => output.write_str(if *v { "true" } else { "false" })?,
        Value::Number(n) if n.is_f64() => {
            let n = n.as_f64().context("invalid YAML float")?;
            if n.is_nan() {
                output.write_str("NaN")?;
            } else if n.is_infinite() {
                output.write_str(if n.is_sign_negative() {
                    "-Infinity"
                } else {
                    "Infinity"
                })?;
            } else {
                json_float(n, output)?;
            }
        }
        Value::Number(n) => write!(output, "{n}")?,
        Value::String(s) => json_string(s, ascii, output)?,
        Value::Sequence(values) => {
            output.write_char('[')?;
            for (i, value) in values.iter().enumerate() {
                if i != 0 {
                    output.write_str(", ")?;
                }
                python_json(value, ascii, output, scratch)?;
            }
            output.write_char(']')?;
        }
        Value::Mapping(values) => python_json_mapping(
            values
                .iter()
                .map(|(key, value)| (key.as_str().expect("validated YAML key"), value)),
            values.len(),
            ascii,
            output,
            scratch,
        )?,
        Value::Tagged(tag) if tag.tag == "integer" => {
            output.write_str(tag.value.as_str().context("invalid YAML integer")?)?;
        }
        Value::Tagged(tag) => bail!(
            "unsupported YAML {} in fingerprint input; quote dates as strings",
            tag.tag
        ),
    }
    Ok(())
}

pub(super) fn python_json_mapping<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a Value)>,
    capacity: usize,
    ascii: bool,
    output: &mut impl fmt::Write,
    scratch: usize,
) -> Result<()> {
    let bytes = buffer_bytes(capacity * size_of::<(&str, &Value)>());
    let scratch = scratch
        .checked_sub(bytes)
        .context("YAML allocation budget exceeded (fingerprint sorting)")?;
    let mut sorted = Vec::with_capacity(capacity);
    sorted.extend(entries);
    sorted.sort_unstable_by_key(|(key, _)| *key);
    output.write_char('{')?;
    for (i, (key, value)) in sorted.into_iter().enumerate() {
        if i != 0 {
            output.write_str(", ")?;
        }
        json_string(key, ascii, output)?;
        output.write_str(": ")?;
        python_json(value, ascii, output, scratch)?;
    }
    output.write_char('}')?;
    Ok(())
}

fn json_float(number: f64, output: &mut impl fmt::Write) -> Result<()> {
    // Debug gives the shortest round-trip precision and the Python display
    // range. Explicit precision rounds decimal ties to even as Python does.
    let shortest = format!("{number:?}");
    let (mantissa, exponent) = shortest
        .split_once('e')
        .map_or((shortest.as_str(), None), |(m, e)| (m, Some(e)));
    let precision = mantissa
        .split_once('.')
        .map_or(0, |(_, digits)| digits.len());
    let rounded = if exponent.is_some() {
        format!("{number:.precision$e}")
    } else {
        format!("{number:.precision$}")
    };
    // At asymmetric rounding boundaries, retain a shortest representation
    // when the nearest decimal at that precision fails to round-trip.
    let value = if rounded.parse::<f64>() == Ok(number) {
        &rounded
    } else {
        &shortest
    };
    if let Some((mantissa, exponent)) = value.split_once('e') {
        write!(output, "{mantissa}e{:+03}", exponent.parse::<i32>()?)?;
    } else {
        output.write_str(value)?;
    }
    Ok(())
}

fn json_string(value: &str, ascii: bool, output: &mut impl fmt::Write) -> Result<()> {
    output.write_char('"')?;
    let mut start = 0;
    for (i, c) in value.char_indices() {
        let escape = match c {
            '"' => "\\\"",
            '\\' => "\\\\",
            '\x08' => "\\b",
            '\x0c' => "\\f",
            '\n' => "\\n",
            '\r' => "\\r",
            '\t' => "\\t",
            c if c <= '\x1f' || (ascii && c >= '\x7f') => {
                output.write_str(&value[start..i])?;
                for unit in c.encode_utf16(&mut [0; 2]) {
                    write!(output, "\\u{unit:04x}")?;
                }
                start = i + c.len_utf8();
                continue;
            }
            _ => continue,
        };
        output.write_str(&value[start..i])?;
        output.write_str(escape)?;
        start = i + 1;
    }
    output.write_str(&value[start..])?;
    output.write_char('"')?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    fn parse(text: &str) -> Result<Value> {
        Ok(parse_yaml(text, &mut YamlBudget::default())?.value)
    }

    fn limits(document_limit: usize, corpus_limit: usize) -> YamlBudget {
        YamlBudget {
            retained: 0,
            document_limit,
            corpus_limit,
        }
    }

    #[test]
    fn scalar_aliases_preserve_key_types() {
        let anchored =
            "[&name system, &quoted '<<', {*name : 42, *quoted : yes}, &nothing null, *nothing]";
        let expanded = "[system, '<<', {system: 42, '<<': yes}, null, null]";
        assert_eq!(parse(anchored).unwrap(), parse(expanded).unwrap());
    }

    #[test]
    fn reject_invalid_aliases_properties_and_keys() {
        for (yaml, expected) in [
            ("[*missing]", "unknown YAML alias"),
            ("[*later, &later []]", "unknown YAML alias"),
            ("&open {child: [*open]}", "cyclic YAML alias"),
            ("[&same {child: &same []}]", "duplicate YAML anchor"),
            ("[&same [], &same x]", "duplicate YAML anchor"),
            ("--- &local []\n--- *local", "multiple YAML documents"),
            ("! {key: value}", "explicit YAML tag"),
            ("!!seq []", "explicit YAML tag"),
            ("&text !!str hello", "explicit YAML tag"),
            ("[&row {}, {<<: *row}]", "YAML merge key"),
            ("[&merge <<, {*merge : {}}]", "YAML merge key"),
            ("[&list [], {*list : value}]", "non-string YAML mapping key"),
            ("[&num 42, {*num : value}]", "non-string YAML mapping key"),
            ("{[key]: value}", "non-string YAML mapping key"),
            (
                "[&key name, {name: first, *key : second}]",
                "duplicate YAML key",
            ),
        ] {
            let error = parse(yaml).unwrap_err();
            assert!(error.to_string().contains(expected), "{yaml}: {error}");
        }
    }

    #[test]
    fn reject_expanded_event_and_depth_overruns() {
        let mut fanout = String::from("- &a0 [0]\n");
        for n in 1..=12 {
            writeln!(fanout, "- &a{n} [*a{}, *a{}]", n - 1, n - 1).unwrap();
        }
        fanout.push_str(&"- *a12\n".repeat(8));
        let error = parse(&fanout).unwrap_err();
        assert!(
            error.to_string().contains("expanded YAML events"),
            "{error}"
        );

        let deep = format!(
            "[&level {}0{}, {}*level{}]",
            "[".repeat(32),
            "]".repeat(32),
            "[".repeat(32),
            "]".repeat(32)
        );
        assert!(parse(&deep)
            .unwrap_err()
            .to_string()
            .contains("expanded YAML nesting"));
    }

    #[test]
    fn cumulative_budget_charges_retained_trees_and_releases_anchors() {
        let text = "x".repeat(16 * 1024);
        let anchored = format!("[&shared '{text}', *shared]");
        let expanded = format!("['{text}', '{text}']");
        let mut corpus = limits(128 * 1024, 192 * 1024);
        let mut written_out = YamlBudget::default();
        let mut trees = Vec::new();
        for _ in 0..4 {
            trees.push(parse_yaml(&anchored, &mut corpus).unwrap());
            let plain = parse_yaml(&expanded, &mut written_out).unwrap();
            assert_eq!(trees.last().unwrap().value, plain.value);
            assert_eq!(corpus.retained, written_out.retained);
        }
        // A fifth tree fits by itself, but its parse peak exceeds the remaining
        // corpus allowance when the other trees are still live.
        let error = parse_yaml(&anchored, &mut corpus).unwrap_err();
        assert!(error.to_string().contains("512 MiB per corpus"), "{error}");
        assert_eq!(corpus.retained, written_out.retained);

        // Two of these unanchored trees would exceed the budget even after
        // all temporary storage was released.
        let item = format!(" - '{}'\n", "y".repeat(128));
        let document = item.repeat(256);
        let mut corpus = YamlBudget::default();
        let first = parse_yaml(&document, &mut corpus).unwrap();
        corpus.corpus_limit = 2 * corpus.retained - 1;
        let error = parse_yaml(&document, &mut corpus).unwrap_err();
        assert!(error.to_string().contains("512 MiB per corpus"), "{error}");
        assert_eq!(first.value.as_sequence().unwrap().len(), 256);
    }

    #[test]
    fn document_budget_bounds_decoding_and_alias_copies() {
        let text = "x".repeat(16 * 1024);
        let anchored = format!("[&shared '{text}', *shared]");
        let mut budget = limits(112 * 1024, 512 * 1024);
        parse_yaml(&anchored, &mut budget).unwrap();

        let amplified = format!("[&shared '{text}'{}]", ", *shared".repeat(6));
        let oversized = format!("'{}'", "y".repeat(48 * 1024));
        for data in [amplified, oversized] {
            let error = parse_yaml(&data, &mut budget).unwrap_err();
            assert!(
                error.to_string().contains("128 MiB per document"),
                "{error}"
            );
        }

        let mut budget = limits(128 * 1024, 64 * 1024);
        parse_yaml(&format!("'{text}'"), &mut limits(128 * 1024, 64 * 1024)).unwrap();
        let error = parse_yaml(&format!("&shared '{text}'"), &mut budget).unwrap_err();
        assert!(error.to_string().contains("512 MiB per corpus"), "{error}");
        assert_eq!(budget.retained, 0);
    }

    #[test]
    fn streamed_json_preserves_escapes_and_ascii_surrogates() {
        let value = "\"\\\u{8}\u{c}\n\r\t\0\u{1f}\u{7f}月🌙";
        let mut out = String::new();
        json_string(value, false, &mut out).unwrap();
        assert_eq!(out, serde_json::to_string(value).unwrap());
        out.clear();
        json_string(value, true, &mut out).unwrap();
        assert!(out.ends_with(r#"\u007f\u6708\ud83c\udf19""#));
        assert_eq!(serde_json::from_str::<String>(&out).unwrap(), value);
    }

    #[test]
    fn numeric_json_matches_python_spacing_and_float_spelling() {
        let data = parse(
            "[-0.0, 1.0e-04, 1.0e-05, 1.0e+16, 1000000000000000.25, .nan, .inf, -.inf, 18446744073709551616]",
        ).unwrap();
        let mut out = String::new();
        python_json(&data, false, &mut out, DOCUMENT_BYTES).unwrap();
        assert_eq!(
            out,
            "[-0.0, 0.0001, 1e-05, 1e+16, 1000000000000000.2, NaN, Infinity, -Infinity, 18446744073709551616]"
        );
    }
}
