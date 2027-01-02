//! Drafts preserve the source revision of a whole document or a selected section.
//! Only the project host reads files. The converter sees relative names, not filesystem handles.
mod book;
mod engine;
mod media;
mod normalize;
mod reference;
mod reimport;
mod sync;
pub use reference::{pdf_figure_size, pdf_preview, serve_tex_pdf};
pub use sync::tex_sync;
mod syntax;
use super::{collation, project_component, Project};
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{
    layout::{registers, Host},
    stamp,
};
use serde_json::{json, Value};

/// Options for an explicit, verifiable conversion of a complete project.
#[derive(Default, Clone, Copy)]
pub struct TexExport<'a> {
    pub images: bool,
    /// Only unchanged copies produced by an earlier sibling migration are reusable.
    pub reusable_figures: &'a [String],
    /// Continue for absent literal includes and bibliography resources.
    pub allow_missing: bool,
    pub guide: Option<&'a str>,
    pub day: Option<chrono::NaiveDate>,
}

/// Only the TeX entry determines a sibling's name. A submitted map never
/// authorizes a different save path. Bibliographies are local to the draft.
struct Outputs {
    draft: String,
    snapshot: String,
    bibliography: String,
}

impl Outputs {
    fn cards(entry: &str, edition: u64) -> Result<Self> {
        let prefix = entry
            .strip_suffix("structure.yaml")
            .filter(|p| p.is_empty() || p.ends_with('/'))
            .context("読順ファイルが不正です")?;
        ensure!((1..=999).contains(&edition), "原稿の版が不正です");
        let suffix = if edition == 1 {
            String::new()
        } else {
            format!("-{edition}")
        };
        Self::new(&format!("{prefix}structure{suffix}.tex"), "")
    }

    fn new(entry: &str, folder: &str) -> Result<Self> {
        if folder.is_empty() {
            ensure!(
                entry.to_ascii_lowercase().ends_with(".tex"),
                "Select a TeX source"
            );
            let draft = format!("{}.yu", &entry[..entry.len() - 4]);
            Ok(Self {
                snapshot: format!("{draft}.tex.snapshot"),
                bibliography: format!("{}.bib", fuzukue_v3::leaf(&draft)),
                draft,
            })
        } else {
            ensure!(
                folder != "." && folder != ".." && !folder.contains(['/', '\\']),
                "Expected a directory name"
            );
            Ok(Self {
                draft: format!("{folder}/main.yu"),
                snapshot: format!("{folder}/source.tex.snapshot"),
                bibliography: "refs.bib".into(),
            })
        }
    }
}

impl Project {
    fn tex(&self, path: &str) -> Result<String> {
        ensure!(
            path.to_ascii_lowercase().ends_with(".tex"),
            "Select a TeX source"
        );
        let text = match String::from_utf8(self.read_bytes(path, false)?) {
            Ok(text) => text,
            Err(err) => {
                // Decode only a declared legacy encoding. Never guess based
                // on the extension or replace invalid bytes with U+FFFD.
                let decoded: String = err.as_bytes().iter().copied().map(char::from).collect();
                let header = decoded.split_once(r"\begin{document}").map_or("", |p| p.0);
                if !header.lines().any(|line| {
                    line.trim_start()
                        .starts_with(r"\usepackage[latin1]{inputenc}")
                }) {
                    return Err(err.into());
                }
                decoded
            }
        };
        ensure!(!text.contains('\0'), "Not a text file");
        Ok(text)
    }

    /// Listing only visits the same directories as the project browser.
    /// The converter sees only the assembled manuscript, never the project tree.
    pub fn migration_files(&self) -> Result<Vec<String>> {
        let mut pending = vec![String::new()];
        let mut paths = Vec::new();
        while let Some(dir) = pending.pop() {
            for (path, folder) in self.entries(&dir, false)? {
                if folder {
                    pending.push(path);
                } else if path.to_ascii_lowercase().ends_with(".tex") {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        Ok(paths)
    }

    /// Compose the ordered, printable parts, never the working notes. Reserve
    /// no names on disk until a person accepts the reviewed proposal.
    pub fn card_document(&self, deck: &str) -> Result<(String, String, Value)> {
        let folder = self.resolve(deck)?;
        let path = if deck.is_empty() {
            "structure.yaml".to_owned()
        } else {
            format!("{deck}/structure.yaml")
        };
        for edition in 1..=999 {
            let outputs = Outputs::cards(&path, edition)?;
            let mut occupied = false;
            for name in [
                &outputs.draft,
                &format!("{}.map.json", outputs.draft),
                &outputs.snapshot,
            ] {
                match folder.join(fuzukue_v3::leaf(name)).symlink_metadata() {
                    Ok(_) => {
                        occupied = true;
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e.into()),
                }
            }
            if !occupied {
                let book = book::Book::cards(self, &path, edition)?;
                let draft = self.convert_book(&path, String::new(), outputs, book, None, None)?;
                return reviewable(draft);
            }
        }
        anyhow::bail!("新しい原稿の保存先がありません")
    }

    pub fn document_draft(&self, path: &str) -> Result<(String, String, Value)> {
        self.prepare_document(path, false).map(|(draft, _)| draft)
    }

    pub fn prepare_document(
        &self,
        path: &str,
        overwrite: bool,
    ) -> Result<((String, String, Value), Option<fuzukue_v3::MigrationBase>)> {
        ensure!(
            path.to_ascii_lowercase().ends_with(".tex"),
            "Select a TeX source"
        );
        // An empty folder selects a sibling of the entry. Non-empty folder
        // names retain the older, self-contained export and section layout.
        // An absent literal include should not prevent the rest of a paper
        // from becoming editable. Invalid paths, unreadable inputs and
        // cycles remain errors. Recheck the same input set before saving.
        let (previous, figures) = if overwrite {
            self.previous_migration(path)?
        } else {
            (None, Vec::new())
        };
        let options = TexExport {
            reusable_figures: &figures,
            images: true,
            allow_missing: true,
            ..TexExport::default()
        };
        let draft = reviewable(self.document_export_config(path, String::new(), options)?)?;
        let names = Outputs::new(path, "")?;
        let parent = self.resolve(path.rsplit_once('/').map_or("", |p| p.0))?;
        let mut files = vec![names.draft.clone(), format!("{}.map.json", names.draft)];
        if let Some(info) = draft.2.get("project") {
            files.push(names.snapshot);
            if info["bibliography"] == true {
                files.push(names.bibliography);
            }
            if let Some(images) = info["media_outputs"].as_array() {
                files.extend(images.iter().filter_map(Value::as_str).map(str::to_owned));
            }
        }
        for file in files {
            if figures.contains(&file)
                && draft.2["project"]["media_outputs"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|name| name == &file))
            {
                // The host re-reads and compares figure bytes at commit.
                continue;
            }
            if previous
                .as_ref()
                .is_some_and(|base| base.files.contains_key(fuzukue_v3::leaf(&file)))
            {
                continue;
            }
            match parent.join(fuzukue_v3::leaf(&file)).symlink_metadata() {
                Ok(_) => anyhow::bail!("{file} は既にあります。上書きせずに移行を止めました。以前に移行した原稿なら「退避して上書き」または /tex --overwrite {path} で再移行できます"),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok((self.automatic_reference(path, draft, options), previous))
    }

    /// Convert in memory. The caller chooses and exclusively creates the
    /// destination directory. Its leaf is also the base of the map paths.
    pub fn document_draft_for(
        &self,
        path: &str,
        folder: String,
    ) -> Result<(String, String, Value)> {
        self.document_export(path, folder, false)
    }

    pub fn document_export(
        &self,
        path: &str,
        folder: String,
        images: bool,
    ) -> Result<(String, String, Value)> {
        let draft = self.document_export_with_guide(path, folder, images, None)?;
        reviewable(draft)
    }

    /// Use measurements made by the native layout engine. Insert these
    /// before rebasing the map, so even macro-use offsets are verified.
    pub fn document_export_with_guide(
        &self,
        path: &str,
        folder: String,
        images: bool,
        guide: Option<&str>,
    ) -> Result<(String, String, Value)> {
        self.document_export_config(
            path,
            folder,
            TexExport {
                images,
                guide,
                ..TexExport::default()
            },
        )
    }

    pub fn document_export_config(
        &self,
        path: &str,
        folder: String,
        options: TexExport<'_>,
    ) -> Result<(String, String, Value)> {
        let TexExport {
            images,
            reusable_figures,
            guide,
            day,
            allow_missing,
        } = options;
        if fuzukue_v3::leaf(path) == "structure.yaml" {
            self.resolve(path)?;
            ensure!(
                !images && !allow_missing && guide.is_none() && day.is_none(),
                "カード原稿は外部の入力ファイルを使いません"
            );
            if folder.is_empty() {
                return self.card_document(path.rsplit_once('/').map_or("", |p| p.0));
            }
            let outputs = Outputs::new(path, &folder)?;
            let book = book::Book::cards(self, path, 1)?;
            return self.convert_book(path, folder, outputs, book, None, None);
        }
        let outputs = Outputs::new(path, &folder)?;
        let mut book = if allow_missing {
            book::Book::read_with_options(self, path, true)?
        } else {
            book::Book::read(self, path)?
        };
        book.load_parent_pages(self, None)?;
        if images {
            book.load_media(self, path, folder.is_empty(), reusable_figures)?;
        }
        self.convert_book(path, folder, outputs, book, guide, day)
    }

    fn convert_book(
        &self,
        path: &str,
        folder: String,
        outputs: Outputs,
        book: book::Book,
        guide: Option<&str>,
        day: Option<chrono::NaiveDate>,
    ) -> Result<(String, String, Value)> {
        let mut manifest = book.manifest(path);
        let attempt = |flatten| {
            let doc = book.document(flatten)?;
            let changed = manifest["amsrefs"] == true
                || manifest["document_hooks"] == true
                || manifest["missing_bibliographies"].is_array()
                || manifest["missing_inputs"].is_array()
                || manifest["awaiting_inputs"].is_array()
                || manifest["inputs"].as_object().unwrap().len() > 1
                || doc.text != book.tex;
            let origin = if changed { &outputs.snapshot } else { path };
            let response = self.draft(&doc.text, origin, None, &outputs.draft)?;
            Ok::<_, anyhow::Error>((doc, changed, response))
        };
        let (mut doc, mut changed, mut response) = attempt(false)?;
        // Older readers cannot translate xcolor wrappers. Retry only if the
        // first pass actually left an equation unconverted.
        let failures = |r: &Value| {
            r["map"]["math"]["formulas"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|f| f["reason"].is_string())
                .count()
        };
        if doc.highlight_used && failures(&response) > 0 {
            let plain = attempt(true)?;
            if failures(&plain.2) < failures(&response) {
                (doc, changed, response) = plain;
                manifest["flatten_highlights"] = json!(true);
            }
        }
        if let Some(coordinates) = guide {
            doc.check_guide(coordinates)?;
            response["map"]["layout_guide"] = json!(coordinates);
        }
        doc.day = day;
        doc.finish(
            &mut response,
            (!book.bib.is_empty()).then_some(outputs.bibliography.as_str()),
        )?;
        if changed {
            doc.note_math_links(
                response["source"].as_str().context("Empty draft")?,
                &response["map"],
            );
            doc.record_manifest(&mut manifest);
            card_spans(&doc, &response["map"], &mut manifest)?;
            response["map"]["project"] = manifest;
        }
        let mut map = response["map"].take();
        let source = response["source"].as_str().context("Empty draft")?;
        if folder.is_empty() && path.to_ascii_lowercase().ends_with(".tex") {
            // Keep the v1 map usable by older viewers. Sync never reads
            // editable destinations from a map received from disk.
            map["sync"] = json!({
                "version": 1, "entry": path, "leaves": book.leaves,
                "projection": stamp(source), "revision": stamp(source),
                "generated": {}
            });
            if doc.markers.iter().any(|token| token == r"\today()") {
                map["sync"]["day"] = json!(doc.day.map(|day| day.to_string()));
            }
            if changed {
                let generated = &mut map["sync"]["generated"];
                generated[fuzukue_v3::leaf(&outputs.snapshot)] = json!(stamp(&doc.text));
                if !book.bib.is_empty() {
                    generated[&outputs.bibliography] = json!(stamp(&book.bib));
                }
                for (file, bytes) in &book.media.files {
                    generated[file] = json!(stamp(bytes));
                }
            }
        }
        ensure!(
            source.len() <= 4 * 1024 * 1024 && serde_json::to_vec(&map)?.len() <= 23 * 1024 * 1024,
            "書き出し用の下書きまたは対応表のサイズが範囲外です"
        );
        Ok((folder, source.to_owned(), map))
    }

    pub(super) fn tex_sections(&self, path: &str) -> Result<Value> {
        let text = self.tex(path)?;
        let mut page = convert(&text, path, None, None)?;
        ensure!(page["sections"].is_array(), "Missing section index");
        page["path"] = json!(path);
        page["revision"] = json!(stamp(&text));
        Ok(page)
    }

    pub(super) fn tex_draft(
        &self,
        path: &str,
        revision: &str,
        section: usize,
        folder: &str,
    ) -> Result<Value> {
        ensure!(
            project_component(folder)
                && !folder.eq_ignore_ascii_case("reference")
                && !self.resolve("")?.join(folder).try_exists()?,
            "Choose a new folder name"
        );
        let text = self.tex(path)?;
        ensure!(stamp(&text) == revision, "TeX changed, list sections again");
        let mut reply = self.draft(&text, path, Some(section), &format!("{folder}/main.yu"))?;
        normalize::Document::default().finish(&mut reply, None)?;
        Ok(reply)
    }

    fn draft(
        &self,
        text: &str,
        path: &str,
        section: Option<usize>,
        destination: &str,
    ) -> Result<Value> {
        let mut reply = convert(text, path, section, Some(destination.into()))?;
        let draft = reply["source"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .context("Empty draft")?;
        let map = &reply["map"];
        ensure!(
            map["origin"]["revision"] == stamp(text)
                && map["origin"]["path"] == path
                && section.is_none_or(|start| map["origin"]["section_start"] == start),
            "Source revision mismatch"
        );
        check_draft(destination, draft, map)?;
        collation::link(&self.root, path, text, &mut reply["map"])?;
        Ok(reply)
    }

    /// The proposal is a snapshot. Editing either side invalidates its
    /// offsets. Never replace the reviewed bytes with a fresh conversion.
    pub fn verify_migration(
        &self,
        folder: &str,
        source: &str,
        map: &Value,
    ) -> Result<fuzukue_v3::Files> {
        Ok(self.verify_export(folder, source, map, false)?.0)
    }

    pub fn verify_export(
        &self,
        folder: &str,
        source: &str,
        map: &Value,
        images: bool,
    ) -> Result<(
        fuzukue_v3::Files,
        std::collections::BTreeMap<String, Vec<u8>>,
    )> {
        let mut assets = std::collections::BTreeMap::new();
        let path = map["origin"]["path"]
            .as_str()
            .context("Missing source path")?;
        let entry = map["project"]["entry"].as_str().unwrap_or(path);
        let cards = map.get("project").and_then(|p| p.get("card_manuscript"));
        let edition = cards
            .map(|v| v["edition"].as_u64().context("原稿の版がありません"))
            .transpose()?;
        let outputs = if let Some(n) = edition {
            ensure!(
                !images && map.get("reference_pdf").is_none(),
                "カード原稿の保存指定が不正です"
            );
            if folder.is_empty() {
                Outputs::cards(entry, n)?
            } else {
                ensure!(n == 1, "原稿の版が不正です");
                Outputs::new(entry, folder)?
            }
        } else {
            Outputs::new(entry, folder)?
        };
        check_draft(&outputs.draft, source, map)?;
        self.check_reference(entry, map)?;
        let mut files = fuzukue_v3::Files::new();
        let tex = if let Some(info) = map.get("project") {
            let entry = info["entry"].as_str().context("Missing TeX entry")?;
            let mut book = if let Some(n) = edition {
                book::Book::cards(self, entry, n)?
            } else {
                book::Book::read_with_options(
                    self,
                    entry,
                    info["missing_inputs"].is_array() || info["missing_bibliographies"].is_array(),
                )?
            };
            book.load_parent_pages(self, Some(info))?;
            if images {
                let figures: Vec<String> = info["media_outputs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|p| p.as_str().map(str::to_owned))
                    .collect();
                book.load_media(self, entry, folder.is_empty(), &figures)?;
            }
            let mut manifest = book.manifest(entry);
            let flatten = info["flatten_highlights"] == true;
            let mut doc = book.document(flatten)?;
            // As during import, bind forward references only after the
            // assigned heading and frame names are available. The host checks the
            // source ranges and map against the normalized TeX below.
            doc.resolve_links(map);
            doc.note_math_links(source, map);
            if flatten {
                manifest["flatten_highlights"] = json!(true);
            }
            doc.record_manifest(&mut manifest);
            card_spans(&doc, map, &mut manifest)?;
            ensure!(
                *info == manifest && path == outputs.snapshot,
                "原稿、文献または画像が更新されました。変換をやり直してください"
            );
            files.insert(fuzukue_v3::leaf(&outputs.snapshot).into(), doc.text.clone());
            if !book.bib.is_empty() {
                files.insert(outputs.bibliography, book.bib);
            }
            assets = book.media.files;
            doc.text
        } else {
            self.tex(path)?
        };
        ensure!(
            map["origin"]["revision"] == stamp(&tex),
            "TeX が更新されました。下書きを作り直してください"
        );
        let mut host = Host::launch("FUZUKUE_YUMARK_CANVAS", &["--check-map"])?.for_batch();
        let verified = host.request(json!({"tex":tex, "yu":source, "map":map}))?;
        ensure!(
            verified["review"] == "pending"
                && verified["items"] == map["items"].as_array().context("Missing items")?.len(),
            "対応表の照合に失敗しました。下書きを作り直してください"
        );
        Ok((files, assets))
    }
}

/// The source and output block lists are in reading order. A card may
/// own many paragraphs, an entire theorem environment or just a proof.
/// Keep ranges in all three files so equal paragraphs need no text search.
fn card_spans(doc: &normalize::Document, map: &Value, manifest: &mut Value) -> Result<()> {
    let Some(offsets) = &doc.card_offsets else {
        return Ok(());
    };
    let parts = manifest["card_manuscript"]["parts"]
        .as_array_mut()
        .context("カードの情報がありません")?;
    let items = map["items"].as_array().context("Missing blocks")?;
    ensure!(
        parts.len() * 2 == offsets.len(),
        "カードの区切りが変わりました"
    );
    for (part, range) in parts.iter_mut().zip(offsets.chunks_exact(2)) {
        let original = doc
            .text
            .get(range[0]..range[1])
            .context("カードの範囲が不正です")?;
        if original.trim().is_empty() {
            continue;
        }
        let start = range[1] - original.trim_start().len();
        let end = range[0] + original.trim_end().len();
        part["tex_start"] = json!(start);
        part["tex_end"] = json!(end);
        let first = items.partition_point(|v| v["end"].as_u64().is_some_and(|n| n <= start as u64));
        let after = items.partition_point(|v| v["start"].as_u64().is_some_and(|n| n < end as u64));
        if first < after {
            part["item_start"] = json!(first);
            part["item_end"] = json!(after);
            part["yu_start"] = items[first]["yu_start"].clone();
            part["yu_end"] = items[after - 1]["yu_end"].clone();
        }
    }
    Ok(())
}

// Match the interactive save limits before offering a draft for review.
// The standalone exporter writes larger maps directly to a new directory.
fn reviewable(draft: (String, String, Value)) -> Result<(String, String, Value)> {
    ensure!(
        !draft.1.trim().is_empty()
            && draft.1.len() <= fuzukue_v3::MANUSCRIPT_BYTES
            && serde_json::to_vec_pretty(&draft.2)?.len() <= fuzukue_v3::SOURCE_MAP_BYTES,
        "下書きまたは対応表のサイズが範囲外です"
    );
    Ok(draft)
}

fn check_draft(destination: &str, source: &str, map: &Value) -> Result<()> {
    ensure!(
        map["format"] == "yumark-tex-map"
            && map["version"] == 1
            && map["hash"] == "sha256"
            && map["offsets"] == "utf8-bytes"
            && map["draft"]["path"] == destination
            && map["draft"]["revision"] == stamp(source)
            && map["draft"]["source"] == source
            && map["draft"]["review"] == "pending"
            && map["items"].as_array().is_some_and(|v| !v.is_empty()),
        "下書きと対応表の版が一致しません"
    );
    Ok(())
}

fn convert(
    text: &str,
    path: &str,
    section: Option<usize>,
    draft_path: Option<String>,
) -> Result<Value> {
    let mode = if section.is_none() && draft_path.is_some() {
        "--tex-document"
    } else {
        "--tex-draft"
    };
    let mut host = Host::launch("FUZUKUE_YUMARK_CANVAS", &[mode])?;
    if mode == "--tex-document" && text.len() > 256 * 1024 {
        host = host.for_batch();
    }
    let response =
        host.request(json!({"source":text,"section":section,"path":path,"draft_path":draft_path}))?;
    if let Some(message) = response["error"].as_str() {
        anyhow::bail!("Cannot import TeX: {message}");
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_beamer_table_rows_fit_without_wrapping() -> Result<()> {
        let tex = r"\documentclass{beamer}
\begin{document}
\begin{frame}{Results}
\begin{columns}[t]
\column{.3\textwidth}First column
\column{.3\textwidth}
\begin{exampleblock}{A compact table}
$H\colon$
\begin{tabular}{ccc}
A & B & C \\\hline
1 & 0 & 2 \\
3 & 2 & 1 \\
0 & 0 & 0 \\
3 & 0 & 0 \\
0 & 0 & 1 \\
2 & 0 & 0 \\
2 & 0 & 2 \\
1 & 1 & 0
\end{tabular}
\end{exampleblock}
\column{.4\textwidth}Last column
\end{columns}
\end{frame}
\end{document}";
        verify_layout_fixture(
            tex,
            &[
                r"\table[c,c,c]",
                r"\row[A & B & C]",
                r#"\row(above="line")[1 & 0 & 2]"#,
                r"\row[3 & 2 & 1]",
                r"\row[1 & 1 & 0]",
            ],
        )
    }

    #[test]
    fn appendix_flags_do_not_treat_math_iff_as_a_branch() -> Result<()> {
        let doc = normalize::Document::parse(
            r"\newif\ifextra\newif\ifmore
\extratrue
\ifextra $a \iff b$\ifmore hidden\else visible\fi\else wrong\fi",
            false,
        )?;
        assert!(doc.text.contains(r"\iff") && doc.text.contains("visible"));
        assert!(!doc.text.contains("wrong") && !doc.text.contains("hidden"));
        assert_eq!(
            syntax::table_rows(r"a&{\shortstack{b\\c}}\\[1ex]d&$x$"),
            [r"a　│　{\shortstack{b\\c}}", "d　│　$x$"]
        );
        Ok(())
    }

    #[test]
    fn shared_bibliography_and_moved_chapters_stay_in_project() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let project = Project {
            root: temp.path().canonicalize()?,
            label: "test".into(),
            private: temp.path().join(".state"),
            library: None,
        };
        let name = "papers/topic/parts/a.tex";
        let root = &project.root;
        std::fs::create_dir_all(root.join("papers/topic/parts"))?;
        std::fs::write(root.join("index.bib"), "@book{main,title={First}}")?;
        std::fs::write(root.join("papers/topic/chapter.tex"), "$x$")?;
        std::fs::write(root.join("papers/topic/intro.tex"), "intro")?;
        let path = root.join(name);
        std::fs::write(
            &path,
            r"\input{old/topic/chapter}\input{../intro}\bibliography{index}",
        )?;
        let shared = book::Book::read(&project, name)?;
        let map = shared.manifest(name);
        assert!(map["inputs"]["index.bib"].is_string());
        assert!(map["inputs"]["papers/topic/chapter.tex"].is_string());
        assert!(map["inputs"]["papers/topic/intro.tex"].is_string());
        std::fs::write(
            root.join("papers/topic/parts/index.bib"),
            "@book{local,title={Local}}",
        )?;
        let local = book::Book::read(&project, name)?;
        assert!(local.bib.contains("Local") && !local.bib.contains("First"));
        assert_ne!(local.manifest(name), map);
        for invalid in [
            "../../../../outside",
            "../.state/inner",
            "../../reference/hidden",
            "bad/../../file",
        ] {
            std::fs::write(&path, format!(r"\input{{{invalid}}}"))?;
            assert!(book::Book::read(&project, name).is_err());
        }
        Ok(())
    }

    #[test]
    fn a_section_inherits_one_literal_parent_and_fails_closed_on_ambiguity() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let p = Project {
            label: "test".into(),
            root: dir.path().canonicalize()?,
            private: dir.path().join(".private"),
            library: None,
        };
        std::fs::create_dir_all(p.root.join("parts"))?;
        let write = |name: &str, text: &str| std::fs::write(p.root.join(name), text);
        let parent = r"\documentclass{jsarticle}
\input{defs}
\begin{document}
\input{index}
\include{parts/two}
\begin{thebibliography}{9}\bibitem{ref} A.\end{thebibliography}
\end{document}";
        let entry = "parts/one.tex";
        write("main.tex", parent)?;
        write(
            "decoy.tex",
            r"\documentclass{article}\begin{document}%\input{parts/one}
\verb|\include{parts/one}|\end{document}",
        )?;
        write("index.tex", r"\input{parts/one}")?;
        write("defs.tex", r"\newcommand{\fX}{\mathfrak X}")?;
        write(
            entry,
            r"\section{一}\label{sec:a} $x\in\fX$ と節\ref{sec:b}、文献\cite{ref}。",
        )?;
        write(
            "parts/two.tex",
            r"\section{二}\label{sec:b} This belongs to section two.",
        )?;
        let book = book::Book::read(&p, entry)?;
        assert_eq!(book.parent.as_deref(), Some("main.tex"));
        assert_eq!(book.manifest(entry)["inputs"].as_object().unwrap().len(), 5);
        assert!(!book.tex.contains("This belongs"));
        assert!(book::Book::read(&p, "defs.tex")?.parent.is_none());
        let doc = book.document(false)?;
        assert!(doc
            .markers
            .iter()
            .any(|s| s == r#"\external_ref("sec:b","2")"#));
        assert!(doc
            .markers
            .iter()
            .any(|s| s == r#"\external_ref("ref","[1]")"#));
        let draft = std::env::var_os("FUZUKUE_YUMARK_CANVAS")
            .map(|_| p.document_draft(entry))
            .transpose()?;
        if let Some((folder, source, map)) = &draft {
            assert!(source.contains("frak(X)") && !source.contains("This belongs"));
            assert_eq!(map["draft"]["path"], "parts/one.yu");
            p.verify_migration(folder, source, map)?;
        }
        write("defs.tex", r"\newcommand{\fX}{\mathcal X}")?;
        if let Some((folder, source, map)) = &draft {
            assert!(p.verify_migration(folder, source, map).is_err());
        }
        write("other.tex", parent)?;
        assert!(book::Book::read(&p, entry)?.parent.is_none());
        Ok(())
    }

    #[test]
    fn copied_manuscripts_only_relocate_an_existing_topic_bibliography() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let p = Project {
            label: "test".into(),
            root: dir.path().canonicalize()?,
            private: dir.path().join(".state"),
            library: None,
        };
        let entry = "papers/topic/cards/full.tex";
        std::fs::create_dir_all(p.root.join("papers/topic/cards"))?;
        std::fs::write(
            p.root.join("papers/topic/references.bib"),
            "@article{a,title={A}}",
        )?;
        let read = |path: &str| -> Result<_> {
            std::fs::write(
                p.root.join(entry),
                format!(
                    r"\documentclass{{article}}\begin{{document}}\cite{{a}}\bibliography{{{path}}}\end{{document}}"
                ),
            )?;
            book::Book::read_with_options(&p, entry, true)
        };
        for name in [
            "/old/location/papers/topic/references",
            "C:/old/location/papers/topic/references.bib",
            "d:/old/location/papers/topic/references",
        ] {
            let m = read(name)?.manifest(entry);
            assert!(m["inputs"]["papers/topic/references.bib"].is_string());
            assert!(!m.to_string().contains("/old/location"));
        }
        for name in [
            "/old/topic/references",
            "/old/otherpapers/topic/references",
            "/old/../papers/topic/references",
            "/old/papers/topic/absent",
            "C:/old/../papers/topic/references",
            "C:old/papers/topic/references",
            "other:/old/papers/topic/references",
            r"C:/old\../papers/topic/references",
        ] {
            assert!(read(name).is_err(), "{name}");
        }
        Ok(())
    }

    #[test]
    fn draft_keeps_absent_dependencies_and_rechecks_arriving_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let p = Project {
            label: "test".into(),
            root: dir.path().canonicalize()?,
            private: dir.path().join(".private"),
            library: None,
        };
        let entry = "papers/topic/main.tex";
        let topic = p.root.join("papers/topic");
        std::fs::create_dir_all(&topic)?;
        let input = r"\documentclass{article}
\input{writing/topic/values.inc}
\begin{document}
Value \Mean{} and \cite{one,unavailable}.
\bibliography{submitted/old/biblio}
\end{document}";
        std::fs::write(p.root.join(entry), input)?;
        std::fs::write(
            p.root.join("index.bib"),
            "@book{one,title={One},author={Author},year={2025}}",
        )?;
        assert!(book::Book::read(&p, entry).is_err());
        let partial = book::Book::read_with_options(&p, entry, true)?;
        let manifest = partial.manifest(entry);
        assert_eq!(
            manifest["missing_inputs"],
            json!(["writing/topic/values.inc"])
        );
        assert!(manifest["inputs"]["index.bib"].is_string());
        assert_eq!(
            manifest["missing_bibliographies"].as_array().unwrap().len(),
            1
        );
        let doc = partial.document(false)?;
        assert!(doc.pending.iter().any(|s| s.contains("Mean")));
        assert!(doc.pending.iter().any(|s| s.contains("unavailable")));
        let draft = std::env::var_os("FUZUKUE_YUMARK_CANVAS")
            .map(|_| p.document_draft(entry))
            .transpose()?;
        if let Some((folder, source, map)) = &draft {
            p.verify_migration(folder, source, map)?;
        }
        std::fs::write(topic.join("values.inc"), r"\newcommand{\Mean}{17}")?;
        let loaded = book::Book::read_with_options(&p, entry, true)?;
        assert!(loaded.manifest(entry)["missing_inputs"].is_null());
        assert!(loaded.manifest(entry)["inputs"]["papers/topic/values.inc"].is_string());
        assert!(loaded.document(false)?.text.contains("17"));
        if let Some((folder, source, map)) = &draft {
            assert!(p.verify_migration(folder, source, map).is_err());
        }
        for invalid in ["../../../secret.inc", "/outside/file.inc", "main.tex"] {
            std::fs::write(
                p.root.join(entry),
                input.replace("writing/topic/values.inc", invalid),
            )?;
            assert!(book::Book::read_with_options(&p, entry, true).is_err());
        }
        Ok(())
    }

    #[test]
    fn missing_template_bib_requires_no_live_citations() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let project = Project {
            label: "paper".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        let path = project.root.join("a.tex");
        let tex="\\documentclass{article}\n\\begin{document}\n% \\cite{example}\n\\bibliography{sample}\n\\end{document}";
        std::fs::write(&path, tex)?;
        let book = book::Book::read(&project, "a.tex")?;
        let manifest = book.manifest("a.tex");
        assert_eq!(manifest["missing_bibliographies"], json!(["sample.bib"]));
        assert!(book
            .document(false)?
            .notes
            .iter()
            .any(|s| s.contains("sample.bib")));
        std::fs::write(&path, tex.replace("% ", ""))?;
        assert!(book::Book::read(&project, "a.tex").is_err());
        std::fs::write(project.root.join("sample.bib"), "@book{Example,title={A}}")?;
        let book = book::Book::read(&project, "a.tex")?;
        assert_ne!(book.manifest("a.tex"), manifest);
        assert!(book.document(false)?.text.contains(r"\cite{Example}"));
        std::fs::write(
            project.root.join("sample.bib"),
            "@book{Example,title={A}}\n@book{EXAMPLE,title={B}}",
        )?;
        assert!(book::Book::read(&project, "a.tex")?
            .document(false)?
            .text
            .contains(r"\cite{example}"));
        std::fs::write(&path, tex.replace("{sample}", "{../outside}"))?;
        assert!(book::Book::read(&project, "a.tex").is_err());
        Ok(())
    }

    #[test]
    fn attaching_images_updates_the_inputs_and_replaces_pending_blocks() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let p = Project {
            label: "slides".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        let tex = r"\documentclass{beamer}\graphicspath{{images/}}\begin{document}
\begin{frame}{Sample}\includegraphics[width=.9\textwidth]{plot.png}\end{frame}\end{document}";
        std::fs::write(p.root.join("a.tex"), tex)?;
        std::fs::create_dir(p.root.join("images"))?;
        let img = p.root.join("images/plot.png");
        std::fs::write(&img, b"\x89PNG\r\n\x1a\nA")?;
        let mut book = book::Book::read(&p, "a.tex")?;
        assert_eq!(book.document(false)?.pending.len(), 1);
        book.load_media(&p, "a.tex", false, &[])?;
        assert!(book.document(false)?.pending.is_empty());
        assert!(book.media.files.contains_key("figure-1.png"));
        let before = book.manifest("a.tex");
        std::fs::write(&img, b"\x89PNG\r\n\x1a\nB")?;
        let mut updated = book::Book::read(&p, "a.tex")?;
        updated.load_media(&p, "a.tex", false, &[])?;
        assert_ne!(before, updated.manifest("a.tex"));
        Ok(())
    }

    #[test]
    fn sibling_drafts_copy_only_placed_images_and_do_not_expose_a_tex_filename() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let p = Project {
            label: "slides".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        let entry = "講義.v2.tex";
        let slides = r"\documentclass{beamer}\begin{document}
\begin{frame}{A}\includegraphics{one.png}\includegraphics{two.png}\end{frame}
\begin{frame}{B}\includegraphics[width=.8\textwidth]{one.png}\end{frame}\end{document}";
        std::fs::write(p.root.join(entry), slides)?;
        std::fs::write(p.root.join("one.png"), b"\x89PNG\r\n\x1a\nA")?;
        std::fs::write(p.root.join("two.png"), b"\x89PNG\r\n\x1a\nB")?;

        // The default frame measures both rows. The second occurrence
        // of one.png must share its first copy.
        let mut measured = book::Book::read(&p, entry)?;
        measured.load_media(&p, entry, true, &[])?;
        let doc = measured.document(false)?;
        assert!(doc.pending.is_empty());
        assert_eq!(doc.placed_images.len(), 2);
        assert_eq!(measured.media.files.len(), 2);
        assert_eq!(
            measured.media.digests.keys().collect::<Vec<_>>(),
            ["one.png", "two.png"]
        );
        for (i, expected) in [2, 1].into_iter().enumerate() {
            let suffix = format!("-figure-{}.png", i + 1);
            let name = measured
                .media
                .files
                .keys()
                .find(|s| s.ends_with(&suffix))
                .unwrap();
            assert_eq!(
                doc.markers.iter().filter(|s| s.contains(name)).count(),
                expected
            );
        }

        // The fallback for an unmeasured theme has a single fixed
        // image panel per frame. Do not copy an unplaced resource.
        let fixed = slides.replace(r"\begin{document}", r"\usetheme{Madrid}\begin{document}");
        std::fs::write(p.root.join(entry), fixed)?;
        let mut book = book::Book::read(&p, entry)?;
        book.load_media(&p, entry, true, &[])?;
        let name = book.media.files.keys().next().unwrap();
        assert!(name.starts_with("slide-") && name.ends_with("-figure-1.png") && name.is_ascii());
        assert_eq!(book.media.files.len(), 1);
        assert_eq!(book.media.digests.keys().collect::<Vec<_>>(), ["one.png"]);
        let doc = book.document(false)?;
        assert_eq!(doc.pending, [r"\includegraphics{two.png}"]);
        assert_eq!(doc.markers.iter().filter(|s| s.contains(name)).count(), 2);
        let copies = std::slice::from_ref(name);
        std::fs::write(p.root.join(name), &book.media.files[name])?;
        let mut normal = book::Book::read(&p, entry)?;
        normal.load_media(&p, entry, true, &[])?;
        assert!(!normal.media.files.contains_key(name));
        let mut reimport = book::Book::read(&p, entry)?;
        reimport.load_media(&p, entry, true, copies)?;
        assert_eq!(reimport.media.files, book.media.files);
        std::fs::write(p.root.join(name), b"older figure")?;
        let mut retry = book::Book::read(&p, entry)?;
        retry.load_media(&p, entry, true, copies)?;
        assert!(retry
            .media
            .files
            .contains_key(&name.replace("figure-1", "figure-2")));
        assert_eq!(std::fs::read(p.root.join(name))?, b"older figure");
        Ok(())
    }

    #[test]
    fn nested_slides_prefer_local_images_then_explicit_paths_from_root() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let p = Project {
            label: "slides".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        let entry = "papers/talk/main.tex";
        let file = |path: &str, bytes: &[u8]| -> Result<()> {
            let path = p.root.join(path);
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(path, bytes)?;
            Ok(())
        };
        let read = |name: &str| -> Result<_> {
            let tex = format!(
                r"\documentclass{{beamer}}\begin{{document}}\begin{{frame}}{{Talk}}\includegraphics{{{name}}}\end{{frame}}\end{{document}}"
            );
            file(entry, tex.as_bytes())?;
            let mut book = book::Book::read(&p, entry)?;
            book.load_media(&p, entry, false, &[])?;
            Ok(book)
        };
        let root = b"\x89PNG\r\n\x1a\nA";
        let local = b"\x89PNG\r\n\x1a\nB";
        file("papers/talk/fig/plot.png", root)?;
        let project_path = "papers/talk/fig/plot.png";
        let from_root = read(project_path)?;
        assert!(from_root.document(false)?.pending.is_empty());
        assert!(from_root.media.digests.contains_key(project_path));
        file("fig/plot.png", local)?;
        assert_eq!(read("fig/plot.png")?.media.files["figure-1.png"], root);
        file("plot.png", local)?;
        assert_eq!(read("plot.png")?.document(false)?.pending.len(), 1);
        assert!(read("../plot.png")?.media.files.is_empty());
        Ok(())
    }

    #[test]
    fn displayed_equations_keep_comments_outside_and_examples_literal() -> Result<()> {
        let doc = normalize::Document::parse(
            r"\documentclass{article}
\begin{document}
\iffalse skip $5$\else shown\fi
\begin{math}a*b\end{math}
{\begin{equation}\bm{\Delta}=\genfrac{(}{)}{0pt}{}{n}{k}\end{equation}}%
Text \verb|$\unknown$|
\begin{displaymath}\dddot{x}\end{displaymath}
\end{document}",
            false,
        )?;
        assert!(doc.pending.is_empty());
        assert!(!doc.text.contains("skip $5$") && doc.text.contains("shown"));
        assert!(doc.text.contains("$a*b$") && doc.text.contains(r"\binom{n}{k}"));
        assert!(doc.text.contains("\\end{equation}\nText"));
        assert!(doc.markers.iter().any(|s| s.contains("bold(Delta)")));
        assert!(!doc.text.contains("unknown"));
        Ok(())
    }

    #[test]
    fn comments_overlays_and_arbitrary_theorem_names() -> Result<()> {
        let doc = normalize::Document::parse(
            r"\documentclass{beamer}
\title[short] % note
{A title}
\begin{document}\begin{frame}\titlepage\end{frame}
\begin{frame}\frametitle<presentation>{Results}Text\end{frame}
\end{document}",
            false,
        )?;
        assert!(doc.text.contains("A title") && doc.text.contains(r"\frametitle{Results}"));
        assert!(!doc.text.contains(r"\titlepage"));
        let doc = normalize::Document::parse(
            r"\newtheorem*{auxcase}{Auxiliary case}
\begin{document}\begin{auxcase}Text\end{auxcase}\end{document}",
            false,
        )?;
        assert!(doc.text.contains("Auxiliary case") && !doc.text.contains(r"\begin{auxcase}"));
        Ok(())
    }

    #[test]
    fn plain_boadilla_keeps_columns_and_the_following_text() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[aspectratio=169]{beamer}
\usetheme{Boadilla}
\usecolortheme{seagull}
\setbeamertemplate{footline}[frame number]
\begin{document}
\begin{frame}{Two paths}
\small
\begin{columns}[T,onlytextwidth]
\begin{column}{.47\textwidth}\fbox{\parbox{.9\linewidth}{Left \[ a=b \]}}\end{column}
\begin{column}{.47\textwidth}Right\end{column}
\end{columns}
After both paths
\end{frame}
\end{document}",
            &[
                r"\columns(",
                r"\column(0.47)",
                "Left",
                "Right",
                "After both paths",
            ],
        )
    }
    #[test]
    fn boadilla_respects_each_columns_measure_and_the_physical_tikz_size() -> Result<()> {
        verify_layout_pages(
            r"\documentclass[aspectratio=169,11pt]{beamer}
\usetheme{Boadilla}
\setbeamertemplate{footline}[frame number]
\begin{document}
\begin{frame}{Diagrams}
\begin{columns}[t]
  \column{.4\textwidth} Left
  \column{.4\textwidth} Right
\end{columns}
\begin{columns}[t,onlytextwidth]
  \column{.5\textwidth} Text
  \column{.5\textwidth} Measure
\end{columns}
\end{frame}
\begin{frame}{Independent picture}
\centering
\begin{tikzpicture}
  \draw (0,0) rectangle (8,5);
\end{tikzpicture}
\end{frame}
\end{document}",
            &[
                r#"\columns(align = "t")"#,
                r#"\columns(align = "t", text_only = true)"#,
                r"\column(0.4)",
                r"\column(0.5)",
                r"\centering()",
                // 8 by 5 cm in hundredths of a TeX point, including
                // the 0.4 pt stroke and a 0.01 pt clearance on each edge.
                r"\drawing(22804,14268,",
                r"pen(width=40,ink(0,0,0))",
            ],
            2,
        )
    }
    #[test]
    fn beamer_ptex_joins_a_soft_endline_after_japanese_only() -> Result<()> {
        let body = r"\begin{document}
\begin{frame}{Sample}
\begin{enumerate}
  \item 項目で
    normalized data と Latin
    words
  \item 結論で space
  \item 別の
    項目
\end{enumerate}
次の段落

New paragraph
\end{frame}
\end{document}";
        let joined = format!("\\documentclass[dvipdfmx]{{beamer}}\n{body}");
        for tex in [&joined, &joined.replace('\n', "\r\n")] {
            let doc = normalize::Document::parse(tex, false)?;
            assert!(doc.text.contains("項目でnormalized data"), "{}", doc.text);
            assert!(doc.text.contains("別の項目"));
            assert!(doc.text.contains("結論で space"));
            assert!(!doc.text.contains("Latinwords"));
            assert!(!doc.text.contains("次の段落New"));
        }
        // A XeLaTeX export can reproduce Japanese font metrics without
        // assigning pTeX's tokenization to an author's subsequent edits.
        let xe = format!(
            r"\documentclass{{beamer}}
\usepackage{{xeCJK}}
\setCJKsansfont[Scale=0.962216]{{HaranoAjiMincho-Regular.otf}}
\xeCJKsetup{{CJKspace=true,CJKecglue=\hskip .25em\relax}}
{body}"
        );
        let doc = normalize::Document::parse(&xe, false)?;
        assert!(!doc.text.contains("項目でnormalized"));
        assert!(!doc.text.contains("別の項目"));
        Ok(())
    }

    #[test]
    fn japanese_soft_endline_before_an_inline_macro_keeps_the_word_together() -> Result<()> {
        fn gap<'a>(text: &'a str, previous: &str) -> &'a str {
            // A style is a marker until the final Yumark pass.
            let (_, tail) = text.split_once(previous).unwrap();
            tail.split_once('\u{e000}').unwrap().0
        }
        let body = r"\newcommand{\keyterm}[1]{\textbf{#1}}
\begin{document}
\begin{frame}{Test}
近似に
  \keyterm{「向き」}を加える。

同じ行に \keyterm{空白}を入れる。

段落で

  \keyterm{改行}

English
  \keyterm{words}
\end{frame}
\end{document}";
        let source = format!("\\documentclass[dvipdfmx]{{beamer}}\n{body}");
        for tex in [&source, &source.replace('\n', "\r\n")] {
            let doc = normalize::Document::parse(tex, false)?;
            assert!(doc.markers.iter().any(|s| s == r"\strong["));
            assert_eq!(gap(&doc.text, "近似に"), "");
            assert_eq!(gap(&doc.text, "同じ行に"), " ");
            assert!(gap(&doc.text, "段落で").matches('\n').count() >= 2);
            assert!(gap(&doc.text, "English").contains('\n'));
        }
        let xe = format!("\\documentclass{{beamer}}\n\\usepackage{{xeCJK}}\n{body}");
        let doc = normalize::Document::parse(&xe, false)?;
        assert!(gap(&doc.text, "近似に").contains('\n'));
        Ok(())
    }

    #[test]
    fn japanese_body_crlf_has_the_same_inline_join_as_lf() -> Result<()> {
        for class in ["amsart", "jsarticle"] {
            let tex = format!(
                "\\documentclass[uplatex]{{{class}}}\r\n\\begin{{document}}\r\n\
                 本文で\r\n  sample\r\n\r\n例で sample\r\n\\end{{document}}"
            );
            let doc = normalize::Document::parse(&tex, false)?;
            assert!(doc.text.contains("本文でsample"), "{}", doc.text);
            assert!(doc.text.contains("例で sample"));
        }
        Ok(())
    }

    #[test]
    fn beamer_reveal_steps_are_shared_and_reset_per_frame() -> Result<()> {
        let doc = normalize::Document::parse(
            r"\documentclass{beamer}
\usepackage{talkstyle}
\begin{document}
\section{A}\talktag{First group}
\begin{frame}{One}
\begin{itemize}
\item<1-> A
\item<2-> B
\end{itemize}
\onslide<2->{C}
\uncover<3->{D}
\visible<3->{E}
\end{frame}
\frame{F\onslide<2->{G}}
\begin{frame}{Three}
\begin{itemize}\item<+-> H\item<+-> I\end{itemize}
\end{frame}
\end{document}",
            false,
        )?;
        assert!(!doc.text.contains("First group"));
        assert_eq!(doc.markers.iter().filter(|m| *m == r"\pause()").count(), 4);
        Ok(())
    }

    #[test]
    fn dark_beamer_diagrams_render_with_declared_latin1() -> Result<()> {
        if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_none()
            || std::env::var_os("YUMARK_FONTS").is_none()
        {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let project = Project {
            label: "deck".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        let tex = r"\documentclass[11pt,aspectratio=169]{beamer}
\usepackage[latin1]{inputenc}
\definecolor{night}{HTML}{10253A}
\setbeamercolor{normal text}{fg=white,bg=night}
\begin{document}
\begin{frame}
\frametitle<presentation>{Café}
\begin{tikzpicture}
\draw[->] (0,0) -- (4,0);
\node at (2,1) {$x_i$};
\end{tikzpicture}
\end{frame}
\end{document}";
        std::fs::write(
            project.root.join("deck.tex"),
            tex.chars().map(|c| c as u8).collect::<Vec<_>>(),
        )?;
        let (folder, source, map) = project.document_draft("deck.tex")?;
        for expected in [
            "Café",
            "background = ink(16, 37, 58)",
            r"\frame[Café]",
            r"\drawing(",
        ] {
            assert!(source.contains(expected), "{expected}: {source}");
        }
        let files = project.verify_migration(&folder, &source, &map)?;
        let pdf =
            fuzukue_v3::layout::Composer::default().export("main.yu", &source, &files, "pdf")?;
        assert!(pdf.starts_with(b"%PDF-"));
        Ok(())
    }

    fn verify_layout_fixture(input: &str, expected: &[&str]) -> Result<()> {
        verify_layout_pages(input, expected, 1)
    }

    fn verify_layout_pages(input: &str, expected: &[&str], pages: usize) -> Result<()> {
        if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_none()
            || std::env::var_os("YUMARK_FONTS").is_none()
        {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let project = Project {
            label: "layout".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        std::fs::write(project.root.join("fixture.tex"), input)?;
        let (path, source, map) = project.document_draft("fixture.tex")?;
        let files = project.verify_migration(&path, &source, &map)?;
        for part in expected {
            assert!(source.contains(part), "missing {part} in {source}");
        }
        assert!(!source.contains(r"\literal("));
        let mut composer = fuzukue_v3::layout::Composer::default();
        assert_eq!(
            composer.view("main.yu", &source, &files, 0, None)?.count,
            pages
        );
        Ok(())
    }

    #[test]
    fn tall_roots_and_fences_keep_their_editable_matrix_in_preview() -> Result<()> {
        for class in ["{amsart}", "[uplatex,dvipdfmx]{jsarticle}"] {
            let source = r"\documentclassCLASS
\usepackage{amssymb,amsmath}
\begin{document}
Compare $a^{\frac{1}{2}}$ with the following expression.
\[
\sqrt{\begin{matrix}a\\b\\c\\d\end{matrix}}
+\sqrt{1+\left(\begin{matrix}a\\b\\c\\d\end{matrix}\right)^2}=B.
\]
\end{document}"
                .replace("CLASS", class);
            verify_layout_fixture(
                &source,
                &["sqrt(matrix(", "sqrt(1+lr((matrix(", "frac(1,2)"],
            )?;
        }
        Ok(())
    }

    #[test]
    fn scripted_delimiters_and_ams_letters_stay_editable_in_preview() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}
\usepackage{amsmath,amssymb}
\begin{document}
\[
x^{\Big| t\Big|} + y_{\Bigl\|t\Bigr\|} + z^{\biggl(t\biggr)} = Q.
\]
\[
\sqrt{r_{\mathbb K}n/2}+\mathfrak{g}=B.
\]
\end{document}",
            &[
                "Big(bar)",
                "Big(norm)",
                "bigg(paren.l)",
                "sqrt(r_(bb(K))n slash 2)",
                "frak(g)",
            ],
        )
    }

    #[test]
    fn standalone_inline_math_stays_in_its_paragraph_next_to_a_display() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{amsmath}
\begin{document}
$x_i$

\(y_j\)

\[ \int_a^b f(x)\,dx = I \]
\end{document}",
            &[
                r"\in_text[$ x_i $]",
                r"\in_text[$ y_j $]",
                "$$ integral_a^b",
            ],
        )
    }

    #[test]
    fn smallmatrix_keeps_its_own_metrics_and_outer_fences() -> Result<()> {
        for class in ["{amsart}", "[uplatex,dvipdfmx]{jsarticle}"] {
            let input = format!("\\documentclass{class}\n")
                + r"\usepackage{mathtools}
\begin{document}
$U=\begin{smallmatrix}a&b\\c&d\end{smallmatrix}$
$V=\left(\begin{smallmatrix}\cos\theta&-\sin\theta\\\sin\theta&\cos\theta\end{smallmatrix}\right)$

$\begin{psmallmatrix}1&2\\3&4\end{psmallmatrix}$
$\begin{bsmallmatrix}1&2\\3&4\end{bsmallmatrix}$
$\begin{Bsmallmatrix}1&2\\3&4\end{Bsmallmatrix}$
$\begin{vsmallmatrix}1&2\\3&4\end{vsmallmatrix}$
$\begin{Vsmallmatrix}1&2\\3&4\end{Vsmallmatrix}$
\end{document}";
            verify_layout_fixture(
                &input,
                &[
                    "smallmatrix(a, b; c, d)",
                    r#"V=(smallmatrix(op("cos") theta"#,
                    "psmallmatrix(1",
                    "bsmallmatrix(1",
                    "Bsmallmatrix(1",
                    "vsmallmatrix(1",
                    "Vsmallmatrix(1",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn book_parts_keep_their_labels_and_date_lines() -> Result<()> {
        verify_layout_pages(
            r"\documentclass[uplatex,dvipdfmx,a4paper,11pt,openany]{jsbook}
\usepackage[margin=24mm]{geometry}
\usepackage{amsmath,amsthm,amssymb}
\usepackage[dvipdfmx,hidelinks]{hyperref}
\usepackage{pxjahyper}
\title{幾何学の基礎\\[0.5em]\large 曲率と空間}
\author{}
\date{研究会の原稿\\2026年12月}
\begin{document}
\frontmatter
\maketitle
\tableofcontents
\mainmatter
\part{測度と変換}\label{part:a}
\chapter{基礎}\label{ch:base}
\section{準備}
第\ref{part:a}部と第\ref{part:b}部の比較。
\part{距離と曲率}\label{part:b}
\chapter{応用}\label{ch:app}
第\ref{ch:base}章と第\ref{ch:app}章より従う。
\end{document}",
            &[
                r"\frontmatter()",
                r"\subtitle: 曲率と空間",
                "\\date: 研究会の原稿\n\n\\date: 2026年12月",
                r#"\part_title(numbered=true, ref="sec_part_a")[測度と変換]"#,
                r#"\part_title(numbered=true, ref="sec_part_b")[距離と曲率]"#,
                r"\number_ref:sec_part_a;",
            ],
            6,
        )
    }

    #[test]
    fn indented_theorem_keeps_its_declaration_label_and_formula_sites() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{amsmath}
\newcommand{\Meas}{\mathcal M^{+}}
\newtheorem{thm}{Theorem}
\begin{document}
\begin{thm}[A bound]\label{thm:first}
First paragraph with $\Meas$.

Second paragraph.
\[
x\in\Meas
\]
\end{thm}
See Theorem~\ref{thm:first}.
\end{document}",
            &[
                "my thm = newtheorem",
                "\\thm(ref=\"thm_first\", title=\"A bound\"):\n    First paragraph",
                r"\number_ref:thm_first;",
                r"$$ x in\Meas; $$",
                "Second paragraph.",
            ],
        )
    }

    #[test]
    fn theorem_titles_keep_words_editable_and_only_explicit_ties_unbreakable() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{jsarticle}
\usepackage{amsthm}
\newtheorem{lemma}{Auxiliary Lemma}
\begin{document}
\begin{lemma}[A  bound for Sets~I--III]
An estimate.
\end{lemma}
\begin{proof}[Proof of Lemma~I]
Clear.
\end{proof}
\end{document}",
            &[
                r#"my lemma = newtheorem("Auxiliary Lemma""#,
                "\\lemma(title=\"A bound for Sets\u{a0}I–III\"):",
                "\\proof(title=\"Proof of Lemma\u{a0}I\"):",
            ],
        )
    }

    #[test]
    fn punctuation_after_a_marker_stays_outside_generated_arguments() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\begin{document}
A citation \cite{first}:
\[x=1\]
With a note \cite[Theorem~2]{second}:
\[y=2\]
After a thin space\,:
\[z=3\]
Recorded in \texttt{review-log.md}; see \cite{first}; check \textbf{again}; done.
Ordinary text; spaced \texttt{code} ; formula $x;y$; unchanged.
\begin{thebibliography}{2}
\bibitem{first} Example one.
\bibitem{second} Example two.
\end{thebibliography}
\end{document}",
            &[
                r#"\citation("first");:"#,
                r"\thinspace();:",
                r#"\code("review-log.md");; see \citation("first");; check \strong[again];; done."#,
                r#"Ordinary text; spaced \code("code") ; formula"#,
            ],
        )
    }

