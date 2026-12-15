use super::*;

const GROUPS: [&str; 4] = ["supports", "against", "null", "context"];
const SEARCH_LIMIT: usize = 192;

pub(super) fn project(
    harness: &Harness,
    input: &mut Input<'_>,
    tags: &navigation::Tags,
    edition: &mut Edition,
) -> Result<Vec<Json>> {
    let mut entries = Vec::new();
    let mut sources = BTreeMap::new();
    let mut source_bytes = 0;
    for (id, card) in &harness.sources {
        let fm = &card.metadata.fields;
        let mut originals = Vec::new();
        for key in ["originals", "original", "local", "local_path", "pdf"] {
            for value in one_or_many(fm.get(key)).iter().filter_map(Value::as_str) {
                if relative(value)
                    && matches!(
                        extension(value).as_str(),
                        "pdf" | "txt" | "md" | "png" | "jpg" | "jpeg" | "gif" | "webp"
                    )
                    && !originals.contains(&value)
                    && input.original(Path::new(value))
                {
                    originals.push(value);
                    ensure!(originals.len() <= 32, "too many local originals");
                }
            }
        }
        let title = field(fm, &["title", "name"])?;
        let terms = field(fm, &["terms_url"])?;
        let explicit_depth = field(fm, &["depth"])?;
        let source_type = string(fm.get("type")).unwrap_or("");
        let depth = if !explicit_depth.is_empty() {
            explicit_depth.as_str()
        } else if matches!(source_type, "database" | "list" | "own")
            || !field(fm, &["coverage"])?.is_empty()
        {
            "records"
        } else {
            "bib"
        };
        let source = json!({
            "id": id, "title": fallback(&title, id),
            "card": locator(&card.metadata.path), "originals": originals,
            "depth": depth, "license": field(fm, &["license"])?,
            "terms_url": if valid_terms(&terms) { &terms } else { "" },
        });
        source_bytes += encode(&source, DETAIL_LIMIT)?.len();
        ensure!(
            source_bytes <= TOTAL_LIMIT,
            "source metadata exceeds the aggregate size limit"
        );
        sources.insert(id.as_str(), source);
    }
    let record = |id: &str| -> Result<Json> {
        let Some(record) = harness.records.get(id) else {
            return Ok(json!({"id": id, "missing": true}));
        };
        let fm = &record.fields;
        let source = string(fm.get("src")).unwrap_or("");
        Ok(json!({
            "id": id, "source": source, "source_info": sources.get(source),
            "file": locator(&record.path), "loc": field(fm, &["loc", "locator"])?,
            "about": field(fm, &["about"])?, "direction": field(fm, &["direction"])?,
            "conditions": field(fm, &["conditions", "condition"])?,
            "comparisons": field(fm, &["comparisons", "comparison"])?,
        }))
    };

    let mut summary_bytes = 0;
    let mut put = |summary: Json, detail: Json| -> Result<()> {
        let ordinal = entries.len();
        ensure!(ordinal < ENTRY_LIMIT, "too many literature entries");
        summary_bytes += encode(&summary, CATALOG_LIMIT)
            .context(MANIFEST_OVERFLOW)?
            .len();
        ensure!(
            summary_bytes <= CATALOG_LIMIT,
            "{MANIFEST_OVERFLOW} (entry summaries alone)"
        );
        edition.add(format!("{}/{ordinal}.json", ordinal / 100), &detail, false)?;
        entries.push(summary);
        Ok(())
    };
    for (id, card) in &harness.claims {
        let fm = &card.metadata.fields;
        ensure!(
            card.body.len() <= DETAIL_LIMIT,
            "claim body exceeds the detail limit"
        );
        let status = &harness.statuses[id];
        let title = field(fm, &["title", "claim", "statement"])?;
        let title = if !title.is_empty() {
            title
        } else if let Some(prose) = prose_title(&card.body) {
            prose
        } else {
            field(fm, &["scope"])?
        };
        let conditions = field(fm, &["conditions", "condition", "scope"])?;
        let keywords = field(fm, &["tags", "keywords"])?;
        let mut search = Search::default();
        search.push(&conditions);
        search.push(&keywords);
        let mut groups = serde_json::Map::new();
        let mut item_ids = tags.linked(fm, "");
        let mut detail_size = card.body.len();
        for group in GROUPS {
            let mut rows = Vec::new();
            for item in one_or_many(fm.get(group)) {
                let rid = ref_id(item, &["id", "record"]).context("invalid evidence record")?;
                let mut row = record(rid)?;
                if let Some(fields) = item.as_mapping() {
                    let condition = field(fields, &["conditions", "condition"])?;
                    if !condition.is_empty() {
                        row["group_conditions"] = json!(condition);
                    }
                }
                if let Some(record) = harness.records.get(rid) {
                    let source = string(record.fields.get("src")).unwrap_or("");
                    item_ids.extend(tags.linked(&record.fields, source));
                }
                detail_size += encode(&row, DETAIL_LIMIT)?.len();
                ensure!(
                    detail_size <= DETAIL_LIMIT,
                    "claim detail exceeds the size limit"
                );
                rows.push(row);
            }
            groups.insert(group.into(), Json::Array(rows));
        }
        for key in ["id", "source"] {
            for group in GROUPS {
                for row in groups[group].as_array().unwrap() {
                    if let Some(value) = row[key].as_str() {
                        search.push(value);
                    }
                }
            }
        }
        let mut searches = Vec::new();
        let mut found = BTreeSet::new();
        for sid in ids(fm.get("searches"), &["id", "search"]).chain(
            ids(fm.get("ext"), &["id", "card"])
                .filter(|target| harness.searches.contains_key(*target)),
        ) {
            if !found.insert(sid) {
                continue;
            }
            let empty = Mapping::new();
            let meta = harness
                .searches
                .get(sid)
                .map_or(&empty, |search| &search.fields);
            let counts = meta.get("ids_file").and_then(Value::as_str)
                .and_then(|path| harness.search_id_files.get(Path::new(path)))
                .map(|raw| {
                    let lines: Vec<_> = raw.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
                    let screened = lines.iter().filter(|line| {
                        serde_json::from_str::<Json>(line)
                            .ok()
                            .is_some_and(|row| row.get("decisions").is_some())
                    }).count();
                    (lines.len(), screened)
                });
            let row = json!({
                "id": sid, "date": field(meta, &["date", "searched_at"])?,
                "hits": counts.map(|(hits, _)| hits.to_string()).unwrap_or(field(meta, &["hits"])?),
                "screened": counts.map(|(_, screened)| screened.to_string()).unwrap_or(field(meta, &["screened"])?),
            });
            detail_size += encode(&row, DETAIL_LIMIT)?.len();
            ensure!(
                detail_size <= DETAIL_LIMIT,
                "claim detail exceeds the size limit"
            );
            searches.push(row);
        }
        let review = match status.review.as_str() {
            "unread" | "unreviewed" => None,
            state @ ("pass" | "findings" | "stale") => Some(state),
            _ => bail!("unknown claim review state"),
        };
        let title = fallback(&title, id);
        ensure!(title.len() <= 2048, "claim title exceeds the size limit");
        put(
            json!({
                "id": id, "kind": "claim", "title": title,
                "class": status.classification, "review": review, "search": search.finish(),
                "tags": tags.assign(fm, &item_ids),
            }),
            json!({
                "id": id, "kind": "claim", "card": locator(&card.metadata.path),
                "body": card.body.replace('\0', ""), "conditions": conditions,
                "groups": groups, "searches": searches,
            }),
        )?;
    }
    for (id, info) in &sources {
        let fm = &harness.sources[*id].metadata.fields;
        let mut search = Search::default();
        search.push(&field(fm, &["tags", "keywords", "author"])?);
        put(
            json!({
                "id": id, "kind": "source", "title": prefix(info["title"].as_str().unwrap_or(id), 512),
                "search": search.finish(), "tags": tags.assign(fm, &tags.linked(fm, id)),
            }),
            json!({"id": id, "kind": "source", "source_info": info}),
        )?;
    }
    for (id, metadata) in &harness.records {
        let info = record(id)?;
        let fm = &metadata.fields;
        let mut search = Search::default();
        for key in ["source", "loc", "direction", "conditions"] {
            search.push(info[key].as_str().unwrap_or(""));
        }
        let source = string(fm.get("src")).unwrap_or("");
        put(
            json!({
                "id": id, "kind": "record", "title": fallback(prefix(info["about"].as_str().unwrap_or(""), 512), id),
                "search": search.finish(), "tags": tags.assign(fm, &tags.linked(fm, source)),
            }),
            json!({"id": id, "kind": "record", "record": info}),
        )?;
    }
    for entry in &mut entries {
        if entry["tags"].as_array().is_some_and(Vec::is_empty) {
            entry.as_object_mut().unwrap().remove("tags");
        }
    }
    Ok(entries)
}

