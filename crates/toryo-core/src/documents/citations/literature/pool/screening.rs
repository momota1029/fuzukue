//! Count the saved external ID lines against the ledger's decisions dictionary.
use super::*;
use fuzukue_server_protocol::citations::SelectionCounts;

pub(super) fn read(input: &mut Input, id: &str) -> Result<ReviewRow> {
    let path = format!("search/{id}.yaml");
    let ledger = input.read(&path)?;
    let data = yaml(&path, &ledger)?;
    let file = data["ids_file"]
        .as_str()
        .filter(|s| {
            s.strip_prefix("search/")
                .is_some_and(|name| !name.contains(['/', '\\', ':']) && name.ends_with(".txt"))
        })
        .ok_or_else(|| invalid(&path))?;
    let ids = input.read(file)?;
    let empty = serde_yaml::Mapping::new();
    let decisions = match data.get("decisions") {
        None => &empty,
        Some(d) => d.as_mapping().ok_or_else(|| invalid(&path))?,
    };
    let mut counts = SelectionCounts::default();
    let mut seen = BTreeSet::new();
    let mut hash = Sha256::new();
    for external in ids.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if external.len() > 512 || external.starts_with(['{', '[']) {
            return Err(invalid(file));
        }
        if counts.hits > 0 {
            hash.update(b"\n");
        }
        hash.update(external);
        counts.hits += 1;
        counts.duplicates += usize::from(!seen.insert(external));
        let Some(value) = decisions.get(external) else {
            continue;
        };
        // A legacy count measures coverage. Only complete decisions contribute
        // to accepted/rejected totals. Never infer an outcome from a null.
        counts.screened += 1;
        match value["decision"].as_str() {
            Some("include") => {
                if value.get("src").is_some() {
                    required(value, "src", &path)?;
                }
                counts.included += 1;
            }
            Some("exclude")
                if value["reason"]
                    .as_str()
                    .is_some_and(|r| !r.trim().is_empty()) =>
            {
                counts.excluded += 1;
            }
            _ => (),
        }
    }
    for key in decisions.keys() {
        let external = key.as_str().ok_or_else(|| invalid(&path))?;
        counts.outside += usize::from(!seen.contains(external));
    }
    let fp = format!("{:x}", hash.finalize());
    counts.stale = data
        .get("count")
        .is_some_and(|n| n.as_u64() != Some(counts.hits as u64))
        || data
            .get("ids_fp")
            .is_some_and(|s| s.as_str() != Some(&fp[..8]));
    Ok(ReviewRow::Search {
        id: id.to_owned(),
        revision: revision(&format!("{fp}{ledger}")),
        counts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(ids: &str, extra: &str) -> SelectionCounts {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("search")).unwrap();
        fs::write(
            dir.path().join("search/s-b.yaml"),
            format!("ids_file: search/s-b-ids.txt\n{extra}"),
        )
        .unwrap();
        fs::write(dir.path().join("search/s-b-ids.txt"), ids).unwrap();
        let mut input = Input {
            root: dir.path(),
            remaining: 4096,
            files: 5,
        };
        let ReviewRow::Search { counts, .. } = read(&mut input, "s-b").unwrap() else {
            unreachable!()
        };
        counts
    }

    #[test]
    fn external_ids_are_lines_and_decisions_are_keyed_by_id() {
        let c = counts(" W1\r\n\nW2\n", "count: 2\nids_fp: d45b1316\ndecisions:\n  W1: {decision: exclude, reason: unrelated}\n  W2: {decision: include, src: src-beta}");
        assert_eq!(
            (c.screened, c.hits, c.included, c.excluded, c.stale),
            (2, 2, 1, 1, false)
        );
        let c = counts(
            "a\nb\nc\n",
            "decisions: {a: include, c: exclude, outside: include}",
        );
        assert_eq!(
            (c.screened, c.hits, c.outside, c.included, c.excluded),
            (2, 3, 1, 0, 0)
        );
        let c = counts(
            "W2\nW2\nPMID:42\n",
            "count: 2\ndecisions: {W2: {decision: include}, 'PMID:42': null}",
        );
        assert_eq!(
            (c.screened, c.hits, c.duplicates, c.included, c.stale),
            (3, 3, 1, 2, true)
        );
    }
}
