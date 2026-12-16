//! Tools operating exclusively on frozen review packets.
use super::*;

pub(super) struct Packet {
    pub data: Json,
    pub manifest: String,
    pub cards: String,
}

impl Packet {
    fn read(dir: &Path) -> Result<Self> {
        ensure!(
            dir.symlink_metadata()?.is_dir(),
            "expected packet directory"
        );
        let raw = bytes(&dir.join("manifest.json"))?;
        let data: Json = serde_json::from_slice(&raw)?;
        let cards = bytes(&dir.join("cards.md"))?;
        ensure!(
            digest(&cards) == string(&data, "cards_sha256")?,
            "frozen cards changed"
        );
        if let Some(hash) = data.get("anchors_sha256") {
            ensure!(
                hash.as_str() == Some(&digest(&bytes(&dir.join("anchors.md"))?)),
                "frozen anchors changed"
            );
        }
        Ok(Self {
            data,
            manifest: digest(&raw),
            cards: String::from_utf8(cards)?,
        })
    }
}

pub(super) fn packets(dir: &Path) -> Result<Vec<Packet>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if let Some(digits) = name.strip_prefix("packet-") {
            let number = digits.parse::<usize>()?;
            ensure!(
                digits == format!("{number:02}") && files.insert(number, entry.path()).is_none(),
                "duplicate or invalid packet folder"
            );
        }
    }
    ensure!(!files.is_empty(), "missing frozen input packets");
    let mut result = Vec::new();
    let mut same = None;
    let mut rows = BTreeSet::new();
    for (i, (number, dir)) in files.iter().enumerate() {
        let packet = Packet::read(dir)?;
        let meta = &packet.data;
        let set = (
            string(meta, "route")?.to_owned(),
            string(meta, "kind")?.to_owned(),
        );
        ensure!(
            same.get_or_insert_with(|| set.clone()) == &set,
            "mixed packet sets"
        );
        ensure!(
            *number == i + 1
                && meta["packet"].as_u64() == Some(*number as u64)
                && meta["of"].as_u64() == Some(files.len() as u64),
            "incomplete or misnumbered packets"
        );
        let entries = array(meta, "cards")?;
        ensure!(!entries.is_empty(), "empty review packet");
        for entry in entries {
            let id = string(entry, "id")?;
            ensure!(
                valid_id(id) && rows.insert(id.to_owned()),
                "invalid or repeated review target {id}"
            );
        }
        result.push(packet);
    }
    Ok(result)
}

pub(super) fn view(root: &Path, name: &str) -> Result<bool> {
    const MARK: &str = "§TF§";
    let packet = Packet::read(&folder(root, name)?)?;
    ensure!(
        !packet.cards.contains(MARK),
        "reserved abbreviation already present"
    );
    let rows = Regex::new(r"(?m)^\\mathrm\{[TF]\}(?: & \\mathrm\{[TF]\})+(?: \\\\)?$")?;
    let cells = Regex::new(r"\\mathrm\{([TF])\}")?;
    let mut count = 0usize;
    let small = rows.replace_all(&packet.cards, |m: &regex::Captures<'_>| {
        count += 1;
        let mut encoded = MARK.to_owned();
        for cell in cells.captures_iter(&m[0]) {
            encoded.push_str(&cell[1]);
        }
        if m[0].ends_with(r"\\") {
            encoded.push_str(r" \\");
        }
        encoded
    });
    let recovered =
        Regex::new(r"§TF§([TF]{2,})")?.replace_all(&small, |m: &regex::Captures<'_>| {
            m[1].chars()
                .map(|c| format!(r"\mathrm{{{c}}}"))
                .collect::<Vec<_>>()
                .join(" & ")
        });
    ensure!(recovered == packet.cards, "truth row round-trip mismatch");
    eprintln!("verified rows in compact notation: {count}");
    if count > 0 {
        println!(
            "{}\n",
            r"Notation in this view only: §TF§TFT means \mathrm{T} & \mathrm{F} & \mathrm{T}. All rows and columns preserved."
        );
    }
    emit(None, small.as_bytes())?;
    Ok(true)
}