    #[test]
    fn explicit_contents_entries_belong_to_the_matching_unnumbered_heading() -> Result<()> {
        for class in ["article", "amsart", "jsarticle"] {
            let tex = r"\documentclass{CLASS}
\begin{document}
\tableofcontents
\section*{Preface}
\phantomsection% keep
\addcontentsline{toc}{section}{Preface}\markboth{Preface}{Preface}\label{preface}
\section{Main}
\subsection*{A map $f$}\label{detail}
\addcontentsline{toc}{subsection}{A map $f$}
\subsection*{Aside}\addcontentsline{lof}{subsection}{Aside}
\subsection*{Other}\addcontentsline{toc}{subsection}{Different}
\subsection*{Another}\addcontentsline{toc}{section}{Another}
\end{document}"
                .replace("CLASS", class);
            verify_layout_fixture(
                &tex,
                &[
                    r#"\section_title(toc=true, ref="sec_preface")[Preface]"#,
                    r#"\subsection_title(toc=true, ref="sec_detail")[A map $ f $]"#,
                    r"\subsection_title[Aside]",
                    r#"\subsection_title(toc_title="Different")[Other]"#,
                    r"\subsection_title[Another]",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn named_colored_boxes_accept_defaults_and_local_options() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{article}
            \newtcolorbox{remarkbox}[2][]{title={#2},colback=green!4,colframe=blue,#1}
            \begin{document}
            \begin{remarkbox}{Sample $A$}One $x$.\end{remarkbox}
            \begin{remarkbox}[colback=red!4]{Again}Two $y$.\end{remarkbox}
            \end{document}",
            &[
                "fill=(245,255,245)",
                "fill=(255,245,245)",
                "[Sample $",
                "[Again]",
                "One $",
                "Two $",
            ],
        )
    }

    #[test]
    fn running_slide_labels_and_inline_chips_do_not_create_extra_pages() -> Result<()> {
        verify_layout_pages(
            r"\documentclass[aspectratio=169,11pt,t]{beamer}
            \usepackage{talkstyle}
            \newcommand{\talktag}[1]{\gdef\tstag{#1}}
            \newcommand{\chip}[1]{{\color{tsamber}\fbox{\fontsize{7}{8.5}\selectfont\strut#1}}}
            \begin{document}
            \talktag{Shape $x$}
            \begin{frame}{Shapes}\chip{$\S$}\end{frame}
            \talktag{}
            \begin{frame}\frametitle{End}Note.\end{frame}
            \end{document}",
            &[
                r"\running_title[Shape $",
                r"\running_title[]",
                r"\framed[\fontsize(7.0)[",
                "Note.",
            ],
            2,
        )
    }

    #[test]
    fn ams_page_break_preserves_a_numbered_heading_with_a_reference() -> Result<()> {
        let src = r"\documentclass{amsart}
\begin{document}
\section{Statement}\label{sec:statement}
The first section.
\newpage
\section{Proof of Section~\ref{sec:statement}}\label{sec:proof}
The second section.
\end{document}";
        let doc = normalize::Document::parse(src, false)?;
        assert!(doc.markers.iter().any(|m| m == r"\newpage()"));
        assert!(!doc.markers.iter().any(|m| m == r"\parthead{"));
        verify_layout_pages(
            src,
            &[
                r"\newpage()",
                r"\section_title(",
                "sec_proof",
                "numbered=true",
                r"\number_ref:sec_statement;",
            ],
            2,
        )
    }

    #[test]
    fn nested_slide_panel_keeps_its_heading_and_number() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[aspectratio=169,t]{beamer}
            \usepackage{talkstyle}
            \definecolor{tsgold}{HTML}{B26109}
            \newtcolorbox{tbox}[2][]{title={#2},colback=tspanel,#1}
            \newenvironment{steps}{\begin{tbox}{Sketch}\fontsize{8}{11}\selectfont}{\end{tbox}}
            \begin{document}
            \begin{frame}{Method}
            \begin{steps}
            \tikz[baseline=(n.base)]\node[circle,fill=tsgold,text=white,font=\fontsize{6}{6}\selectfont\bfseries](n){3}; Step $x$.
            \end{steps}
            \srctag{Origin}
            \end{frame}
            \end{document}",
            &[
                r"\tbox(size=8.0, lead=11.0)[Sketch]",
                "my tsgold_badge = badge(",
                r#"\tsgold_badge("3")"#,
                r"\srctag:",
            ],
        )
    }

    #[test]
    fn index_columns_boxed_text_and_leaders_are_editable() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{jsarticle}
\usepackage{multicol,tcolorbox}
\begin{document}
\makebox[2cm][l]{Left} \hrulefill \makebox[2cm][r]{Right}

\begin{multicols}{2}
Parameter $k$ \dotfill 12
\columnbreak
Parameter $n$ \dotfill 18
\end{multicols}
\begin{tcolorbox}[colback=red!5,title={A $p$}]Alpha $x$.\end{tcolorbox}
\begin{tcolorbox}[colback=red!5,title={B $q$}]Beta $y$.\end{tcolorbox}
\end{document}",
            &[
                r"\inline_box(",
                r#"align="left""#,
                r#"align="right""#,
                r"\rulefill()",
                r"\dotfill()",
                r"\multicols(2):",
                r"\column_break()",
                "my note_box = callout(",
                r"\note_box[A $",
                r"\note_box[B $",
            ],
        )
    }

    #[test]
    fn numbered_algorithm_steps_retain_their_label_and_reference() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\begin{document}
Algorithm~\ref{alg:one} on p.~\pageref{alg:one}.
\begin{algorithm}[H]
\caption{Map $P$}\label{alg:one}
\begin{algorithmic}[1]
\Require $x$ in $S$
\State Apply $P$.
\State \Return $y$
\end{algorithmic}
\end{algorithm}
\end{document}",
            &[
                r#"\algorithm(label = "alg:one", numbered=true)"#,
                r#"\anchor_ref("alg:one")"#,
                r#"\anchor_page("alg:one")"#,
                r"\state[Apply",
                r"\requirement[",
                r"\return_value[",
            ],
        )
    }

    #[test]
    fn slide_equations_keep_unnamed_counters_and_manual_tags() -> Result<()> {
        let input = r"\documentclass{beamer}
\begin{document}
\begin{frame}{Calculation}
\begin{equation}a=1\end{equation}
\begin{equation}b=2\tag{B}\end{equation}
\begin{equation}\label{eq:item}c=3\end{equation}
See \eqref{eq:item}.
\end{frame}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r"a=1 \numbered",
                r#"b=2 \tag("B")"#,
                "$$:eq_item\n",
                r"\paren_ref:eq_item;",
            ],
        )
    }

    #[test]
    fn slide_links_keep_starred_numbers_plain_unless_the_same_target_wraps_them() -> Result<()> {
        verify_layout_pages(
            r"\documentclass{beamer}
\begin{document}
\begin{frame}{From}
Next \ref{ex:result} on \hyperref[ex:result]{\pageref*{ex:result}}.
\pause
Plain \ref*{ex:result} on \pageref*{ex:result}.
\end{frame}
\begin{frame}[label=ex:result]{Result}
Linked \hyperref[ex:result]{\ref*{ex:result}}.
See \hyperref[ex:result]{the result}.
\begin{equation}\label{eq:value}a=1\end{equation}
Equation \ref*{eq:value} on \pageref*{eq:value}.
Live \hyperref[eq:value]{\pageref*{eq:value}}.
\end{frame}
\end{document}",
            &[
                r"Next \ref:ex_result; on \page_ref:ex_result;.",
                r"Plain \plain_ref:ex_result; on \page_number:ex_result;.",
                r"Linked \ref:ex_result;.",
                r#"See \slide_link("ex_result")[the result]."#,
                r"Equation \plain_ref:eq_value; on \page_number:eq_value;.",
                r"Live \page_ref:eq_value;.",
            ],
            3,
        )
    }

    #[test]
    fn slide_links_keep_distinct_frame_names_and_do_not_guess_later_stages() -> Result<()> {
        let input = r"\documentclass{beamer}
\begin{document}
\begin{frame}{Start}
\hypertarget{home}{}Statement.
\pause
\hyperlink{ex:result<1>}{\beamergotobutton{Proof}}
\hyperlink{ex:result<2>}{\beamerbutton{More}}
\end{frame}
\begin{frame}[label=ex:result]{Result}
Proof. \hyperlink{home}{\beamerreturnbutton{Back}}
\end{frame}
\end{document}";
        verify_layout_pages(
            input,
            &[
                r#"\anchor("home")"#,
                r#"\slide_label("ex_result")"#,
                r#"\slide_link("ex_result")[\strong["#,
                r#"\jump("home")[\strong["#,
                r"\strong[More]",
            ],
            3,
        )
    }

    #[test]
    fn rich_titles_remain_headings_with_a_single_live_target() -> Result<()> {
        for class in ["article", "amsart", "jsarticle"] {
            verify_layout_fixture(
                &r"\documentclass{CLASS}
\newcommand{\R}{\mathbb{R}}
\begin{document}
\section{Classes/Fock}\label{base}
Body.\subsection{Functions on $\R$}\label{sec:space}
See \ref{sec:space}.
\section{Norms $x$}
Text.
\section*{Acknowledgments}
Words.
\end{document}"
                    .replace("CLASS", class),
                &[
                    "#:sec_base Classes/Fock",
                    r#"\subsection_title(numbered=true, ref="sec_space")[Functions on $ bb(R) $]"#,
                    r"\number_ref:sec_space;",
                    r"\section_title(numbered=true)[Norms $ x $]",
                    r"\section_title[Acknowledgments]",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn sketch_keeps_tex_units_separate_from_js_magnification() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[11pt]{jsarticle}
\begin{document}
\begin{tikzpicture}[x=0.75cm,y=0.74cm]
\draw[thick] (0,0) -- (4,2);
\node[above] at (2,1) {$x$};
\end{tikzpicture}
\end{document}",
            &[r"\sketch(x=0.75, y=0.74, scale=1.095):", r"\pin(", "(4, 2)"],
        )
    }

    #[test]
    fn ams_static_hook_keeps_the_credits_with_the_abstract() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\title{A small article}
\author{A. Writer}
\AtBeginDocument{%
\address{First hall}%
\email{author@example.org}%
\subjclass[2020]{Primary 53C23; Secondary 28A33}%
\keywords{A family of sets, $\Gamma$-calculus}%
\begin{abstract}
A short abstract.
\end{abstract}}
\keywords{Initial keywords}
\begin{document}
\maketitle
\section{First}
Text.
\end{document}",
            &[
                r"\subject: Primary 53C23; Secondary 28A33.",
                r"\keywords: A family of sets, $ ",
                r"\address: First hall",
                r"\email: author@example.org",
                r"\abstract: ",
                "A short abstract.",
                "# First",
            ],
        )
    }

    #[test]
    fn ams_first_page_line_gaps_stay_inside_the_colored_credit() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{xcolor}
\title{Spacing}
\author{A. Writer}
\thanks{\textcolor{red}{First hall\\First contact}\\[.4ex]\textcolor{blue}{Second hall\\Second contact}}
\begin{document}
\maketitle
First statement.\\[2pt]Next statement.
\end{document}",
            &[
                r"\thanks",
                r"First hall\newline()First contact",
                r#"\linebreak(unit="ex", 0.4)"#,
                r"Second hall\newline()Second contact",
                r"First statement.\linebreak(2.0)Next statement.",
            ],
        )
    }

    #[test]
    fn ams_thanks_retains_an_authored_linebreak() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\title{A small article}
\author{A. Writer}
\thanks{A long
department name\\Corresponding author: \texttt{author@example.org}}
\begin{document}
\maketitle
Text.
\end{document}",
            &[
                r"\thanks",
                r"A long department name\newline()Corresponding author:",
            ],
        )
    }

    #[test]
    fn ams_title_keeps_multiple_authors_and_first_page_credits() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\title[Short Poincar\'e]{An article}
\author{Alice Smith}
\author{Bob Jones\thanks{A grant.}}
\date{Winter 2026}
\address{Main hall}
\email{example@example.org}
\subjclass[2010]{Primary 32A05}
\keywords{Concentration, $L^2$ spaces}
\begin{document}
\begin{abstract}Short abstract.\end{abstract}
\maketitle
\section{Start}
Text.
\end{document}",
            &[
                r#"\title(short="Short Poincaré"){An article}"#,
                r"\author: Alice Smith",
                r"\author: Bob Jones",
                r"\date: Winter 2026.",
                r"\subject(year=2010)",
                r"\keywords: Concentration, $ L^2 $ spaces.",
                r"\thanks: A grant.",
                r"\address: Main hall",
                r"\email: example@example.org",
            ],
        )
    }

    #[test]
    fn theorem_textup_preserves_bold_and_sans_contexts() -> Result<()> {
        for class in [
            r"\documentclass{amsart}",
            r"\documentclass[uplatex,11pt]{jsarticle}",
        ] {
            let tex = format!(
                r"{class}
\usepackage{{amsthm}}
\newtheorem{{lemma}}{{Lemma}}
\begin{{document}}
\begin{{lemma}}
Assume \textup{{(UI)}}. Use \textbf{{\textup{{bold}}}} and \textsf{{\textup{{sans}}}}.
Then \textnormal{{normal}}.
\end{{lemma}}
\end{{document}}"
            );
            verify_layout_fixture(
                &tex,
                &[
                    r"\textup[(UI)]",
                    r"\strong[\textup[bold]]",
                    r"\sans_serif[\textup[sans]]",
                    r"\textnormal[normal]",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn upright_proof_titles_are_local_to_one_heading() -> Result<()> {
        for class in [
            r"\documentclass{amsart}",
            r"\documentclass[uplatex,11pt]{jsarticle}",
        ] {
            let tex = format!(
                r"{class}
\usepackage{{amsthm}}
\begin{{document}}
\begin{{proof}}[\textup{{[Case A]}}]First.\end{{proof}}
\begin{{proof}}[\textup{{Proof}}]Second.\end{{proof}}
\begin{{proof}}[\textup{{Finished.}}]Third.\end{{proof}}
\begin{{proof}}[Another proof]Fourth.\end{{proof}}
\begin{{proof}}[\textup{{For $x=0$}}]Fifth.\end{{proof}}
\begin{{proof}}[First \textup{{part}} only]Sixth.\end{{proof}}
\begin{{proof}}Default.\end{{proof}}
\end{{document}}"
            );
            verify_layout_fixture(
                &tex,
                &[
                    r#"\proof(title="[Case A]", upright=true):"#,
                    r#"\proof(title="Proof", upright=true):"#,
                    r#"\proof(title="Finished.", upright=true):"#,
                    r#"\proof(title="Another proof"):"#,
                    r"\textnormal[For $ x=0 $]",
                    r"First \textnormal[part] only",
                    "]Sixth.",
                    "\\proof:\n    Default.",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn ams_proof_title_keeps_its_reference_and_end_mark_on_the_display() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\newtheorem{lemma}{Lemma}[section]
\begin{document}
\section{Limits}
\begin{lemma}\label{lem:base}Take $x=1$.\end{lemma}
\begin{proof}[Proof of Lemma~\ref{lem:base} for $x>0$]
Then \[ x^2 = x.\qedhere \]
\end{proof}
\begin{proof}[Another proof]Use the definition.\end{proof}
\end{document}",
            &[
                "\\proof:\n    \\proof_heading[",
                r"\number_ref:lem_base;",
                r"\qed_here()",
                r#"\proof(title="Another proof"):"#,
            ],
        )
    }

    #[test]
    fn ams_styles_share_a_counter_and_keep_tagged_equations_inside_proofs() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\newtheorem{lemma}{Lemma}[section]
\theoremstyle{definition}
\newtheorem{definition}[lemma]{Definition}
\theoremstyle{remark}
\newtheorem{remark}[lemma]{Remark}
\begin{document}
\section{Examples}
\begin{lemma}[Limit]Suppose $\lim x_n = x$.\end{lemma}
\begin{proof}
Write \begin{equation*}\tag{E}\label{eq:one}x=1\end{equation*}
and \[ y=2. \tag{B2}\label{eq:two}\]
Compare \eqref{eq:one} and \eqref{eq:two}.
\end{proof}
\begin{definition}A number.\end{definition}
\begin{remark}See \eqref{eq:three}.\end{remark}
In running text \begin{equation}\label{eq:three} z=3.\end{equation}
\end{document}",
            &[
                r#"newtheorem("Lemma", "lemma", "section")"#,
                r#"newtheorem(style="definition", "Definition", "lemma", "section")"#,
                r#"newtheorem(style="remark", "Remark", "lemma", "section")"#,
                r"\proof:",
                r#"\tag("E")"#,
                r#"\tag("B2")"#,
                r"\paren_ref:eq_one",
                r"\paren_ref:eq_two",
                r"\paren_ref:eq_three",
            ],
        )
    }

    #[test]
    fn manual_frame_bibliography_resolves_title_and_body_citations() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{beamer}
\newcommand{\bookcite}[1]{\cite{#1}}
\begin{document}
\begin{frame}{Sources \bookcite{first}}
See \cite{second}.
\begin{thebibliography}{XX}
\bibitem[A(2020)]{first} First.
\bibitem[B; 2021]{second} Second.
\end{thebibliography}
\end{frame}
\end{document}",
            &[
                r#"\citation("first")"#,
                r#"\citation("second")"#,
                r#"\bibitem("first", "A(2020)")"#,
                r#"\bibitem("second", "B; 2021")"#,
            ],
        )
    }

    #[test]
    fn commutative_diagrams_keep_math_cells_edges_and_phantom_labels() -> Result<()> {
        let input = r#"\documentclass{jsarticle}
\usepackage{tikz-cd}
\newcommand{\ST}{\mathcal{S}}
\begin{document}
\[
\begin{tikzcd}[row sep=large,column sep=5em]
\ST \arrow[r,shift left=1.2ex,"{f,g}"] \arrow[r,phantom,"\bot"{description,fill=none,inner sep=0pt}]
    \ar[d]_{z} & T \arrow[l,shift left=1.2ex,"g"] \arrow[d,"q"']\\
U \arrow[r,dashed,bend left=15,"p"] & V_1
\end{tikzcd}
\]
\end{document}"#;
        let doc = normalize::Document::parse(input, false)?;
        assert!(doc.pending.is_empty(), "{:?}", doc.pending);
        for (name, n) in [(r"\object(", 4), (r"\morphism(", 5), (r"\between(", 1)] {
            assert_eq!(
                doc.markers.iter().filter(|m| m.starts_with(name)).count(),
                n
            );
        }
        assert!(!doc.markers.iter().any(|m| m.contains("diagram_paths")));
        for class in ["jsarticle", "article", "amsart"] {
            verify_layout_fixture(
                &input.replace("jsarticle", class),
                &[
                    r"\commute(column_gap=5, row_gap=2.7)",
                    r"\object(2, 2)",
                    r"\between(1, 2)",
                    r#"\morphism(side="right", 2, 4)"#,
                    r"\morphism(dashed=true, bend=-15, 3, 4)",
                    r"\morphism(shift=1.2, 1, 2)",
                ],
            )?;
        }
        Ok(())
    }
    #[test]
    fn cleveref_keeps_authored_names_even_when_they_look_like_defaults() -> Result<()> {
        let input = r"\documentclass{amsart}
\usepackage[nameinlink]{cleveref}
\crefname{table}{Table}{Tables}
\crefname{section}{sect.}{sects.}
\Crefname{section}{Part}{Parts}
\crefname{figure}{Panel}{Panels}
\begin{document}
\section{First}\label{sec:first}
\begin{table}[htbp]
\caption{Data.}\label{tab:data}
\begin{tabular}{ll} A & B\\ C & D \end{tabular}
\end{table}
\Cref{tab:data} compares \cref{sec:first} and \Cref{sec:first}.
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r"\ref_style(linked=true)",
                r#"\ref_name("section", "sect.", plural="sects.")"#,
                r#"\ref_name("section", "Part", plural="Parts", capital=true)"#,
                r#"\ref_name("table", "Table", plural="Tables")"#,
                r"\Cref:tab_data;",
                r"\cref:sec_first;",
                r"\Cref:sec_first;",
            ],
        )
    }

    #[test]
    fn floating_figures_and_tables_keep_placement_and_nested_captions() -> Result<()> {
        for (class, options) in [
            ("{amsart}", ""),
            ("{article}", ""),
            ("{article}\n\\usepackage{fontspec}", ""),
            ("{jsarticle}", ""),
            ("[english]{jsarticle}", ", english=true"),
        ] {
            let input = r"\documentclass{CLASS}
\begin{document}
Before.
\begin{figure}[!htbp]\centering
A diagram.
\caption{Example.}\label{fig:point}
\end{figure}
\begin{table*}[t]
\caption{Data.}\label{tab:data}
\begin{tabular}{ll} A & B\\ C & D \end{tabular}
\end{table*}
See \ref{fig:point} and \ref{tab:data}.
\end{document}"
                .replace("{CLASS}", class);
            verify_layout_fixture(
                &input,
                &[
                    r#"\figure_block(place="!htbp"):"#,
                    "    A diagram.",
                    &format!(r#"    \figcaption(ref="fig_point"{options}):"#),
                    "        Example.",
                    r#"\table_block(place="t", centered=false, wide=true):"#,
                    &format!(r#"    \tablecaption(ref="tab_data"{options}):"#),
                    "        Data.",
                    "    \\table(",
                    "fig_point",
                    "tab_data",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn flush_environments_keep_manual_lines_and_paragraphs_together() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[11pt]{article}
\usepackage{parskip}
\begin{document}
\begin{flushright}First line\\Second line

Next paragraph\end{flushright}
Between.
\begin{flushleft}Left sentence\\Last line\end{flushleft}
Closing.
\end{document}",
            &[
                "\\flushright:\n    First line\\newline()Second line\n\n    Next paragraph",
                "\\noindent()\n\nBetween.",
                "\\flushleft:\n    Left sentence\\newline()Last line",
                "\\noindent()\n\nClosing.",
            ],
        )
    }

    #[test]
    fn japanese_center_and_quote_continue_only_the_current_paragraph() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{jsarticle}
\begin{document}
\begin{center}\begin{tabular}{ll} X & Y\\ \end{tabular}\end{center}
Continues.
\begin{center}Mark.\end{center}
Text.
\begin{quote}First.\end{quote}
After.
\begin{quote}Second.\end{quote}

Space.
\end{document}",
            &[
                "\\noindent()\n\nContinues.",
                "\\noindent()\n\nText.",
                "\\noindent()\n\nAfter.",
                "    Second.\n\nSpace.",
            ],
        )
    }
    #[test]
    fn centered_table_declarations_do_not_shrink_following_chapters() -> Result<()> {
        let src = r"\documentclass[11pt]{jsarticle}
\usepackage{array,tabularx}
\begin{document}
\begin{center}
  \small
  \renewcommand{\arraystretch}{1.18}
  \begin{tabular}{ll} A & B\\ \end{tabular}
\end{center}
\begin{center}
  \setlength{\tabcolsep}{3pt}
  \scriptsize % the following table only
  \renewcommand{\arraystretch}{1.22}
  \begin{tabularx}{\linewidth}{lX} C & D\\ \end{tabularx}
\end{center}
\section{本文}
通常の大きさ。
\begin{tabular}{ll} E & F\\ \end{tabular}
\end{document}";
        let doc = normalize::Document::parse(src, false)?;
        let lines = doc.markers.join("\n");
        assert!(!lines.contains(r"\body_font("), "{lines}");
        let tables = lines
            .lines()
            .filter(|s| s.starts_with(r"\table("))
            .collect::<Vec<_>>();
        assert_eq!(tables.len(), 3, "{lines}");
        for (i, size, stretch) in [(0, 9, "1.18"), (1, 7, "1.22")] {
            let table = tables[i];
            assert!(table.contains(&format!("size={size}")), "{lines}");
            assert!(table.contains(&format!("stretch={stretch}")), "{lines}");
            assert!(!table.contains("centered=false"), "{lines}");
        }
        assert!(tables[1].contains("padding=3"));
        assert!(tables[2].contains("centered=false"));
        for key in ["stretch=", "padding=", "size="] {
            assert!(!tables[2].contains(key), "{lines}");
        }
        verify_layout_fixture(src, &["通常の大きさ", "size=7", "stretch=1.18"])
    }

    #[test]
    fn size_inside_a_mixed_alignment_environment_stays_local() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\begin{document}
\large
本文。
\begin{center}
\scriptsize
見出し。
\begin{tabular}{cc} a&b\\ \end{tabular}
\end{center}
通常の本文。
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        let sizes: Vec<_> = doc
            .markers
            .iter()
            .map(String::as_str)
            .filter(|s| s.starts_with(r"\body_font("))
            .collect();
        assert_eq!(
            sizes,
            [r"\body_font(12)", r"\body_font(7)", r"\body_font(12)"]
        );
        Ok(())
    }

    #[test]
    fn table_lengths_are_local_and_continuation_headers_do_not_duplicate() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{graphicx,array,url,longtable,booktabs}
\begin{document}
\begingroup
\Urlmuskip=0mu plus 1mu
\sloppy
\hbadness=10000
\setlength{\tabcolsep}{2pt}
\renewcommand{\arraystretch}{1.2}
\resizebox{.90\textwidth}{!}{%
\begin{tabular}{|p{50mm}|p{68mm}|}
\hline
項目 & 説明\\
\hline
式 & 正方形\newline $x^2$\\
\hline
\end{tabular}}
\endgroup
\begin{longtable}{@{}p{20mm}p{50mm}@{}}
\toprule
番号 & 値\\\midrule
\endfirsthead
\toprule 番号 & 値\\\midrule\endhead
一 & 甲\\
二 & 乙\\\bottomrule
\end{longtable}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        let specs: Vec<_> = doc
            .markers
            .iter()
            .filter(|m| m.starts_with(r"\table("))
            .collect();
        assert_eq!(specs.len(), 2);
        assert!(
            specs[0].contains("grid=true")
                && specs[0].contains("stretch=1.2")
                && specs[0].contains("padding=2")
        );
        assert!(
            specs[1].contains("left=0, right=0")
                && !specs[1].contains("padding=")
                && !specs[1].contains("grid")
        );
        assert_eq!(doc.text.matches("番号").count(), 1);
        assert!(!doc.text.contains("10000") && !doc.text.contains("mu"));
        verify_layout_fixture(input, &["番号", "正方形", "grid=true", r#"\cell()"#])
    }
    #[test]
    fn spaces_before_the_end_of_inline_groups_keep_their_face() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{xcolor}
\begin{document}
{\scriptsize old }word, {\bf next  }word.
{\color{red}last }word. {\small tight}word.
\end{document}",
            &[
                r"\scriptsize[old ]word",
                r"\strong[next ]word",
                r"\textcolor(255,0,0)[last ]word",
                r"\small[tight]word",
            ],
        )
    }

    #[test]
    fn ams_revision_pair_survives_a_proof_and_its_inline_note() -> Result<()> {
        let input = r"%DIF LATEXDIFF DIFFERENCE FILE
\documentclass[11pt]{amsart}
\usepackage{xcolor}
\begin{document}
\begin{proof}[Comparison]
Compare
\[q\DIFdelbegin \DIFdel{_{m,k}}\DIFdelend \DIFaddbegin \DIFadd{_n}\DIFaddend (x)\]
in both versions.
\end{proof}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r"\proof",
                r"\center:",
                "display(q_(m,k)",
                "display(q_n",
                r"$] \textcolor(0,0,255)[$",
                "in both versions.",
            ],
        )
    }

    #[test]
    fn fixed_absolute_values_keep_explicit_inner_sizes() -> Result<()> {
        let input = r"\documentclass{amsart}
\newcommand{\abs}[1]{\lvert#1\rvert}
\begin{document}
$\abs{x}$ and $\abs{\bigl(x\bigr)}$.

$\lvert\Bigl[y\Bigr]\rvert$ and $\left|\biggl(z\biggr)\right|$.

$\abs{\Biggl\langle u\Biggr\rangle}$.
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "abs(x)",
                "fixed(| big(paren.l) x big(paren.r) |)",
                "fixed(| Big(bracket.l) y Big(bracket.r) |)",
                "lr(| bigg(paren.l) z bigg(paren.r) |)",
                "fixed(| Bigg(angle.l) u Bigg(angle.r) |)",
            ],
        )
    }

    #[test]
    fn sized_operator_arguments_keep_their_thin_space_across_scripts() -> Result<()> {
        let input = r"\documentclass{amsart}
\begin{document}
$\min_l\big\{x\big\}$ and $\min_l\bigl\{x\bigr\}$.

$\sum_{i=1}^n\Big[a_i\Big]$ and $\sin\big(x\big)$.

$\max_j x\big(y\big)$ and $\operatorname*{arg\,min}_k\bigg\langle z\bigg\rangle$.
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"limits("min")_l thin big(brace.l)"#,
                r#"limits("min")_l big(brace.l)"#,
                "^n thin Big(bracket.l)",
                r#"op("sin") thin big(paren.l)"#,
                "x big(paren.l)",
                r#"limits("arg min")_k thin bigg(angle.l)"#,
            ],
        )
    }

    #[test]
    fn js_maps_and_fixed_mid_preserve_their_math_classes() -> Result<()> {
        let input = r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{amsmath,amssymb}
\begin{document}
写像 $f:X\to Y$ と $g\colon X\to Y$ と添字 $A_{1:k}$。
演算子 $\operatorname*{ess\,sup}_m U$ と $\operatorname{arg\,min}(x)$。
立体 $t\mathrm{Sep}(x)$ と文章 $\text{Sep}$ と演算子 $\operatorname{Sep}(x)$。
\[
\Bigl\{x\Bigm| x\in X\Bigr\}
=\Bigl\{x\mathrel{\Big|} x\in X\Bigr\}\ne\varnothing
\]
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "jsarticle(",
                "f:X",
                "g colon X",
                "1:k",
                r#"limits("ess sup")_m"#,
                r#"op("arg min")"#,
                "upright(Sep)",
                r#""Sep""#,
                r#"op("Sep")"#,
                "Big(mid)",
                "emptyset.alt",
            ],
        )
    }

    #[test]
    fn ams_maps_keep_literal_relations_and_explicit_colons_distinct() -> Result<()> {
        let input = r"\documentclass{amsart}
\usepackage{mathtools}
\begin{document}
Let $f:X\to Y$ and $g\colon X\to Y$ be maps.
Write $A_{1:k}$ or $B_{a\colon b}$.
\[
  \underbrace{\bigl(x+y\bigr)}_{n}
\]
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "amsart(mathtools=true,",
                "f:X",
                "g colon X",
                "1:k",
                "a colon b",
                "underbrace(big(paren.l)",
            ],
        )
    }

    #[test]
    fn variant_limits_keep_their_arrows_and_rules() -> Result<()> {
        let input = r"\documentclass{amsart}
\begin{document}
Compare $\varprojlim_i X$ and $\varinjlim_j X$.
\[
\varliminf_n x_n \leq \varlimsup_n x_n
\]
\end{document}";
        verify_layout_fixture(
            input,
            &["varprojlim_i", "varinjlim_j", "varliminf_n", "varlimsup_n"],
        )
    }

    #[test]
    fn ams_congruences_and_gaussian_coefficients_remain_editable() -> Result<()> {
        let input = r"\documentclass{amsart}
\begin{document}
If $a\equiv b\pmod{p^2}$, use $c\equiv d\pod m$ or $e\equiv f\mod n$.
Reduce $x\bmod n$ and $(x+1)\bmod(n+1)$.
\[
  {n\brack k}_q+{n\choose k}
\]
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "pmod(p^2)",
                "pod(m)",
                "modulo(n)",
                "x bmod n",
                "(x+1) bmod (n+1)",
                "brack(n,k)_q",
                "binom(n,k)",
            ],
        )
    }

    #[test]
    fn reimport_square_genfrac_as_a_binomial_with_the_same_script_scope() -> Result<()> {
        let input = r"\documentclass{amsart}
\begin{document}
Let $ {\genfrac{[}{]}{0pt}{}{n}{k}}_{q} $ be given.
\[
  \frac{{\genfrac{[}{]}{0pt}{}{n}{k}}_{q}}{\genfrac{[}{]}{0pt}{}{n}{r}} = A.
\]
The styles are $\genfrac{[}{]}{0pt}{0}{m+1}{i}$,
$\genfrac{[}{]}{0pt}{1}{m}{i+1}$ and $\genfrac{[}{]}{0pt}{}{a,b}{c}$.
Compare $a\genfrac{[}{]}{0pt}{0}{x}{y}b$ with
$x_{\genfrac{[}{]}{0pt}{2}{m}{l}}+y_{\genfrac{[}{]}{0pt}{3}{m}{l}}$.
Keep the group ${1+\genfrac{[}{]}{0pt}{}{n}{k}}_{q}$.
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "brack(n,k)_(q)",
                "frac(brack(n,k)_(q),brack(n,r))",
                "display(brack(m+1,i))",
                "inline(brack(m,i+1))",
                "brack(a comma b,c)",
                "a display(brack(x,y))b",
                "x_(script(brack(m,l)))+y_(scriptscript(brack(m,l)))",
                "lr(1+brack(n,k))_(q)",
            ],
        )
    }

    #[test]
    fn japanese_ams_keeps_the_engine_without_switching_document_classes() -> Result<()> {
        let input = r"\documentclass[uplatex,dvipdfmx,11pt]{amsart}
\title{和文のテスト}
\begin{document}
\maketitle
\section{仮定}
和文の行末
   は詰める。

実数 $x$ を取る。
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"amsart(size=11, japanese="uplatex","#,
                "和文のテスト",
                "仮定",
                "和文の行末は詰める。",
            ],
        )
    }

    #[test]
    fn page_adjustment_preserves_lines_points_and_compaction() -> Result<()> {
        let input = r"\documentclass{amsart}
\begin{document}
First part.

\enlargethispage{\baselineskip}
\section{Next}
Second part.

\enlargethispage*{-1.5\baselineskip}
\enlargethispage{2pt}
Third part.
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r"\enlarge_page(lines=1)",
                r"\enlarge_page(compact=true, lines=-1.5)",
                r"\enlarge_page(points=2)",
            ],
        )
    }

    #[test]
    fn cell_alignment_is_shared_only_by_unanimous_columns() -> Result<()> {
        let input = r"\documentclass{amsart}
\usepackage{array}
\begin{document}
\begin{tabular}{|>{\centering}p{.18\textwidth}|p{.2\textwidth}p{.15\textwidth}p{.1\textwidth}|}
\raggedright Regime & \centering Scale & \raggedleft Limit & \centering Name\tabularnewline
\raggedright $\beta_n$ & \centering $1$ & \raggedleft\arraybackslash Fixed & Text\tabularnewline
\end{tabular}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        let spec = doc
            .markers
            .iter()
            .find(|m| m.starts_with(r"\table("))
            .unwrap();
        assert!(spec.ends_with("[|l:18%,|c:20%,r:15%,10%|]{"), "{spec}");
        assert!(!doc.text.contains("ragged") && !doc.text.contains("arraybackslash"));
        verify_layout_fixture(
            input,
            &[
                r"\cells:",
                "Regime",
                "Scale",
                "Limit",
                r#"\aligned_cell("center")"#,
                "Name",
                "Fixed & Text]",
            ],
        )
    }

    #[test]
    fn local_alignment_preserves_blank_columns_and_stacks() -> Result<()> {
        let input = r"\documentclass{amsart}
\begin{document}
\begin{tabular}{p{.2\textwidth}p{.2\textwidth}p{.2\textwidth}}
Name & Description & Area\\
 & \raggedleft Examples & East\\
\centering North & & West\\
\raggedleft South & \shortstack[l]{one\\two} & \\
\end{tabular}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r"\row[Name & Description & Area]",
                r#"\aligned_cell("right")"#,
                r#"\aligned_cell("center")"#,
                r#"\shortstack("left")"#,
                r"\cell()",
                "Examples",
                "West",
            ],
        )
    }

    #[test]
    fn header_alignment_wraps_the_header_without_changing_the_body_columns() -> Result<()> {
        let input = r"\documentclass{amsart}
\usepackage{array,booktabs}
\begin{document}
\begin{tabular}{@{}p{.25\textwidth}p{.31\textwidth}p{.31\textwidth}@{}}
\toprule
\raggedright Feature & \raggedright Distribution in finite products & \raggedright Model \tabularnewline
\midrule
Height & symmetric & directed \\
\bottomrule
\end{tabular}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "[25%,31%,31%]",
                r#"\row(above="top", align="left")[Feature & Distribution in finite products & Model]"#,
                "[Height & symmetric & directed]",
            ],
        )
    }

    #[test]
    fn longtable_caption_is_numbered_before_first_header_and_keeps_cells() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{longtable,array}
