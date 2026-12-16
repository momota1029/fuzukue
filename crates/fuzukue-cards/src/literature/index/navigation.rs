use super::*;

pub(super) struct Document {
    pub id: String,
    pub title: String,
    pub data: Json,
}

pub(super) fn maps(input: &mut Input<'_>) -> Result<Vec<Document>> {
    let mut maps = Vec::new();
    let mut diagrams = keyed(Some(Value::Mapping(read_mapping(
        input,
        "diagram/maps.yaml",
    )?)))?;
    for path in input.list(Path::new("pool/diagrams"), "yaml")? {
        let id = path
            .file_stem()
            .and_then(|name| name.to_str())
            .filter(|name| relative(name) && valid_summary_id(name))
            .with_context(|| format!("{}: invalid diagram filename", path.display()))?;
        let raw = input.read(&path)?;
        let fields = mapping(
            input
                .parse_yaml(&raw)
                .with_context(|| format!("{}: invalid diagram", path.display()))?
                .value,
        )?;
        diagrams.push((id.to_owned(), fields));
    }
    let mut seen = BTreeSet::new();
    for (id, fields) in &diagrams {
        ensure!(seen.insert(id), "ambiguous diagram ID: {id}");
        let id = id.as_str();
        let kind = field(fields, &["kind", "type", "role"])?;
        if id == "source_only"
            || kind == "source_only"
            || fields.get("source_only").is_some_and(truthy)
        {
            continue;
        }
        let title = field(fields, &["title", "label"])?;
        let parent = field(fields, &["region_of"])?;
        let overview = match fields.get("overview") {
            None | Some(Value::Null) => id == "overview" || kind == "overview",
            Some(value) => value.as_bool() == Some(true),
        };
        let rank = if overview {
            0
        } else if !parent.is_empty() {
            1
        } else {
            2
        };
        let mut size = 0;
        let mut nodes = Vec::new();
        if let Some(mapping) = fields.get("nodes").and_then(Value::as_mapping) {
            for (key, raw) in mapping {
                let id = document_id(key)?;
                let node = raw.as_mapping().context("expected map node fields")?;
                let label = field(node, &["label"])?;
                push(
                    &mut nodes,
                    &mut size,
                    json!({
                        "id": id, "label": fallback(&label, id), "xy": xy(node.get("xy")),
                        "sub": field(node, &["sub"])?, "desc": field(node, &["desc"])?,
                        "region": field(node, &["region"])?,
                    }),
                )?;
            }
        }
        let mut edges = Vec::new();
        for edge in rows(fields.get("edges")) {
            let edge = edge.as_mapping().context("expected map edge fields")?;
            let mut row = strings(
                edge,
                &["id", "from", "to", "type", "basis", "label", "status"],
            )?;
            row["claims"] = json!(ids(edge.get("claim"), &["claim", "id"]).collect::<Vec<_>>());
            row["evidence"] =
                json!(ids(edge.get("evidence"), &["record", "id"]).collect::<Vec<_>>());
            row["maps"] = json!(ids(edge.get("via_map"), &["id"]).collect::<Vec<_>>());
            push(&mut edges, &mut size, row)?;
        }
        let mut regions = Vec::new();
        for region in rows(fields.get("regions")) {
            let region = region.as_mapping().context("expected map region fields")?;
            push(
                &mut regions,
                &mut size,
                json!({
                    "id": field(region, &["id"])?, "label": field(region, &["label", "id"])?,
                    "xy": xy(region.get("xy")), "size": xy(region.get("size")),
                    "maps": ids(region.get("map"), &["id"]).chain(ids(region.get("maps"), &["id"])).collect::<Vec<_>>(),
                    "jump": field(region, &["jump"])?,
                }),
            )?;
            if let Some(parent)=region.get("kind_of").and_then(Value::as_str){
                regions.last_mut().unwrap()["kind_of"]=json!(parent);
            }
        }
        maps.push((rank, Document {
            id: id.into(), title: fallback(&title, id).into(),
            data: json!({"nodes": nodes, "edges": edges, "regions": regions, "region_of": parent}),
        }));
    }
    maps.sort_by_key(|(rank, _)| *rank);

    Ok(maps.into_iter().map(|(_, map)| map).collect())
}

