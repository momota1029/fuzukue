use fuzukue_proto::ManuscriptPublication;

use super::*;

const MAX_META_BYTES: usize = 256 * 1024;

#[derive(Default, Serialize)]
pub(super) struct Metadata {
    #[serde(skip)]
    pub(super) title: Option<String>,
    #[serde(skip)]
    pub(super) has_originals: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    summary: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    next: String,
    #[serde(skip_serializing_if = "ManuscriptPublication::is_empty")]
    publication: ManuscriptPublication,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    review_materials: Vec<String>,
}

pub(super) fn is_material(relative: &Path) -> bool {
    if relative.parent().is_some_and(|parent| components(parent).any(|part| {
        matches!(name_key(part.to_str().unwrap()).as_str(), "review" | "reviews" | "review-frozen")
    })) {
        return true;
    }
    // A filename alone is ambiguous in directories used for other deck content.
    if relative.parent().is_some_and(|parent| components(parent).any(|part| {
        matches!(name_key(part.to_str().unwrap()).as_str(),
            "cards" | "reference" | "references" | "reading" | "decisions" | "build" | "output")
    })) {
        return false;
    }
    let name = name_key(stem(relative));
    name.split(['-', '_', '.', ' ']).any(|word| {
        matches!(word, "review" | "reviews" | "referee" | "referees" | "response" | "rebuttal")
            || word == "revision" && (extension(relative, "md") || extension(relative, "txt"))
    })
}

fn previewable(path: &Path) -> bool {
    !text(path).contains(':') && [
        "pdf", "md", "txt", "tex", "bib", "bbl", "toml", "patch", "diff", "yaml", "yml", "json",
    ].iter().any(|ext| extension(path, ext))
}

fn note(plan: &mut Plan, id: &str, path: &Path) {
    plan.warnings.push(LocalizedMessage::new(id, [("path", format!("{path:?}"))]));
}

fn read_metadata(source: &OwnedFd, path: &Path, data: &mut Metadata, plan: &mut Plan) -> Result<()> {
    let mut bytes = Vec::new();
    regular_file(source, path)?.take((MAX_META_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    let table = (bytes.len() <= MAX_META_BYTES).then(|| {
        std::str::from_utf8(&bytes).ok().and_then(|text| toml::from_str::<toml::Table>(text).ok())
    }).flatten();
    let Some(table) = table else {
        note(plan, "tolab-paper-metadata-invalid", path);
        return Ok(());
    };

    for (key, value) in table {
        if key == "journal_targets" {
            if let Some(targets) = value.as_array().and_then(|items| {
                items.iter().map(|item| item.as_str().filter(|s| !s.trim().is_empty()).map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            }) {
                data.publication.journal_targets = targets;
                continue;
            }
        }
        let value = value.as_str().filter(|value| !value.trim().is_empty());
        let field = match key.as_str() {
            "title" if value.is_some() => {
                data.title = value.map(str::to_owned);
                continue;
            }
            "type" if value == Some("paper") => continue,
            "status" => Some(&mut data.status),
            "summary" => Some(&mut data.summary),
            "next" => Some(&mut data.next),
            "journal" => Some(&mut data.publication.journal),
            "arxiv" => Some(&mut data.publication.arxiv),
            "arxiv_submission_date" => Some(&mut data.publication.arxiv_submission_date),
            "doi" => Some(&mut data.publication.doi),
            "bibkey" => Some(&mut data.publication.bibkey),
            _ => None,
        };
        if let (Some(field), Some(value)) = (field, value) {
            *field = value.to_owned();
        } else {
            plan.warnings.push(LocalizedMessage::new("tolab-paper-metadata-key", [
                ("path", format!("{path:?}")), ("key", format!("{key:?}")),
            ]));
        }
    }
    Ok(())
}

pub(super) fn collect(
    source: &OwnedFd, root: &Path, deck: &Path, files: &[&Path], plan: &mut Plan,
) -> Result<Metadata> {
    let mut data = Metadata::default();
    let mut occupied: BTreeMap<_, _> = plan.copies.range(deck.to_owned()..)
        .take_while(|(path, _)| path.starts_with(deck))
        .flat_map(|(path, _)| path.ancestors().take_while(|part| *part != deck))
        .map(|path| (name_key(text(path)), path.to_owned()))
        .collect();

    for path in files {
        let Ok(relative) = path.strip_prefix(root) else { continue };
        let metadata = relative == Path::new("meta.toml");
        if !metadata && !is_material(relative) {
            continue;
        }
        data.has_originals = true;
        let mut target = Path::new("source").join(relative);
        let destination = deck.join(&target);
        if destination.ancestors().take_while(|part| *part != deck).any(|part| {
            occupied.get(&name_key(text(part))).is_some_and(|existing| existing != part)
        }) {
            let hash = digest(text(path).as_bytes());
            target = Path::new("review-materials/legacy").join(&hash[..16]).join(relative);
            note(plan, "tolab-paper-original-relocated", path);
        }
        let destination = deck.join(&target);
        for part in destination.ancestors().take_while(|part| *part != deck) {
            occupied.insert(name_key(text(part)), part.to_owned());
        }
        plan.copies.insert(destination, path.to_path_buf());
        if metadata {
            read_metadata(source, path, &mut data, plan)?;
        } else if previewable(&target) {
            data.review_materials.push(text(&target).to_owned());
        } else {
            note(plan, "tolab-paper-material-unmapped", path);
        }
    }
    Ok(data)
}