\begin{document}
表\ref{tab:one}は\pageref{tab:one}ページ。
\begin{longtable}{|>{\raggedright\arraybackslash}p{.3\textwidth}|p{.42\textwidth}|}
\caption[短い題]{測定値}%
\label{tab:one}\\
\hline 列名 & 単位\\\hline\endfirsthead
\hline 列名 & 単位\\\hline\endhead
長さ & メートル\\\hline
\end{longtable}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert_eq!(doc.text.matches("列名").count(), 1);
        assert_eq!(doc.text.matches("測定値").count(), 1);
        assert!(!doc.text.contains("短い題"));
        let clever = input.replace(r"表\ref", r"\cref");
        let with_prefix = normalize::Document::parse(&clever, false)?;
        assert_eq!(with_prefix.text, doc.text);
        let wide = input.replace(
            "長さ & メートル",
            r"\multicolumn{2}{|l|}{\emph{単位の説明}}\\\hline 長さ & メートル",
        );
        let joined = normalize::Document::parse(&wide, false)?;
        assert_eq!(joined.text.matches("測定値").count(), 1);
        assert!(joined.text.contains("単位の説明"));
        assert_eq!(joined.text.matches(r"\label{tab:one}").count(), 1);
        verify_layout_fixture(
            &wide,
            &[
                r"\longcaption(",
                r#"long="c", repeat=1"#,
                r#"\multicolumn(2, "left")"#,
                r"\number_ref:tab_one",
                "単位の説明",
                "メートル",
            ],
        )?;
        verify_layout_fixture(
            input,
            &[
                r"\longcaption(",
                r#"long="c", repeat=1"#,
                r"\table(",
                r"\number_ref:tab_one",
                "メートル",
            ],
        )
    }

    #[test]
    fn jsclasses_multicolumn_keeps_later_cells_in_their_actual_columns() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{array}
