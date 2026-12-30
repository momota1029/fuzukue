//! Assemble an entry in memory. Only literal paths pass through the project
//! reader. Never run TeX, search TEXINPUTS or follow paths from a saved map.
mod amsrefs;
mod context;
mod filecontents;
mod paths;
mod related;
mod series;
mod styles;
#[cfg(test)]
mod tests;
mod waiting;
mod xr;
use super::super::project_component;
use super::syntax::{command, group, opaque};
use super::{ensure, json, stamp, Context, Project, Result, Value};
use std::collections::BTreeMap;
pub(super) use waiting::{moved_topic, Waiting};

/// Original byte ranges in expansion order. A normalized snapshot is
/// not an editable source and can never substitute for these ranges.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct Leaf {
    pub path: String,
    pub start: usize,
    pub end: usize,
}

// copy_part receives suffixes of one input. The prefix up to 'original'
// and the body after any inserted hook are verbatim ranges on disk.
struct Origin {
    end: usize,
    body: std::ops::Range<usize>,
    original: usize,
}

// The spelling of the active input is also the forward-search target.
// It is never an editable range of the expanded document.
#[derive(Clone, Copy)]
struct Inclusion<'s> {
    name: &'s str,
    command: &'s str,
}

// A submission wrapper can choose one of two spellings of the same
// input. Only accept a literal inclusion in each branch, with no other
// commands. The selected name still goes through the normal resolver.
fn alternatives(t: &str) -> Option<(Inclusion<'_>, Inclusion<'_>, &str)> {
    fn skip(mut s: &str) -> &str {
        s = s.trim_start();
        while s.starts_with('%') {
            s = opaque(s).unwrap_or_default().trim_start();
        }
        s
    }
    fn single(s: &str) -> Option<Inclusion<'_>> {
        let s = skip(s);
        let ("input", t) = command(s)? else {
            return None;
        };
        let (path, rest) = group(t)?;
        (skip(rest).is_empty() && !path.contains('\\')).then_some(Inclusion {
            name: path.trim(),
            command: &s[..s.len() - rest.len()],
        })
    }
    let (probe, t) = group(t)?;
    let (yes, t) = group(t)?;
    let (no, t) = group(t)?;
    let original = single(yes)?;
    fn key(path: &str) -> &str {
        let path = path.trim().trim_start_matches("./");
        path.strip_suffix(".tex").unwrap_or(path)
    }
    (key(probe) == key(original.name)).then_some((original, single(no)?, t))
}

fn listing_extension(ext: &str) -> bool {
    matches!(
        ext,
        "py" | "jl"
            | "txt"
            | "r"
            | "m"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "hpp"
            | "rs"
            | "lean"
            | "java"
            | "js"
            | "ts"
            | "scala"
            | "f"
            | "f90"
            | "hs"
            | "go"
            | "rb"
            | "sh"
            | "sql"
            | "lua"
    )
}

fn input_extension(name: &str) -> &'static str {
    if name.trim().to_ascii_lowercase().ends_with(".inc") {
        ".inc"
    } else {
        ".tex"
    }
}

#[derive(Default)]
pub(super) struct Book {
    pub tex: String,
    engine: super::engine::Tests,
    // Only populated by an editor preview. A migration, a diff or any
    // revalidation for a write always uses the actual files.
    buffers: BTreeMap<String, String>,
    pub(super) leaves: Vec<Leaf>,
    // The command in its source file and this expansion’s range of leaves.
    pub(super) inclusions: Vec<(Leaf, std::ops::Range<usize>)>,
    pub(super) parent: Option<String>,
    shared_parents: Vec<String>,
    alternatives: std::collections::BTreeSet<String>,
    definitions: Option<String>,
    companion: Option<String>,
    examples: Option<String>,
    hooks: bool,
    amsrefs: bool,
    parts: BTreeMap<String, Vec<std::ops::Range<usize>>>,
    cards: Option<Value>,
    pub bib: String,
    embedded: BTreeMap<String, filecontents::Database>,
    files: BTreeMap<String, String>,
    styles: styles::Styles,
    paths: paths::Names,
    listings: BTreeMap<String, String>,
    snippets: BTreeMap<String, String>,
    listing_bytes: usize,
    missing: Vec<String>,
    cited_missing: bool,
    shared_bib: bool,
    allow_missing: bool,
    missing_inputs: Vec<String>,
    pub(super) waiting: Waiting,
    duplicate_keys: Vec<String>,
    external: super::normalize::Catalog,
    external_reads: usize,
    pub media: super::media::Media,
    stack: Vec<String>,
    relocated: BTreeMap<String, String>,
    reads: usize,
    bytes: usize,
}

// BibTeX can prefix a database with TeX declarations. Keep the original
// bytes in the revision check and comment the declarations in the copy.
// Percent signs inside a quoted declaration are data, not TeX comments.
fn bibliography(text: &str) -> String {
    let s = text.trim_start();
    if !s
        .get(..10)
        .is_some_and(|h| h.eq_ignore_ascii_case("@preamble{"))
    {
        return text.to_owned();
    }
    let mut depth = 0;
    let mut it = s.char_indices();
    while let Some((i, ch)) = it.next() {
        match ch {
            '\\' => {
                it.next();
            }
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    let mut out = String::new();
                    for line in s[..=i].lines() {
                        out.push_str("% ");
                        out.push_str(line);
                        out.push('\n');
                    }
                    out.push_str(&s[i + 1..]);
                    return out;
                }
            }
            _ => (),
        }
    }
    text.to_owned()
}

