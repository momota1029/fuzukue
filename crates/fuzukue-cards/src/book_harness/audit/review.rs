//! Old Book card vocabulary, review evidence hashes, and read-only reconciliation.
use super::*;
use walkdir::WalkDir;
mod batches;
mod trial;
pub(super) use self::{batches::batches, trial::trial};

pub(super) struct Item {
    pub meta: Json,
    pub body: String,
    pub sections: BTreeMap<&'static str, String>,
    pub file_sha256: String,
    repeated_sections: BTreeSet<&'static str>,
    pub fp: String,
}

pub(super) fn section_key(kind: &str, name: &str) -> Option<&'static str> {
    let key = match (kind, name.trim().to_lowercase().as_str()) {
        (_, "本文" | "body" | "body (imported text)") => "body",
        ("A1", "定義" | "definition") => "definition",
        ("A1", "前提" | "premises") => "premise",
        ("A1", "記法" | "notation") => "notation",
        ("A1", "注意" | "caution") => "caution",
        ("A2", "仮定" | "hypotheses") => "hypotheses",
        ("A2", "結論" | "conclusion") => "conclusion",
        ("A2", "量化子" | "quantifiers") => "quantifiers",
        ("A2", "境界の場合" | "boundary cases") => "boundary",
        ("A2", "備考" | "remarks") => "remarks",
        ("A2", "使いどころ" | "when to use it") => "application",
        ("A3", "方針" | "plan") => "plan",
        ("A3", "段階" | "steps") => "steps",
        ("A3", "境界の場合の確認" | "boundary check") => "boundary-check",
        ("A3", "使った仮定" | "hypotheses used") => "used-hyps",
        ("A3", "証明の概略" | "proof outline") => "overview",
        ("A3", "証明の手筋" | "proof technique") => "pattern",
        ("A4", "設定" | "setting") => "setting",
        ("A4", "確認" | "verification") => "verification",
        ("A4", "何が分かるか" | "what it shows") => "lesson",
        ("A5", "問" | "question") | ("B1", "問い" | "question") => "question",
        ("A5", "解答" | "solution") => "solution",
        ("A5", "使う主張" | "claims used") => "uses",
        ("A6", "規約" | "convention") => "convention",
        ("A6", "適用範囲" | "scope") => "scope",
        ("A6", "例外の宣言のしかた" | "declaring exceptions") => "exceptions",
        ("B1", "なぜ自然か" | "why natural") => "why",
        ("B1", "次に導くもの" | "leads to") => "leads",
        ("B2", "済んだこと" | "done") => "done",
        ("B2", "足りないこと" | "missing") => "missing",
        ("B2", "次にすること" | "next") => "next",
        ("B3", "後で示すこと" | "to be shown later") => "later",
        ("B3", "今は使わない旨" | "not used yet") => "no-use",
        ("B4", "確立したこと" | "established") => "established",
        ("B4", "残ったこと" | "left open") => "left",
        ("B5", "問いと終点" | "question and endpoint") => "endpoint",
        ("B5", "前提とする既知事実" | "assumed known results") => "known",
        ("B5", "規約" | "conventions") => "conventions",
        ("B5", "想定する読者" | "intended reader") => "reader",
        ("C1", "書誌" | "bibliography") => "biblio",
        ("C1", "版・ハッシュ" | "edition and hash") => "edition",
        ("C1", "頁対応" | "page map") => "pages",
        ("C2", "原著との差" | "difference from the source") => "difference",
        ("C2", "残る義務" | "remaining obligations") => "duty",
        ("D1", "所見" | "finding") => "finding",
        ("D1", "修復" | "repair") => "repair",
        ("D1", "再確認の範囲" | "recheck scope") => "recheck",
        _ => return None,
    };
    Some(key)
}