\begin{document}
\begin{tabular}{|l|c|p{5cm}|}
\hline
\multicolumn{2}{|c|}{見出し} & \raggedleft 説明\tabularnewline\hline
例 & \multicolumn{2}{r|}{右寄せ}\\\hline
一 & 二 & \raggedleft 三\tabularnewline\hline
\end{tabular}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"\multicolumn(2, "center")"#,
                r#"\multicolumn(2, "right")"#,
                "見出し",
                "右寄せ",
                "三",
            ],
        )
    }

    #[test]
    fn statements_with_leading_displays_keep_their_body_and_equation_anchor() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsmath,amsthm}
\newtheorem{proposition}{命題}
\begin{document}
命題\ref{p:first}と式\eqref{eq:one}。
\begin{proposition}[条件]\label{p:first}
\begin{align*}
x&=y\\
y&=z
\end{align*}
が成り立つ。
\end{proposition}
\begin{proposition}
\begin{enumerate}
\item 最初の条件。
\begin{equation}
x=z\label{eq:one}
\end{equation}
\item 次の条件。
\end{enumerate}
\end{proposition}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"\proposition(ref="thm_p_first", title="条件"):"#,
                r"\align:",
                "次の条件",
                "eq_one",
            ],
        )
    }

    #[test]
    fn japanese_diagrams_keep_math_and_double_arrows_as_coordinates() -> Result<()> {
        let input = r"\documentclass[uplatex,nomag*,12pt]{jsarticle}
\usepackage{tikz}
\definecolor{mist}{HTML}{EFF5FA}
\definecolor{ink}{HTML}{172E52}
\begin{document}
\begin{center}
\begin{tikzpicture}[x=1cm,y=1cm,every node/.style={font=\small}]
  \fill[mist,rounded corners=4pt] (.05,.12) rectangle (6.53,1.53);
  \foreach \x/\lab in {1/{A},5/{B}}{\node[ink] at (\x,1.1) {$\lab_r$};}
  \draw[ink,thick,<->] (2,1.1)--(4,1.1) node[above,midway]{$\phi$};
  \draw[ink,|<->|] (1,.45)--(5,.45);
\end{tikzpicture}
\end{center}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r"\sketch",
                r"\panel(",
                r#"\segment(tips="both""#,
                r#"\segment(tips="measure""#,
                r"\pin(",
                "A_r",
                "B_r",
                "phi",
            ],
        )
    }

    #[test]
    fn math_arrays_do_not_turn_into_alignments_or_lose_their_rules() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsmath}
\begin{document}
\[
 \begin{array}{c|lc}
      &i\in J &j\in K\\ \hline
 T(t) & B_0   & A+\frac{t}{1-t}\\[2pt]
 T_0(t) & A   & x
 \end{array}
\]
\[
P\qquad\begin{array}{@{}c@{\quad\Longrightarrow\quad}c@{}}
  \begin{array}{c}a\\[-1mm]b\end{array} & c;\\[-0.2em]
  \multicolumn{2}{c}{a+b=c}
\end{array}
\]
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"    array("c|lc";
        & i in J & j in K;
        hline;
        T(t) & B_0 & A+frac(t,1-t); rowgap(2);
        T_0(t) & A & x
    )"#,
                r#"    P wide array("@c@c@c@";
        array("c";
            a; rowgap(-1mm);
            b
        )"#,
                "c semicolon",
                "; rowgap(-0.2em);",
                "colspan(3;",
                "T(t)",
                "T_0(t)",
            ],
        )
    }

    #[test]
    fn highlighted_arrays_keep_their_background_and_row_gap() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{article}
\usepackage{amsmath,xcolor}
\definecolor{ink}{HTML}{102030}
\definecolor{mist}{HTML}{F0F4F8}
\newcommand{\key}[1]{\begingroup\setlength{\fboxsep}{6pt}\colorbox{mist}{\color{ink}$\displaystyle #1$}\endgroup}
\begin{document}
\begin{equation}\label{test}
  \key{\begin{array}{ll}
    \text{A}& x,y\\[2pt]
    \text{B}& z
  \end{array}}
\end{equation}
\end{document}",
            &[
                "my key arg = highlight",
                "fill:rgb {red:240, green:244, blue:248}, pad:6000",
                r#"key(lr(array("ll";"#,
                r#""A" & x,y; rowgap(2);"#,
                r#""B" & z"#,
            ],
        )
    }

    #[test]
    fn semicolons_in_math_cells_keep_their_punctuation_class() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{article}
\usepackage{amsmath}
\newcommand{\myPair}[2]{#1;#2}
\begin{document}
Inline $a;b$ and $\text{;}$.
\[\begin{gathered}
 f\bigl(x;y\bigr)\\
 g(x;y)\\
 \myPair{p}{q}
\end{gathered}\]
\[\begin{bmatrix}u;v&w\\x&\myPair{r}{s}\end{bmatrix}\]
\end{document}",
            &[
                "a;b",
                r#"";""#,
                "big(paren.l)",
                "x semicolon y",
                "big(paren.r)",
                "u semicolon v",
                "p semicolon q",
                "r semicolon s",
            ],
        )
    }

    #[test]
    fn paired_theorem_switches_copy_and_restore_the_declared_style() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsthm}
\newtheorem{proposition}{命題}[section]
\theoremstyle{definition}
\newtheorem{example}[proposition]{例}
\let\savedprop\proposition
\let\savedend = \endproposition
\newcommand{\asexample}{\let\proposition=\example\let\endproposition\endexample}
\newcommand{\restoreprop}{\let\proposition\savedprop\let\endproposition\savedend}
\begin{document}
\section{準備}
\asexample
\begin{proposition}\label{ex:one}First.\end{proposition}
\restoreprop
\begin{proposition}\label{prop:two}Second.\end{proposition}
\begingroup\asexample
\begin{proposition}\label{ex:three}Third.\end{proposition}
\endgroup
\begin{proposition}\label{prop:four}Fourth.\end{proposition}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        let (_, body) = doc.text.split_once(r"\begin{document}").unwrap();
        assert!(
            !body.contains(r"\asexample") && !body.contains(r"\restoreprop"),
            "{body}"
        );
        verify_layout_fixture(
            input,
            &[
                r#"\example(ref="ex_one"):"#,
                r#"\proposition(ref="prop_two"):"#,
                r#"\example(ref="ex_three"):"#,
                r#"\proposition(ref="prop_four"):"#,
            ],
        )
    }

    #[test]
    fn named_theorem_style_is_reused_for_distinct_declarations_and_proof_names() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{jsbook}
\usepackage{amsthm}
\newtheoremstyle{ofga}{0.8em}{0.5em}{\normalfont}
  {}{\bfseries}{．}{0.5em}{}
\theoremstyle{ofga}
\newtheorem{theorem}{定理}[chapter]
\newtheorem{lemma}[theorem]{補題}
\theoremstyle{remark}
\newtheorem{remark}[theorem]{注意}
\renewcommand{\proofname}{\textbf{証明}}
\begin{document}
\chapter{準備}
\begin{theorem}One.\end{theorem}
\begin{proof}[別証]Short.\end{proof}
\begin{lemma}Two.\end{lemma}
\begin{proof}Long.\end{proof}
\begin{remark}Three.\end{remark}
\end{document}",
            &[
                r#"my ofga_style = theorem_style(above=0.8, below=0.5, "ofga")"#,
                r#"ofga_style("定理", "theorem", "chapter")"#,
                r#"ofga_style("補題", "theorem", "chapter")"#,
                r#"newtheorem(style="remark", "注意", "theorem", "chapter")"#,
                r#"my proof = bold_proof "証明""#,
                r#"\proof(title="別証")"#,
            ],
        )
    }
    #[test]
    fn japanese_theorems_share_only_the_counter_not_the_face() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{jsarticle}
\usepackage{amsthm}
\newtheorem{theorem}{定理}[section]
\theoremstyle{definition}
\newtheorem{definition}[theorem]{定義}
\theoremstyle{remark}
\newtheorem{remark}[theorem]{注意}
\begin{document}
\section{準備}
\begin{theorem}Italic.\end{theorem}
\begin{definition}Upright.\end{definition}
\begin{remark}Note.\end{remark}
\end{document}",
            &[
                r#"newtheorem("定理", "theorem", "section")"#,
                r#"newtheorem(style="definition", "定義", "theorem", "section")"#,
                r#"newtheorem(style="remark", "注意", "theorem", "section")"#,
            ],
        )
    }
    #[test]
    fn contents_depth_is_independent_of_section_labels() -> Result<()> {
        let input = r"\documentclass{amsart}
\begin{document}
\tableofcontents
\section{Introduction}
\subsection{Warm-up}
Hello.
\subsection{The map $f$}\label{sec:main}
See \ref{sec:main}.
\end{document}";
        verify_layout_fixture(
            input,
            &[r"\contents(depth=2)()", "# Introduction", "## Warm-up"],
        )?;
        for input in [
            input.replace(
                r"\begin{document}",
                r"\setcounter{tocdepth}{1}\begin{document}",
            ),
            input.replace(
                r"\tableofcontents",
                r"\setcounter{tocdepth}{1}\tableofcontents",
            ),
            input.replace("amsart", "jsbook"),
        ] {
            let doc = normalize::Document::parse(&input, false)?;
            assert!(
                doc.markers.iter().any(|s| s == r"\contents(depth=1)()"),
                "{:?}",
                doc.markers
            );
        }
        Ok(())
    }
    #[test]
    fn enumitem_resume_in_a_statement_carries_its_counter_past_an_inner_list() -> Result<()> {
        let input = r"\documentclass{amsart}
\usepackage{enumitem}
\newtheorem{theorem}{Theorem}
\begin{document}
\begin{theorem}
Assume the following.
\begin{enumerate}
\item First.
\item Second.
\begin{enumerate}\item Left.\item Right.\end{enumerate}
\item Third.
\end{enumerate}
Then the next assertion holds.
\begin{enumerate}[resume]
\item Fourth.
\end{enumerate}
\end{theorem}
\end{document}";
        verify_layout_fixture(input, &["3. Third.", r"\enumerate(start=4):", "4. Fourth."])
    }

    #[test]
    fn ams_list_keeps_its_counter_and_style_across_display_math() -> Result<()> {
        let input = r"\documentclass{amsart}
\usepackage{enumitem}
\newtheorem{theorem}{Theorem}
\begin{document}
\begin{theorem}
Assume the following.
\begin{enumerate}[label=\textup{(\roman*)}]
\item First.
\item For every $x$,
\[ x=x. \]
The same holds for $y$.
\item Finally.
\end{enumerate}
\end{theorem}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"\enumerate(label="(i)"):"#,
                "1. First.",
                "2. For every",
                "The same holds",
                "3. Finally.",
            ],
        )
    }

    #[test]
    fn list_inside_statement_retains_page_targets_in_the_item() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsthm,enumitem}
\newtheorem{lemma}{補題}
\begin{document}
補題\ref{lem:one}の続きは\pageref{it:one}ページ。
\begin{lemma}\label{lem:one}
\begin{enumerate}[label=(\alph*)]
\item $a$ と $b$ を取る。\label{it:one}続いて $c$ を取る。
\item もう一つの項目。
\end{enumerate}
\end{lemma}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"\anchor("it:one")"#,
                r#"\anchor_page("it:one")"#,
                r"\number_ref:lem_one",
                r#"\enumerate(label="(a)"):"#,
                "2. もう一つの項目。",
            ],
        )
    }

    #[test]
    fn japanese_soft_endline_keeps_the_colour_and_live_reference_together() -> Result<()> {
        let tex = r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{xcolor}
\usepackage{cleveref}
\begin{document}
\section{例}\label{first}
まず，
  \Cref{first}を見る。
  {\color{blue}次は
  \cref{first}の続きで，
  確かめる。}終わり。

ここで \Cref{first}に戻る。

色も
  {\color{blue}前に{\color{red}\Cref{first}}後ろ}。
\end{document}";
        for input in [tex, &tex.replace('\n', "\r\n")] {
            verify_layout_fixture(
                input,
                &[
                    r"まず，\Cref:sec_first;を見る。\textcolor(0,0,255)[次は\cref:sec_first;の続きで，確かめる。]終わり。",
                    r"ここで \Cref:sec_first;に戻る。",
                    r"色も\textcolor(0,0,255)[前に\textcolor(255,0,0)[\Cref:sec_first;]後ろ]。",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn color_boxes_keep_the_named_fill_strut_and_inline_formula() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{xcolor}
\definecolor{warm}{HTML}{F4E7CC}
\begin{document}
The \colorbox{warm}{\strut maximum} occurs at \colorbox{warm}{$x=1$}.
Another \colorbox[RGB]{100,150,200}{case}.
Use \colorbox{warm}{$\partial_t u$} and \textcolor[RGB]{0,0,255}{$a\parallel b$}.
\end{document}",
            &[
                "my warm_fill = (244, 231, 204)",
                r"\colorbox(strut=true, warm_fill)[maximum]",
                r"\colorbox(warm_fill)[$ x=1 $]",
                r"\colorbox((100,150,200))[case]",
                r"\colorbox(warm_fill)[$ partial",
                r"\textcolor(0,0,255)[$ a",
            ],
        )
    }

    #[test]
    fn inline_box_macro_keeps_its_size_and_following_theorem_paragraph() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsthm}
\newtheorem{theorem}{Theorem}
\newcommand{\status}{{\normalfont\footnotesize\fbox{確認中}}\ }
\begin{document}
\begin{theorem}\label{thm:x}
\status

続きの段落。
\end{theorem}
\end{document}";
        verify_layout_fixture(
            input,
            &[r"\footnotesize[\framed[確認中]]", "\n\n    続きの段落。"],
        )
    }

    #[test]
    fn leavevmode_separates_only_a_heading_and_its_leading_list() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsthm,enumitem}
\newtheorem{lemma}{Lemma}
\begin{document}
\begin{lemma}[Bound $\mu$]\label{lem:a}\leavevmode% keep the title
\begin{enumerate}\item[(a)] First case.\item[(b)] Second case.\end{enumerate}
\end{lemma}
\begin{proof}\leavevmode
\begin{itemize}\item One.\item Two.\end{itemize}
\end{proof}
\begin{lemma}\leavevmode\label{lem:b}
\begin{enumerate}\item Another.\end{enumerate}
\end{lemma}
\begin{lemma}\begin{enumerate}\item Same line.\end{enumerate}\end{lemma}
\begin{proof}\leavevmode Plain.\end{proof}
\leavevmode\begin{enumerate}\item Outside.\end{enumerate}
See \ref{lem:a} and \ref{lem:b}.
\end{document}";
        for text in [input.to_owned(), input.replace("jsarticle", "amsart")] {
            let doc = normalize::Document::parse(&text, false)?;
            assert_eq!(
                doc.markers
                    .iter()
                    .filter(|s| *s == r"\heading_break()")
                    .count(),
                3,
                "{:?}",
                doc.markers
            );
            verify_layout_fixture(
                &text,
                &[
                    r#"\lemma(ref="lem_a"):"#,
                    r"\theorem_note[Bound $ mu $]",
                    "\\heading_break()\n\n    \\enumerate:",
                    "\\proof:\n    \\heading_break()\n\n    \\itemize:",
                    r#"\lemma(ref="lem_b"):"#,
                    r"See \number_ref:lem_a; and \number_ref:lem_b;",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn proof_trailing_paragraph_is_distinct_from_a_single_line_break() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{jsarticle}
\usepackage{amsthm}
\renewcommand{\proofname}{証明}
\begin{document}
\begin{proof}一つ目。
\end{proof}
\begin{proof}二つ目。

\end{proof}
\end{document}",
            &[
                "\\proof:\n    一つ目。",
                "\\proof(separate=true):\n    二つ目。",
            ],
        )
    }

    #[test]
    fn js_group_endlines_preserve_emphasis_and_explicit_spaces() -> Result<()> {
        let input = r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\begin{document}
\emph{場合分け．}
  初めに\textit{反例}
を示す。\textbf{結論} 本文。

\emph{Remark}
next word.

\emph{前の段落．}

後の段落。
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r"\emph[場合分け．]初めに\textit[反例]を示す。\strong[結論] 本文。",
                r"\emph[Remark] next word.",
                "\\emph[前の段落．]\n\n後の段落。",
            ],
        )
    }

    #[test]
    fn js_list_paragraphs_preserve_an_explicit_indent_after_the_last_item() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex]{jsarticle}
\usepackage{enumitem,amsthm}
\newtheorem{definition}{定義}
\begin{document}
\begin{definition}
\begin{enumerate}
\item[(1)] 初めの条件。
\item[(2)] 次の条件。
\end{enumerate}

位数が零のときの条件。
\end{definition}
\begin{itemize}\item 別の条件。\end{itemize}
この文は字下げしない。
\begin{enumerate}\item 最後の項目。\end{enumerate}\par
改段落。
\end{document}",
            &[
                "    \\new_paragraph()\n\n    位数が零のときの条件。",
                "\\noindent()\n\nこの文は字下げしない。",
                "\\new_paragraph()\n\n改段落。",
            ],
        )
    }

    #[test]
    fn js_list_paragraphs_followed_by_references_keep_the_source_indent() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}
\usepackage{cleveref}
\crefname{section}{節}{節}
\Crefname{section}{節}{節}
\begin{document}
\section{最初}\label{first}
\section{次}\label{second}
\begin{enumerate}\item 条件。\end{enumerate}

\Cref{first,second}から得た結果である。
\begin{enumerate}\item 補足。\end{enumerate}
\cref{first}を見よ。
\begin{enumerate}\item もう一つ。\end{enumerate}\par
\Cref{second}も見よ。
\end{document}",
            &[
                "\\new_paragraph()\n\n\\Cref(\"sec_first, sec_second\")",
                "\\noindent()\n\n\\cref:sec_first;",
                "\\new_paragraph()\n\n\\Cref:sec_second;",
            ],
        )
    }

    #[test]
    fn js_statement_prefixes_and_dependent_equations_remain_editable() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{amsthm,amsmath,cleveref}
\newtheorem{result}{項目}
\renewcommand{\theresult}{P\arabic{result}}
\newtheorem{lemma}[result]{補題}
\newtheorem{fact}[result]{事実}
\numberwithin{equation}{result}
\crefname{result}{項目}{項目}
\begin{document}
\begin{lemma}\label{lem}準備。\end{lemma}
\begin{proof}
\begin{equation}\label{eq:first}x=y\end{equation}
\end{proof}
\begin{fact}\label{next}結論。\end{fact}
\begin{equation}\label{eq:next}y=z\end{equation}
\Cref{lem}と\eqref{eq:first}を用いる。
\end{document}",
            &[
                r#"newtheorem("補題", "result", "document")"#,
                r#"newtheorem("事実", "result", "document")"#,
                r#"equations="result""#,
                r#"\counter_prefix("result", "P")"#,
                r#"\ref_name("result", "項目")"#,
                r"\Cref:thm_lem;",
                r"\paren_ref:eq_first;",
            ],
        )
    }

    #[test]
    fn js_appendix_keeps_japanese_heading_and_short_counter_declarations() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsthm,amsmath,enumitem}
\newtheorem{theorem}{定理}[section]
\newtheorem{lemma}[theorem]{補題}
\numberwithin{equation}{section}
\setlist[enumerate]{leftmargin=2em,itemsep=.25em,topsep=.4em}
\begin{document}
\appendix
\renewcommand{\thetheorem}{\Alph{section}.\arabic{theorem}}
\renewcommand{\theequation}{\Alph{section}.\arabic{equation}}
\section{準備}\label{app}
\begin{lemma}\label{lem}
\begin{enumerate}
\item[(i)] $x$ を取る。
\[x=x.\]
\item[(ii)] 結論を得る。
\end{enumerate}
\end{lemma}
\begin{equation}\label{eq:test}x=x.\end{equation}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"\appendix(short=true, "ja")"#,
                r#"\enumerate(spacing=0.25, margin=2, around=0.4):"#,
                r"- \term[(i)]",
                r"- \term[(ii)] 結論を得る。",
            ],
        )
    }

    #[test]
    fn js_appendix_recognizes_a_saved_command_and_a_heading_only_prefix() -> Result<()> {
        let input = r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{amsmath,amsthm}
\newtheorem{lemma}{補題}[section]
\numberwithin{equation}{section}
\makeatletter
\let\savedApp=\appendix
\renewcommand{\appendix}{\savedApp
    \gdef\thesection{\@Alph\c@section}%
    \gdef\@seccntformat##1{\expandafter\ifx\csname ##1\endcsname\section 付録\fi\csname the##1\endcsname\quad}}
\makeatother
\begin{document}
\section{本文}\label{sec:body}
詳細は付録\ref{app:demo}にある。付録\ref{sec:body}は本文への参照。
\appendix
\section{計算}\label{app:demo}
\begin{lemma}\label{lem:a}主張。\end{lemma}
\begin{equation}\label{eq:a}x=x.\end{equation}
再び付録\ref{app:demo}の補題\ref{lem:a}を使う。番号は\ref{app:demo}。
\end{document}";
        for other in [
            input.replace(r"\let\savedApp=\appendix", r"\let\savedApp=\relax"),
            input.replace(r"\makeatother", r"\let\savedApp\relax\makeatother"),
            input.replace(r"\section 付録", r"\section 資料"),
            input.replace(r"\csname the", r"\csnamethe"),
            input.replace(r"\quad}", r"\quad\relax}"),
        ] {
            let doc = normalize::Document::parse(&other, false)?;
            assert!(doc.markers.iter().any(|m| m == r#"\appendix("ja")"#));
        }
        let (prefix, rest) = input.split_once(r"\makeatletter").unwrap();
        let (_, body) = rest.split_once(r"\makeatother").unwrap();
        let exported = format!("{prefix}{body}").replace(
            r"\appendix",
            r"\appendix
\renewcommand{\thesection}{\Alph{section}}
\makeatletter
\renewcommand{\@seccntformat}[1]{%
  \expandafter\ifx\csname #1\endcsname\section 付録\fi
  \csname the#1\endcsname\quad}
\makeatother",
        );
        let option = r#"\appendix(heading_only=true, "ja")"#;
        for source in [input, exported.as_str()] {
            let doc = normalize::Document::parse(source, false)?;
            assert!(doc.markers.iter().any(|m| m == option), "{:?}", doc.markers);
            verify_layout_fixture(
                source,
                &[
                    option,
                    r"詳細は付録\number_ref:sec_app_demo;にある。付録\number_ref:sec_body;",
                    r"再び付録\number_ref:sec_app_demo;の補題",
                    r"番号は\number_ref:sec_app_demo;。",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn counted_paragraph_keeps_its_counter_and_smallskip_without_a_theorem() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\newcounter{card}[section]
\newenvironment{card}[1]{\par\medskip\noindent\hrule\medskip
\refstepcounter{card}\small\noindent\textbf{カード\thecard：#1}\par\nobreak\smallskip}
{\par\medskip\noindent\hrule\medskip}
\begin{document}
\section{例}
\begin{card}{一つ目}\label{card:one}
\noindent 最初の条件。
\end{card}
\begin{card}{二つ目}\label{card:two}
\noindent カード\ref{card:one}に戻る。
\end{card}
段落の字下げを戻す。
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert_eq!(
            doc.markers
                .iter()
                .filter(|s| s.contains(r"\noindent()"))
                .count(),
            2
        );
        verify_layout_fixture(
            input,
            &[
                r#"step_heading(within="section", gap=false, "カード", "card")"#,
                "[：一つ目]",
                r"\smallskip()",
                "[：二つ目]",
                r"\number_ref:",
            ],
        )
    }

    #[test]
    fn centered_minipage_keeps_its_measure_frame_and_paragraphs() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\begin{document}
前の段落。
\begin{center}
\fbox{\begin{minipage}{0.91\textwidth}
\textbf{主張。}式 $x+y$ を含む。

次の行。
\end{minipage}}
\end{center}
\begin{center}\begin{minipage}[t]{.8\linewidth}枠なし。\end{minipage}\end{center}
後の段落。
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r"\minipage(width=0.91, frame=true):",
                r"\strong[主張。]",
                "次の行。",
                r#"\minipage(width=0.8, align="top"):"#,
                "後の段落。",
            ],
        )
    }

    #[test]
    fn minipages_keep_independent_lines_and_inline_annotations() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{stackengine,ulem,xcolor}
\definecolor{memo}{RGB}{20,90,200}
\newcommand{\noteabove}[2]{\stackon[1pt]{#1}{\makebox[0pt]{\color{memo}\scriptsize #2}}}
\begin{document}
\begin{minipage}[t]{.46\linewidth}
\uline{左側の見出し}

\noteabove{average}{平均}
\hrule
\uwave{波線}
\end{minipage}\hfill\vrule\hfill
\begin{minipage}[t]{.47\linewidth}
\uuline{$a*b$}

$\noteabove{$x+y$}{$x,y$ の和}\le 1$
\end{minipage}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert!(doc
            .markers
            .iter()
            .any(|m| m.contains("widths=(0.46, 0.47), divider=true")));
        assert!(!doc.markers.iter().any(|m| m.contains(r"\pair(")));
        verify_layout_fixture(
            input,
            &[
                r"\my left_pane:",
                r"\minipages(widths=(0.46, 0.47), divider=true, left_pane):",
                r"\double_underline[",
                r"\wavy_underline[",
                "my noteabove = stackon(gap = 0.108, lap = true, color = ink(20, 90, 200))",
                "noteabove(",
                "平均",
                "の和",
            ],
        )
    }

    #[test]
    fn proof_gaps_start_a_new_block() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{jsarticle}
\usepackage{amsthm}
\begin{document}
\begin{proof}
First.

\smallskip
\noindent\textbf{Step 1.} Next.
\end{proof}
\end{document}",
            &[r"\smallskip()", r"\noindent()", r"\strong[Step 1.] Next."],
        )
    }

    #[test]
    fn an_inline_style_in_a_norm_keeps_the_following_sum_in_text_style() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\begin{document}
\[
 \|f-\textstyle\int f\|_2^2\le\|Df\|_2^2:=\sum_i\|D_i f\|_2^2.
\]
\end{document}",
            &[
                "bar.v.double",
                "inline(integral f",
                "|| D f ||_2^2",
                "sum_i",
            ],
        )
    }

    #[test]
    fn display_text_keeps_the_limits_of_an_embedded_sum_without_an_extra_space() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}
\usepackage{amsmath}
\begin{document}
\begin{equation}\label{eq:test}
a=0\quad\text{for every $x>0$ satisfying $\sum_{i=0}^N\kappa_i<1$}
\end{equation}
\end{document}",
            &[
                r#""for every ""#,
                r#"" satisfying ""#,
                "display(sum_(i=0)^N kappa_i<1)",
            ],
        )
    }

    #[test]
    fn ams_math_styles_stay_editable_in_groups_and_alignment_cells() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{amsmath}
\begin{document}
Consider $\displaystyle \sum_{i=1}^n {\textstyle \frac{1}{i}}$.
\begin{align*}
  a &= {\scriptstyle b} + c \\
  d &= \scriptscriptstyle e
\end{align*}
\end{document}",
            &["display(", "inline(", "script(", "scriptscript("],
        )
    }

    #[test]
    fn japanese_mathematics_uses_unpaired_fences_and_real_scripts() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{mathtools}
\newcommand{\backwards}{d_{\overleftarrow{\mathrm F}}}
\begin{document}
$F=\{$ 左右に分けた括弧 $\}$ と $[0,r)$、$(a,b]$。

$\|\|g\|_2\|_q$ と $\backwards$。
\[
 0<x\le 1ならば，\quad A=\begin{psmallmatrix}0&-1\\1&0\end{psmallmatrix}
 \text{ by \emph{definition}}
\]
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "brace.l",
                "brace.r",
                "bracket.l",
                "bracket.r",
                "bar.v.double",
                "psmallmatrix(",
                "ならば",
                "definition",
            ],
        )
    }

    #[test]
    fn rules_are_coloured_vectors_with_physical_dimensions() -> Result<()> {
        let input = r"\documentclass{article}
\begin{document}
First
\textcolor{blue}{\rule{.5\linewidth}{.7pt}}
Second
\rule{20mm}{1bp}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        // Half of article.cls's 345 TeX point line, in hundredths of a bp.
        assert!(
            doc.markers.iter().any(|m| m.contains("drawing(17186,70,")),
            "{:?}",
            doc.markers
        );
        verify_layout_fixture(input, &["ink(0,0,255)", "drawing(5669,100,"])
    }

    #[test]
    fn math_accents_are_editable_operators_including_dot_next_to_a_product() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{amsmath,amssymb}