// BibTeX keeps the first definition of an exact key. Preserve the later
// records as comments in the exported copy and report every collision.
// Parse whole entries so an @ in a field can never start another record.
fn unique_records(text: &str) -> (String, Vec<String>) {
    let mut rest = text;
    let mut out = String::with_capacity(text.len());
    let mut seen = std::collections::BTreeSet::new();
    let mut duplicate = Vec::new();
    while !rest.is_empty() {
        let (line, next) = rest.split_once('\n').map_or((rest, ""), |(s, t)| (s, t));
        let Some((kind, fields)) = line
            .trim_start()
            .strip_prefix('@')
            .and_then(|s| s.split_once(['{', '(']))
        else {
            out.push_str(&rest[..rest.len() - next.len()]);
            rest = next;
            continue;
        };
        if !kind.trim().bytes().all(|c| c.is_ascii_alphabetic()) {
            out.push_str(&rest[..rest.len() - next.len()]);
            rest = next;
            continue;
        }
        let start = line.len() - fields.len() - 1;
        let braced = rest.as_bytes()[start] == b'{';
        let mut depth = 0usize;
        let mut quote = false;
        let mut escaped = false;
        let mut limit = None;
        for (i, c) in rest[start + 1..].char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            match c {
                '\\' => escaped = true,
                '"' if depth == 0 => quote = !quote,
                '{' => depth += 1,
                '}' if depth > 0 => depth -= 1,
                '}' | ')' if (c == '}') == braced && depth == 0 && !quote => {
                    limit = Some(start + 2 + i);
                    break;
                }
                _ => (),
            }
        }
        let Some(end) = limit else {
            out.push_str(rest);
            break;
        };
        let (record, after) = rest.split_at(end);
        let key = record[start + 1..]
            .split_once(',')
            .map(|p| p.0.trim())
            .unwrap_or("");
        if !matches!(
            kind.trim().to_ascii_lowercase().as_str(),
            "comment" | "preamble" | "string"
        ) && !key.is_empty()
            && !key.contains(char::is_whitespace)
            && !seen.insert(key)
        {
            duplicate.push(key.to_owned());
            if !out.ends_with('\n') {
                out.push('\n');
            }
            for line in record.lines() {
                out.push_str("% ");
                out.push_str(line);
                out.push('\n');
            }
        } else {
            out.push_str(record);
        }
        rest = after;
    }
    (out, duplicate)
}

impl Book {
    pub(super) fn is_document(source: &str) -> bool {
        let header = context::header(source);
        header.class || header.body.is_some()
    }

    pub fn cards(project: &Project, entry: &str, edition: u64) -> Result<Self> {
        ensure!(
            fuzukue_v3::leaf(entry) == "structure.yaml",
            "カードの読順を選択してください"
        );
        project.resolve(entry)?;
        let deck = entry.rsplit_once('/').map_or("", |p| p.0);
        let (mut manuscript, files) = project.assemble_cards(deck)?;
        manuscript.index["edition"] = json!(edition);
        let mark = super::normalize::CARD_BOUNDARY;
        ensure!(
            !manuscript.tex.contains(mark),
            "カード本文に予約済みの文字があります"
        );
        let mut tex =
            String::with_capacity(manuscript.tex.len() + mark.len() * manuscript.boundaries.len());
        let mut from = 0;
        for pos in manuscript.boundaries {
            tex.push_str(&manuscript.tex[from..pos]);
            tex.push_str(mark);
            from = pos;
        }
        tex.push_str(&manuscript.tex[from..]);
        Ok(Self {
            tex,
            files,
            cards: Some(manuscript.index),
            ..Self::default()
        })
    }

    pub fn read(project: &Project, path: &str) -> Result<Self> {
        Self::read_with_options(project, path, false)
    }
    pub fn read_with_options(project: &Project, path: &str, allow_missing: bool) -> Result<Self> {
        let source = project.tex(path)?;
        if let Some(part) = Self::part(project, path, &source, allow_missing, None)? {
            return Ok(part);
        }
        let mut book = Self::read_entry(project, path, allow_missing)?;
        book.note_unavailable_root(project, path, &source);
        // Only an explicitly opened file may become a reference sheet.
        // Includes in a manuscript must keep their original semantics.
        book.examples = super::normalize::definitions_sheet(&book.tex);
        Ok(book)
    }

    fn read_entry(project: &Project, path: &str, allow_missing: bool) -> Result<Self> {
        Self::read_buffers(project, path, allow_missing, BTreeMap::new())
    }

    /// Preview the enclosing document only if its current include graph
    /// uniquely selects it. Otherwise a matching set of fragments may
    /// supply definitions but the open fragment stays the entry.
    pub(super) fn preview(
        project: &Project,
        path: String,
        buffers: &BTreeMap<String, String>,
    ) -> Result<(String, Self)> {
        let source = match buffers.get(&path) {
            Some(s) => s.clone(),
            None => project.tex(&path)?,
        };
        if let Some(mut book) = Self::part(project, &path, &source, true, Some(buffers))? {
            return Ok((book.parent.take().unwrap_or(path), book));
        }
        let mut book = Self::read_buffers(project, &path, true, buffers.clone())?;
        book.note_unavailable_root(project, &path, &source);
        book.examples = super::normalize::definitions_sheet(&book.tex);
        Ok((path, book))
    }