impl Item {
    fn read(file: &Path) -> Result<Self> {
        let raw = bytes(file)?;
        let file_sha256 = digest(&raw);
        let source = std::str::from_utf8(&raw)?
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        let (header, body) =
            crate::split_frontmatter(&source).context("missing Book card front matter")?;
        let mut meta: Json = serde_yaml::from_str(header)?;
        // Legacy YAML emits an eight-character fingerprint such as 12e45678
        // as plain text. YAML 1.2 treats it as scientific notation. Recover
        // the exact scalar only in the anchors map and only for this spelling.
        if let Some(pins) = meta.get_mut("anchors").and_then(Json::as_object_mut) {
            if pins.values().any(|pin| !pin.is_string()) {
                #[derive(serde::Deserialize)]
                struct LexicalPins {
                    anchors: BTreeMap<String, String>,
                }
                let raw = serde_yaml::from_str::<LexicalPins>(header)?;
                for (id, value) in raw.anchors {
                    if value.len() == 8
                        && value.split_once('e').is_some_and(|(a, b)| {
                            !a.is_empty()
                                && !b.is_empty()
                                && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
                        })
                    {
                        pins.insert(id, Json::String(value));
                    }
                }
            }
        }
        let kind = string(&meta, "kind")?;
        let mut sections = BTreeMap::new();
        let mut repeated_sections = BTreeSet::new();
        for (name, text) in crate::markdown::card_sections(body) {
            if let Some(key) = section_key(kind, name) {
                // Old Book fingerprints use the last occurrence of a heading,
                // including its translated aliases. Flag ambiguity in the ledger.
                if sections.insert(key, text.trim().to_owned()).is_some() {
                    repeated_sections.insert(key);
                }
            }
        }
        let mut version = format!("{kind}\n{}", meta["variant"].as_str().unwrap_or(""));
        for (key, text) in &sections {
            if !matches!(
                *key,
                "remarks" | "caution" | "why" | "application" | "overview" | "pattern"
            ) {
                version.push_str(&format!(
                    "\n{key}:{}",
                    text.split_whitespace().collect::<Vec<_>>().join(" ")
                ));
            }
        }
        Ok(Self {
            meta,
            body: body.to_owned(),
            sections,
            file_sha256,
            repeated_sections,
            fp: digest(version.as_bytes()),
        })
    }
    pub fn kind(&self) -> &str {
        self.meta["kind"].as_str().unwrap_or_default()
    }
    pub fn field(&self, key: &str) -> &str {
        self.sections.get(key).map_or("", String::as_str)
    }
    pub fn refs(&self, key: &str) -> Result<Vec<&str>> {
        strings(list(&self.meta, key)?)
    }
    fn targets(&self) -> Result<BTreeSet<&str>> {
        let mut out = BTreeSet::new();
        for key in ["requires", "between"] {
            out.extend(self.refs(key)?);
        }
        for key in ["proves", "illustrates"] {
            if let Some(id) = self.meta[key].as_str() {
                out.insert(id);
            }
        }
        for row in list(&self.meta, "maps_to")? {
            out.insert(string(row, "card")?);
        }
        Ok(out)
    }
}

pub(super) struct Book<'a> {
    pub deck: &'a Path,
    pub route: &'a Route,
    pub items: BTreeMap<String, Item>,
    pub proof: BTreeMap<String, String>,
}