\newcommand{\pb}{\partial_b}
\newcommand{\caron}{\check}
\begin{document}
Consider $\caron V_{F_a}$, $\Check{X}$ and $\pb^j h$.
\[
 \dot p + \ddot{x} + \dddot y + \ddddot z + a \cdot (b+c).
\]
Compare $\acute x + \grave y +\breve{z}+\mathring{B}$.
\end{document}",
            &[
                "check(V)",
                "check(X)",
                "dot(p)",
                "ddot(x)",
                "dddot(y)",
                "ddddot(z)",
                "acute(x)",
                "grave(y)",
                "breve(z)",
                "ring(B)",
            ],
        )
    }

    #[test]
    fn author_notes_and_accents_keep_balanced_metadata_and_a_single_heading() -> Result<()> {
        let tex = r#"\documentclass{jsarticle}
\title{Erd\H{o}s と \'Swiat}
\author{M{\"u}ller\thanks{First\\\texttt{author@example.invalid}} \and Smith\thanks{Second\\Note}}
\date{}
\begin{document}
\maketitle
\section{Garc\'{\i}a と \L{}ukasz}\label{sec:a}
\Cref{sec:a,% comment
sec:b}.
\section{Second}\label{sec:b}
\end{document}"#;
        let doc = normalize::Document::parse(tex, false)?;
        let text = doc.text.split_once(r"\begin{document}").unwrap().1;
        assert!(text.contains("Erdős と Świat"), "{text}");
        assert!(
            text.contains("Müller")
                && text.contains("First")
                && text.contains("Smith")
                && text.contains("Second")
                && !text.contains("（First"),
            "{text}"
        );
        assert!(doc
            .markers
            .iter()
            .any(|s| s == r#"\code("author@example.invalid")"#));
        assert!(
            text.contains(r"\section{García と Łukasz}\label{sec:a}"),
            "{text}"
        );
        for key in ["sec:a", "sec:b"] {
            assert!(text.contains(&format!(r"\ref{{{key}}}")), "{text}");
        }
        assert!(!text.contains(r"\Cref"));
        verify_layout_fixture(
            tex,
            &[
                "Erdős と Świat",
                "Müller",
                r#"\code("author@example.invalid")"#,
                r"\authors:",
                r#"Müller\thanks[First\newline()\code("author@example.invalid")]"#,
                r"Smith\thanks[Second\newline()Note]",
            ],
        )
    }

    #[test]
    fn author_note_breaks_keep_their_unit_and_leave_soft_wraps_alone() -> Result<()> {
        let input = r"\documentclass{article}
\title{Title}
\author{A\thanks{First
institute\\[.4ex]Contact} \and B\thanks{Second\\Office}}
\date{}
\begin{document}
\maketitle
Text.
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"A\thanks[First institute\linebreak(unit="ex", 0.4)Contact]"#,
                r"B\thanks[Second\newline()Office]",
            ],
        )
    }

    #[test]
    fn slide_labels_and_page_links_survive_frame_normalization() -> Result<()> {
        let tex = r"\documentclass{beamer}
\begin{document}
\begin{frame}[plain,label=one]{Intro}
See \ref{two} on \pageref{two}.
\end{frame}
\frame[label=two]{\frametitle{Next}See \ref{one}.}
\end{document}";
        let doc = normalize::Document::parse(tex, false)?;
        for expected in [
            r"\begin{frame}[label=one]",
            r"\begin{frame}[label=two]",
            r"\pageref{two}",
            r"\ref{one}",
        ] {
            assert!(doc.text.contains(expected), "{}", doc.text);
        }
        Ok(())
    }

    #[test]
    fn exported_beamer_spans_keep_spaces_and_the_end_of_display_paragraphs() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[dvipdfmx,aspectratio=169,11pt,t]{beamer}
\usetheme{Boadilla}
\setbeamertemplate{footline}[frame number]
\usepackage{pxjahyper}
\begin{document}
\begin{frame}[c]{Test}
\centering
\textbf{Heading}
\par
\raggedright
{\color[RGB]{255,0,0}距離 }{\color[RGB]{255,0,0}$ d $}{\color[RGB]{255,0,0} を測る}
\begin{equation*}
  d = 1
\end{equation*}

\smallskip
Next
\end{frame}
\end{document}",
            &[
                r"\centerline[",
                "距離 ",
                " を測る",
                r"\new_par()",
                r"\smallskip()",
            ],
        )
    }

    #[test]
    fn exported_beamer_sections_paths_and_bibliography_stay_editable() -> Result<()> {
        verify_layout_pages(
            r"\documentclass[dvipdfmx,aspectratio=169,11pt,t]{beamer}
\usetheme{Boadilla}
\usecolortheme{seagull}
\setbeamertemplate{footline}[frame number]
\usepackage{pxjahyper}
\usepackage{tikz}
\begin{document}
\section{準備}
\begin{frame}[c]
  \centering\Large\insertsectionhead
\end{frame}
\begin{frame}[c]{Shape}
\resizebox{\ifdim\width>\linewidth\linewidth\else\width\fi}{!}{%
  \fontsize{9.96264bp}{11.95517bp}\selectfont
  \begin{tikzpicture}[x=9.9626401bp,y=-9.9626401bp,line join=round]
    \path (0,0) rectangle (8,3);
    \path[draw={rgb,255:red,2;green,10;blue,110},line width=0.3985056bp]
      (1,2) -- (3,1) .. controls (3,2) and (4,2) .. (5,1) -- cycle;
    \node[anchor=west,inner sep=0pt,outer sep=0pt,scale=1,text={rgb,255:red,0;green,0;blue,0}] at (6,1) {A\ensuremath{\mu}};
  \end{tikzpicture}%
}
\bigskip
Caption \ensuremath{\bigcirc}\ensuremath{\times}
\begin{equation*}
  x=1\qquad \text{\cite[§6.1]{a}.}
\end{equation*}
\end{frame}
\begin{frame}[allowframebreaks,c]{References}
\begingroup
\setbeamertemplate{bibliography item}[text]
\begin{thebibliography}{A}
\bibitem[A]{a} Title
\end{thebibliography}
\endgroup
\end{frame}
\end{document}",
            &[
                r"\sectionpage()",
                r"\drawing(8000,3000,",
                "pen(width=40,ink(2,10,110))",
                "curve_to(pt(3000,2000),pt(4000,2000),pt(5000,1000))",
                "close_path",
                "Aμ",
                "○×",
                r"\displayline[",
                r#"\bibref("a"), §6.1].]"#,
                r"\thebibliography(",
            ],
            3,
        )
    }

    #[test]
    fn beamer_title_rule_and_section_bar_use_the_template() -> Result<()> {
        let input = r"\documentclass[aspectratio=169]{beamer}
\definecolor{track}{HTML}{D6DEE5}
\definecolor{active}{HTML}{007B78}
\setbeamercolor{normal text}{fg=black,bg=white}
\setbeamertemplate{frametitle}{\insertframetitle\textcolor{track}{\rule{\linewidth}{0.7pt}}}
\setbeamertemplate{headline}{\fill[track] (0,0) rectangle (\paperwidth,2pt);\fill[active] (0,0) rectangle ({\insertframenumber/\mainframetotal*\paperwidth},2pt);}
\begin{document}
\section[Intro]{Introduction}
\begin{frame}{First}
One
\end{frame}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "stroke = ink(214, 222, 229)",
                "active = ink(0, 123, 120)",
                "progress = 1.993",
                "track = ink(214, 222, 229)",
                "rule = 0.7",
                r#"\frame(section = "Intro")[First]"#,
            ],
        )?;
        // With a measured title the lone 2pt progress strip must also
        // reserve space, even without a section-navigation color box.
        let measured = input.replace(
            r"\definecolor{track}",
            r"\usepackage{xeCJK}
\setbeamerfont{frametitle}{size=\Large}
\definecolor{track}",
        );
        verify_layout_fixture(&measured, &["space = 1.992528", "progress = 1.993"])
    }

    #[test]
    fn standalone_heading_rules_follow_geometry_and_bookmarks() -> Result<()> {
        let input = r"\documentclass[11pt,a4paper]{jsarticle}
\usepackage[margin=17.5mm]{geometry}
\definecolor{ink}{HTML}{172E52}
\newcommand{\breakline}{\color{ink}\hrule height .7pt}
\newcommand{\parthead}[2]{\clearpage\refstepcounter{section}\label{#1}#2\breakline}
\begin{document}
\begin{center}{\LARGE Title\par}\end{center}
\refstepcounter{section}\label{a}\pdfbookmark[1]{1 First}{nav}
{\Large\bfseries 1\quad First\par}\breakline
Text.
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert!(doc.text.contains(r"\section{First}\label{a}"));
        assert!(doc.markers.iter().any(|m| m == r"\breakline()"));
        verify_layout_fixture(
            input,
            &[
                r"\center:",
                "\\breakline()",
                "separator(color = ink(23, 46, 82), 543.188, 0.764)",
            ],
        )
    }

    #[test]
    fn notes_keep_the_rule_small_headings_and_bottom_notes() -> Result<()> {
        let input = r"\documentclass[11pt,a4paper]{jsarticle}
\usepackage[margin=20mm]{geometry}
\definecolor{ink}{HTML}{172E52}
\definecolor{blueink}{HTML}{225C8F}
\newcommand{\breakline}{\par{\color{blueink}\hrule height .7pt}}
\newcommand{\parthead}[2]{\clearpage\refstepcounter{section}\label{#1}#2\breakline}
\newcommand{\sub}[1]{\par\addvspace{1.55ex}#1\par}
\begin{document}
\parthead{a}{Test}
\sub{Measure}
Body\footnote{A \textit{citation} about $\ell^1$.}
\begin{equation}\label{a1}a=b\end{equation}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        for marker in [
            r"\parthead{",
            "\\subheading{\n\n",
            r#"\note("A citation about ℓ¹.")"#,
        ] {
            assert!(doc.markers.iter().any(|m| m == marker), "{:?}", doc.markers);
        }
        verify_layout_fixture(
            input,
            &[
                "ink(34, 92, 143)",
                // platex + dvipdfmx: geometry receives the class's explicit
                // a4paper option. 11pt usemag scales paper, margin and rule.
                // 527.669bp between the margins, in a local 2bp em.
                "separator(color = ink(34, 92, 143), 527.668, 0.764)",
                "size=11",
                "sheetscale=1.095",
                "margin=21.9",
                "custom=true",
                r#"display_breaks="tex""#,
                r#"equations="document""#,
                "$$:eq_a1",
            ],
        )
    }
    #[test]
    fn amsplain_selects_the_manual_list_style_without_changing_the_citation() -> Result<()> {
        let input = r"\documentclass{amsart}
\begin{document}
See \cite{one}.
\bibliographystyle{amsplain}
\begin{thebibliography}{1}
\bibitem{one} First.
\end{thebibliography}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"\reference_list(style="amsplain", widest="1", "References"):"#,
                r#"\bibitem("one", "1")"#,
                r#"\citation("one")"#,
            ],
        )
    }

    #[test]
    fn ordered_bibliographies_have_an_explicit_scope() -> Result<()> {
        for (class, list) in [
            ("amsart", r#"\reference_list(widest="99", "#),
            ("jsarticle", r#"\reference_section(widest="99", "#),
        ] {
            let input = r"\documentclass{CLASS}
\begin{document}
See \cite{second,first}.
\begin{thebibliography}{99}
\bibitem{first} First.
\bibitem[A(2020)]{second} Second.
\end{thebibliography}
After the list.
\end{document}"
                .replace("CLASS", class);
            verify_layout_fixture(
                &input,
                &[
                    list,
                    r#"\bibitem("first", "1")"#,
                    r#"\bibitem("second", "A(2020)")"#,
                    "After the list.",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn js_size_groups_bind_only_the_open_paragraph_and_local_table() -> Result<()> {
        let before = r"\documentclass{jsarticle}
\usepackage{array}
\newenvironment{indexentries}
{\begin{center}\footnotesize
 \setlength{\tabcolsep}{3pt}
 \setlength{\emergencystretch}{3em}
 \Urlmuskip=0mu plus 1mu\sloppy
 \begin{tabular}{lr}}
{\end{tabular}\end{center}}
\begin{document}
冒頭の式 $p=1$。";
        let group = r"\begingroup
\small\setlength{\parskip}{1pt}
小さい文字。\par
\endgroup
\begin{indexentries}
表中 & 項目\\
\end{indexentries}
次の段落。
\end{document}";
        for (separator, open) in [("\n", true), ("\n\n", false), ("\\par\n", false)] {
            let input = format!("{before}{separator}{group}");
            let doc = normalize::Document::parse(&input, false)?;
            assert_eq!(doc.markers.iter().any(|m| m == r"\end_size(9)"), open);
            assert!(!doc.markers.iter().any(|m| m == r"\body_font(8)"));
            assert!(doc.notes.iter().any(|n| n.contains("URL の改行")));
        }
        verify_layout_fixture(
            &format!("{before}\n{group}"),
            &[
                r"\end_size(9)",
                r"\body_font(parskip=0.996, 9)",
                r"\table(size=8, padding=3",
                "\\noindent()\n\n次の段落。",
            ],
        )
    }

    #[test]
    fn jsclasses_retain_rich_headings_and_one_linked_bibliography() -> Result<()> {
        let input = r"\documentclass[11pt,nomag*]{jsarticle}
\usepackage[margin=20mm]{geometry}
\title{測度空間\\[2pt]{\large 定義と例}}
\author{}\date{研究会}
\begin{document}
\maketitle
\section{空間 $K(X)$}\label{sec:k}
第\ref{sec:k}節，\cite{second} と式\eqref{eq:x}．
\begin{equation}\label{eq:x}x=1\end{equation}
\phantomsection\label{sec:bib}\pdfbookmark[1]{参考文献}{nav}
\begin{thebibliography}{9}
\bibitem{first} First.
\bibitem{second} Second.
\end{thebibliography}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert_eq!(doc.text.matches("参考文献").count(), 1);
        assert!(doc
            .markers
            .iter()
            .any(|m| m.contains("title-argument:section")));
        verify_layout_fixture(
            input,
            &[
                "jsarticle(\n    size=11,\n    margin=20,\n    magnify=false,\n    fixed=true,",
                r#"equations="document""#,
                "$$:eq_x",
                "\\subtitle(grouped=true):\n    定義と例",
                r#"\section_title(numbered=true, ref="sec_k")[空間 $"#,
                "\\bibliography_section:\n    #:sec_bib 参考文献",
                r"\number_ref:sec_k",
                r"\paren_ref:eq_x",
                r#"\citation("second")"#,
                r#"\bibitem("first", "1")"#,
            ],
        )
    }

    #[test]
    fn jsclasses_article_default_label_gap_keeps_the_description_list() -> Result<()> {
        for gap in [
            r"[leftmargin=*,labelsep=0.5em]",
            r"\setlength{\labelsep}{.5em}",
        ] {
            let input = format!(
                r"\documentclass[11pt]{{article}}
\usepackage[margin=1in]{{geometry}}
\usepackage{{enumitem}}
\begin{{document}}
\begin{{description}}{gap}
  \item[Start.] First entry.
  \item[Finish.] Second entry.
\end{{description}}
\end{{document}}"
            );
            verify_layout_fixture(
                &input,
                &[
                    r"\description:",
                    r"- \term[Start.] First entry.",
                    r"- \term[Finish.] Second entry.",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn jsclasses_xearticle_preserves_localized_summary_and_reference_names() -> Result<()> {
        let input = r"\documentclass[11pt,a4paper]{article}
\usepackage{fontspec}
\usepackage[margin=23mm]{geometry}
\renewcommand{\abstractname}{概要}
\renewcommand{\contentsname}{目次}
\renewcommand{\refname}{参考文献と資料}
\begin{document}
\begin{abstract}
短い要旨。
\end{abstract}
\tableofcontents
\section{導入}
文献\cite{first}。
\begin{thebibliography}{9}
\bibitem{first} A. Author, Title.
\end{thebibliography}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "xearticle(",
                r#"\abstract(name="概要")"#,
                r#"\contents(name="目次", depth=3)()"#,
                r#"\reference_section(widest="9", "参考文献と資料")"#,
                r#"\bibitem("first", "1")"#,
            ],
        )
    }

    #[test]
    fn jsclasses_bibtex_titles_keep_their_scoped_face_across_source_lines() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\begin{document}
本文。
\begin{thebibliography}{9}
\bibitem{one} A.~Writer.
\newblock {\em Metric {Measure}
  Geometry}, volume~1.
\bibitem{two} B.~Author.
\newblock {\itshape Journal}, 2026.
\end{thebibliography}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r"Writer. \newblock()\emph[Metric Measure Geometry], volume",
                r"Author. \newblock()\textit[Journal], 2026.",
            ],
        )
    }

    #[test]
    fn jsclasses_keep_manual_reference_spacing_relative_to_the_local_pitch() -> Result<()> {
        for (bookmark, spacing, expected) in [
            (
                "",
                r"\setlength{\itemsep}{-0.2\baselineskip}",
                r#"\reference_section(widest="9", itemsep_lines=-0.2, "参考文献")"#,
            ),
            (
                "",
                r"\raggedright\itemsep = -.2 \baselineskip\relax",
                r#"\reference_section(widest="9", align="left", itemsep_lines=-0.2, "参考文献")"#,
            ),
            (
                "",
                r"\itemsep 2pt\centering",
                r#"\reference_section(widest="9", align="center", itemsep=2.0, "参考文献")"#,
            ),
            (
                r"\phantomsection\label{sec:bib}\pdfbookmark[1]{参考文献}{nav}",
                r"\itemsep=.25\baselineskip",
                r"\bibliography_section(itemsep_lines=0.25)",
            ),
            (
                r"\phantomsection\label{sec:bib}\pdfbookmark[1]{参考文献}{nav}",
                r"\setlength{\itemsep}{1.5pt}",
                r"\bibliography_section(itemsep=1.5)",
            ),
        ] {
            let input = format!(
                r"\documentclass{{jsarticle}}
\begin{{document}}
文献\cite{{one,two}}。
{bookmark}
\begin{{thebibliography}}{{9}}
{spacing}
\bibitem{{one}} First.
\bibitem{{two}} Second.
\end{{thebibliography}}
\end{{document}}"
            );
            verify_layout_fixture(
                &input,
                &[
                    expected,
                    r#"\bibitem("one", "1")"#,
                    r#"\bibitem("two", "2")"#,
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn jsclasses_manual_bibliography_labels_do_not_step_the_counter() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\begin{document}
文献\cite{one,two}。
\begin{thebibliography}{Kirszbraun}
\bibitem[CG-R]{cg} First.
\bibitem{one} Second.
\bibitem[Kirszbraun]{k} Third.
\bibitem{two} Fourth.
\end{thebibliography}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"\reference_section(widest="Kirszbraun", "参考文献")"#,
                r#"\bibitem("cg", "CG-R")"#,
                r#"\bibitem("one", "1")"#,
                r#"\bibitem("k", "Kirszbraun")"#,
                r#"\bibitem("two", "2")"#,
            ],
        )
    }

    #[test]
    fn jsclasses_item_commands_keep_question_and_answer_in_one_list() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{enumitem}
\newcommand{\qa}[2]{\item[\textbf{Q.}] #1\par\noindent\textbf{A.}\ #2}
\begin{document}
\begin{enumerate}[leftmargin=2.2em,label=\arabic*.,itemsep=6pt]
\qa{最初の質問}{最初の答え}
\qa{二つ目の質問}{二つ目の答え}
\end{enumerate}
結び。
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"\enumerate(spacing=0.6, label="1.", margin=2.2)"#,
                r"- \term[\strong[Q.]] 最初の質問",
                r"- \term[\strong[Q.]] 二つ目の質問",
                "二つ目の答え",
            ],
        )
    }

    #[test]
    fn jsclasses_mix_explicit_labels_with_regular_items_and_preserve_answers() -> Result<()> {
        let source = r"\documentclass{jsarticle}
\usepackage{enumitem}
\begin{document}
\begin{enumerate}[series=quiz]
\item First.
\item[\textbf{Q.}] Question?
\par\noindent\textbf{A.} Answer.
\item Second.
\end{enumerate}
\begin{itemize}
\item[Case $x$] Case one.
\item Other case.
\end{itemize}
\begin{enumerate}[resume=quiz]\item Third.\end{enumerate}
\end{document}";
        verify_layout_fixture(
            source,
            &[
                "1. First.",
                r"- \term[\strong[Q.]] Question?",
                "Answer.",
                "2. Second.",
                r"- \term[Case $ x $] Case one.",
                "- Other case.",
                r"\enumerate(start=3)",
                "3. Third.",
            ],
        )
    }

    #[test]
    fn wide_aligned_displays_keep_one_unnumbered_group() -> Result<()> {
        if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_none()
            || std::env::var_os("YUMARK_FONTS").is_none()
        {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let project = Project {
            label: "aligned displays".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        for class in ["{amsart}", "[uplatex,dvipdfmx]{jsarticle}"] {
            let input = format!("\\documentclass{class}\n")
                + r"\usepackage{amsmath}
\begin{document}
First\[
  \begin{aligned}
    P&=p&&\text{for }x>0\\
    Q&=q&&\text{for }x<0
  \end{aligned}
\]
\[\begin{aligned}x&=a&&b\end{aligned}\]
\[\begin{aligned}x&=a&y&\\z&=b&w&=c\\\end{aligned}\]
\begin{equation}\begin{aligned}p&=1&q&\end{aligned}\end{equation}
\[\begin{aligned}u&=3\\v&=4\end{aligned}\]
\begin{align*}
  x&=a&y&=b\\
  z&=c&w&=d
\end{align*}
\begin{equation}\label{eq:last}a=b\end{equation}
See \eqref{eq:last}.
\end{document}";
            std::fs::write(project.root.join("main.tex"), input)?;
            let (path, source, map) = project.document_draft("main.tex")?;
            let files = project.verify_migration(&path, &source, &map)?;
            assert_eq!(source.matches("$$:\n").count(), 4, "{source}");
            assert!(
                source.contains("aligned(") && source.contains("$$:eq_last"),
                "{source}"
            );
            let mut composer = fuzukue_v3::layout::Composer::default();
            let tex = String::from_utf8(composer.export("main.yu", &source, &files, "tex")?)?;
            let stops = tex
                .split(r"\begin{aligned}")
                .skip(1)
                .map(|group| {
                    group
                        .split_once(r"\end{aligned}")
                        .unwrap()
                        .0
                        .matches('&')
                        .count()
                })
                .collect::<Vec<_>>();
            assert_eq!(stops, [6, 3, 6, 3, 2], "{tex}");
            assert_eq!(tex.matches(r"\begin{align*}").count(), 1, "{tex}");
            assert_eq!(tex.matches(r"\begin{equation}").count(), 2, "{tex}");
        }
        Ok(())
    }

    #[test]
    fn jsclasses_keep_one_author_and_one_equation_across_lines() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsmath}
\title{幾何学}
\author{著者\\大学\\\texttt{a@example.org}}\date{}
\begin{document}
\maketitle
\[\begin{aligned}x&=1\\y&=2\end{aligned}\]
\[\begin{aligned}u&=3\\v&=4\end{aligned}\tag{A}\label{eq:one}\]
式\eqref{eq:one}。
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "\\author:\n    著者\n\n    大学",
                "aligned(\n        x & =1;",
                "aligned(\n        u & =3;",
                r#") \label("eq_one") \tag("A")"#,
            ],
        )
    }

    #[test]
    fn jsclasses_keep_split_separate_from_aligned_with_one_tag_per_display() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsmath}
\begin{document}
\begin{equation}\label{eq:one}
\begin{split}x&=a\\&=b\end{split}
\end{equation}
\[\begin{aligned}u&=c\\&=d\end{aligned}\]
\[\begin{split}x+y\\&=w\end{split}\tag{QM}\label{eq:two}\]
式\eqref{eq:one}，\eqref{eq:two}。
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "split(\n        x & =a;",
                "& =b",
                "aligned(\n        u & =c;",
                "split(\n        x+y;",
                "& =w",
                r#") \label("eq_two") \tag("QM")"#,
            ],
        )
    }

    #[test]
    fn empty_set_subscripts_survive_the_equation_and_label() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{amsmath,amssymb}
\newcommand{\SepScale}{\operatorname{SepScale}}
\newcommand{\vL}{\boldsymbol L}
\begin{document}
\begin{equation}\label{eq:positive}
\SepScale_{N,\varnothing}(X;\vL_\varnothing\mid Y)=S_\emptyset
\end{equation}
式\eqref{eq:positive}．
\end{document}",
            &[
                "$$:eq_positive",
                r"\SepScale;_(N,emptyset.alt)",
                r"\vL;_emptyset.alt mid Y",
                "=S_emptyset",
                r"\paren_ref:eq_positive;",
            ],
        )
    }

    #[test]
    fn mathpar_keeps_named_rules_and_their_premises_in_one_display() -> Result<()> {
        let input = r"\documentclass[11pt]{article}
\usepackage{mathpartir}
\usepackage{amssymb}
\begin{document}
$\emptyset\ne\varnothing$
\begin{mathpar}
\inferrule*[Right=Var]{P \\ Q}{R_{\varnothing}}\qquad
\inferrule*[Right=Lam]{A}{B}\\
\inferrule*[Right={Pair, first}]{C,D \\ E}{F}
\end{mathpar}
\[X+\inferrule*[Right=Step]{I}{J}\]
Inline $\inferrule{A}{B}$.
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "emptyset",
                "emptyset.alt",
                "infer(premises(",
                "\"Var\") wide infer(",
                "\"Lam\")",
                "\"Pair, first\")",
                "infer(I, J, \"Step\")",
                "infer(A, B)",
            ],
        )
    }

    #[test]
    fn jsclasses_grouped_formulas_keep_the_lengths_between_rows() -> Result<()> {
        let input = r"\documentclass[11pt]{article}
\usepackage[margin=25mm]{geometry}
\setlength{\emergencystretch}{1.5em}
\usepackage{amsmath}
\begin{document}
\[f(x)=\begin{cases}a&x>0\\[.4em]b&x\le 0\end{cases}\]
\begin{equation}\label{eq:one}
\begin{split}x&=a\\[-2pt]&=b\end{split}
\end{equation}
\[\begin{aligned}u&=c\\[-1mm]&=d\end{aligned}\]
\[\begin{gathered}i,j\\[0.5em]m,n\end{gathered}\]
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "emergency_stretch=1.5",
                "cases(",
                "rowgap(0.4em),",
                "split(",
                "rowgap(-2);",
                "aligned(",
                "rowgap(-1mm);",
                "gathered(",
                "rowgap(0.5em);",
            ],
        )
    }

    #[test]
    fn jsclasses_keep_named_subtitle_sizes_in_selected_title_lines() -> Result<()> {
        let input = r"\documentclass[11pt]{jsarticle}
\newif\ifnotes\notestrue
\newif\ifextras\extrastrue
\title{幾何学\\{\large 定義と例}\\[0.5em]
\ifnotes\ifextras{\normalsize 講義と補足}\else{\normalsize 講義}\fi\else{\normalsize 配布用}\fi
\\{\small 第三版}}
\author{}\date{}
\begin{document}
\maketitle
本文。
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "\\subtitle(grouped=true):\n    定義と例",
                "\\subtitle(grouped=true):\n    \\normalsize[講義と補足]",
                "\\subtitle(grouped=true):\n    \\small[第三版]",
            ],
        )
    }

    #[test]
    fn a_picture_keeps_the_frame_and_live_formula_labels() -> Result<()> {
        let s = r"\documentclass{jsarticle}
\setlength{\unitlength}{1bp}
\begin{document}
\begin{picture}(150,90)(-10,0)
\put(0,15){\vector(1,0){90}}
\put(100,15){$x_i$}
\put(12,70){$\mathcal A\longrightarrow B$}
\qbezier(0,15)(44,60)(90,15)
\put(90,15){\circle*{4}}
\end{picture}
\end{document}";
        verify_layout_fixture(
            s,
            &[
                r#"\sketch(unit="bp", canvas=(150, 90))"#,
                r"\segment(vector=true, (10, 15), (100, 15))",
                r"\ring(width=0, fill=(0, 0, 0), (100, 15),",
                r"\quadratic((10, 15), (54, 60), (100, 15))",
                r#"\pin(side="baseline", padding=0, (110, 15))"#,
                r#"\pin(side="baseline", padding=0, (22, 70))"#,
                "x_i",
                "cal(A)",
                "arrow.r.long",
            ],
        )
    }

    #[test]
    fn pgfplots_keeps_functions_instead_of_sampled_coordinates() -> Result<()> {
        let source = r"\documentclass[11pt]{amsart}
\usepackage{pgfplots}
\begin{document}
\begin{figure}
\begin{tikzpicture}
\begin{axis}[width=.9\textwidth,height=55mm,domain=-2:2,samples=100,
  ymin=-.1,ymax=1.1,xlabel={$\theta$},ylabel={Intensity},
  xtick={-1,0,1},xticklabels={$-1$,$p=0$,$1$},grid=major,grid style={gray!18},
  legend style={at={(.02,.98)},anchor=north west,draw=none,fill=white}]
\addplot[very thick,blue!65!black] {exp(-3*(1-cos(deg(x)))^2/2)};
\addlegendentry{curve}
\addplot[orange,dashed] {0.2};
\addplot[only marks,mark=*,mark size=2pt,teal] coordinates {(0,1)};
\end{axis}
\end{tikzpicture}
\caption{Measured curve.}\label{fig:curve}
\end{figure}
See Figure~\ref{fig:curve}.
\end{document}";
        let doc = normalize::Document::parse(source, false)?;
        assert!(doc.pending.is_empty(), "{:?}", doc.pending);
        assert!(doc
            .markers
            .iter()
            .any(|s| s.contains("graph_on(frame, -2, 2, 99,")));
        verify_layout_fixture(
            source,
            &[
                "use std::mark::plot::*",
                "use std::stats::numeric::{exponential, square}",
                r"\framed_plot(",
                "numeric_axis(",
                "line_key(pen1, \"curve\")",
                r"graph_on(frame, -2, 2, 99, \x -> exponential(-3.0 * square(1.0 - cos_rad(x)) / 2.0))",
                "ink(0, 0, 166)",
                "p=0",
                "θ",
                "scatter(radius=",
                "dash=272",
                "Measured curve.",
            ],
        )?;
        for (before, after) in [
            ("samples=100", "samples=9999999"),
            ("0.2};", "1/x};"),
            ("ymax=1.1", "ymax=0.8"),
            ("grid=major", "axis x line=middle"),
            ("xlabel=", "xlabel=missing,unknown="),
            ("p=0", r"\custom{x}"),
            (r"\end{axis}", r"\addplot table {data.csv};\end{axis}"),
            ("1-cos", "1-somefunction"),
        ] {
            let bad = source.replace(before, after);
            let doc = normalize::Document::parse(&bad, false)?;
            assert!(
                doc.pending.iter().any(|raw| raw.contains(r"\begin{axis}")),
                "{after}"
            );
            assert!(!doc.markers.iter().any(|s| s.contains("plot_area(")));
        }
        Ok(())
    }

    #[test]
    fn literal_tikz_paths_are_readable_and_keep_postfix_labels() -> Result<()> {
        let s = r"\documentclass{amsart}
\begin{document}
\begin{tikzpicture}[x=1.5cm,y=1cm,every node/.style={font=\small}]
\fill[blue!10] (0,0) -- (1,2) -- (3,0) -- cycle;
\draw (0,0) ellipse (1 and 0.5);
\draw[->] (0,0) -- (3,0) node[below right] {$\alpha$};
\fill[gray!20] plot[smooth] coordinates {(0,0) (1,1) (2,1)}
 -- plot[smooth] coordinates {(2,2) (1,2) (0,1)} -- cycle;
\draw[red,thick] plot[smooth] coordinates {(0,0) (1,1) (2,1)};
\coordinate (A) at (1,0);
\draw[->] ([yshift=2pt]A) .. controls (2,1) and (2,2) .. node[pos=0.4,right] {$f$} (3,1);
\end{tikzpicture}
\end{document}";
        let d = normalize::Document::parse(s, false)?;
        assert!(d.pending.is_empty(), "{:?}", d.pending);
        verify_layout_fixture(
            s,
            &[
                r"\sketch(x=1.5)",
                r"\oval((0, 0), (1, 0.5))",
                r"\plot(closed=true",
                r"\ribbon(fill=",
                r"\plot(smooth=true",
                r"\cubic(arrow=",
                r#"\pin(side="below right""#,
                "alpha",
            ],
        )?;
        for unsupported in [
            r"\draw (0,0) arc (10:90:3);",
            r"\draw (0,0)--(9,5) garbage;",
            r"\fill plot[smooth] coordinates {(1,2)};",
        ] {
            let bad = s.replace(
                r"\end{tikzpicture}",
                &format!(r"{unsupported}\end{{tikzpicture}}"),
            );
            let doc = normalize::Document::parse(&bad, false)?;
            assert!(
                doc.pending.iter().any(|v| v.contains(unsupported)),
                "{unsupported}"
            );
            assert!(!doc.markers.iter().any(|s| s.starts_with(r"\sketch")));
        }
        Ok(())
    }
    #[test]
    fn relative_nodes_use_live_text_and_edge_labels() -> Result<()> {
        let t = r"\documentclass{jsarticle}
\begin{document}
\begin{tikzpicture}[node distance=8mm and 10mm,
every node/.style={draw,align=center,font=\small},
box/.style={rounded corners=2pt,draw,text width=25mm},
open/.style={box,thick,dashed},arrow/.style={-{Stealth[length=2mm]},thick}]
\node[open] (p) {Initial\\条件 $x$};
\node[below right=of p] (q) {Next};
\draw[arrow] (p) -- node[draw=none,fill=white]{label} (q);
\end{tikzpicture}
\end{document}";
        let doc = normalize::Document::parse(t, false)?;
        assert!(doc.pending.is_empty());
        verify_layout_fixture(
            t,
            &[
                r#"\connector(arrow="end", stealth=true"#,
                r"dashed=true",
                r"wrap=2.5",
                r#"\next_to(side="below right""#,
                r#"\on_connector(side="center""#,
                r"\pin_line(size=9)[Initial]",
            ],
        )
    }
    #[test]
    fn zero_picture_supports_rotated_text_and_horizontal_digits() -> Result<()> {
        let t = r"\documentclass{jsarticle}
\newcommand{\headingA}{\parbox<t>{26mm}{\centering\Large\bfseries見出し\par}}
\newcommand{\headingB}{\parbox<t>{30mm}{\centering\Large\bfseries\rensuji{2027}年\par}}
\newcommand{\heading}[1]{\csname heading#1\endcsname}
\newcommand{\atline}[3][0mm]{\put(45,-#2){\makebox(0,0)[t]{\makebox[0pt][l]{\hspace*{#1}\makebox[0pt][c]{#3}}}}}
\begin{document}
\setlength{\unitlength}{1truemm}
\begin{picture}(0,0)(0,0)
\atline{12}{\heading{B}}
\atline[5mm]{42}{\rotatebox[origin=c]{-90}{\hbox{\bfseries Example}}}
\end{picture}
\null
\end{document}";
        let doc = normalize::Document::parse(t, false)?;
        assert!(doc.pending.is_empty(), "{:?}", doc.pending);
        verify_layout_fixture(
            t,
            &[
                r#"\sketch(unit="mm""#,
                r"\vertical_at(size=14",
                r"(45, -12)",
                r"\tcy[2027]年",
                r"\pin(turn=90,",
                r"(50, -42)",
            ],
        )?;
        for bad in [
            r"\heading{absent}",
            r"\csname \name\endcsname",
            r"\input{missing}",
        ] {
            let t = t.replace(r"\heading{B}", bad);
            let doc = normalize::Document::parse(&t, false)?;
            assert!(!doc.pending.is_empty());
        }
        Ok(())
    }
    #[test]
    fn cover_spacing_stays_outside_inline_beamer_faces() -> Result<()> {
        let tex = r"\documentclass[11pt,aspectratio=169]{beamer}
\setbeamercolor{normal text}{fg=black,bg=white}
\begin{document}
\begin{frame}[t]
\vspace{0.08cm}
{\large\bfseries Opening}\par
\vspace{0.24cm}
{\fontsize{28}{36}\selectfont\bfseries First line\par Second line}\par
\end{frame}
\end{document}";
        verify_layout_fixture(
            tex,
            &[
                "\\title_gap(2):\n        \\strong[\\large[Opening]]",
                r"\strong[First line]",
                r"\strong[Second line]",
            ],
        )
    }

    #[test]
    fn a_beamer_background_does_not_move_the_first_paragraph_or_hide_its_color() -> Result<()> {
        let tex = r"\documentclass[aspectratio=169,11pt]{beamer}
\usepackage{xeCJK,tikz,tcolorbox}
\definecolor{navy}{HTML}{193552}
\definecolor{paper}{HTML}{F6F8FB}
\setbeamercolor{normal text}{fg=navy}
\setbeamercolor{background canvas}{bg=paper}
\setbeamerfont{frametitle}{size=\Large}
\setbeamertemplate{frametitle}{\insertframetitle}
\setbeamertemplate{footline}{\begin{beamercolorbox}[wd=\paperwidth,dp=1.7ex]{normal text}
\textcolor{navy}{\scriptsize Notes}\hfill
\textcolor{navy}{\scriptsize \insertframenumber / \inserttotalframenumber}\end{beamercolorbox}}
\tcbset{base/.style={colback=blue},%
 feature/.style={colback=paper,colframe=navy,boxrule=0pt}}
\begin{document}
\begin{frame}[plain]
\begin{tikzpicture}[remember picture,overlay]
\fill[navy] (current page.south west) rectangle (current page.north east);
\fill[teal] ([xshift=-1cm,yshift=1cm]current page.north east) circle (2cm);
\end{tikzpicture}
\vspace*{1cm}
\hspace*{5mm}{\color{white}\fontsize{17}{21}\selectfont Chapter
01}\par
\vspace*{2mm}
{\color{white}\Large Text}
\end{frame}
\begin{frame}[t]{Review}
\begin{tcolorbox}[feature]Step one.\end{tcolorbox}
\begin{tikzpicture}
\draw[->] (0,0) -- (3,0);
\draw[->] (3,0) .. controls +(0,-1) and +(0,-1) .. node[below]{Repeat} (0,0);
\end{tikzpicture}
\end{frame}
\end{document}";
        let doc = normalize::Document::parse(tex, false)?;
        assert!(doc.pending.is_empty(), "{:?}", doc.pending);
        verify_layout_pages(
            tex,
            &[
                "my feature_box = callout(fill=(246,248,251)",
                r"\feature_box[]:",
                r"\overlay(x=0,y=0,",
                r"fill(ink(25,53,82),rect(",
                r"path(arc(",
                r"\glue(",
                r"\fontsize(17.0)[Chapter 01]",
                r"\vspace(10.0)",
                r"bezier(",
                "Notes",
            ],
            2,
        )
    }

    #[test]
    fn a_local_linespread_uses_the_selected_class_size_and_ends_with_the_group() -> Result<()> {
        let tex = r"\documentclass[11pt]{article}
\usepackage[margin=25mm]{geometry}
\linespread{1.18}
\begin{document}
Ordinary text.
\begingroup
\small
\linespread{1.0}\selectfont
Short line.
\endgroup
Ordinary again.
\end{document}";
        verify_layout_fixture(
            tex,
            &[
                r"\fontsize(leading=12.0, 10.0):",
                "    Short line.",
                "\nOrdinary again.",
            ],
        )
    }

    #[test]
    fn an_inset_slide_title_and_first_column_boxes_keep_their_own_glue() -> Result<()> {
        let tex = r"\documentclass[aspectratio=169,11pt]{beamer}
\usepackage{xeCJK,tcolorbox}
\setCJKsansfont{Example}
\setbeamercolor{background canvas}{bg=white}
\setbeamerfont{frametitle}{size=\Large}
\setbeamertemplate{frametitle}{%
\nointerlineskip\vspace*{4bp}\hspace*{18bp}\insertframetitle\par
\vspace*{3bp}\hspace*{18bp}\textcolor{red}{\rule{250bp}{1pt}}\vspace*{2bp}}
\tcbset{example/.style={colback=white,boxrule=1pt,arc=3bp}}
\begin{document}
\begin{frame}[t]{In the margin}
Start
\begin{tcolorbox}[example]Statement.\end{tcolorbox}
\vspace{2mm}
\begin{columns}[T,onlytextwidth]
\column{.48\textwidth}\begin{tcolorbox}[example]Left.\end{tcolorbox}
\column{.48\textwidth}\begin{tcolorbox}[example]Right.\end{tcolorbox}
\end{columns}
\end{frame}
\end{document}";
        verify_layout_fixture(
            tex,
            &[
                "inset = 18.0",
                r#"japanese = "full""#,
                "underline = title_rule(width = 250.0, before = 3.0, color = ink(255, 0, 0))",
                "below = 2.0",
                "radius=3.0",
                "balanced=true",
                r"\example_box[]:",
                r"\vspace(2.0)",
                r#"\columns(align = "T""#,
            ],
        )
    }

    #[test]
    fn a_box_size_ends_before_the_next_beamer_box() -> Result<()> {
        let tex = r"\documentclass[aspectratio=169,11pt]{beamer}
\setbeamercolor{normal text}{fg=black,bg=white}
\usepackage{tcolorbox}
\begin{document}
\begin{frame}[t]{Examples}
\begin{tcolorbox}[title=One]\textbf{Heading}\par\small Alpha\end{tcolorbox}
\begin{tcolorbox}[title=Two]Beta\par\large Gamma\end{tcolorbox}
End
\end{frame}
\end{document}";
        verify_layout_fixture(
            tex,
            &[
                r"\callout[One]:",
                "\\callout[Two]:\n        Beta",
                "\n    End",
            ],
        )
    }

    #[test]
    fn a_face_in_a_multiline_title_is_closed_at_each_explicit_break() -> Result<()> {
        let tex = r"\documentclass{jsarticle}
\title{\textbf{First line\\Second line}\\[5pt]\large Subtitle}
\author{A}
\begin{document}
\maketitle
Body.
\end{document}";
        verify_layout_fixture(
            tex,
            &[
                r"\strong[First line]",
                r"\strong[Second line]",
                "\\subtitle: Subtitle\n\n\\author: A",
            ],
        )
    }

    #[test]
    fn cover_keeps_face_across_paragraphs_and_trailing_space_local() -> Result<()> {
        let t = r"\documentclass{jsarticle}
\begin{document}
\begin{titlepage}\centering
\vspace*{17mm}{\LARGE\bfseries First\par\vspace{2mm}Second\par}
\vfill{\Large End\par}\vspace*{10mm}
\end{titlepage}
\end{document}";
        verify_layout_fixture(
            t,
            &[
                r#"\titlepage(align="center")"#,
                r"\strong[\LARGE[First]]",
                r"\vspace(2)",
                r"\strong[\LARGE[Second]]",
                r"\vfill()",
                r"\Large[End]",
                r"\vspace(10)",
            ],
        )
    }

    #[test]
    fn first_noindent_depends_on_body_text_only() -> Result<()> {
        for class in ["amsart", "jsarticle"] {
            let source = format!(
                "\\documentclass{{{class}}}\n\\begin{{document}}\n\\noindent First.\\noindent Still here.\n\nNext.\n\\end{{document}}"
            );
            let doc = normalize::Document::parse(&source, false)?;
            assert_eq!(
                doc.markers.iter().filter(|s| *s == r"\noindent()").count(),
                1
            );
            verify_layout_fixture(&source, &["\\noindent()\n\nFirst.", "Still here."])?;
        }
        Ok(())
    }

    #[test]
    fn connector_labels_stay_on_the_left_and_right_of_the_midpoint() -> Result<()> {
        let s = r"\documentclass{amsart}
\begin{document}
\begin{tikzpicture}[>=stealth]
  \node (A) at (0,1.5) {$a$};
  \node (B) at (-1.5,0) {$b$};
  \node (C) at (1.5,0) {$c$};
  \draw[->] (B) -- node[left] {$0.1$} (A);
  \draw[->] (C) -- node[right] {$0.2$} (A);
\end{tikzpicture}
\end{document}";
        let doc = normalize::Document::parse(s, false)?;
        let code = doc.markers.join("\n");
        assert_eq!(code.matches(r"\connector(").count(), 2, "{code}");
        assert!(!code.contains(r"\drawing("), "{code}");
        verify_layout_fixture(
            s,
            &[
                r#"\on_connector(side="left", 1)"#,
                r#"\on_connector(side="right", 2)"#,
            ],
        )
    }

    #[test]
    fn tikz_without_text_preserves_physical_units_inside_a_float() -> Result<()> {
        let s = r"\documentclass[11pt]{amsart}
\usepackage{tikz}
\begin{document}
\begin{figure}[htbp]\centering
  \begin{tikzpicture}
    \draw (0,0) -- (4,0);
    \draw (0,0) -- (0,3);
    \draw (0,3) -- (4,0);
  \end{tikzpicture}
  \caption{A triangle.}\label{fig:triangle}
\end{figure}
See \ref{fig:triangle}.
\end{document}";
        let doc = normalize::Document::parse(s, false)?;
        let code = doc.markers.join("\n");
        assert_eq!(code.matches(r"\segment(").count(), 3, "{code}");
        assert!(!code.contains(r"\drawing("), "{code}");
        verify_layout_fixture(
            s,
            &[
                r"\sketch:",
                r"\segment((0, 0), (4, 0))",
                r"\segment((0, 3), (4, 0))",
                r#"\figcaption(ref="fig_triangle")"#,
            ],
        )
    }

    #[test]
    fn a_picture_without_text_still_generates_vector_paths() -> Result<()> {
        let s = r"\documentclass{article}
\begin{document}
\setlength{\unitlength}{1mm}
\begin{picture}(40,30)
\put(2,10){\vector(1,0){35}}
\put(14,20){\circle*{2}}
\qbezier(2,8)(20,29)(34,10)
\end{picture}
\end{document}";
        verify_layout_fixture(
            s,
            &[
                r#"\sketch(unit="mm", canvas=(40, 30))"#,
                r"\segment(vector=true, (2, 10), (37, 10))",
                r"\ring(",
                r"\quadratic((2, 8), (20, 29), (34, 10))",
            ],
        )
    }

    #[test]
    fn slide_sources_keep_nested_language_choices_and_section_locators() -> Result<()> {
        let input = r"\documentclass{beamer}
\usepackage{talkstyle}
\newif\ifsecond\secondfalse
\newcommand{\T}[2]{\ifsecond#2\else#1\fi}
\newcommand{\captionnote}{\T{Outer}{Inner}}
\begin{document}
\begin{frame}{Source}
\srctag{\T{First \captionnote}{Second \captionnote} \where{$\S$4.1} \figtag{Fig.7B}}
\end{frame}
\end{document}";
        for (condition, chosen, unused) in [
            ("false", "First Outer", "Inner"),
            ("true", "Second Inner", "Outer"),
        ] {
            let src = input.replace("secondfalse", &format!("second{condition}"));
            let doc = normalize::Document::parse(&src, false)?;
            let body = doc.text.split_once(r"\begin{document}").unwrap().1;
            assert!(!body.contains(unused), "{body}");
            assert!(body.contains(chosen), "{body}");
            for name in [r"\where{$\S$4.1}", r"\figtag{Fig.7B}"] {
                assert!(
                    doc.notes.iter().any(|n| n.contains(name)),
                    "{:?}",
                    doc.notes
                );
                assert!(!doc.text.contains(name));
            }
            verify_layout_fixture(&src, &[chosen, "$ section $4.1", "Fig.7B"])?;
        }
        Ok(())
    }

    #[test]
    fn bilingual_annotations_choose_the_declared_text_and_keep_proof_destinations() -> Result<()> {
        let input = r"\documentclass{article}
\newif\ifsecond\secondtrue
\newcommand{\choosewords}[2]{\ifsecond #2\else #1\fi}
\begin{document}
$X_{\text{\choosewords{unused}{対象}}}$ and $\text{CO_2}$.
\[ A \overset{?}{=} B\quad\text{\urilink{~/paper/proofs.html}{B.5}{↗}\proofmark{B.6}} \]
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert!(!doc.text.contains("unused"));
        assert!(doc.text.contains("↗B.6"), "{}", doc.text);
        assert!(doc
            .notes
            .iter()
            .any(|note| note.contains("proofs.html#B.5")));
        verify_layout_fixture(input, &["対象", r#""CO"_"#, r#"overset("?",=)"#, "↗B.6"])
    }

    #[test]
    fn unbraced_script_labels_and_ams_relations_are_editable() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsmath,amssymb,mathtools}
\begin{document}
式\eqref{eq:alias} と \ref{eq:second} の参照。
\begin{equation}\label{eq:test}
\csname ltx@label\endcsname{eq:alias}\csname ltx@label\endcsname{eq:second}
d_\text{距離}(X,Y)\not\cong S^\text{min}\not\preceq T_\textbf{max}
\end{equation}
\[ A \xRightarrow{\ \eta^1\ } B \xLeftarrow[\beta]{n} C \xLeftrightarrow{f} D \xleftrightarrow[j]{i} E \]
\[ \mathcal S_\rhd \nsim b \nsimeq c \napprox d \not< e \not > f \nprec g \nsucc h \not \succeq i \]
\[ a \not\parallel b \not\mid c \not\leq d \not\geq e \not\subseteq f \not\supseteq g \]
\[ A \not\rightarrow B \not\Rightarrow C \not \Leftarrow D \not\Leftrightarrow E \]
{\bf 13} (2026)
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert!(!doc.text.contains(r"\csname"));
        assert_eq!(doc.text.matches(r"\label{eq:test}").count(), 1);
        assert_eq!(doc.text.matches(r"\ref{eq:test}").count(), 2);
        assert!(doc.text.contains(r"d_{\text{距離}}"));
        assert!(doc.text.contains(r"\npreceq"));
        verify_layout_fixture(
            input,
            &[
                r#"d_("距離")"#,
                "tilde.equiv.not",
                "prec.curly.eq.not",
                "arrow.r.not",
                "arrow.r.double.not",
                "arrow.l.double.not",
                "arrow.l.r.double.not",
                r"\strong[13]",
                "cal(S)_gt.closed",
                "lt.not",
                "gt.not",
                "tilde.not",
                "approx.not",
                "succ.curly.eq.not",
                "parallel.not",
                "divides.not",
                "subset.eq.not",
                "supset.eq.not",
                "arrow.r.double.long",
                "underset(beta,overset(n,arrow.l.double.long))",
                "arrow.l.r.double.long",
                "arrow.l.r.long",
                r#"equations="document""#,
                "$$:eq_test",
            ],
        )
    }

    #[test]
    fn math_hspace_preserves_literal_widths_including_wide_alignment_offsets() -> Result<()> {
        let input = r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{amsmath}
\begin{document}
$x\hspace{2pt}y\hspace{-0.25em}z$
\begin{align*}
a &= b \\
  &\hspace{38mm}\le C
\end{align*}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert!(doc.text.contains(r"\hspace{38mm}\le"));
        assert!(!doc.notes.iter().any(|n| n.contains(r"\hspace")));
        verify_layout_fixture(input, &["hspace(38mm)", "hspace(2pt)", "hspace(-0.25em)"])
    }

    #[test]
    fn unsupported_math_hspace_keeps_the_formula_and_a_review_note() -> Result<()> {
        let input = r"\documentclass{article}
\begin{document}
$x\hspace{\linewidth}+\hspace*{1em}y\hspace{351mm}=\hspace{1pt plus 2pt}z$
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert!(doc.text.contains("x+y=z"));
        for skip in [
            r"\hspace{\linewidth}",
            r"\hspace*{1em}",
            r"\hspace{351mm}",
            r"\hspace{1pt plus 2pt}",
        ] {
            assert!(doc.notes.iter().any(|n| n.contains(skip)), "{skip}");
        }
        Ok(())
    }

    #[test]
    fn negated_long_arrows_keep_their_direction_length_and_weight() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsmath,amssymb}
\begin{document}
\[ A \not\longrightarrow B \not \longleftarrow C \not\longleftrightarrow D \]
\[ A \not\Longrightarrow B \not \Longleftarrow C \not\Longleftrightarrow D \]
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert_eq!(doc.text.matches(r"\not\long").count(), 2);
        assert_eq!(doc.text.matches(r"\not\Long").count(), 2);
        assert!(doc.text.contains(r"\not \longleftarrow"));
        assert!(doc.text.contains(r"\not \Longleftarrow"));
        verify_layout_fixture(
            input,
            &[
                "arrow.r.long.not",
                "arrow.l.long.not",
                "arrow.l.r.long.not",
                "arrow.r.double.long.not",
                "arrow.l.double.long.not",
                "arrow.l.r.double.long.not",
            ],
        )
    }

    #[test]
    fn unrelated_csname_and_unknown_negation_remain_for_review() -> Result<()> {
        let input = r"\documentclass{article}
\begin{document}
\begin{equation}\label{eq:one}\csname other@label\endcsname{eq:two} x \not\unknown y\end{equation}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert!(doc.text.contains(r"\csname other@label\endcsname{eq:two}"));
        assert!(doc.text.contains(r"\not\unknown"));
        Ok(())
    }

    #[test]
    fn sans_reference_above_a_relation_keeps_the_local_math_size() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{amsmath,hyperref}
\newcommand{\stepref}[1]{\hyperref[#1]{\textsf{(\ref*{#1})}}}
\begin{document}
\begin{equation}\label{eq:step}
x=y
\end{equation}
\[a\overset{\stepref{eq:step}}{\leq}b\qquad \eqref{eq:step}\]
\end{document}",
            &[
                r#"overset(sans(\eqnum("eq_step")),<=)"#,
                r#"\eqnum("eq_step")"#,
            ],
        )
    }

    #[test]
    fn styled_math_references_in_text_follow_the_macro_body() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{amsmath,hyperref}
\newcommand{\myref}[1]{\hyperref[#1]{\textsf{(\ref*{#1})}}}
\newcommand{\jumpref}[1]{\hyperref[#1]{\textsf{(\ref*{#1})}}}
\begin{document}
\begin{equation}\label{eq:first}x=y\end{equation}
\begin{equation}\label{eq:second}a=b\end{equation}
\[a\xrightarrow{\text{式\myref{eq:first}から\jumpref{eq:second}まで}}b\]
\[\text{別の式\eqref{eq:first}}\]
\end{document}",
            &[
                r#"sans(\eqnum("eq_first"))"#,
                r#"sans(\eqnum("eq_second"))"#,
                r#"\eqnum("eq_first")"#,
                r#""から""#,
                r#""まで""#,
            ],
        )
    }

    #[test]
    fn a_named_math_link_and_mixed_running_head_survive_document_verification() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{amsmath,amsthm,fancyhdr,hyperref}
\pagestyle{fancy}\fancyhf{}
\fancyhead[L]{\small 重み$\ell^1$積}
\fancyhead[R]{\small 比較}
\newtheorem{lemma}{補題}
\begin{document}
\[A\xrightarrow{\text{\autoref{lem:split}による}} B\]
\begin{lemma}\label{lem:split}分割できる。\end{lemma}
\end{document}",
            &[
                "left_head=running_title('[重み$ ℓ^1 $積])",
                r#"right_head="比較""#,
                r#"\autoref("lem_split")"#,
            ],
        )
    }

    #[test]
    fn custom_links_to_statements_and_equations_reuse_the_assigned_names() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{hyperref}
\newtheorem{theorem}{Theorem}
\begin{document}
\hyperref[thm:a]{Statement} and \hyperref[eq:a]{its formula}.
\begin{theorem}\label{thm:a}
There is an identity.
\end{theorem}
\begin{equation}\label{eq:a}
x=x
\end{equation}
See \hyperref[eq:a]{\textsf{(\ref*{eq:a})}}.
\hyperref[thm:a]{\pageref*{thm:a}} and \ref*{thm:a}.
\end{document}",
            &[
                r#"\link_to("thm_a")[Statement]"#,
                r#"\link_to("eq_a")[its formula]"#,
                r"\number_ref:eq_a;",
                r"\plain_ref:thm_a;",
            ],
        )
    }

    #[test]
    fn forward_jumps_follow_label_aliases_and_local_prefixes() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{jsarticle}
\usepackage{hyperref}
\newcommand{\PartName}{local}
\begin{document}
\hyperref[\PartName:extra]{First jump} (\pageref{\PartName:extra}).
\phantomsection\label{local:original}\label{local:extra}First destination.

\renewcommand{\PartName}{all}
\hyperref[\PartName:extra]{Second jump} (\pageref{\PartName:extra}).
\phantomsection\label{all:original}\label{all:extra}Second destination.
\end{document}",
            &[
                r#"\jump("local:original")[First jump]"#,
                r#"\anchor_page("local:original")"#,
                r#"\jump("all:original")[Second jump]"#,
                r#"\anchor_page("all:original")"#,
            ],
        )
    }

    #[test]
    fn empty_unary_arguments_and_unnumbered_page_targets_survive() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\newcommand{\Family}[1]{\mathcal F_{#1}}
\begin{document}
参照は\pageref{note:1}頁。
\paragraph{準備}\label{note:1}対象は $\Family{}+\Family{x}$。
別の場所。\phantomsection\label{note:2}
続きは\pageref{note:2}頁。
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"Family("")+Family(x)"#,
                r#"\anchor("note:1")"#,
                r#"\anchor_page("note:1")"#,
                r#"\anchor("note:2")"#,
                r#"\anchor_page("note:2")"#,
            ],
        )
    }

    #[test]
    fn standalone_prose_labels_keep_page_links_without_numbering_a_paragraph() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\begin{document}