    fn read_buffers(
        project: &Project,
        path: &str,
        allow_missing: bool,
        buffers: BTreeMap<String, String>,
    ) -> Result<Self> {
        let mut book = Self {
            allow_missing,
            buffers,
            ..Self::default()
        };
        book.include(project, path, false, &[])?;
        book.split_switched_leaves();
        if book.tex.contains(r"\input") || book.tex.contains(r"\lstinputlisting") {
            book.load_snippets(project, path)?;
        }
        if !book.missing.is_empty() {
            // Missing template slots with no citations require no fallback.
            let mut rest = book.tex.as_str();
            while !rest.is_empty() {
                if let Some(t) = opaque(rest) {
                    rest = t;
                    continue;
                }
                if let Some((name, t)) = command(rest) {
                    if name.to_ascii_lowercase().contains("cite") {
                        ensure!(allow_missing, "{} を読み込めません", book.missing[0]);
                        book.cited_missing = true;
                        break;
                    }
                    rest = t;
                } else {
                    rest = &rest[rest.chars().next().unwrap().len_utf8()..];
                }
            }
            // A project-wide index can supply real records for old submitted
            // copies. Keep the missing filename and the actual database in
            // the map. Never substitute an unrelated database for \nocite{*}.
            if book.cited_missing
                && book.bib.is_empty()
                && !book.tex.contains(r"\nocite")
                && !book.related_database(project, path)?
                && project.resolve("index.bib").is_ok_and(|p| p.is_file())
            {
                let shared = book.file(project, "index.bib", true)?;
                book.bib = bibliography(shared.trim_start_matches('\u{feff}'));
                book.shared_bib = true;
            }
        }
        (book.bib, book.duplicate_keys) = unique_records(&book.bib);
        Ok(book)
    }

    // Only a chapter with an actual external page reference pays for
    // typesetting the parent. Unavailable measurements stay pending.
    pub(super) fn load_parent_pages(
        &mut self,
        project: &Project,
        verifying: Option<&Value>,
    ) -> Result<()> {
        let Some(entry) = self.parent.as_deref() else {
            return Ok(());
        };
        if self.tex.contains(r"\pageref") {
            // Verify the same projection that was exported. A second layout
            // after a timed-out first attempt might now succeed, changing the
            // tokens without any edit. Never take a page number from the map.
            let pending = verifying
                .map(super::normalize::pending_pages)
                .unwrap_or_default();
            if self.document(false).is_ok_and(|d| {
                d.pending.iter().any(|item| {
                    item.starts_with(super::normalize::PENDING_PAGE)
                        && !pending.contains(item.as_str())
                })
            }) {
                match project.parent_pages(entry) {
                    Ok(pages) => self.external.pages = pages,
                    Err(error) if verifying.is_some() => {
                        return Err(error.context("親原稿のページ番号を再確認できませんでした"))
                    }
                    Err(_) => {}
                }
            }
        }
        Ok(())
    }

    pub fn document(&self, flatten: bool) -> Result<super::normalize::Document> {
        let sheet;
        let source = if let Some(examples) = &self.examples {
            sheet = format!(
                "{}\n\\begin{{document}}\n{examples}\n\\end{{document}}\n",
                self.tex
            );
            &sheet
        } else {
            &self.tex
        };
        let mut doc = super::normalize::Document::with_bib(
            source,
            flatten,
            &self.bib,
            super::normalize::Resources {
                images: self.media.names.clone(),
                listings: self.listings.clone(),
                snippets: self.snippets.clone(),
                alternatives: self.alternatives.clone(),
            },
            self.external.clone(),
            &self.missing_inputs,
            self.cards.is_some(),
        )?;
        doc.notes.extend(self.styles.warnings.iter().cloned());
        if self.examples.is_some() {
            doc.notes.insert("本文を持たない定義ファイル。数式コマンドに仮引数を与えた用例を作成。書式設定やフックは元ファイルを参照".into());
        }
        if let Some(cards) = &self.cards {
            let expected = cards["parts"]
                .as_array()
                .context("カードの区間がありません")?
                .len()
                * 2;
            if doc
                .card_offsets
                .as_ref()
                .is_none_or(|v| v.len() != expected)
            {
                doc.notes
                    .insert("展開後にカードの区切りを確認できず、原稿内の位置情報を省略".into());
                doc.card_offsets = None;
            }
            ensure!(
                !doc.text.contains(super::normalize::CARD_BOUNDARY),
                "カードの区切りが未変換です"
            );
            let total = cards["cards"].as_array().map_or(0, Vec::len);
            let printed = cards["printed"].as_u64().unwrap_or(0);
            doc.notes.insert(format!("読順に沿って {total} 枚中 {printed} 枚を本文に使用。カードと執筆用メモは元の Markdown に保持"));
            for note in cards["notes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                doc.notes.insert(note.to_owned());
            }
        }
        for key in &self.duplicate_keys {
            doc.notes.insert(format!(
                "重複した文献キー {key} は先の定義を採用し、残りを移行先の文献ファイルのコメントに保存"
            ));
        }
        if let Some(entry) = &self.parent {
            doc.notes.insert(format!(
                "分割原稿の共通定義と参照番号を親原稿から取得: {entry}"
            ));
        }
        if !self.shared_parents.is_empty() {
            doc.notes
                .insert("複数の親原稿から一致する宣言だけを取得。親ごとの参照番号は未確定".into());
            if !self.alternatives.is_empty() {
                doc.notes.insert(
                    "言語などを切り替える両方の文を保持。second_version で表示を選択".into(),
                );
            }
        }
        if let Some(path) = &self.companion {
            doc.notes.insert(format!("同じ組の全断片の参照先が一致したカード原稿から共通定義と番号を取得: {path}。直接の読み込み関係はないため版を照合"));
        }
        if let Some(entry) = &self.definitions {
            doc.notes.insert(format!("分冊のラベルが全件同じ順序の原稿から共通定義を取得: {entry}。本文と番号は分冊から再構成。定義に変更がないか照合"));
        }
        for path in &self.missing {
            let note = if let Some(source) = self.relocated.get(path) {
                doc.notes.insert(format!("指定の文献ファイル {path} がないため同じ原稿の {source} で全引用キーを照合。版の違いを確認"));
                continue;
            } else if self.shared_bib {
                "文献ファイルがないためプロジェクトの index.bib と引用キーを照合。書誌の確認が必要"
            } else if self.cited_missing {
                "文献ファイルがないため引用キーの確認が必要"
            } else {
                "引用のない未配置の文献ファイル"
            };
            doc.notes.insert(format!("{note}: {path}"));
        }
        Ok(doc)
    }