#[derive(Default)]
struct Search {
    text: String,
    seen: BTreeSet<String>,
}

impl Search {
    fn push(&mut self, value: &str) {
        if self.text.len() >= SEARCH_LIMIT {
            return;
        }
        // Use the same NUL removal as the legacy label renderer before deduplication.
        let normalized;
        let value = if value.contains('\0') {
            normalized = value.replace('\0', "");
            normalized.as_str()
        } else {
            value
        };
        let value = prefix(value, 512);
        if !value.is_empty() && self.seen.insert(value.to_owned()) {
            if !self.text.is_empty() {
                self.text.push(' ');
            }
            self.text.push_str(value);
        }
    }

    fn finish(mut self) -> String {
        // Cut the joined prefix once so a split character cannot admit later values.
        self.text.truncate(prefix(&self.text, SEARCH_LIMIT).len());
        self.text
    }
}

fn prose_title(body: &str) -> Option<String> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^]]+)\]\([^)]*\)").unwrap());
    static NUMBERED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+[.)]\s").unwrap());
    let mut fence = false;
    for line in body.lines().map(str::trim) {
        if line.starts_with("\x60\x60\x60") || line.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence || line.is_empty() || line.starts_with(['>', '|']) || line.starts_with("<!--") {
            continue;
        }
        let title = if let Some(heading) = line.strip_prefix('#') {
            let heading = heading.trim_matches('#').trim();
            if heading.chars().count() < 2
                || matches!(
                    heading.to_ascii_lowercase().as_str(),
                    "主" | "本文" | "概要" | "内容" | "claim" | "statement"
                )
            {
                continue;
            }
            heading.to_owned()
        } else {
            if line.starts_with("- ") || line.starts_with("* ") || NUMBERED.is_match(line) {
                continue;
            }
            LINK.replace_all(line, "$1").replace(['*', '_', '\x60'], "")
        };
        let title = prefix(title.trim(), 512).replace('\0', "");
        if !title.is_empty() {
            return Some(title);
        }
    }
    None
}

fn valid_terms(text: &str) -> bool {
    let Some(rest) = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
    else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    !host.is_empty()
        && !host.contains('@')
        && !rest.contains(['?', '#', '\\'])
        && !rest.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_normalizes_and_deduplicates_values_in_order() {
        let mut search = Search::default();
        for value in ["読\0書", "", "読書", "読書  記録", "記録", "読書  記録"] {
            search.push(value);
        }
        assert_eq!(search.finish(), "読書 読書  記録 記録");
    }

    #[test]
    fn search_cuts_the_joined_utf8_prefix() {
        let leading = "a".repeat(189);
        let mut search = Search::default();
        search.push(&leading);
        search.push("本");
        search.push("x");
        assert_eq!(search.finish(), format!("{leading} "));

        let mut search = Search::default();
        search.push(&"本".repeat(180));
        assert_eq!(search.finish(), "本".repeat(64));
    }
}