\section{(a) and (b)}\label{sec:first}
節\ref{sec:first}、続きは\pageref{point}ページ。
段落の途中\label{point}は番号を持たない。$x$;\
次の行。
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "(a) and (b)",
                r#"\anchor("point")"#,
                r#"\anchor_page("point")"#,
                r"\number_ref:sec_first",
                "次の行",
            ],
        )?;
        let duplicate =
            normalize::Document::parse(&input.replace("次の行", r"別\label{point}"), false)?;
        assert_eq!(duplicate.text.matches(r"\label{point}").count(), 2);
        Ok(())
    }

    #[test]
    fn binary_triangles_keep_their_class_in_formulas_and_macros() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{article}
\newcommand{\symdiff}{\mathbin{\triangle}}
\begin{document}
$A\mathbin\triangle B$ and $C\mathbin{\triangle}D$.
$E\symdiff F$, $G\bigtriangleup H$ and $I\varbigtriangleup J$.
\end{document}",
            &[
                "A bin(triangle.t) B",
                "C bin(triangle.t) D",
                "E bin(triangle.t) F",
                "G bin(triangle.t) H",
                "I bin(triangle.t) J",
            ],
        )
    }

    #[test]
    fn keep_the_shape_and_direction_of_math_operators() -> Result<()> {
        let input = r"\documentclass{article}
\usepackage{amsmath,amssymb,mathtools}
\begin{document}
\[ A \rightharpoonup B \twoheadrightarrow C \rightsquigarrow D \Downarrow E \]
\[ a\star b \ast c \sqcup d \rhd e \triangleright f \ni g \Diamond h \]
\[ \mu\mathbin{\llcorner}A\quad \mathord{\llcorner}A\quad \varsigma \mathrel{\to}T \]
\[ \coprod_{i=1}^n X_i \]
\[ \bigvee_{i} X_i \bigotimes Y \bigoplus Z \iiint_A f \iiiint_B g \]
\[ \blacktriangle \blacktriangledown \xrightleftharpoons[s]{t} \blacktriangleright \]
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "harpoon.rt",
                "arrow.r.twohead",
                "arrow.r.squiggly",
                "arrow.b.double",
                "star",
                "*",
                "union.sq",
                "bin(corner.l.b) A",
                "corner.l.b A",
                "sigma.alt",
                "gt.closed",
                "triangle.stroked.r",
                "in.rev",
                "diamond.stroked",
                "product.co",
                "or.big",
                "times.o.big",
                "plus.o.big",
                "integral.triple",
                "integral.quad",
                "harpoons.rtlb",
                "triangle.filled.t",
                "triangle.filled.b",
                "triangle.filled.r",
            ],
        )
    }

    #[test]
    fn grouped_references_preserve_a_following_semicolon() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{article}
\usepackage{amsthm,cleveref}
\newtheorem{lemma}{Lemma}
\begin{document}
\begin{lemma}\label{x}First.\end{lemma}
\begin{lemma}\label{y}Second.\end{lemma}
\Cref{x,y}; see also \cref{x,y}.
\end{document}",
            &[r#"\Cref("thm_x, thm_y");; see also \cref("thm_x, thm_y")."#],
        )
    }

    #[test]
    fn a_reference_after_a_nested_display_keeps_the_outer_statement_number() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsthm,cleveref}
\newtheorem{defn}{定義}
\begin{document}
\Cref{same}と式\eqref{inner}を使う。
\begin{defn}[例]\label{first}
冒頭。
\begin{equation}\label{inner}a=b\end{equation}
途中。\label{same}末尾。
\end{defn}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert!(doc.text.contains(r"\ref{first}"));
        assert!(doc.text.contains(r"\ref{inner}"));
        assert!(!doc.text.contains("{same}"));
        verify_layout_fixture(
            input,
            &[
                r#"my defn = newtheorem("定義", "defn", "document")"#,
                r"\defn(",
                r"\Cref:thm_first;",
                r"\paren_ref:eq_inner;",
                "冒頭",
                "末尾",
            ],
        )
    }

    #[test]
    fn ams_inner_display_keeps_its_aligned_box_and_empty_left_cells() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[11pt]{amsart}
\begin{document}
\[\begin{aligned}
  S_i(x) &= \int_X (x_i+y_i)\,d\mu_X\\
         &= T_i(x).
\end{aligned}\]
\begin{align*}
  x &= y\\
  a &= b
\end{align*}
\end{document}",
            &["aligned(", "& =T_i(x).", "x & =y \\", "a & =b"],
        )
    }

    #[test]
    fn each_tagged_row_keeps_its_number_inside_a_display() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\begin{document}