pub(super) fn exposure(root: &Path, input: &str, args: &[String]) -> Result<bool> {
    let changed = match args {
        [] => &[][..],
        [flag, ids @ ..] if flag == "--changed" && !ids.is_empty() => ids,
        _ => bail!("{USAGE}"),
    };
    let frozen = packets(&folder(root, input)?)?;
    let mut groups = Vec::new();
    let mut reads = BTreeMap::<&str, BTreeSet<&str>>::new();
    for packet in &frozen {
        ensure!(packet.data["kind"] == "math", "expected a math input");
        let mut group = BTreeSet::new();
        for entry in array(&packet.data, "cards")? {
            let id = string(entry, "id")?;
            group.insert(id);
            let refs = entry["context_versions"]
                .as_object()
                .context("missing frozen contexts")?;
            for source in refs.keys().map(String::as_str).chain([id]) {
                reads.entry(source).or_default().insert(id);
            }
            if !entry["owner_proof"].is_null() {
                reads
                    .entry(string(&entry["owner_proof"], "id")?)
                    .or_default()
                    .insert(id);
            }
        }
        groups.push(group);
    }
    let mut impacted = BTreeSet::new();
    for key in changed {
        impacted.extend(
            reads
                .get(key.as_str())
                .with_context(|| format!("unknown evidence {key}"))?,
        );
    }
    let mut reports = Vec::new();
    for (i, ids) in groups.iter().enumerate() {
        let all = ids
            .iter()
            .flat_map(|id| reads[id].iter().copied())
            .collect::<BTreeSet<_>>();
        reports.push(json!({"packet":i+1,"review":ids.len(),"other_rows":all.difference(ids).count(),"affected":ids.intersection(&impacted).collect::<Vec<_>>() }));
    }
    let counts = reads
        .iter()
        .map(|(id, rows)| (*id, rows.len()))
        .collect::<BTreeMap<_, _>>();
    write_json(
        &json!({"route":frozen[0].data["route"],"review":groups.iter().map(BTreeSet::len).sum::<usize>(),"affected":impacted.len(),"packets":reports,"exposure":counts}),
    )?;
    Ok(true)
}

pub(super) fn omission(root: &Path, packet: &str, args: &[String]) -> Result<bool> {
    let [a, share, b, pairs, c, plan, d, out] = args else {
        bail!("{USAGE}")
    };
    ensure!(
        a == "--share" && b == "--pairs" && c == "--plan" && d == "--out",
        "{USAGE}"
    );
    let dir = folder(root, packet)?;
    let share = folder(root, share)?;
    let out = new_dir(root, out, &[&share, &dir])?;
    let packet = Packet::read(&dir)?;
    ensure!(
        packet.data["kind"] == "output",
        "expected a frozen output review"
    );
    let rows = array(&packet.data, "cards")?
        .iter()
        .map(|entry| string(entry, "id"))
        .collect::<Result<BTreeSet<_>>>()?;
    let mut wanted = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut current = None;
    for line in packet.cards.lines() {
        if line.starts_with("<!-- ") {
            current = line
                .strip_prefix("<!-- REVIEW ")
                .and_then(|s| s.split_once(" fingerprint "))
                .map(|(id, _)| id);
            if let Some(id) = current {
                ensure!(valid_id(id) && seen.insert(id), "duplicate review block");
            }
        } else if line == "scope_audit: OUT" {
            if let Some(id) = current {
                wanted.insert(id);
            }
        }
    }
    let plan = json_file(&path(root, plan)?)?;
    let items = plan.as_object().context("expected an OUT row map")?;
    ensure!(
        !wanted.is_empty()
            && wanted.is_subset(&rows)
            && wanted == items.keys().map(String::as_str).collect(),
        "supply exactly the frozen OUT rows"
    );
    let mut pins = BTreeMap::new();
    let text = String::from_utf8(bytes(&path(root, pairs)?)?)?;
    for line in text.lines() {
        let pieces = line.split_whitespace().collect::<Vec<_>>();
        ensure!(
            pieces.len() == 2 && sha(pieces[1]) && pins.insert(pieces[0], pieces[1]).is_none(),
            "invalid or duplicate proof pin"
        );
    }
    let mut copies = BTreeMap::new();
    let mut stored = BTreeMap::new();
    for (id, substitutes) in items {
        let mut distinct = BTreeSet::new();
        let values = substitutes.as_array().context("expected substitute list")?;
        ensure!(!values.is_empty(), "empty substitute list for {id}");
        for key in strings(values)? {
            ensure!(
                valid_id(key) && distinct.insert(key),
                "invalid or repeated substitute {key}"
            );
            if stored.contains_key(key) {
                continue;
            }
            let pin = pins.get(key).context("unlisted substitute")?;
            let name = format!("{key}.md");
            let raw = bytes(&share.join(&name))?;
            ensure!(digest(&raw) == **pin, "changed substitute {key}");
            let header = format!("id: {key}");
            ensure!(
                std::str::from_utf8(&raw)?
                    .lines()
                    .any(|line| line == header),
                "wrong substitute {key}"
            );
            stored.insert(key, *pin);
            copies.insert(name, raw);
        }
    }
    let record = json!({"manifest":packet.manifest,"cards":packet.data["cards_sha256"],"substitutes":plan,"excerpts":stored});
    let mut buffer = serde_json::to_vec_pretty(&record)?;
    buffer.push(b'\n');
    fs::create_dir(&out)?;
    for (name, data) in copies {
        emit(Some(&out.join(name)), &data)?;
    }
    emit(Some(&out.join("supplement.json")), &buffer)?;
    write_json(&json!({"rows":wanted.len(),"excerpts":stored.len(),"sha256":digest(&buffer)}))?;
    Ok(true)
}