impl<'a> Book<'a> {
    pub fn load(root: &Path, deck: &'a Path, route: &'a Route) -> Result<Self> {
        let mut items = BTreeMap::new();
        for (id, card) in &route.graph.cards {
            let path = workspace_paths::resolve(root, deck, &card.path)?;
            let value = Item::read(&path)?;
            ensure!(
                value.file_sha256 == route.revisions[id],
                "card changed while reading {id}"
            );
            items.insert(id.clone(), value);
        }
        // Mapping, finding and source files are deliberately outside the
        // reader's public graph. Only evaluation commands need them.
        let mut private = vec![deck.join("src")];
        for area in ["map", "finding"] {
            private.push(deck.join("route").join(&route.slug).join(area));
        }
        for dir in private {
            if !dir.try_exists()? {
                continue;
            }
            ensure!(
                workspace_paths::resolve(root, deck, &dir)? == dir,
                "use original private directory"
            );
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let file = entry.path();
                if file.extension().is_none_or(|e| e != "md") || entry.file_name() == "README.md" {
                    continue;
                }
                let value = Item::read(&file)?;
                let id = string(&value.meta, "id")?.to_owned();
                ensure!(
                    valid_id(&id) && items.insert(id.clone(), value).is_none(),
                    "invalid or duplicate private ID {id}"
                );
            }
        }
        let mut proof = BTreeMap::new();
        let mut owners = BTreeSet::new();
        for (id, item) in &items {
            if item.kind() != "A3" {
                continue;
            }
            let Some(target) = item.meta["proves"].as_str() else {
                continue;
            };
            if item.meta["owner"] == true {
                ensure!(owners.insert(target), "multiple owner proofs for {target}");
                proof.insert(target.to_owned(), id.clone());
            } else {
                proof.entry(target.to_owned()).or_insert_with(|| id.clone());
            }
        }
        Ok(Self {
            deck,
            route,
            items,
            proof,
        })
    }

    pub fn placed(&self) -> Result<BTreeSet<&str>> {
        let mut ids = BTreeSet::new();
        for id in self
            .route
            .sections
            .iter()
            .flat_map(|section| &section.cards)
        {
            ensure!(self.items.contains_key(id), "unknown placed card {id}");
            ids.insert(id.as_str());
            if let Some(proof) = self.proof.get(id) {
                ids.insert(proof);
            }
        }
        Ok(ids)
    }

    fn version(&self, id: &str, kind: &str) -> Result<String> {
        let card = self
            .items
            .get(id)
            .with_context(|| format!("missing evidence {id}"))?;
        let mut fields = card.meta.clone();
        fields
            .as_object_mut()
            .context("invalid review metadata")?
            .retain(|k, _| {
                if kind == "math" {
                    matches!(
                        k.as_str(),
                        "requires"
                            | "references"
                            | "proves"
                            | "owner"
                            | "illustrates"
                            | "conventions"
                            | "well_defined"
                    )
                } else {
                    !matches!(k.as_str(), "status" | "reviews" | "anchors")
                }
            });
        let text = if kind == "math" { &card.fp } else { &card.body };
        let owner = self
            .proof
            .get(id)
            .filter(|_| matches!(card.kind(), "A1" | "A2" | "A5"));
        Ok(digest(
            legacy_json(&json!([text, fields, owner])).as_bytes(),
        ))
    }

    fn mapping(&self, item: &Item) -> Result<BTreeSet<&str>> {
        let mut full = BTreeSet::new();
        if item.kind() == "C2" {
            for id in item.targets()? {
                let Some((id, c)) = self.items.get_key_value(id) else {
                    continue;
                };
                if !c.kind().starts_with(['A', 'B']) {
                    continue;
                }
                full.insert(id.as_str());
                if let Some(target) = c.meta["proves"].as_str() {
                    full.insert(target);
                }
                if let Some(proof) = self.proof.get(id) {
                    full.insert(proof.as_str());
                }
            }
        }
        Ok(full)
    }

    fn entry(&self, id: &str, kind: &str, refs: &BTreeSet<&str>) -> Result<Json> {
        let card = self.items.get(id).context("unknown target")?;
        let mut entry = json!({"id":id,"fp":&card.fp[..8],"file_sha256":card.file_sha256,
            "evidence_version":self.version(id,kind)?,"context_versions":{}});
        for key in refs {
            entry["context_versions"][key] = json!(self.version(key, kind)?);
        }
        if kind == "math" {
            if let Some(owner) = self.proof.get(id) {
                entry["owner_proof"] = json!({"id":owner,"version":self.version(owner,kind)?});
            }
        } else {
            let mut anchors = card.targets()?;
            if let Some(stored) = card.meta["anchors"].as_object() {
                anchors.extend(stored.keys().map(String::as_str));
            }
            entry["anchor_versions"] = json!({});
            for target in anchors {
                let current = self.items.get(target);
                entry["anchor_versions"][target] = json!({"stored":card.meta["anchors"][target],"current":current.map(|c|&c.fp[..8]),
                    "version":current.map(|_|self.version(target,kind)).transpose()?});
            }
            entry["source_versions"] = json!({});
            for row in list(&card.meta, "sources")? {
                let source = string(row, "src")?;
                let source_meta = self
                    .items
                    .get(source)
                    .filter(|c| c.kind() == "C1")
                    .map(|c| &c.meta)
                    .unwrap_or(&Json::Null);
                entry["source_versions"][source] =
                    json!({"edition":source_meta["edition"],"sha256":source_meta["sha256"]});
            }
        }
        Ok(entry)
    }
}

fn targets(root: &Path, file: &str) -> Result<Vec<String>> {
    let body = String::from_utf8(bytes(&path(root, file)?)?)?;
    let ids = body
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    ensure!(
        !ids.is_empty() && ids.iter().collect::<BTreeSet<_>>().len() == ids.len(),
        "choose distinct targets"
    );
    Ok(ids)
}