\[\begin{aligned}
P(A)&=x\tag{\color{blue}{2.1}}\\
P(B)&=y\tag{\text{4'}}
\end{aligned}\]
\end{document}",
            &[r"\align:", r#"\tag("2.1")"#, r#"\tag("4'")"#],
        )
    }

    #[test]
    fn attachment_labels_record_literal_requests_without_implying_pdf_embedding() -> Result<()> {
        let source = r"\documentclass{article}
\newcommand{\entryfile}[1]{\csname file@#1\endcsname}
\expandafter\def\csname file@alpha\endcsname{model.py}
\begin{document}
\textattachfile[mimetype=text/plain]{assets/\entryfile{alpha}}{Read code}.
\attachfile[icon=Paperclip]{assets/data.zip}
\textattachfile{assets/\unknown{key}}{Read supplement}.
\end{document}";
        let doc = normalize::Document::parse(source, false)?;
        let mut map = serde_json::json!({});
        doc.record_manifest(&mut map);
        assert_eq!(
            map["attachment_requests"],
            serde_json::json!(["assets/data.zip", "assets/model.py"])
        );
        assert!(doc.notes.iter().any(|s| s.contains("パスが未確定")));
        assert!(map.get("awaiting_inputs").is_none());
        assert!(map.get("inputs").is_none());
        verify_layout_fixture(source, &["Read code", "data.zip", "Read supplement"])
    }

    #[test]
    fn listing_tab_stops_keep_the_original_source_and_respect_local_overrides() -> Result<()> {
        let source = concat!(
            "\\documentclass{ltjsarticle}\n\\usepackage{listings}\n",
            "\\lstset{language=C,tabsize=4}\n\\begin{document}\n",
            "\\begin{lstlisting}\n\tif (ok)\n\t\tf();\n\\end{lstlisting}\n",
            "\\begin{lstlisting}[tabsize=2]\na\tb\n\\end{lstlisting}\n",
            "\\begin{lstlisting}\nno_tabs();\n\\end{lstlisting}\n",
            "\\begin{verbatim}\nx\ty\n\\end{verbatim}\n\\end{document}",
        );
        verify_layout_fixture(
            source,
            &[
                "```listing C tabsize=4\n\tif (ok)\n\t\tf();",
                "```listing C tabsize=2\na\tb",
                "```listing C\nno_tabs();",
                "```listing text\nx\ty",
            ],
        )
    }

    #[test]
    fn listing_defaults_follow_tex_groups_and_leave_verbatim_alone() -> Result<()> {
        let source = r"\documentclass{ltjsarticle}
\usepackage{listings}
\lstset{language=Python,numbers=left,frame=single,backgroundcolor=\color{black!3}}
\begin{document}
\begin{lstlisting}[firstnumber=61]
def weight(x):
    return x * 2
\end{lstlisting}
\begingroup
\lstset{numbers=none,frame=none}
\begin{lstlisting}[language=R]
answer <- 42
\end{lstlisting}
\endgroup
\begin{lstlisting}[numbers=none]
print(1)
\end{lstlisting}
\begin{verbatim}
literal
\end{verbatim}
\end{document}";
        verify_layout_fixture(
            source,
            &[
                "```listing Python frame=single shade=3 first=61\ndef weight(x):\n    return x * 2",
                // frame=none disables the rules but keeps the inherited fill.
                "```listing R shade=3\nanswer <- 42",
                "```listing Python frame=single shade=3\nprint(1)",
                "```listing text\nliteral",
            ],
        )
    }

    #[test]
    fn ams_tables_keep_the_class_padding_unless_overridden() -> Result<()> {
        let source = r"\documentclass[11pt]{amsart}
\begin{document}
\begin{tabular}{lr}
A & 1\\
\end{tabular}
\begingroup
\setlength{\tabcolsep}{6pt}
\begin{tabular}{lr}
B & 2\\
\end{tabular}
\endgroup
\end{document}";
        verify_layout_fixture(
            source,
            &[
                r"\table(centered=false)[l,r]:",
                r"\table(centered=false, padding=6)[l,r]:",
            ],
        )
    }

    #[test]
    fn a_sized_final_cell_stays_inside_its_spanning_row() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[aspectratio=169,11pt]{beamer}
\usepackage{booktabs}
\begin{document}
\begin{frame}{Rows}
\small
\begin{tabular}{ll}
Left & Right\\[2pt]
\addlinespace[1mm]
\multicolumn{2}{r}{\scriptsize Sum of $a+b$}
\end{tabular}
\end{frame}
\end{document}",
            &[
                "space_after=1)[Left & Right]",
                "\\multicolumn(2, \"right\")\n\n                \\scriptsize:\n                    Sum of $ a+b $",
            ],
        )
    }

    #[test]
    fn empty_numbered_headings_keep_their_labels_in_each_article_class() -> Result<()> {
        let input = r"\documentclass{CLASS}
\begin{document}
\section{A}
\subsection{}
Text with a number.
\section{}\label{sec:end}
Final text.
\end{document}";
        for class in ["article", "amsart", "jsarticle"] {
            verify_layout_fixture(
                &input.replace("CLASS", class),
                &[
                    r"\subsection_title(numbered=true)[]",
                    r#"\section_title(numbered=true, ref="sec_end")[]"#,
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn ams_commented_deletion_keeps_only_the_number_and_counter_update() -> Result<()> {
        verify_layout_fixture(
            r"%DIF LATEXDIFF DIFFERENCE FILE
\documentclass{amsart}
\usepackage[hidelinks]{hyperref}
\begin{document}
\section{Original}
\subsection{%DIFDELCMD < \texorpdfstring{Old $f(x)$}{Old f}%%%
}
%DIFAUXCMD
\addtocounter{subsection}{-1}%DIFAUXCMD
Text before the next subsection.
\subsection{Current}
Text.
\section{}\label{sec:last}
Last section.
\end{document}",
            &[
                r"\subsection_title(numbered=true)[]",
                r#"\add_counter("subsection", -1)"#,
                "## Current",
                r#"\section_title(numbered=true, ref="sec_last")[]"#,
            ],
        )
    }

    #[test]
    fn a_deleted_section_resets_children_before_the_counter_is_restored() -> Result<()> {
        verify_layout_fixture(
            r"%DIF LATEXDIFF DIFFERENCE FILE
\documentclass{amsart}
\newtheorem{thm}{Theorem}[section]
\begin{document}
\section{First}
\begin{thm}Original.\end{thm}
\section{\DIFdel{Old}}%DIFAUXCMD
\addtocounter{section}{-1}%DIFAUXCMD
\subsection{New}
\begin{thm}\label{new}Replacement.\end{thm}
\section{Last}
\end{document}",
            &[
                r"\section_title(numbered=true)[\textcolor(255,0,0)[Old]]",
                r#"\add_counter("section", -1)"#,
                "## New",
                r#"\thm(ref="thm_new"):"#,
            ],
        )
    }

    #[test]
    fn revised_table_cells_stack_only_in_natural_width_columns() -> Result<()> {
        verify_layout_fixture(
            r"%DIF LATEXDIFF DIFFERENCE FILE
\documentclass{amsart}
%DIF PREAMBLE EXTENSION ADDED BY LATEXDIFF
\providecommand{\DIFaddtex}[1]{{\protect\color{blue} \sf #1}} %DIF PREAMBLE
\providecommand{\DIFdeltex}[1]{{\protect\color{red} \scriptsize #1}} %DIF PREAMBLE
%DIF END PREAMBLE EXTENSION ADDED BY LATEXDIFF
\begin{document}
\begin{tabular}{|c|p{28mm}}
\DIFdel{Short}\DIFadd{New} & \DIFdel{Paragraph}\DIFadd{Another}\\
\end{tabular}
\end{document}",
            &[
                "\\shortstack(\"center\")\n\n        \\textcolor(255,0,0)[\\scriptsize[Short]]",
                "\\cell()\n\n        \\textcolor(255,0,0)[\\scriptsize[Paragraph]]",
                r"\textcolor(0,0,255)[\sans_serif[New]]",
                r"\textcolor(0,0,255)[\sans_serif[Another]]",
            ],
        )
    }

    #[test]
    fn japanese_fraction_signs_keep_their_script_next_to_latin_commands() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\begin{document}
例3½.1, 1¼A, 2¾B and 3\textonehalf{}.1, 1\textonequarter A, 2\textthreequarters B.
\end{document}",
            &[r"例3\ja_half;.1, 1\ja_quarter;A, 2\ja_three_quarters;B and 3½.1, 1¼A, 2¾B."],
        )
    }

    #[test]
    fn literal_japanese_dashes_and_western_ligatures_keep_distinct_widths() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{amsthm}
\newtheorem{lemma}{Lemma}
\begin{document}
\section*{A–B}
Names Arzelà–Ascoli, 4--5 and 6–7.
\begin{lemma}[Left–Right]Statement.\end{lemma}
\begin{proof}[A–B]Proof text.\end{proof}
\end{document}",
            &[
                r"\section_title[A\ja_dash;B]",
                r"Arzelà\ja_dash;Ascoli, 4–5 and 6\ja_dash;7.",
                r"\theorem_note[Left\ja_dash;Right]",
                r"\proof_title[A\ja_dash;B",
            ],
        )
    }

    #[test]
    fn section_sign_keeps_the_latin_face_in_headings_and_running_text() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\begin{document}
\section*{\S4. Examples}
See \S 4 and \textsection{}5. Keep §6.
\end{document}",
            &[
                r"\section_title[\section_sign;4. Examples]",
                r"See \section_sign;4 and \section_sign;5. Keep §6.",
            ],
        )
    }

    #[test]
    fn article_title_breaks_measure_the_font_before_the_break() -> Result<()> {
        for (options, package, gap) in [
            ("10pt", "", 9.474),
            ("11pt", r"\usepackage{lmodern}", 9.474),
            ("12pt", "", 11.371),
            ("10pt", r"\usepackage{xeCJK}", 10.329),
            ("12pt", r"\usepackage{fontspec}", 12.398),
        ] {
            let input = r"\documentclass[SIZE]{article}
PACKAGE
\title{\textbf{Main}\\[.6em]\large Subtitle}
\author{A. Writer}\date{}
\begin{document}
\maketitle
Body.
\end{document}"
                .replace("SIZE", options)
                .replace("PACKAGE", package);
            let doc = normalize::Document::parse(&input, false)?;
            let expected = format!(r"\vskip({gap})");
            assert!(
                doc.markers.contains(&expected),
                "{options} {package}: {:?}",
                doc.markers
            );
        }
        Ok(())
    }

    #[test]
    fn ams_local_emergency_stretch_ends_with_its_group() -> Result<()> {
        let input = r"\documentclass{amsart}
\emergencystretch=2em
\begin{document}
Before.\par
{\setlength{\emergencystretch}{15pt}First paragraph.\par
Second paragraph.\par}
After.\par
{\emergencystretch=0em Tight.

}
Default again.
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        let eleven = normalize::Document::parse(
            r"\documentclass[11pt]{amsart}
\begin{document}
{\emergencystretch=10.95pt One em.\par}
\end{document}",
            false,
        )?;
        assert!(eleven
            .markers
            .iter()
            .any(|s| s.trim() == r"\emergency_stretch(1){"));
        let settings: Vec<_> = doc
            .markers
            .iter()
            .filter(|s| s.contains(r"\emergency_stretch("))
            .map(|s| s.trim())
            .collect();
        assert_eq!(
            settings,
            [r"\emergency_stretch(1.5){", r"\emergency_stretch(0){"]
        );
        verify_layout_fixture(
            input,
            &[
                "amsart(emergency_stretch=2, ",
                "\\emergency_stretch(1.5):\n    First paragraph.\n\n    Second paragraph.",
                "\n\nAfter.",
                "\\emergency_stretch(0):\n    Tight.",
                "\n\nDefault again.",
            ],
        )?;
        for group in [
            r"{\emergencystretch=1em No local end.}\par",
            r"Earlier text {\emergencystretch=1em Continuation.\par}",
            r"{\emergencystretch=1em\par}",
            r"{\setlength{\hbadness}{100}Unrelated.\par}",
        ] {
            let input =
                format!("\\documentclass{{amsart}}\\begin{{document}}{group}\\end{{document}}");
            let doc = normalize::Document::parse(&input, false)?;
            assert!(
                !doc.markers
                    .iter()
                    .any(|s| s.contains(r"\emergency_stretch(")),
                "{group}"
            );
        }
        Ok(())
    }

    #[test]
    fn grouped_ams_display_and_explicit_space_survive_the_draft() -> Result<()> {
        let input = r"\documentclass{amsart}
\begin{document}
First {\[x=y\]}
Next.

Again \[y=z\]
{\space}Last.
\end{document}";
        verify_layout_fixture(input, &[r"\space;Next.", r"\space;Last."])
    }

    #[test]
    fn ams_display_paragraphs_keep_explicit_and_grouped_breaks() -> Result<()> {
        let input = r"\documentclass{amsart}
\newtheorem{cor}{Corollary}
\begin{document}
Same paragraph
\[a=b\]
Continued.

\[c=d\]

\[e=f\]
{\emergencystretch=1.5em Last line.\par}
\begin{align*}x&=y\\z&=w\end{align*}
Then inline.\par
$x$ and $y$.
\begin{cor}
{\emergencystretch=1.5em This follows.\par}
\begin{align} a &= b. \end{align}
\end{cor}
\begin{cor}
{\emergencystretch=.5em Part one.\par Part two.\par}
Outside the group.
\end{cor}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert_eq!(
            doc.markers
                .iter()
                .filter(|s| *s == r"\new_paragraph()")
                .count(),
            4,
            "{:?}",
            doc.markers
        );
        verify_layout_fixture(
            input,
            &[
                "Continued.\n\n\\new_paragraph()",
                "\\emergency_stretch(1.5):\n    Last line.\n\n\\new_paragraph()",
                "    \\emergency_stretch(1.5):\n        This follows.\n\n    \\new_paragraph()",
                "    \\emergency_stretch(0.5):\n        Part one.\n\n        Part two.\n\n    Outside the group.",
            ],
        )
    }

    #[test]
    fn wide_accents_follow_used_definitions_and_the_source_font() -> Result<()> {
        let input = r"\documentclass{article}
\usepackage{amsmath}
\def\w#1{\widehat{#1}}
\newcommand{\wt}[1]{\widetilde{#1}}
\begin{document}
$\w{ABC}$ and $\wt{XYZ}$.
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "article(amsfonts=false, manuscript::get())",
                "widehat(A B C)",
                r"widetilde(\arg;)",
            ],
        )?;
        let unused = r"\documentclass{article}
\newcommand{\wt}[1]{\widetilde{#1}}
\begin{document}
Only $x$.
\end{document}
$\widehat{ABC}$";
        verify_layout_fixture(unused, &["article(manuscript::get())"])
    }

    #[test]
    fn trailing_blank_after_exported_display_does_not_start_a_paragraph() -> Result<()> {
        for class in ["amsart", "article", "jsarticle"] {
            let source = format!(
                "\\documentclass{{{class}}}\n\\usepackage{{amsmath,amssymb}}\n\\begin{{document}}\n\
                 A display.\n\\begin{{equation*}}\n  \\widehat{{A(n)}}\n\\end{{equation*}}\n\n\
                 % end of the manuscript\n\\end{{document}}"
            );
            let doc = normalize::Document::parse(&source, false)?;
            assert!(
                !doc.markers.iter().any(|m| m == r"\new_paragraph()"),
                "{class}: {:?}",
                doc.markers
            );
        }
        Ok(())
    }

    #[test]
    fn article_display_paragraphs_distinguish_a_blank_line_from_a_continuation() -> Result<()> {
        for package in ["", r"\usepackage{xeCJK}"] {
            let input = r"\documentclass{article}
PACKAGE
\usepackage{amsmath}
\setlength{\parskip}{3.5pt}
\begin{document}
Before
\[a=b\]
\[c=d\]

New paragraph.

\begin{equation*} e=f \end{equation*}
Continued.
\end{document}"
                .replace("PACKAGE", package);
            let doc = normalize::Document::parse(&input, false)?;
            assert_eq!(
                doc.markers
                    .iter()
                    .filter(|s| *s == r"\new_paragraph()")
                    .count(),
                2,
                "{:?}",
                doc.markers
            );
            verify_layout_fixture(
                &input,
                &[
                    "\\new_paragraph()\n\nNew paragraph.",
                    "New paragraph.\n\n\\new_paragraph()",
                    "Continued.",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn article_spread_keeps_the_title_size_and_stretches_the_gaps_only() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[11pt]{article}
\usepackage[T1]{fontenc}
\usepackage{lmodern,microtype}
\title{A short title\\\large First continuation\\ Second continuation}
\author{A. Writer}
\date{Autumn}
\begin{document}
\maketitle
\begin{center}
\begin{tabular*}{.8\textwidth}{@{\extracolsep{\fill}}lcr@{}}
Left & Middle & Right \\ A & B & C
\end{tabular*}
\end{center}
\end{document}",
            &[
                "article(",
                "lmodern=true",
                "microtype=true",
                r"\title: A short title",
                r"\subtitle: First continuation",
                r"\subtitle: Second continuation",
                r"\table(spread=80)[l,c,r]",
                r"\row[Left & Middle & Right]",
            ],
        )
    }

    #[test]
    fn table_padding_keeps_the_outer_edges_and_reports_unequal_gaps() -> Result<()> {
        let doc = normalize::Document::parse(
            r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\begin{document}
\begin{center}\begin{tabular}{c@{\qquad}c@{\qquad}c}
A&B&C\\D&E&F
\end{tabular}\end{center}
\begin{tabular}{l@{}l}One&Two\end{tabular}
\begin{tabular}{l@{\quad}l@{\qquad}l}X&Y&Z\\1&2&3\end{tabular}
\end{document}",
            false,
        )?;
        assert!(doc
            .markers
            .iter()
            .any(|m| m == r"\table(padding=10, left=6, right=6)[c,c,c]{"));
        assert!(doc
            .markers
            .iter()
            .any(|m| m.ends_with(r"padding=0, left=6, right=6)[l,l]{")));
        assert!(doc.text.contains("X　│　Y　│　Z"));
        assert_eq!(
            doc.pending,
            [r"\begin{tabular}{l@{\quad}l@{\qquad}l}X&Y&Z\\1&2&3\end{tabular}"]
        );
        Ok(())
    }

    #[test]
    fn table_padding_can_go_past_the_text_measure_without_losing_columns() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx,a4paper]{jsarticle}
\usepackage[margin=25mm]{geometry}
\usepackage{longtable,array,xcolor}
\begin{document}
\section*{\S4では}
\begin{longtable}{p{.6\linewidth}>{\small\color[RGB]{20,90,200}}p{.35\linewidth}}
問題 & 注記 \\
\multicolumn{2}{l}{補足} \\
次の行 & 続き \\
\end{longtable}
\end{document}",
            &[
                r"\section_title[\section_sign;4では]",
                r#"\table(centered=false, long="c")[60%,35%]"#,
                r##"\column_style(2, size=9, color="#145AC8")"##,
                r"\row[問題 & 注記]",
                r#"\multicolumn(2, "left")"#,
                r"\row[次の行 & 続き]",
            ],
        )
    }

    #[test]
    fn column_styles_follow_named_columns_and_nested_preamble_declarations() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx,11pt,a4paper,landscape]{jsarticle}
\usepackage[truedimen,a4paper,landscape,margin=14mm]{geometry}
\usepackage{longtable,array,xcolor}
\definecolor{memo}{RGB}{20,90,200}
\newcolumntype{B}{>{\raggedright\arraybackslash}p{0.60\linewidth}}
\newcolumntype{M}{>{\raggedright\arraybackslash\leavevmode\color{memo}\small}p{0.35\linewidth}}
\begin{document}
\begin{longtable}{BM}
First & Blue \\
\multicolumn{2}{l}{Wide} \\
Next & Note \\
\end{longtable}
\end{document}",
            &[
                r#"\table(centered=false, long="c")[l:60%,l:35%]"#,
                r##"\column_style(2, size=9, color="#145AC8")"##,
                r"\row[First & Blue]",
                r#"\multicolumn(2, "left")"#,
                r"\row[Next & Note]",
            ],
        )
    }

    #[test]
    fn column_styles_inherit_the_color_around_a_table_but_not_the_next_one() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{array,xcolor}
\definecolor{memo}{RGB}{20,90,200}
\begin{document}
{\color{memo}\small
\begin{tabular}{@{}p{0.5\linewidth}>{\color[RGB]{200,40,40}}l@{}}
Left & Right \\
\end{tabular}}

Following.
\begin{tabular}{ll}
Normal & Black \\
\end{tabular}
\end{document}",
            &[
                r"\table(size=9, centered=false, left=0, right=0)[50%,l]",
                r##"\column_style(1, color="#145AC8")"##,
                r##"\column_style(2, color="#C82828")"##,
                r"\row[Left & Right]",
                r"\table(centered=false)[l,l]",
                r"\row[Normal & Black]",
            ],
        )
    }

    #[test]
    fn column_styles_in_ams_tables_reimport_the_generated_array_template() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{array,xcolor}
\begin{document}
\begin{tabular}{>{\small}l>{\color[RGB]{20,90,200}}r}
First & Blue \\
Next & Note \\
\end{tabular}
\end{document}",
            &[
                "column_style, shortstack",
                r"\column_style(1, size=9)",
                r##"\column_style(2, color="#145AC8")"##,
                r"\row[First & Blue]",
                r"\row[Next & Note]",
            ],
        )
    }

    #[test]
    fn js_proof_mark_macros_keep_explicit_right_alignment() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}
\usepackage{amssymb,xcolor}
\definecolor{ink}{RGB}{20,30,40}
\newcommand{\done}{\hfill\textcolor{ink}{$\square$}}
\newcommand{\plainmark}{$\square$}
\begin{document}
完了．\done

左．\plainmark
\end{document}",
            &[
                r"完了．\hfill()\textcolor(20,30,40)[$ square.stroked $]",
                "左．　$ square.stroked $",
            ],
        )
    }

    #[test]
    fn longtable_macro_rows_keep_trailing_empty_cells_and_space_after_rules() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}
\usepackage{longtable,array,xcolor}
\definecolor{fix}{RGB}{200,40,40}
\newcolumntype{B}{>{\raggedright\arraybackslash}p{0.6\linewidth}}
\newcommand{\entry}[2]{#1 & #2\\[4pt]}
\newcommand{\divider}{\hline\noalign{\vskip4pt}}
\begin{document}
\begin{longtable}{Bp{0.3\linewidth}}
\entry{One\\Two}{Note}
\divider
\entry{Three}{After}
\entry{\color{fix}$x+y$}{Plain}
\entry{\leavevmode\color{fix}$x-y$}{Inline}
\end{longtable}
\end{document}",
            &[
                r#"\table(centered=false, long="c")[l:60%,30%]"#,
                "One & ",
                r#"below="line""#,
                "space_after=",
                "Two & Note",
                "Three & After",
                r"\textcolor(200,40,40):",
                r"\in_text[$ x+y $]",
                r"\textcolor(200,40,40)[$ x-y $] & Inline",
            ],
        )
    }

    #[test]
    fn longtable_keeps_exported_addlinespace_on_the_row_above() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}
\usepackage{longtable,booktabs}
\begin{document}
\begin{longtable}{ll}
One & Note \\[4pt]
\hline
\addlinespace[3.98506bp]
Two & After \\
\addlinespace[4pt]
Three & Last \\
\end{longtable}
\end{document}",
            &[
                r#"below="line", gap=1.539394, space_after=1.53939"#,
                "One & Note",
                r"\row(space_after=1.539394)[Two & After]",
                r"\row[Three & Last]",
            ],
        )
    }

    #[test]
    fn ams_local_size_and_stretch_follow_a_longtable_only() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{array,longtable}
\begin{document}
Before.
\begingroup
\small
\renewcommand{\arraystretch}{1.12}
\begin{longtable}{|ll|}
Heading & Comment \\
\endhead
One & Two \\
\end{longtable}
\endgroup
After.
\begin{tabular}{ll}
Three & Four \\
\end{tabular}
\end{document}",
            &[
                r#"\table(size=9, centered=false, stretch=1.12, grid=true, long="c", repeat=1)"#,
                "One & Two",
                "After.",
                r"\table(centered=false)[l,l]",
                "Three & Four",
            ],
        )
    }

    #[test]
    fn article_tables_keep_local_line_breaks_and_flexible_columns() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{tabularx}
\begin{document}
\begin{tabularx}{\linewidth}{lX}
\shortstack{First\\Second} & A longer explanation\\
\shortstack[l]{Third\\Fourth} & Another line\\
\end{tabularx}
\end{document}",
            &[
                r#"\shortstack("center")"#,
                r#"\shortstack("left")"#,
                "First",
                "Second",
                "Another line",
            ],
        )
    }

    #[test]
    fn equation_tags_follow_the_last_macro_without_extending_its_span() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{jsbook}
\newcommand{\cE}{\mathcal E}
\newcommand{\R}{\mathbb R}
\begin{document}
\chapter{確認}
\begin{equation}\label{eq:first}
x \in \cE
\end{equation}
\begin{equation}\label{eq:second}
y \in \R \tag{B}
\end{equation}
\end{document}",
            &[
                "$$:eq_first\n    x in cal(E)\n$$",
                r#"bb(R) \label("eq_second") \tag("B")"#,
            ],
        )
    }

    #[test]
    fn ams_ink_inside_statements_keeps_both_display_boundaries() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{xcolor}
\newtheorem{theorem}{Theorem}
\begin{document}
\begin{theorem}\label{thm:main}
Every weak subsequential limit of the {\color{blue}Frobenius} pyramids
\[{\color{blue}\mathcal P(X)}\]
{\color{blue}satisfies the estimate.}
\end{theorem}
\begin{proof}
The claim follows from
\begin{equation*}
  \textcolor[RGB]{255,0,0}{a=b}\tag{H1}\label{eq:red}
\end{equation*}
by the theorem.
\end{proof}
\end{document}",
            &[
                "\n    \\textcolor(0,0,255):\n        $$",
                "\n    \\textcolor(255,0,0):\n        $$",
                r#"a=b \label("eq_red") \tag("H1")"#,
                "\n    by the theorem.",
            ],
        )
    }

    #[test]
    fn ams_ink_inside_a_display_roundtrips_without_tinting_the_next_paragraph() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{xcolor}
\begin{document}
One equality is
\begin{equation*}
  \textcolor[RGB]{0,0,255}{x=y.}
\end{equation*}
Another is
\[{\color{red} a=b.}\]
The last paragraph.
\end{document}",
            &[
                "\\textcolor(0,0,255):\n    $$ x=y. $$",
                "\\textcolor(255,0,0):\n    $$ a=b. $$",
                "\nThe last paragraph.",
            ],
        )
    }

    #[test]
    fn ams_ink_keeps_the_tag_and_reference_on_the_colored_equation() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\usepackage{xcolor}
\begin{document}
One equality is
\begin{equation*}
  \textcolor[RGB]{0,0,255}{x=y.}\tag{H1}\label{eq:prior}
\end{equation*}
Another is
\begin{equation}
  \textcolor{red}{a=b.}\label{eq:later}
\end{equation}
Compare \eqref{eq:prior} and \eqref{eq:later}.
\end{document}",
            &[
                "\\textcolor(0,0,255):",
                r#"x=y. \label("eq_prior") \tag("H1")"#,
                "\\textcolor(255,0,0):\n    $$:eq_later",
                r"\paren_ref:eq_prior;",
                r"\paren_ref:eq_later;",
            ],
        )
    }

    #[test]
    fn ams_ink_roundtrips_a_proof_and_a_small_equation() -> Result<()> {
        let input = r"\documentclass{amsart}
\usepackage{xcolor}
\begin{document}
\begingroup\color[RGB]{0,0,255}
\begin{proof}
  This follows from the estimates.
\end{proof}
\endgroup

\begingroup\scriptsize
\color[RGB]{255,0,0}
\begin{equation*}
  x=y
\end{equation*}
\endgroup

The last paragraph.
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "\\textcolor(0,0,255):\n    \\proof:",
                "\\scriptsize:\n    \\textcolor(255,0,0):",
                "$$ x=y $$",
                "\nThe last paragraph.",
            ],
        )
    }

    #[test]
    fn ams_ink_keeps_a_section_after_a_proof_and_its_paragraphs_together() -> Result<()> {
        let input = r"\documentclass{amsart}
\usepackage{xcolor}
\begin{document}
\begin{proof}
The two cases agree.
\end{proof}
{\color{red}
\section{Bounds}
Within the group.

Another paragraph.
}
\section{Conclusion}
Outside the group.
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "\\textcolor(255,0,0):\n    # Bounds",
                "\n    Within the group.",
                "\n    Another paragraph.",
                "\n# Conclusion",
                "\nOutside the group.",
            ],
        )
    }

    #[test]
    fn ams_ink_preserves_a_whole_proof_in_its_own_scope() -> Result<()> {
        let input = r"\documentclass{amsart}
\usepackage{xcolor}
\newtheorem{theorem}{Theorem}
\begin{document}
\begin{theorem}\label{first}The bound holds.\end{theorem}
{\color{blue}
\begin{proof}
The two cases give
\[ x=y. \]
Thus the bound follows.
\end{proof}
}
\section{Conclusion}
This paragraph has the original color.
\end{document}";
        verify_layout_fixture(
            input,
            &[
                "\\textcolor(0,0,255):\n    \\proof:",
                "The two cases give",
                "$$ x=y. $$",
                "\n# Conclusion",
                "This paragraph has the original color.",
            ],
        )
    }

    #[test]
    fn interword_spaces_are_tex_tokens_outside_verbatim_and_math() -> Result<()> {
        let input = "\\documentclass{amsart}\n\\begin{document}
First.  Then  \t  second.    \n    Next    line. A~~B.

Use \\verb|a  b| and $a  +   b$ here.
\\end{document}";
        verify_layout_fixture(
            input,
            &[
                "First. Then second. Next line. A\u{a0}\u{a0}B.",
                "a  b",
                "a+b",
            ],
        )
    }

    #[test]
    fn nonbreaking_words_and_text_spaces_use_native_text_in_all_classes() -> Result<()> {
        for class in ["amsart", "jsarticle", "beamer"] {
            let words =
                r"A~B and~$x$ C\space D E\ F a\,b\:c\;d\enspace e\quad f\qquad g\allowbreak h";
            let body = if class == "beamer" {
                format!(r"\begin{{frame}}{{T}}{words}\end{{frame}}")
            } else {
                words.to_owned()
            };
            let input =
                format!(r"\documentclass{{{class}}}\begin{{document}}{body}\end{{document}}");
            let doc = normalize::Document::parse(&input, false)?;
            let markers = doc.markers.join(" ");
            assert!(!markers.contains(r"\glue("), "{class}: {markers}");
            verify_layout_fixture(
                &input,
                &[
                    "A\u{a0}B and\u{a0}$ x $ C D E F",
                    r"a\thinspace()b\medspace()c\thickspace()d\enspace()e\quad()f\qquad()g\allowbreak()h",
                ],
            )?;
        }
        Ok(())
    }

    #[test]
    fn article_size_groups_preserve_displays_and_do_not_invent_a_title() -> Result<()> {
        let input = r"\documentclass{article}
\usepackage{amsmath}
\begin{document}
Before {\Large Important} after.

{\fontsize{20}{24}\selectfont \[\left(\dfrac{1}{\dfrac12}\right)\]}

{\Large $$x^2$$}

{\footnotesize \begin{equation*}y=z\end{equation*}}

Normal again.
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        let markers = doc.markers.join(" ");
        for prefix in [
            r"\Large[",
            r"\fontsize(20.0){",
            r"\Large{",
            r"\footnotesize{",
        ] {
            assert!(markers.contains(prefix), "{prefix} in {markers}");
        }
        assert!(!markers.contains(r"\title:"), "{markers}");
        verify_layout_fixture(
            input,
            &[
                r"\Large[Important]",
                r"\fontsize(20.0):",
                "dfrac(1,dfrac(1,2))",
                r"\Large:",
                r"\footnotesize:",
                "Normal again.",
            ],
        )
    }

    #[test]
    fn a_wrapped_inline_formula_keeps_the_local_size_inside_the_sentence() -> Result<()> {
        let input = r"\documentclass{amsart}
\begin{document}
Before {\small $x
=y$} after.

And {\footnotesize \(u
=v\)} again.

{\small \[a=b\]}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        let markers = doc.markers.join(" ");
        for prefix in [r"\small[", r"\footnotesize[", r"\small{"] {
            assert!(markers.contains(prefix), "{prefix} in {markers}");
        }
        verify_layout_fixture(
            input,
            &[
                r"Before \small[$",
                "$] after.",
                r"And \footnotesize[$",
                "$] again.",
                r"\small:",
            ],
        )
    }

    #[test]
    fn one_line_display_groups_restore_the_surrounding_font() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsmath}
\begin{document}
{\small \[a=b\]}

本文。

{\large \begin{equation*}\mathcal{A}=B\end{equation*}}

{\footnotesize $$c=d$$}

終わり。
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        let faces: Vec<_> = doc
            .markers
            .iter()
            .map(String::as_str)
            .filter(|m| m.starts_with(r"\body_font("))
            .collect();
        assert_eq!(
            faces,
            [9, 10, 12, 10, 8, 10].map(|n| format!(r"\body_font({n})"))
        );
        verify_layout_fixture(
            input,
            &[
                r"\body_font(9)",
                "本文",
                "cal(A)",
                r"\body_font(8)",
                "終わり",
            ],
        )
    }

    #[test]
    fn display_wrappers_and_theorem_aliases_preserve_their_boundaries() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsmath,amsthm}
\newtheorem{claim}{主張}
\begin{document}
3. \textbf{説明} $x*y$.