    pub fn manifest(&self, entry: &str) -> Value {
        let mut m = json!({"relocated":self.relocated,"entry":entry,"inputs":self.files,"bibliography":!self.bib.is_empty()});
        if !self.waiting.paths.is_empty() {
            m["awaiting_inputs"] = json!(self.waiting.paths);
        }
        if self.amsrefs {
            m["amsrefs"] = json!(true);
        }
        if self.hooks {
            m["document_hooks"] = json!(true);
        }
        if self.examples.is_some() {
            m["definition_examples"] = json!(true);
        }
        if let Some(parent) = &self.parent {
            m["parent"] = json!(parent);
        }
        if !self.shared_parents.is_empty() {
            m["shared_parents"] = json!(self.shared_parents);
        }
        if let Some(companion) = &self.companion {
            m["card_context"] = json!(companion);
        }
        if let Some(definitions) = &self.definitions {
            m["definitions_from"] = json!(definitions);
        }
        if let Some(cards) = &self.cards {
            m["card_manuscript"] = cards.clone();
        }
        if !self.missing_inputs.is_empty() {
            m["missing_inputs"] = json!(self.missing_inputs);
        }
        if !self.styles.loaded.is_empty() {
            m["styles"] = json!(self.styles.loaded);
        }
        if !self.media.digests.is_empty() {
            m["media"] = json!(self.media.digests);
        }
        // Save and export repeat the sibling figure lookup when this
        // list is present. An empty result still records missing inputs.
        // Skipping that lookup made unchanged drafts fail verification.
        if self.media.siblings {
            m["media_outputs"] = json!(self.media.files.keys().collect::<Vec<_>>());
        }
        if !self.missing.is_empty() {
            m["missing_bibliographies"] = json!(self.missing)
        }
        m
    }

    fn file(&mut self, project: &Project, path: &str, bib: bool) -> Result<String> {
        self.reads += 1;
        ensure!(self.reads <= 512, "読み込みは512回までです");
        let text = if let Some(text) = self.buffers.get(path) {
            text.clone()
        } else if bib {
            ensure!(path.to_ascii_lowercase().ends_with(".bib"), "Expected .bib");
            String::from_utf8(project.read_bytes(path, false)?)?
        } else if !self.stack.is_empty()
            && matches!(
                path.to_ascii_lowercase().rsplit('.').next(),
                Some("inc" | "sty" | "cls" | "def")
            )
        {
            String::from_utf8(project.read_bytes(path, false)?)?
        } else {
            project.tex(path)?
        };
        self.bytes += text.len();
        ensure!(
            !text.contains('\0') && self.bytes <= 4 * 1024 * 1024,
            "TeX と文献は合計 4 MiB までです"
        );
        let hash = stamp(&text);
        if let Some(previous) = self.files.insert(path.into(), hash.clone()) {
            ensure!(previous == hash, "{path} が更新されました");
        }
        Ok(text)
    }

    // Generated papers sometimes embed the absolute path to a local
    // bibliography. A project copy can match a full, multi-component
    // ancestor of the current manuscript, never just the basename. The
    // old prefix is only string data. Do not stat it, even if it exists.
    fn moved_bibliography(&mut self, project: &Project, name: &str) -> Option<String> {
        let mut dir = self.stack.first()?.rsplit_once('/')?.0;
        let (_, leaf) = name.rsplit_once('/')?;
        if !project_component(leaf)
            || name.contains('\\')
            || leaf.contains(['{', '}', '#', '%'])
            || name.split('/').any(|p| matches!(p, "." | ".."))
        {
            return None;
        }
        let leaf = if leaf.to_ascii_lowercase().ends_with(".bib") {
            leaf.to_owned()
        } else {
            format!("{leaf}.bib")
        };
        let old_dir = name.rsplit_once('/')?.0;
        while let Some((up, _)) = dir.rsplit_once('/') {
            if old_dir.strip_suffix(dir).is_some_and(|s| s.ends_with('/')) {
                let file = format!("{dir}/{leaf}");
                if project.resolve(&file).is_ok_and(|p| p.is_file()) {
                    self.relocated.insert(format!("/{file}"), file.clone());
                    return Some(file);
                }
            }
            dir = up;
        }
        None
    }

