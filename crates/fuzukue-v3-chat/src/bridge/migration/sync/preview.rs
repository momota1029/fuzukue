//! Read-only TeX projection for an editor that keeps TeX on disk.
//! This never starts a migration or opens generated files for writing.
use super::super::book::{Book, Leaf};
use super::{files, patch, *};
use base64::{engine::general_purpose::STANDARD, Engine};

#[derive(Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Format {
    #[default]
    Source,
    Pdf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    root: PathBuf,
    path: String,
    action: String,
    #[serde(default)]
    buffers: BTreeMap<String, String>,
    #[serde(default)]
    format: Format,
}

pub(super) fn preview(request: Value) -> Result<Value> {
    let Preview {
        root,
        path,
        action,
        buffers,
        format,
    } = serde_json::from_value(request)?;
    ensure!(
        action == "preview" && ends(&path, ".tex"),
        "TeX ファイルを開いてください"
    );
    let root = root.canonicalize()?;
    let project = Project {
        label: String::new(),
        private: root.join(".state"),
        root,
        library: None,
    };
    project.resolve(&path)?;
    ensure!(
        buffers.len() <= 512
            && buffers.values().map(String::len).sum::<usize>() <= MANUSCRIPT_BYTES,
        "プレビューに送る変更は合計 4 MiB までです"
    );
    for (key, text) in &buffers {
        ensure!(
            [".tex", ".sty", ".cls", ".def", ".bib", ".inc"]
                .iter()
                .any(|s| ends(key, s))
                && !text.contains('\0')
                && files::dependency(&project, key)?.is_file(),
            "原稿の編集内容を読み取れません: {key}"
        );
    }
    let (entry, mut book) = Book::preview(&project, path, &buffers)?;
    book.load_media(&project, &entry, true, &[])?;
    let mut texts = BTreeMap::new();
    let leaves: Vec<Leaf> = book.leaves.clone();
    let inclusions = std::mem::take(&mut book.inclusions);
    for part in leaves.iter().chain(inclusions.iter().map(|(site, _)| site)) {
        if !texts.contains_key(&part.path) {
            let text = match buffers.get(&part.path) {
                Some(s) => s.clone(),
                None => project.tex(&part.path)?,
            };
            texts.insert(part.path.clone(), text);
        }
    }
    let manifest = book.manifest(&entry);
    for (name, text) in &texts {
        ensure!(
            manifest["inputs"][name] == stamp(text),
            "読み込み中に原稿が変更されました"
        );
    }
    let inputs: Vec<_> = ["inputs", "media"]
        .into_iter()
        .flat_map(|field| {
            manifest[field]
                .as_object()
                .into_iter()
                .flat_map(|m| m.keys())
        })
        .map(String::as_str)
        .chain(
            manifest["awaiting_inputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .collect();
    let assets = book.media.files.clone();
    let outputs = Outputs::new(&entry, "")?;
    let mut files = BTreeMap::new();
    if !book.bib.is_empty() {
        files.insert(outputs.bibliography.clone(), book.bib.clone());
    }
    let draft = outputs.draft.clone();
    let (_, source, report) =
        project.convert_book(&entry, String::new(), outputs, book, None, None)?;
    let pending = report["project"]["pending"].as_array().map_or(0, Vec::len);
    let literal_commands = report["literal_commands"]["total"].as_u64().unwrap_or(0);
    let raw = report["math"]["formulas"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["reason"].is_string())
        .count();
    if format == Format::Pdf {
        use fuzukue_v3::{layout::Composer, yumark_images::measure_attachments};
        measure_attachments(
            &source,
            &mut files,
            &assets,
            super::super::reference::pdf_figure_size,
        );
        let bytes =
            Composer::default().export_with_images(&draft, &source, &files, "pdf", |names| {
                names
                    .iter()
                    .map(|name| {
                        // Resolve exclusively from this projection, including figures
                        // on pages that have never been displayed in an editor.
                        let bytes = assets
                            .get(name)
                            .with_context(|| format!("図が見つかりません: {name}"))?;
                        Ok((name.clone(), STANDARD.encode(bytes)))
                    })
                    .collect()
            })?;
        return Ok(json!({
            "status":"preview", "entry":entry, "inputs":inputs,
            "pdf":STANDARD.encode(bytes), "pending":pending, "raw":raw,
            "literal_commands":literal_commands
        }));
    }
    let images: BTreeMap<_, _> = assets
        .into_iter()
        .map(|(name, bytes)| (name, STANDARD.encode(bytes)))
        .collect();
    let notation = fuzukue_v3::math::for_composer(&fuzukue_v3::layout::normalize(&source));
    // A very large edit may exceed the token alignment budget. Its preview
    // remains useful even if it has no reliable forward/inverse search.
    let mut positions = patch::positions(&notation, &texts, &leaves, &report).unwrap_or_default();
    positions.contacts(&notation.text, &texts, &leaves, &entry);
    let includes = positions.include_targets(&inclusions);
    files.insert(leaf(&draft).to_owned(), notation.text);
    Ok(json!({
        "status":"preview", "entry":entry, "draft":draft, "inputs":inputs,
        "files":files, "images":images, "originals":texts, "spans":positions.spans,
        "pending":pending, "raw":raw, "commands":positions.commands, "includes":includes,
        "literal_commands":literal_commands
    }))
}