pub(super) fn documents(input: &mut Input<'_>) -> Result<(Vec<Document>, Vec<Document>)> {
    let maps = maps(input)?;
    let mut routes = Vec::new();
    for (name, kind) in input.children(Path::new("route"))?.unwrap_or_default() {
        let Some(id) = name.to_str().filter(|id| relative(id)) else {
            continue;
        };
        if kind != Kind::Directory {
            continue;
        }
        let path = Path::new("route").join(id).join("route.yaml");
        let Some(text) = input.read_optional(&path)? else {
            continue;
        };
        let raw = input
            .parse_yaml(&text)
            .with_context(|| format!("{}: invalid route", path.display()))?
            .value;
        routes.push(route(id, &raw)?);
    }
    Ok((maps, routes))
}

fn route(id: &str, value: &Value) -> Result<Document> {
    ensure!(valid_summary_id(id), "invalid route ID");
    let empty = Mapping::new();
    let fields = value.as_mapping().unwrap_or(&empty);
    ensure!(
        value.is_mapping() || value.is_sequence(),
        "expected route fields or sections"
    );
    let mut sections = Vec::new();
    let mut size = 0;
    for section in rows(fields.get("sections").or(Some(value))) {
        let section = section
            .as_mapping()
            .context("expected route section fields")?;
        let mut row = strings(section, &["id", "title", "lead", "diagram", "after"])?;
        row["claims"] =
            json!(ids(section.get("items"), &["claim", "card", "id"]).collect::<Vec<_>>());
        push(&mut sections, &mut size, row)?;
    }
    let title = field(fields, &["title", "label"])?;
    Ok(Document {
        id: id.into(),
        title: fallback(&title, id).into(),
        data: json!({"sections": sections}),
    })
}

fn push(rows: &mut Vec<Json>, size: &mut usize, row: Json) -> Result<()> {
    *size += encode(&row, DETAIL_LIMIT)?.len();
    ensure!(
        *size <= DETAIL_LIMIT,
        "navigation document exceeds the detail limit"
    );
    rows.push(row);
    Ok(())
}

fn document_id(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|id| valid_summary_id(id))
        .context("invalid navigation ID")
}

fn strings(fields: &Mapping, keys: &[&str]) -> Result<Json> {
    let pairs = keys
        .iter()
        .map(|&key| Ok((key.into(), json!(field(fields, &[key])?))));
    Ok(Json::Object(pairs.collect::<Result<_>>()?))
}

fn xy(value: Option<&Value>) -> Option<[f64; 2]> {
    let value = value?;
    let pair = match value {
        Value::Mapping(m) => [m.get("x")?, m.get("y")?],
        Value::Sequence(s) if s.len() == 2 => [&s[0], &s[1]],
        _ => return None,
    };
    let xy = [pair[0].as_f64()?, pair[1].as_f64()?];
    xy.iter().all(|n| n.abs() <= 1e9).then_some(xy)
}

#[derive(Default)]
pub(super) struct Tags {
    pub facets: Vec<Json>,
    rules: Vec<Rule>,
    source_items: BTreeMap<String, BTreeSet<String>>,
    subject: String,
}

struct Rule {
    key: Option<String>,
    positions: BTreeMap<String, usize>,
    assignments: Mapping,
    empty: Option<usize>,
}

impl Tags {
    pub fn load(input: &mut Input<'_>, harness: &Harness) -> Result<Self> {
        let mut result = Self {
            subject: harness.schema.subject.clone(),
            ..Self::default()
        };
        let mut raw = read_mapping(input, "pool/tags.yaml")?;
        let mut known = BTreeSet::new();
        for facet in raw.values().filter_map(Value::as_mapping) {
            if let Some(values) = facet.get("values").and_then(Value::as_mapping) {
                known.extend(values.keys().filter_map(Value::as_str).map(str::to_owned));
            }
        }
        let mut free = Mapping::new();
        for card in harness.claims.values() {
            let tags = card.metadata.fields.get("tags");
            if let Some(direct) = tags.and_then(Value::as_mapping) {
                for (key, values) in direct {
                    let Some(key) = key.as_str().filter(|key| valid_summary_id(key)) else {
                        continue;
                    };
                    let mut values = ids(Some(values), &["id"]).peekable();
                    if values.peek().is_none() {
                        continue;
                    }
                    let data = raw
                        .entry(key.into())
                        .or_insert_with(|| Value::Mapping(Mapping::new()))
                        .as_mapping_mut()
                        .context("expected facet fields")?;
                    let labels = data
                        .entry("values".into())
                        .or_insert_with(|| Value::Mapping(Mapping::new()))
                        .as_mapping_mut()
                        .context("expected facet labels")?;
                    for value in values {
                        labels.entry(value.into()).or_insert_with(|| value.into());
                    }
                }
            } else {
                for tag in ids(tags, &["id"]).filter(|tag| !known.contains(*tag)) {
                    free.insert(tag.into(), tag.into());
                }
            }
        }
        ensure!(raw.len() <= 256, "too many literature facets");
        for (key, data) in &raw {
            let key = document_id(key)?;
            let data = data.as_mapping().context("expected facet fields")?;
            result.add(Some(key), data)?;
        }
        if !free.is_empty() {
            result.add(
                None,
                &Mapping::from_iter([("values".into(), Value::Mapping(free))]),
            )?;
        }
        for item in keyed(read_value(input, "pool/items.yaml")?)? {
            for sid in ids(item.1.get("src"), &["source", "id"]) {
                result
                    .source_items
                    .entry(sid.into())
                    .or_default()
                    .insert(item.0.clone());
            }
        }
        Ok(result)
    }