    fn relative(&mut self, project: &Project, name: &str, ext: &str) -> Result<String> {
        let name = name.trim().trim_start_matches("./");
        // TeX files travel between hosts. Windows treats "/Users/..." as
        // drive-relative, and Unix treats "C:/..." as a relative path.
        // A foreign prefix is only a hint for a local bibliography match.
        let absolute = name.starts_with('/')
            || matches!(name.as_bytes(), [drive, b':', b'/', ..] if drive.is_ascii_alphabetic())
            || std::path::Path::new(name).is_absolute();
        let name = if absolute {
            if let Some(local) = std::path::Path::new(name)
                .strip_prefix(&project.root)
                .ok()
                .and_then(|p| p.to_str())
            {
                local
            } else if ext == ".bib" {
                return self
                    .moved_bibliography(project, name)
                    .context("プロジェクト外のファイルは参照できません");
            } else {
                anyhow::bail!("プロジェクト外のファイルは参照できません")
            }
        } else {
            name
        };
        let mut base = self.stack[0].rsplit_once('/').map_or("", |p| p.0);
        let mut relative = name;
        // A nested entry may refer to a sibling chapter. Remove leading
        // parent components lexically, never handing ".." to the OS.
        if !absolute {
            while let Some(t) = relative.strip_prefix("../") {
                ensure!(!base.is_empty(), "プロジェクト外のファイルは参照できません");
                base = base.rsplit_once('/').map_or("", |p| p.0);
                relative = t;
            }
        }
        ensure!(
            relative
                .split('/')
                .all(|p| project_component(p) && !p.eq_ignore_ascii_case("reference"))
                && !relative.contains(['\\', '{', '}', '#', '%']),
            "固定のファイル名が必要です"
        );
        if relative != name {
            let mut local = if base.is_empty() {
                relative.to_owned()
            } else {
                format!("{base}/{relative}")
            };
            if !local.to_ascii_lowercase().ends_with(ext) {
                local.push_str(ext);
            }
            self.waiting.absent(project, &local);
            return Ok(local);
        }
        let mut shared = name.to_owned();
        if !shared.to_ascii_lowercase().ends_with(ext) {
            shared.push_str(ext);
        }
        if absolute {
            self.waiting.absent(project, &shared);
            return Ok(shared);
        }
        let mut path = self.stack[0]
            .rsplit_once('/')
            .map_or(String::new(), |(dir, _)| format!("{dir}/"));
        path.push_str(&shared);
        // Preserve entry-relative precedence. Only a genuinely absent file
        // can use the opened project's root as its second search directory.
        // Both are ordinary project reads, recorded in the revision manifest.
        let missing = project.resolve(&path).is_err_and(|e| {
            e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        });
        if path != shared && missing {
            if project.resolve(&shared).is_ok() {
                self.relocated.insert(path, shared.clone());
                return Ok(shared);
            }
            // An entry moved with its enclosing topic directory. Match a
            // complete directory component, never a substring or a basename
            // alone. The destination still has to be a regular project file.
            if let Some((_, tail)) = shared.split_once('/') {
                if tail.contains('/') {
                    if let Some(moved) = moved_topic(base, &shared) {
                        if project.resolve(&moved).is_ok() {
                            self.relocated.insert(path, moved.clone());
                            return Ok(moved);
                        }
                    }
                    // A different project may cite that same topic. Only
                    // accept a unique full suffix in a regular top-level
                    // directory of the opened project, never a symlink.
                    let parents = project.entries("", false)?;
                    let mut matches = parents
                        .iter()
                        .filter(|(_, dir)| *dir)
                        .map(|(dir, _)| format!("{dir}/{tail}"))
                        .filter(|name| project.resolve(name).is_ok_and(|p| p.is_file()));
                    if let Some(moved) = matches.next().filter(|_| matches.next().is_none()) {
                        self.relocated.insert(path, moved.clone());
                        return Ok(moved);
                    }
                }
            }
        }
        // A moved project may still use its former parent as a prefix.
        // Only try a sibling when the folder name agrees and the original
        // path does not exist. Both paths still go through Project::resolve.
        if let Some((dir, file)) = name.rsplit_once('/') {
            let entry = &self.stack[0];
            let (base, folder) = entry.rsplit_once('/').map_or_else(
                || {
                    (
                        "",
                        project
                            .root
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or(""),
                    )
                },
                |(base, _)| (base, fuzukue_v3::leaf(base)),
            );
            if fuzukue_v3::leaf(dir) == folder && !file.is_empty() && missing {
                let leaf = fuzukue_v3::leaf(&path);
                let sibling = if base.is_empty() {
                    leaf.into()
                } else {
                    format!("{base}/{leaf}")
                };
                match project.resolve(&sibling) {
                    Ok(p) if p.is_file() => {
                        self.relocated.insert(path, sibling.clone());
                        return Ok(sibling);
                    }
                    Ok(_) => anyhow::bail!("入力先がファイルではありません"),
                    Err(e)
                        if e.downcast_ref::<std::io::Error>()
                            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                    {
                        self.waiting.insert(&sibling);
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        if missing {
            self.waiting.insert(&path);
            if path != shared {
                self.waiting.absent(project, &shared);
                if let Some(moved) = moved_topic(base, &shared) {
                    self.waiting.absent(project, &moved);
                }
            }
        }
        Ok(path)
    }

    fn read_external(
        &mut self,
        project: &Project,
        prefix: &str,
        path: &str,
        referring: &str,
    ) -> Result<()> {
        if self.external_reads >= 32 {
            return Ok(());
        }
        self.external_reads += 1;
        self.external.add(prefix, "");
        // xr often names the auxiliary output in a build directory.
        // Only look for the corresponding visible .tex source. Normal
        // project component checks and revision tracking still apply.
        let path = path.trim().trim_end_matches(".aux");
        let source = xr::source(path);
        // "output" can also be a real source folder. Prefer that literal
        // TeX file over the usual auxiliary-file convention when it exists.
        let source = if source != path && xr::explicit(project, &self.stack[0], path) {
            path.to_owned()
        } else {
            source
        };
        let Ok(file) = self.relative(project, &source, ".tex") else {
            return Ok(());
        };
        let file = match project.resolve(&file) {
            Ok(p) if p.is_file() => file,
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                let Some(found) =
                    xr::submitted(project, &self.stack[0], &source, prefix, referring)
                else {
                    return Ok(());
                };
                self.relocated.insert(file, found.clone());
                found
            }
            _ => return Ok(()),
        };
        if self.stack.contains(&file) {
            return Ok(());
        }
        self.external_labels(project, prefix, &file)?;
        Ok(())
    }
    /// Read only static source listings below the open project. Keep
    /// their revisions in the same validation pass as the TeX inputs.
    /// Ordinary chat reads and the project file filter remain unchanged.
    fn read_listing(&mut self, project: &Project, name: &str) -> Result<()> {
        if self.listings.contains_key(name)
            || name.len() > 1024
            || self.reads >= 512
            || self.listings.len() >= 256
            || self.listing_bytes >= 4 * 1024 * 1024
        {
            return Ok(());
        }
        let Some((_, ext)) = name.rsplit_once('.') else {
            return Ok(());
        };
        if !listing_extension(&ext.to_ascii_lowercase()) {
            return Ok(());
        }
        let path = if name.split('/').any(|p| p.eq_ignore_ascii_case("reference")) {
            let name = name.trim_start_matches("./");
            if !name.split('/').all(project_component) {
                return Ok(());
            }
            let local = self
                .stack
                .first()
                .and_then(|p| p.rsplit_once('/'))
                .map(|(dir, _)| format!("{dir}/{name}"));
            // "reference/code.m" relative to a paper may be an ordinary
            // attachment. The project's separate reference library remains
            // outside the search, even after copying or moving a pair.
            let shared = !name
                .split('/')
                .next()
                .unwrap()
                .eq_ignore_ascii_case("reference");
            let choices = [local.as_deref(), shared.then_some(name)];
            let Some(path) = choices
                .into_iter()
                .flatten()
                .find(|path| project.attachment(path).is_ok())
            else {
                for path in choices.into_iter().flatten() {
                    self.waiting.absent(project, path);
                }
                return Ok(());
            };
            path.to_owned()
        } else if let Ok(path) = self.relative(project, name, "") {
            path
        } else {
            return Ok(());
        };
        if !project.attachment(&path).is_ok_and(|p| p.is_file()) {
            return Ok(());
        }
        self.reads += 1;
        let Ok(bytes) = project.read_attachment(&path, false) else {
            return Ok(());
        };
        if bytes.len() > 1024 * 1024 || self.listing_bytes + bytes.len() > 4 * 1024 * 1024 {
            return Ok(());
        }
        let Ok(text) = String::from_utf8(bytes) else {
            return Ok(());
        };
        if text.contains(['\0', '\u{e000}', '\u{e001}']) {
            return Ok(());
        }
        let hash = stamp(&text);
        if let Some(previous) = self.files.insert(path.clone(), hash.clone()) {
            ensure!(previous == hash, "{path} が更新されました");
        }
        self.listing_bytes += text.len();
        self.listings.insert(name.to_owned(), text);
        Ok(())
    }

    // A literal path in a command body is meaningful only after the
    // command is called. Discover reachable inputs from the normalizer,
    // then read each through exactly the same project and revision checks
    // as a top-level \input. Don't follow unused definitions or branches.
    fn load_snippets(&mut self, project: &Project, entry: &str) -> Result<()> {
        self.stack.push(entry.to_owned());
        let mut visited = std::collections::BTreeSet::new();
        let mut listings = std::collections::BTreeSet::new();
        for _ in 0..8 {
            let doc = self.document(false)?;
            for name in doc.requested_listings {
                if listings.insert(name.clone()) {
                    self.read_listing(project, &name)?;
                }
            }
            let mut added = false;
            for name in doc.requested_inputs {
                if !visited.insert(name.clone()) {
                    continue;
                }
                ensure!(visited.len() <= 512, "入力ファイルの不足が多すぎます");
                let path = self.relative(project, &name, input_extension(&name))?;
                if project.resolve(&path).is_err_and(|e| {
                    e.downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                }) {
                    continue;
                }
                let text = self.file(project, &path, false)?;
                ensure!(
                    !text.contains(['\u{e000}', '\u{e001}', '\u{e002}']),
                    "Reserved TeX import character"
                );
                self.snippets.insert(name, text);
                added = true;
            }
            if !added {
                break;
            }
        }
        self.stack.pop();
        Ok(())
    }

    fn copy_part(&mut self, path: &str, origin: &Origin, start: &str, remaining: usize) {
        let text = &start[..start.len() - remaining];
        self.tex.push_str(text);
        if !path.to_ascii_lowercase().ends_with(".tex") {
            return;
        }
        let begin = origin.end - start.len();
        let end = origin.end - remaining;
        // The literal preamble contains the editable title, credits and
        // hook text. Never map the second copy inserted after \maketitle.
        for (span, offset) in [
            (0..origin.original, 0),
            (origin.body.clone(), origin.original),
        ] {
            let from = begin.max(span.start);
            let to = end.min(span.end);
            if from < to {
                self.leaves.push(Leaf {
                    path: path.to_owned(),
                    start: offset + (from - span.start),
                    end: offset + (to - span.start),
                });
            }
        }
    }

    fn include(
        &mut self,
        project: &Project,
        path: &str,
        subfile: bool,
        external_from: &[String],
    ) -> Result<()> {
        ensure!(
            self.stack.len() < 32 && !self.stack.iter().chain(external_from).any(|p| p == path),
            "TeX の循環参照または深すぎる読み込み: {path}"
        );
        let source = self
            .file(project, path, false)
            .with_context(|| format!("{path} を読み込めません"))?;
        if self.stack.is_empty() {
            self.engine = super::engine::Tests::read(&source);
        }
        if !external_from.is_empty()
            && path
                .rsplit('.')
                .next()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("tex"))
        {
            // Retain physical lines before document hooks and input expansion.
            self.external.collect_hints(path, &source);
        }
        self.stack.push(path.into());
        let before = self.tex.len();
        let hooked = (!subfile)
            .then(|| super::normalize::document_hooks(&source))
            .flatten();
        self.hooks |= hooked.is_some();
        let mut rest = hooked.as_ref().map_or(source.as_str(), |h| h.text.as_str());
        let mut origin = Origin {
            end: rest.len(),
            body: hooked.as_ref().map_or(0..rest.len(), |h| h.body.clone()),
            original: hooked.as_ref().map_or(0, |h| h.original),
        };
        if subfile {
            if let Some((_, body)) = rest.split_once(r"\begin{document}") {
                rest = body
                    .split_once(r"\end{document}")
                    .context("subfile の終端がありません")?
                    .0;
                origin.end -= body.len() - rest.len();
            }
        }
        let mut depth = 0usize;
        let mut start = rest;
        let mut arms = Vec::<(usize, &str)>::new();
        while !rest.is_empty() {
            if let Some(&(end, after)) = arms.last() {
                if rest.len() == end {
                    self.copy_part(path, &origin, start, rest.len());
                    rest = after;
                    start = rest;
                    arms.pop();
                    continue;
                }
            }
            if depth == 0 && rest.starts_with(r"\if") && arms.len() < 64 {
                if let Some((live, end, after)) = self.engine.select(rest) {
                    self.copy_part(path, &origin, start, rest.len());
                    if live.len() > end {
                        arms.push((end, after));
                        rest = live;
                    } else {
                        rest = after;
                    }
                    start = rest;
                    continue;
                }
            }
            if depth == 0 && external_from.is_empty() && rest.starts_with(r"\begin") {
                if let Some(after) = self.embedded_database(rest) {
                    // Only the enclosing TeX file is a real input. Split the source
                    // intervals so later edits can never replace the database.
                    self.copy_part(path, &origin, start, rest.len());
                    self.tex.push('\n');
                    rest = after;
                    start = rest;
                    continue;
                }
            }
            if let Some(tail) = opaque(rest) {
                rest = tail;
                continue;
            }
            if let Some((cmd, tail)) = command(rest) {
                if depth == 0 {
                    if let Some(after) = self.engine.operand(cmd, tail) {
                        rest = after;
                        continue;
                    }
                }
                if depth == 0 && !external_from.is_empty() {
                    // Only the other manuscript's numbering matters. Never
                    // chase another xr edge or merge its BibTeX catalogue.
                    if matches!(cmd, "externaldocument" | "bibliography" | "addbibresource") {
                        rest = tail;
                        continue;
                    }
                    if cmd == "includeonly" {
                        anyhow::bail!("外部原稿の一部だけが指定されています");
                    }
                }
                if depth == 0 {
                    self.paths.observe(rest, cmd);
                }
                if depth == 0 && cmd == "begin" {
                    if let Some((records, after)) = amsrefs::list(rest) {
                        ensure!(
                            self.bib.len() + records.len() <= 4 * 1024 * 1024,
                            "文献一覧が長すぎます"
                        );
                        self.amsrefs = true;
                        self.bib.push_str(&records);
                        self.copy_part(path, &origin, start, rest.len());
                        self.tex.push_str("\n\\nocite{*}\n");
                        rest = after;
                        start = after;
                        continue;
                    }
                }
                if let Some((after, replacement)) = (depth == 0)
                    .then(|| self.style_command(project, rest, cmd, tail))
                    .transpose()?
                    .flatten()
                {
                    if let Some(expanded) = replacement {
                        self.copy_part(path, &origin, start, rest.len());
                        self.tex.push_str(&expanded);
                        start = after;
                    }
                    rest = after;
                    continue;
                }
                if cmd == "lstinputlisting" {
                    let args = super::syntax::option(tail).map_or(tail, |(_, s)| s);
                    if let Some((_, after)) = group(args) {
                        // Resolve after conditionals and command arguments.
                        rest = after;
                        continue;
                    }
                }
                if depth == 0 && cmd == "externaldocument" {
                    let tail = tail.trim_start_matches('*');
                    let (prefix, t) = super::syntax::option(tail).unwrap_or(("", tail));
                    if let Some((name, after)) = group(t) {
                        self.read_external(project, prefix, name, after)?;
                        rest = after;
                        continue;
                    }
                }
                let alternate = (depth == 0 && cmd == "IfFileExists")
                    .then(|| alternatives(tail))
                    .flatten();
                let expanded = if depth == 0 && matches!(cmd, "input" | "include" | "subfile") {
                    group(tail).and_then(|(name, _)| self.paths.expand(name))
                } else {
                    None
                };
                if depth == 0
                    && (alternate.is_some()
                        || matches!(
                            cmd,
                            "input" | "include" | "subfile" | "bibliography" | "addbibresource"
                        ))
                    && !(cmd == "input"
                        && expanded.is_none()
                        && group(tail).is_some_and(|(name, _)| name.contains('\\')))
                {
                    let (site, after) = if let Some((primary, fallback, after)) = alternate {
                        let first =
                            self.relative(project, primary.name, input_extension(primary.name))?;
                        let active = match project.resolve(&first) {
                            Ok(_) => primary,
                            Err(e)
                                if e.downcast_ref::<std::io::Error>()
                                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                            {
                                fallback
                            }
                            Err(e) => return Err(e),
                        };
                        (active, after)
                    } else {
                        let tail = if cmd == "addbibresource" {
                            super::syntax::option(tail).map_or(tail, |(_, after)| after)
                        } else {
                            tail
                        };
                        let (name, after) = group(tail).with_context(|| {
                            format!("{path}: \\{cmd} のファイル名を確認してください")
                        })?;
                        (
                            Inclusion {
                                name,
                                command: &rest[..rest.len() - after.len()],
                            },
                            after,
                        )
                    };
                    let name = expanded.as_deref().unwrap_or(site.name);
                    if matches!(cmd, "bibliography" | "addbibresource") {
                        for name in name.split(',').filter(|name| !name.trim().is_empty()) {
                            let Some(file) = self.database_path(project, name)? else {
                                continue;
                            };
                            if !self.files.contains_key(&file) {
                                let bib = match self.file(project, &file, true) {
                                    Ok(text) => text,
                                    Err(e)
                                        if e.downcast_ref::<std::io::Error>().is_some_and(
                                            |e| e.kind() == std::io::ErrorKind::NotFound,
                                        ) =>
                                    {
                                        self.missing.push(file);
                                        continue;
                                    }
                                    Err(e) => {
                                        return Err(e)
                                            .with_context(|| format!("{file} を読み込めません"))
                                    }
                                };
                                self.bib
                                    .push_str(&bibliography(bib.trim_start_matches('\u{feff}')));
                                self.bib.push('\n');
                            }
                        }
                    } else {
                        self.copy_part(path, &origin, start, rest.len());
                        if !name.trim().is_empty() || cmd != "include" {
                            let file = self.relative(project, name, input_extension(name))?;
                            if self.allow_missing
                                && project.resolve(&file).is_err_and(|e| {
                                    e.downcast_ref::<std::io::Error>()
                                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                                })
                            {
                                ensure!(
                                    self.missing_inputs.len() < 512,
                                    "入力ファイルの不足が多すぎます"
                                );
                                self.missing_inputs.push(name.trim().to_owned());
                                if self.tex.contains(r"\begin{document}") {
                                    self.tex.push_str(&format!(
                                        "\n\n【要確認 {}】\n\n",
                                        self.missing_inputs.len()
                                    ));
                                } else {
                                    self.tex.push('\n');
                                }
                            } else {
                                let first = self.leaves.len();
                                self.include(project, &file, cmd == "subfile", external_from)?;
                                // Both spellings above are slices of rest. Generated
                                // hooks outside the verbatim part have no source site.
                                let offset = site.command.as_ptr().addr() - rest.as_ptr().addr();
                                let start = origin.end - rest.len() + offset;
                                let end = start + site.command.len();
                                if self.leaves.len() > first
                                    && start >= origin.body.start
                                    && end <= origin.body.end
                                    && path.to_ascii_lowercase().ends_with(".tex")
                                    && file.to_ascii_lowercase().ends_with(".tex")
                                {
                                    self.inclusions.push((
                                        Leaf {
                                            path: path.to_owned(),
                                            start: origin.original + (start - origin.body.start),
                                            end: origin.original + (end - origin.body.start),
                                        },
                                        first..self.leaves.len(),
                                    ));
                                }
                            }
                        }
                        start = after;
                    }
                    rest = after;
                } else {
                    if depth == 0
                        && cmd == "end"
                        && group(tail).is_some_and(|(n, _)| n == "document")
                    {
                        break;
                    }
                    rest = tail;
                }
            } else {
                let ch = rest.chars().next().unwrap();
                match ch {
                    '{' => depth += 1,
                    '}' => depth = depth.saturating_sub(1),
                    _ => (),
                }
                rest = &rest[ch.len_utf8()..];
            }
        }
        self.copy_part(path, &origin, start, 0);
        self.parts
            .entry(path.to_owned())
            .or_default()
            .push(before..self.tex.len());
        self.stack.pop();
        Ok(())
    }
}