\begin{claim}\label{c:a}\csname ltx@label\endcsname{c:b}
仮定を置く。
\end{claim}
主張\ref{c:b}による。
\paragraph{確認}\[
 \boxed{
  \mathcal{X}^+ = A
 }
 \tag{2.3}
\]続き。
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert!(!doc.text.contains(r"\csname"));
        let (_, rest) = doc.text.split_once(r"\begin{equation}").unwrap();
        let (eq, _) = rest.split_once(r"\end{equation}").unwrap();
        assert!(!eq.lines().skip(1).any(|s| s.trim().is_empty()));
        verify_layout_fixture(input, &[r#"\tag("2.3")"#, "説明", "続き", "boxed(cal(X)"])
    }
    #[test]
    fn evaluation_bar_keeps_the_fraction_and_excludes_the_preceding_sum() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{jsarticle}
\usepackage{amsmath}
\newcommand{\eval}[2][\right]{\relax\ifx#1\right\relax\left.\fi#2#1\rvert}
\begin{document}
\[a+\left.\frac{d}{dt}f(t)\right|_{t=0}\]
\[\left.\left|x\right|+y\right\rvert_0^T\]
\[x|_0+\left|z\right|\]
\[\eval{\frac{a}{b}}_0^1\]
\[\left.\left.y\right|_a\right\vert_b^c\]
\[a,\qquad \left.x\right|_0\]
\[\alpha\left.y\right|_1\]
\end{document}",
            &[
                "lr(frac(d,d t)f(t) |)_(t=0)",
                "lr(lr(| x |)+y |)_0^T",
                "x|_0+lr(| z |)",
                "lr(frac(a,b) |)_0^1",
                "lr(lr(y |)_a |)_b^c",
                "a,wide lr(x |)_0",
                "alpha lr(y |)_1",
            ],
        )
    }
    #[test]
    fn a_middle_bar_next_to_an_invisible_fence_keeps_both_rows_editable() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{jsarticle}
\usepackage{amsmath}
\begin{document}
\[\begin{aligned}
  A&=\left\{x>0\ \middle|\right.\\
  &\left.y\le x\right\}
\end{aligned}\]
\[\left\{a\middle\vert b\right\}\]
\end{document}",
            &[
                "brace.l x>0 space | ;",
                "y <= x brace.r",
                "lr(brace.l a middle(bar) b brace.r)",
            ],
        )
    }
    #[test]
    fn right_braced_conditions_preserve_rows_and_alignment() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{jsarticle}
\begin{document}
\[\left.\begin{aligned}x &\le a,\\y &= b\end{aligned}\right\}\quad\Rightarrow z\]
\[\left.\begin{array}{l}p\\q\end{array}\right\rbrace\]
\end{document}",
            &[
                "rcases(\n        x & <= a,;\n        y & =b\n    ) quad => z",
                "rcases(\n        p;\n        q\n    )",
            ],
        )
    }
    #[test]
    fn ams_braces_and_arrow_labels_remain_editable() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsmath}
\begin{document}
\[\underbrace{x+y}_{a}+\overbrace{p+q}^n+\underbrace{x,y}_{i,j}\]
\[\boxed{X \xrightarrow[j]{n} Y \xleftarrow{f} Z}\]
\[A \xrightarrow[i]{} B \xleftarrow[j]{ } C\]
\[\underbrace{x}_{}+\overbrace{y}\]
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert!(!doc.text.contains(r"\underset"));
        verify_layout_fixture(
            input,
            &[
                "underbrace(x+y,text=a)",
                "overbrace(p+q,text=n)",
                "boxed(",
                "xrightarrow(n,j)",
                "xleftarrow(f)",
                r#"xrightarrow("",i)"#,
                r#"xleftarrow("",j)"#,
                "underbrace(x)+overbrace(y)",
            ],
        )
    }
    #[test]
    fn ams_document_settings_reach_the_native_composer() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[11pt,reqno]{amsart}
\linespread{1.25}
\setlength{\normalparindent}{8pt}
\setlength{\parindent}{\normalparindent}
\setlength{\emergencystretch}{2em}
\brokenpenalty=0
\raggedbottom
\begin{document}
\section{Test}
The first paragraph.

The second paragraph.
\end{document}",
            &[
                r#"amsart(size=11, tags="right", leading=16.25, indent=8, hyphen_pages=true, ragged_bottom=true, emergency_stretch=2, manuscript::get())"#,
            ],
        )
    }

    #[test]
    fn trimmed_footnotes_and_spaced_punctuation_keep_the_next_sentence() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{article}
\begin{document}
Texte\footnote{% lead
Note 35\% complète.% end
} puis \texttt{pause} :

Suite du texte.
\end{document}",
            &[
                r"\footnote[",
                "complète.]",
                r#"\code("pause"); :"#,
                "Suite du texte.",
            ],
        )
    }

    #[test]
    fn gather_rows_keep_split_and_align_breaks_inside_their_own_cells() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\begin{document}
\begin{gather*}
\begin{split}f(x)&=x+1\\&=1+x\end{split}\\[4pt]
\begin{align}a&=1,\\b&=2\end{align}
\end{gather*}
\end{document}",
            &[
                "gather(aligned(",
                "f(x) & =x+1;",
                "& =1+x",
                "a & =1,",
                "b & =2",
            ],
        )
    }

    #[test]
    fn multline_and_gather_preserve_rows_without_inventing_alignment_points() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\begin{document}
\begin{multline*}a+b+c\\ =d+e\\[2pt] +f\end{multline*}
\begin{multline}\label{eq:one}\Bigl|f(x,y)\\=g(x,y)\Bigr|\end{multline}
\begin{gather*}x,y\in X\\y=x\end{gather*}
\begin{multline*}\Delta(x,y)\Bigl|\\ x-y\\ \Bigr|+z\end{multline*}
\begin{multline*}x\\ \begin{matrix}a&b\\c&d\end{matrix}\end{multline*}
\[\min\left\{\begin{gathered}x,y\\ y,z\end{gathered}\right\}\]
\begin{align*}
  & a=b \\
  & \Leftrightarrow\left(\begin{aligned}[c]
    &x,y\\[2pt]
    &z,w
  \end{aligned}\right)
\end{align*}
See \eqref{eq:one}.
\end{document}",
            &[
                "$$:\n    multline(",
                "$$:eq_one\n    multline(",
                "$$\n    gather(x comma y in X,\n      y=x)\n$$",
                "multline(Delta (x,y) Big(bar),\n      x-y,\n      Big(bar) +z)",
                "multline(x,\n      matrix(\n          a, b;\n          c, d\n      ))",
                "gathered(\n        x,y;\n        y,z\n    )",
                "aligned(\n        & x,y;\n        rowgap(2);\n        & z,w\n    )",
                "f(x,y)",
                "Big(bar)",
            ],
        )
    }

    #[test]
    fn boxed_alignments_keep_their_own_rows_and_columns() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{beamer}
\usepackage{amsmath}
\newcommand{\ncirc}{\mathbin{\mkern-3mu\circ\mkern-3mu}}
\begin{document}
\begin{frame}
\[\boxed{\begin{aligned}&f\ncirc g\\ &\qquad\le x\end{aligned}}\]
\[\boxed{\begin{aligned}a&=b\\ c&=d\end{aligned}}\]
\[\boxed{\begin{aligned}a&=b\\ &\le c\end{aligned}}\]
\[\boxed{\begin{aligned}&f(x,y),g(z)\\ &\le u\end{aligned}}\]
\end{frame}
\end{document}",
            &[
                "boxed(aligned(\n            & f",
                "negthin",
                "bin(negthin compose negthin)",
                "a & =b;",
                "& <= c",
                "f(x, y), g(z)",
                "wide <=",
            ],
        )
    }

    #[test]
    fn inner_claim_does_not_flatten_the_enclosing_proof() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex]{jsarticle}
\usepackage{amsmath,amsthm}
\newtheorem{claim}{Claim}
\begin{document}
\begin{proof}
Outer.
\begin{claim}A claim.\end{claim}
\begin{proof}[Step]
Inside.
\end{proof}
The conclusion.
\end{proof}
After.
\end{document}",
            &[
                "\\proof:\n    Outer.",
                "    \\proof(title=\"Step\"):\n        Inside.",
                "    The conclusion.\n\nAfter.",
            ],
        )
    }

    #[test]
    fn japanese_multline_keeps_the_group_label_and_source_rows() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass[uplatex]{jsarticle}
\usepackage{amsmath}
\begin{document}
\begin{multline}\label{eq:one}
    a+b+c\\
    =d+e\\
    +f
\end{multline}
\begin{equation}\label{eq:two}
    \begin{aligned}
    x &= y+1\\
    & = z
    \end{aligned}
\end{equation}
\begin{align*}x&=a\\ & =b\end{align*}
See \eqref{eq:one} and \eqref{eq:two}.
\end{document}",
            &[
                "$$:eq_one\n    multline(a+b+c,\n      =d+e,\n      +f)\n$$",
                "$$:eq_two\n    aligned(\n        x & =y+1;\n        & =z\n    )\n$$",
                "\\align:\n    $$\n        x & =a\n    $$\n\n    $$\n        & =b\n    $$\n\nSee",
                r"\paren_ref:eq_one;",
                r"\paren_ref:eq_two;",
            ],
        )
    }

    #[test]
    fn unlabelled_ams_displays_and_rows_keep_live_numbering() -> Result<()> {
        let input = r"\documentclass{amsart}
\begin{document}
\begin{equation}a=1 % \notag
\end{equation}
\begin{equation}b=2\notag\end{equation}
\begin{equation*}c=3\end{equation*}
\begin{equation}d=4\tag{X}\end{equation}
\begin{align}e&=5\\ f&=6\nonumber\\g&=7\label{last}\end{align}
See \eqref{last}.
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r"a=1 \numbered",
                "b=2",
                "c=3",
                r#"d=4 \tag("X")"#,
                r"\align:",
                r"=5 \numbered",
                "$$:eq_last",
            ],
        )
    }

    #[test]
    fn anonymous_equation_groups_keep_their_single_counter() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\begin{document}
\begin{equation}
    \begin{aligned} x &= y \\ z &= w \end{aligned}
\end{equation}
\begin{multline}a+b\\=c\end{multline}
\begin{equation}\label{last}r=s\end{equation}
See \eqref{last}.
\end{document}",
            &[
                "$$\n    aligned(\n        x & =y;\n        z & =w\n    ) \\numbered\n$$",
                "$$:\n    multline(a+b,\n      =c \\numbered)\n$$",
                "$$:eq_last\n    r=s\n$$",
                r"\paren_ref:eq_last;",
            ],
        )
    }

    #[test]
    fn indented_manual_tags_do_not_advance_the_equation_counter() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsmath}
\begin{document}
\begin{enumerate}
 \item Local condition.
   \[
      a=1
      \tag{LD}
   \]
 \item Second condition.
    \begin{equation*}
      b=2\tag*{Extra}
    \end{equation*}
\end{enumerate}
\begin{equation}\label{eq:first}c=3\end{equation}
See \eqref{eq:first}.
\end{document}";
        verify_layout_fixture(
            input,
            &[r#"\tag("LD")"#, r#"\tag_plain("Extra")"#, "$$:eq_first"],
        )
    }

    #[test]
    fn js_equations_preserve_group_counters_across_headings_and_explicit_tags() -> Result<()> {
        let input = r"\documentclass{jsarticle}
\usepackage{amsmath}
\begin{document}
\section{First}
\begin{equation}\label{eq:a}
\begin{aligned}
x &= 1 \\
  &= 2-1
\end{aligned}
\end{equation}
\begin{equation*}\tag{K}\label{eq:k}y=2\end{equation*}
\section{Second}
\begin{equation}\label{eq:b}z=3\end{equation}
\eqref{eq:a} \eqref{eq:b}
\end{document}";
        verify_layout_fixture(
            input,
            &[
                r#"equations="document""#,
                "$$:eq_a\n    aligned(\n        x & =1;\n        & =2-1\n    )\n$$",
                r#"\tag("K")"#,
                "$$:eq_b",
            ],
        )
    }

    #[test]
    fn mathematical_tags_keep_their_labels_and_the_next_ordinary_number() -> Result<()> {
        verify_layout_fixture(
            r"\documentclass{amsart}
\begin{document}
See $\eqref{eq:star}$, $\eqref{eq:sub}$ and \eqref{eq:sub}.
\begin{equation}a=1\label{eq:one}\end{equation}
\[b=2\tag{$*$}\label{eq:star}\]
\begin{equation*}c=3\tag{BI$_1$}\label{eq:sub}\end{equation*}
\begin{equation*}d=4\tag*{\(*\)}\end{equation*}
\begin{equation}e=5\label{eq:two}\end{equation}
Compare \eqref{eq:one} and \eqref{eq:two}.
\end{document}",
            &[
                r#"\tag("∗")"#,
                r#"\tag("BI₁")"#,
                r#"\tag_plain("∗")"#,
                r#"\eqnum("eq_star")"#,
                r#"\eqnum("eq_sub")"#,
                r"\paren_ref:eq_sub;",
                r"\paren_ref:eq_two;",
            ],
        )
    }

    #[test]
    fn tagged_display_and_forward_math_reference() -> Result<()> {
        let input = r"\documentclass{article}
\usepackage{amsmath}
\begin{document}
See $\eqref{eq:later}$.
\begin{equation}x=1\end{equation}
\begin{equation*}\tag{UI}\label{eq:later}y=2\end{equation*}
\[y=2 % \tag{wrong}
 \tag*{Q}\label{eq:bare}\]
\begin{equation}z=3\end{equation}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert!(doc.markers.iter().any(|s| s == "eq:later"));
        verify_layout_fixture(
            input,
            &[
                r#"article(equations="document", manuscript::get())"#,
                r"x=1 \numbered",
                r#"\tag("UI")"#,
                r#"\tag_plain("Q")"#,
                r"z=3 \numbered",
                r#"See $ \eqnum("eq_later") $."#,
            ],
        )
    }
    #[test]
    fn missing_and_repeated_math_targets_round_trip_through_the_manifest() -> Result<()> {
        if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_none() {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let project = Project {
            label: "ambiguous".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        let path = project.root.join("main.tex");
        let input = r"\documentclass{amsart}
\begin{document}
\[a\overset{\eqref{eq:twice}}{=}b\underset{\ref{missing}}{=}c\]
\[ A\xrightarrow{\text{\hyperref[missing]{Further reading}}}B \]
\begin{equation}\label{eq:twice}a=1\end{equation}
\begin{equation}\label{eq:twice}a=2\end{equation}
\end{document}";
        std::fs::write(&path, input)?;
        let (folder, source, map) = project.document_draft("main.tex")?;
        for key in ["eq:twice", "missing"] {
            assert!(source.contains(&format!("\"{key}\"")), "{source}");
            let note = format!("数式内の参照先を確認: {key}");
            assert!(map["project"]["notes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s == &note));
        }
        assert!(!source.contains(r"\eqnum("));
        assert!(source.contains("Further reading"), "{source}");
        assert!(!source.contains(r"\mathlink("));
        project.verify_migration(&folder, &source, &map)?;
        let mut forged = map.clone();
        forged["project"]["notes"] = serde_json::json!([]);
        assert!(project.verify_migration(&folder, &source, &forged).is_err());
        std::fs::write(path, input.replace("a=2", "a=3"))?;
        assert!(project.verify_migration(&folder, &source, &map).is_err());
        Ok(())
    }

    #[test]
    fn talkstyle_columns_stay_in_separate_placed_panels() -> Result<()> {
        let input = r"\documentclass[aspectratio=169]{beamer}
\usepackage{talkstyle}
\renewcommand{\talktabs}{\tab{1}{Overview}\tab{2}{Results}}
\renewcommand{\talkfooter}{Talk}
\begin{document}
\talktag{1 Overview}
\begin{frame}
\frametitle{Heading}
\framesubtitle{Subtitle}
\begin{columns}[T]
\begin{column}{0.50\textwidth}
\begin{tbox}{Left}Here is $x^2$.\end{tbox}
\end{column}
\begin{column}{0.46\textwidth}
\begin{tbox}{Right}Here is $y^2$.\end{tbox}
\end{column}
\end{columns}
\srctag{Source}
\closing{Takeaway}
\end{frame}
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert_eq!(
            doc.markers
                .iter()
                .filter(|s| s.starts_with(r"\tbox["))
                .count(),
            2
        );
        assert!(doc
            .markers
            .iter()
            .any(|s| s == r"\split_columns(0.5, 0.46){"));
        verify_layout_fixture(
            input,
            &[
                r"\my left_pane:",
                r"\split_columns(0.5, 0.46, left_pane):",
                r"\tbox[Left]:",
                r"\tbox[Right]:",
                r"\closing:",
                "talk(",
                r#"\frame(section = "1 Overview", short = "1")[Heading]:"#,
                r"\framesubtitle[Subtitle]",
                r"\srctag:",
                "Results",
                "Subtitle",
                "Takeaway",
            ],
        )
    }

    #[test]
    fn page_headings_and_page_references_survive_renumbering() -> Result<()> {
        let input = r"\documentclass[11pt,a4paper]{jsarticle}
\usepackage[margin=20mm]{geometry}
\setlength{\parindent}{0pt}
\newcommand{\parthead}[2]{\clearpage\refstepcounter{section}\label{#1}#2}
\newcommand{\localhead}[3]{\refstepcounter{subsection}\label{#1}#2 #3}
\newcommand{\whereis}[1]{\hyperref[#1]{p.\pageref*{#1}}}
\newcommand{\jumppage}[1]{\hyperref[#1]{\textsf{p.\pageref*{#1}}}}
\newcommand{\stepref}[1]{\hyperref[#1]{\textsf{(\ref*{#1})}}}
\newcommand{\lineitem}[4]{\noindent\makebox[.075\linewidth][l]{\jumppage{#1}}\makebox[.285\linewidth][l]{\hyperref[#1]{$#2$}}#3\hfill #4\par}
\begin{document}
\parthead{a}{First}
See \whereis{b} and \ref{b}.
See also \jumppage{b}.
\lineitem{b}{K}{Space}{\stepref{b}}
\localhead{s}{Small}{}
Text.
\newpage
\section{Second}\label{b}
See \pageref{a}.
\end{document}";
        let doc = normalize::Document::parse(input, false)?;
        assert_eq!(
            doc.markers.iter().filter(|m| *m == r"\parthead{").count(),
            2
        );
        assert_eq!(doc.markers.iter().filter(|m| *m == r"\pageref").count(), 2);
        assert_eq!(
            doc.markers.iter().filter(|m| *m == r"\page_number").count(),
            2
        );
        assert_eq!(
            doc.markers.iter().filter(|m| *m == r"\plain_ref").count(),
            1
        );
        assert_eq!(
            doc.markers.iter().filter(|m| *m == r"\sans_serif[").count(),
            3
        );
        assert!(doc.text.contains(r"\section{First}") && doc.text.contains(r"\subsection{Small}"));
        if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_none()
            || std::env::var_os("YUMARK_FONTS").is_none()
        {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let project = Project {
            label: "test".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        std::fs::write(project.root.join("note.tex"), input)?;
        let (folder, source, map) = project.document_draft("note.tex")?;
        let files = project.verify_migration(&folder, &source, &map)?;
        assert!(source.contains(r"\linked_page:sec_b;"));
        assert!(source.contains(r"\linked_page:sec_a;"));
        assert_eq!(
            source
                .matches(r#"\link_to("sec_b")[\sans_serif[p.\page_number:sec_b;]]"#)
                .count(),
            2,
            "{source}"
        );
        assert!(
            source.contains(r#"\link_to("sec_b")[\sans_serif[(\plain_ref:sec_b;)]]"#),
            "{source}"
        );
        assert_eq!(source.matches(r"\number_ref:sec_b").count(), 1);
        let mut composer = fuzukue_v3::layout::Composer::default();
        assert_eq!(composer.view("main.yu", &source, &files, 0, None)?.count, 2);
        Ok(())
    }

    #[test]
    fn ams_bibliography_preserves_repeated_author_names_and_math_titles() -> Result<()> {
        if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_none()
            || std::env::var_os("YUMARK_FONTS").is_none()
        {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let project = Project {
            label: "bibliography credits".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        std::fs::write(
            project.root.join("works.bib"),
            concat!(
                "@misc{b, author={Green, A.}, title={The {$L_{p}$} norm}}\n",
                "@misc{a, author={Green, A.}, title={An estimate}}\n"
            ),
        )?;
        std::fs::write(
            project.root.join("main.tex"),
            r"\documentclass{amsart}
\renewcommand{\bysame}{A.~Green}% repeat the name
\begin{document}
Compare \cite{b} with \cite{a}.
\bibliographystyle{amsplain}
\bibliography{works}
\end{document}",
        )?;
        let (path, source, map) = project.document_draft("main.tex")?;
        let files = project.verify_migration(&path, &source, &map)?;
        assert!(
            source.contains("\\bibtex(bysame=\"A.\u{a0}Green\", \"amsplain\", references)"),
            "{source}"
        );
        let mut composer = fuzukue_v3::layout::Composer::default();
        let tex = String::from_utf8(composer.export("main.yu", &source, &files, "tex")?)?;
        assert!(tex.contains(r"\renewcommand{\bysame}{A.~Green}"), "{tex}");
        assert!(
            tex.contains(r"\bibitem{b} \bysame, \emph{The $ L_{p} $ norm}"),
            "{tex}"
        );
        assert!(composer
            .export("main.yu", &source, &files, "pdf")?
            .starts_with(b"%PDF-"));
        Ok(())
    }

    #[test]
    fn numeric_bibliography_style_survives_migration_and_standalone_export() -> Result<()> {
        if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_none()
            || std::env::var_os("YUMARK_FONTS").is_none()
        {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let project = Project {
            label: "bibliography style".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        std::fs::write(
            project.root.join("works.bib"),
            concat!(
                "@article{z,author={Zed, Ann},title={On {XYZ} Groups},journal={J},year={2024}}\n",
                "@misc{c,author={Unused, John},title={Unused}}\n",
                "@book{a,author={Brown, Ted},title={A Book},year={2020},publisher={Press}}\n"
            ),
        )?;
        for (style, preamble) in [("abbrv", false), ("amsplain", true), ("unsrt", false)] {
            let command = format!("\\bibliographystyle{{{style}}}");
            let (head, tail) = if preamble {
                (command.as_str(), "")
            } else {
                ("", command.as_str())
            };
            let source = format!("\\documentclass{{amsart}}\n{head}\n\\begin{{document}}\nSee \\cite{{z}}.\\nocite{{a}}\n{tail}\n\\bibliography{{works}}\n\\end{{document}}");
            std::fs::write(project.root.join("main.tex"), source)?;
            let (folder, source, map) = project.document_draft("main.tex")?;
            let files = project.verify_migration(&folder, &source, &map)?;
            assert!(
                source.contains(&format!(r#"\bibtex("{style}", references)"#)),
                "{source}"
            );
            let mut composer = fuzukue_v3::layout::Composer::default();
            let tex = String::from_utf8(composer.export("main.yu", &source, &files, "tex")?)?;
            assert_eq!(tex.matches(r"\bibitem").count(), 2, "{tex}");
            let a = tex.find(r"\bibitem{a}").unwrap();
            let z = tex.find(r"\bibitem{z}").unwrap();
            assert_eq!(a < z, style != "unsrt", "{tex}");
            assert!(
                tex.contains("On XYZ groups") && !tex.contains("Unused"),
                "{tex}"
            );
            assert_eq!(tex.contains("Ann Zed"), style != "abbrv", "{tex}");
            assert!(composer
                .export("main.yu", &source, &files, "pdf")?
                .starts_with(b"%PDF-"));
        }
        // A journal style may live outside the checkout. Keep the database
        // editable and generate a self-contained list in the returned TeX.
        for path in ["styles/tjm", "styles/tjm.bst"] {
            let input = format!(
                r"\documentclass{{amsart}}
\begin{{document}}
See \cite{{z}}.\nocite{{a}}
\bibliographystyle{{{path}}}
\bibliography{{works}}
\end{{document}}"
            );
            std::fs::write(project.root.join("main.tex"), input)?;
            let (folder, source, map) = project.document_draft("main.tex")?;
            let files = project.verify_migration(&folder, &source, &map)?;
            assert!(source.contains(r#"\bibtex("tjm", references)"#), "{source}");
            let mut composer = fuzukue_v3::layout::Composer::default();
            let tex = String::from_utf8(composer.export("main.yu", &source, &files, "tex")?)?;
            assert!(tex.contains("Zed, A., On XYZ Groups, J (2024)."), "{tex}");
            assert!(tex.contains("Brown, T., A Book, Press, 2020."), "{tex}");
            assert!(!tex.contains("Unused") && !tex.contains(path), "{tex}");
        }
        Ok(())
    }

    #[test]
    fn biblatex_fields_and_two_notes_retain_the_live_database() -> Result<()> {
        if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_none()
            || std::env::var_os("YUMARK_FONTS").is_none()
        {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let project = Project {
            label: "bibliography".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        std::fs::write(
            project.root.join("works.bib"),
            "@book{Smith/2020+,author={Alice Smith},title={A book},year={2020},publisher={Example}}\n",
        )?;
        for body in [
            r"\citeauthor{smith/2020+}, \citetitle*{Smith/2020+} (\citeyear{Smith/2020+}).",
            r"\textcite[see][Thm.~3]{Smith/2020+} and \parencite[also][]{Smith/2020+}.",
        ] {
            let tex = format!("\\documentclass{{amsart}}\n\\addbibresource{{works.bib}}\n\\begin{{document}}\n{body}\n\\printbibliography\n\\end{{document}}");
            std::fs::write(project.root.join("a.tex"), tex)?;
            let (folder, source, map) = project.document_draft("a.tex")?;
            let files = project.verify_migration(&folder, &source, &map)?;
            assert!(
                source.contains(r#"\bib_field(references, "Smith/2020+", "author")"#),
                "{source}"
            );
            assert_eq!(source.matches("read_bib(").count(), 1);
            assert_eq!(source.matches(r"\bibliography_as(").count(), 1);
            assert!(source.contains(r"\bibliography_as(english_reference, references)"));
            assert!(!source.contains(r"\bibliography("));
            assert!(!source.contains(r"\literal("), "{source}");
            assert_eq!(map["citation_keys"], serde_json::json!(["Smith/2020+"]));
            if body.contains("parencite") {
                for part in ["see ", "Thm.", "also ", r#"\bib("Smith/2020+")"#] {
                    assert!(source.contains(part), "{source}");
                }
            }
            let pdf = fuzukue_v3::layout::Composer::default()
                .export("main.yu", &source, &files, "pdf")?;
            assert!(pdf.starts_with(b"%PDF-"));
        }
        Ok(())
    }

    #[test]
    fn nocite_works_without_a_visible_citation_and_does_not_duplicate_the_list() -> Result<()> {
        if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_none()
            || std::env::var_os("YUMARK_FONTS").is_none()
        {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let project = Project {
            label: "nocite".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        std::fs::write(
            project.root.join("works.bib"),
            "@book{Z,title={Zero}}\n@book{A,title={Alpha}}\n",
        )?;
        for (body, expected) in [
            (r"本文。\nocite{z}", "Z"),
            (r"\nocite{*}", "*"),
            (r"\cite{A}\nocite{z,*}\cite{Z}", "Z,*"),
        ] {
            let tex = format!("\\documentclass{{jsarticle}}\n\\begin{{document}}\n{body}\n\\bibliography{{works}}\n\\end{{document}}");
            std::fs::write(project.root.join("a.tex"), tex)?;
            let (folder, source, map) = project.document_draft("a.tex")?;
            let files = project.verify_migration(&folder, &source, &map)?;
            assert_eq!(source.matches(r"\bibliography(").count(), 1);
            assert!(source.contains(&format!("\\nocite(\"{expected}\")")));
            assert!(!source.contains(r"\bibliography_as("));
            assert!(!source.contains(r"\literal("));
            assert_eq!(
                source.matches(r"\bib(").count(),
                body.matches(r"\cite{").count()
            );
            let pdf = fuzukue_v3::layout::Composer::default()
                .export("main.yu", &source, &files, "pdf")?;
            assert!(pdf.starts_with(b"%PDF-"));
        }
        Ok(())
    }

    #[test]
    fn whole_article_to_pdf_and_changed_bibliography() -> Result<()> {
        if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_none()
            || std::env::var_os("YUMARK_FONTS").is_none()
        {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let project = Project {
            label: "test".into(),
            root: temp.path().canonicalize()?,
            private: temp.path().join(".state"),
            library: None,
        };
        let entry = r"\documentclass{article}
\usepackage{amsmath,amssymb}
\title{Theory of $\mathcal F$}
\author{Tester}
\DeclareMathOperator*{\argmax}{arg\,max}
\DeclareMathOperator{\weaklim}{w-lim}
\newcommand{\Family}{\mathcal{F}}
\begin{document}
\maketitle
{\large Large text} and $\Family\subseteq \mathbb{R}^*$.
\begin{alignat}2
A&=\begin{pmatrix}1&2\\3&4\end{pmatrix} & a&=b\label{eq:A}
\end{alignat}
\[\begin{cases} a, & x<0 \\ b, & x\geq 0\end{cases}\]
\[\operatorname*{arg\,min}_{x\in \mathbb R} f(x)\]
\[\operatorname{X-1}(x)=\weaklim_n f_n(x)\]
\[\argmax_x f(x)\implies \nexists y\in A\subsetneq B\]
\[\begin{smallmatrix}1&2\\3&4\end{smallmatrix}\quad\dotsb\]
\[\sum_{\substack{i\in I\\j\in J}} x_{ij}+\dfrac{a}{b}+\tbinom{n}{k}\]
\[\sqrt[n]{x_i} \not= \frac{1}{2}_3\]
\begin{subequations}
\begin{eqnarray}
a &=& b\\
c &=& d
\end{eqnarray}
\end{subequations}
\cite{test}.
\bibliography{refs}
\end{document}";
        let bib = project.root.join("refs.bib");
        std::fs::write(
            &bib,
            "@article{test,author={A Test},title={Worked example},year={2008}}",
        )?;
        std::fs::write(project.root.join("a.tex"), entry)?;
        let (folder, source, map) = project.document_draft("a.tex")?;
        let files = project.verify_migration(&folder, &source, &map)?;
        for needle in [
            r"\title: Theory",
            r"\large[Large text]",
            "cal(F)",
            "subset.eq bb(R)^*",
            "\\align:\n    $$:eq_A\n        A & = mat(\n            1, 2;\n            3, 4\n        )",
            "$$::\n    a & = & b \\\n    c & = & d\n$$",
            "cases(",
            r#"limits("arg min")"#,
            r#"limits("arg max")"#,
            r#"op("X-1")"#,
            r#"op("w-lim")"#,
            "subset.neq",
            "smallmatrix(\n        1, 2;\n        3, 4\n    )",
            "substack(",
            "root(n, x_i)",
            "frac(1,2)_3",
            "dfrac(",
            "tbinom(",
        ] {
            assert!(source.contains(needle), "{needle}\n{source}");
        }
        assert!(!source.contains(r"\literal(") && !source.contains('\u{e000}'));
        assert!(files["a.yu.bib"].contains("Worked example"));
        assert!(source.contains(r#"my references = "a.yu.bib""#));
        assert!(source.contains(r"\bibliography_as(english_reference, references)"));
        let pdf =
            fuzukue_v3::layout::Composer::default().export("main.yu", &source, &files, "pdf")?;
        assert!(pdf.starts_with(b"%PDF-"));
        std::fs::write(bib, "changed")?;
        assert!(project.verify_migration(&folder, &source, &map).is_err());
        Ok(())
    }
}
