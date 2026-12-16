//! Local reader notes and ordered excerpts. The original day files and the
//! imported excerpts.yaml remain untouched, including annotations and layout.
use super::*;

fn sha(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}

const NOTES: &str = "reviews/comments";
const MAX_NOTE: usize = 64 * 1024;
const SETS: &str = "pool/excerpts.yaml";
const SAVED: &str = "pool/fuzukue-excerpts";

pub(super) fn comments(root: &Path, input: &mut Input<'_>, args: &[String]) -> Result<Json> {
    match args {
        [] => {
            let files = input.list(Path::new(NOTES), "md")?;
            let paths = files
                .iter()
                .map(|p| {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .context("invalid filename")
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(json!({"files":paths}))
        }
        [flag, path] if flag == "--read" => {
            ensure!(
                index::relative(path)
                    && Path::new(path).components().count() == 1
                    && path.ends_with(".md"),
                "expected a comment filename"
            );
            let text = input.read(&Path::new(NOTES).join(path))?;
            Ok(json!({"file":path,"text":text,"sha256":sha(&text)}))
        }
        [flag, file] if flag == "--save" => {
            let text = read(input, file)?;
            ensure!(
                !text.trim().is_empty() && !text.contains('\0') && text.len() <= MAX_NOTE,
                "expected a nonempty comment of at most 64 KiB"
            );
            // A retry with the same content must not duplicate the note.
            let name = format!("note-{}.md", sha(&text));
            let relative = Path::new(NOTES).join(&name);
            let exists = input.read_optional(&relative)?;
            if let Some(old) = &exists {
                ensure!(old == &text, "existing comment differs");
            } else {
                unchanged(root, input)?;
                ledger::create_text(root, &relative, &text)?;
            }
            Ok(json!({"file":name,"created":exists.is_none(),"sha256":sha(&text)}))
        }
        _ => bail!("expected comments [--read NAME.md | --save FILE]"),
    }
}

#[derive(Deserialize, Serialize, Clone, Default)]
struct Choice {
    id: String,
    #[serde(default)]
    items: Vec<String>,
    #[serde(default)]
    dropped: Vec<String>,
}

impl Choice {
    fn check(&self) -> Result<()> {
        valid_id(&self.id)?;
        let mut seen = BTreeSet::new();
        ensure!(
            self.items.len() + self.dropped.len() <= 40_000,
            "too many items"
        );
        for item in self.items.iter().chain(&self.dropped) {
            valid_id(item)?;
            ensure!(seen.insert(item), "duplicate or overlapping selection");
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    origin: String,
    selection: Choice,
}

fn selection_path(id: &str) -> PathBuf {
    Path::new(SAVED).join(format!("{}.json", sha(id)))
}

fn revision(set: &Selection) -> Result<String> {
    Ok(sha(serde_json::to_vec(set)?))
}

fn read_sets(input: &mut Input<'_>) -> Result<BTreeMap<String, Selection>> {
    let mut result = BTreeMap::new();
    if let Some(text) = input.read_optional(Path::new(SETS))? {
        let value = input.parse_yaml(&text)?.value;
        if !value.is_null() {
            for row in value.as_sequence().context("expected a list of excerpts")? {
                let choice: Choice = serde_yaml::from_value(row.clone())?;
                choice.check()?;
                let origin = sha(serde_yaml::to_string(row)?);
                ensure!(
                    result
                        .insert(
                            choice.id.clone(),
                            Selection {
                                origin,
                                selection: choice
                            }
                        )
                        .is_none(),
                    "duplicate excerpt"
                );
            }
        }
    }
    Ok(result)
}

fn overlay(
    input: &mut Input<'_>,
    path: &Path,
    sets: &mut BTreeMap<String, Selection>,
) -> Result<Option<String>> {
    let Some(raw) = input.read_optional(path)? else {
        return Ok(None);
    };
    let saved: Selection = serde_yaml::from_value(input.parse_yaml(&raw)?.value)?;
    saved.selection.check()?;
    ensure!(
        serde_json::to_string_pretty(&saved)? + "\n" == raw,
        "manually edited excerpt, preserve changes before continuing"
    );
    let id = &saved.selection.id;
    ensure!(path == selection_path(id), "excerpt filename mismatch");
    let source = sets.get(id).map(|s| s.origin.as_str()).unwrap_or("new");
    ensure!(
        source == saved.origin,
        "original excerpt changed, review both versions"
    );
    sets.insert(id.clone(), saved);
    Ok(Some(raw))
}

pub(super) fn excerpt(root: &Path, input: &mut Input<'_>, args: &[String]) -> Result<Json> {
    let mut sets = read_sets(input)?;
    if args.is_empty() {
        for path in input.list(Path::new(SAVED), "json")? {
            overlay(input, &path, &mut sets)?.context("missing excerpt")?;
        }
        let rows=sets.iter().map(|(id,s)|json!({"id":id,"items":s.selection.items.len(),"dropped":s.selection.dropped.len()})).collect::<Vec<_>>();
        return Ok(json!({"excerpts":rows}));
    }
    let [action, id, rest @ ..] = args else {
        bail!("expected excerpt show|create|add|drop ID")
    };
    valid_id(id)?;
    let path = selection_path(id);
    let old = overlay(input, &path, &mut sets)?;
    let mut set = match action.as_str() {
        "create" => {
            ensure!(!sets.contains_key(id), "excerpt already exists");
            Selection {
                origin: "new".into(),
                selection: Choice {
                    id: id.clone(),
                    ..Default::default()
                },
            }
        }
        "show" | "add" | "drop" => sets.remove(id).context("unknown excerpt")?,
        _ => bail!("unknown excerpt operation"),
    };
    let requested=match (action.as_str(),rest){
        ("show",[])=>return Ok(json!({"revision":revision(&set)?,"excerpt":set.selection})),
        ("create",items)=>items,
        ("add"|"drop",[flag,expected,items @ ..]) if flag=="--expected" && !items.is_empty()=>{
            ensure!(revision(&set)?==*expected,"excerpt changed, retry");
            items
        }
        _=>bail!("expected excerpt show ID | create ID [ITEM...] | add|drop ID --expected SHA256 ITEM..."),
    };
    ensure!(requested.len() <= 1000, "at most 1000 changes");
    let mut known = BTreeSet::new();
    if !requested.is_empty() {
        for row in read_yaml(input, Path::new("pool/items.yaml"))?
            .value
            .as_sequence()
            .context("expected item list")?
        {
            let id = id_field(row.as_mapping().context("expected item")?, "id")?;
            ensure!(known.insert(id), "duplicate item ID");
        }
    }
    let mut batch = BTreeSet::new();
    for id in requested {
        ensure!(
            batch.insert(id) && known.contains(id),
            "unknown or repeated item"
        );
    }
    let previous = revision(&set)?;
    let (to, from) = if action == "drop" {
        (&mut set.selection.dropped, &mut set.selection.items)
    } else {
        (&mut set.selection.items, &mut set.selection.dropped)
    };
    from.retain(|id| !batch.contains(id));
    let present = to.iter().collect::<BTreeSet<_>>();
    let added = requested
        .iter()
        .filter(|id| !present.contains(*id))
        .cloned()
        .collect::<Vec<_>>();
    to.extend(added);
    set.selection.check()?;
    let version = revision(&set)?;
    let changed = previous != version || action == "create";
    if changed {
        let data = serde_yaml::to_value(&set)?;
        let text = serde_json::to_string_pretty(&set)? + "\n";
        unchanged(root, input)?;
        ledger::publish(root, &path, old.map(|s| (s, text)), data)?;
    }
    Ok(json!({"revision":version,"changed":changed,"excerpt":set.selection}))
}