    fn add(&mut self, key: Option<&str>, data: &Mapping) -> Result<()> {
        let empty = Mapping::new();
        let values = data
            .get("values")
            .and_then(Value::as_mapping)
            .unwrap_or(&empty);
        let assignments = data
            .get("items")
            .and_then(Value::as_mapping)
            .unwrap_or(&empty);
        let mut positions = BTreeMap::new();
        let mut captions = Vec::new();
        let mut bytes = 0;
        for value in values
            .keys()
            .filter_map(Value::as_str)
            .chain(assignments.values().flat_map(|v| ids(Some(v), &["id"])))
            .filter(|value| valid_summary_id(value))
        {
            if !positions.contains_key(value) {
                let caption = field(values, &[value])?;
                let caption = fallback(&caption, value);
                bytes += caption.len();
                ensure!(
                    bytes <= CATALOG_LIMIT,
                    "{MANIFEST_OVERFLOW} (facet labels alone)"
                );
                positions.insert(value.to_owned(), captions.len());
                captions.push(caption.to_owned());
            }
        }
        let untagged = field(data, &["untagged"])?;
        let index = (!untagged.is_empty()).then_some(captions.len());
        if index.is_some() {
            captions.push(untagged);
        }
        if !captions.is_empty() {
            let label = field(data, &["label"])?;
            self.facets
                .push(json!({"label": fallback(&label, key.unwrap_or("")), "values": captions}));
            self.rules.push(Rule {
                key: key.map(str::to_owned),
                positions,
                assignments: assignments.clone(),
                empty: index,
            });
        }
        Ok(())
    }

    pub fn linked<'a>(&'a self, fields: &'a Mapping, source: &str) -> BTreeSet<&'a str> {
        let mut item_ids = BTreeSet::new();
        for key in ["item", "items", "item_id"] {
            item_ids.extend(ids(fields.get(key), &["item", "id"]));
        }
        let mut subject_present = false;
        for key in ["about", "scope"] {
            if let Some(value) = fields
                .get(key)
                .and_then(Value::as_mapping)
                .and_then(|m| m.get(&self.subject))
            {
                subject_present = true;
                item_ids.extend(ids(Some(value), &["id"]));
            }
        }
        if item_ids.is_empty() && !subject_present {
            if let Some(items) = self
                .source_items
                .get(source)
                .filter(|items| items.len() == 1)
            {
                item_ids.extend(items.iter().map(String::as_str));
            }
        }
        item_ids
    }

    pub fn assign(&self, fields: &Mapping, items: &BTreeSet<&str>) -> Vec<[usize; 2]> {
        let mut result = Vec::new();
        let direct = fields.get("tags");
        for (facet, rule) in self.rules.iter().enumerate() {
            let tags = match direct.and_then(Value::as_mapping) {
                Some(tags) => rule.key.as_ref().and_then(|key| tags.get(key)),
                None => direct,
            };
            let values: BTreeSet<_> = ids(tags, &["id"])
                .chain(
                    items
                        .iter()
                        .flat_map(|id| ids(rule.assignments.get(*id), &["id"])),
                )
                .filter_map(|tag| rule.positions.get(tag).copied())
                .collect();
            if values.is_empty() {
                result.extend(rule.empty.map(|value| [facet, value]));
            } else {
                result.extend(values.into_iter().map(|value| [facet, value]));
            }
        }
        result
    }
}