fn compare(book: &Book, dir: &Path, expected: Option<&[String]>) -> Result<Json> {
    let packets = frozen::packets(dir)?;
    let kind = string(&packets[0].data, "kind")?;
    ensure!(
        matches!(kind, "math" | "output") && packets[0].data["route"] == book.route.slug,
        "wrong kind or route"
    );
    let mut changes = BTreeMap::new();
    let mut ids = BTreeSet::new();
    let mut bytes_changed = Vec::new();
    let mut history = BTreeMap::new();
    let mut repeated = BTreeMap::new();
    let marker = Regex::new(r"(?m)^<!-- REVIEW ([a-z0-9-]+) fingerprint ([0-9a-f]+) -->\n")?;
    for packet in &packets {
        let rows = array(&packet.data, "cards")?;
        let mut block_ids = Vec::new();
        for hit in marker.captures_iter(&packet.cards) {
            let raw = &packet.cards[hit.get(0).unwrap().end()..];
            let (front, _) = crate::split_frontmatter(raw).context("missing review metadata")?;
            let fields: Json = serde_yaml::from_str(front)?;
            ensure!(
                fields["id"] == hit[1]
                    && fields.get("reviews").is_none()
                    && fields.get("status").is_none(),
                "review identity or blinding mismatch"
            );
            block_ids.push((hit[1].to_owned(), hit[2].to_owned()));
        }
        ensure!(block_ids.len() == rows.len(), "incomplete REVIEW blocks");
        for (entry, (block, fp)) in rows.iter().zip(block_ids) {
            let id = string(entry, "id")?;
            ensure!(
                id == block && entry["fp"] == fp,
                "REVIEW marker does not match manifest"
            );
            ids.insert(id.to_owned());
            let Some(card) = book.items.get(id) else {
                changes.insert(id, vec![id.to_owned()]);
                continue;
            };
            if !card.repeated_sections.is_empty() {
                repeated.insert(id, &card.repeated_sections);
            }
            if entry["file_sha256"] != card.file_sha256 {
                bytes_changed.push(id);
            }
            let context = entry["context_versions"]
                .as_object()
                .context("unversioned review context")?;
            let mut deps = context.keys().map(String::as_str).collect::<BTreeSet<_>>();
            let mut delta = BTreeSet::new();
            deps.retain(|key| {
                let ok = book.items.contains_key(*key);
                if !ok {
                    delta.insert(key.to_string());
                }
                ok
            });
            if kind == "output" {
                for source in book.mapping(card)? {
                    if !deps.contains(source) {
                        delta.insert(source.to_owned());
                    }
                }
            }
            let live = book.entry(id, kind, &deps)?;
            if live["fp"] != entry["fp"]
                || live["evidence_version"] != entry["evidence_version"]
                || live["owner_proof"] != entry["owner_proof"]
            {
                delta.insert(id.to_owned());
            }
            for field in ["context_versions", "anchor_versions", "source_versions"] {
                let mut keys = BTreeSet::new();
                for side in [entry, &live] {
                    if let Some(items) = side[field].as_object() {
                        keys.extend(items.keys());
                    }
                }
                for key in keys {
                    if live[field][key] != entry[field][key] {
                        delta.insert(key.clone());
                    }
                }
            }
            if !delta.is_empty() {
                changes.insert(id, delta.into_iter().collect());
            }
            let mut counts = BTreeMap::<&str, usize>::new();
            for record in list(&card.meta, "reviews")? {
                if record["kind"] != kind {
                    continue;
                }
                let status = if record["fp"] == entry["fp"] {
                    "same_fingerprint"
                } else {
                    "other_fingerprint"
                };
                *counts.entry(status).or_default() += 1;
            }
            history.insert(id, counts);
        }
    }
    if let Some(expected) = expected {
        ensure!(
            ids == expected.iter().cloned().collect(),
            "review selection differs from expected cards"
        );
    }
    Ok(
        json!({"route":book.route.slug,"kind":kind,"packets":packets.len(),"checked":ids.len(),"changed":changes,
        "repeated_sections":repeated,"file_bytes_changed":bytes_changed,"history":history,"ok":changes.is_empty(),"approval_granted":false}),
    )
}

pub(super) fn ledger(root: &Path, book: &Book, args: &[String]) -> Result<bool> {
    let [flag, name, rest @ ..] = args else {
        bail!("{USAGE}")
    };
    ensure!(flag == "--input", "{USAGE}");
    let ids = match rest {
        [] => None,
        [key, file] if key == "--cards-file" => Some(targets(root, file)?),
        _ => bail!("{USAGE}"),
    };
    let report = compare(book, &folder(root, name)?, ids.as_deref())?;
    write_json(&report)?;
    Ok(report["ok"] == true)
}
