//! Re-import a candidate from an isolated copy of just the inputs read by
//! the current converter. A computed patch is never an authority to write
//! anything. It must reproduce the merged manuscript first.
use super::super::{book::Leaf, normalize};
use super::{
    files::{self, Batch, Files},
    patch, *,
};
use fuzukue_v3::{layout::Host, leaf};
use std::{collections::BTreeMap, ffi::OsStr, path::Path};
use tempfile::TempDir;

pub(super) struct Import {
    pub source: String,
    pub map: Value,
    pub generated: Files,
}

// A redirected Windows TEMP can allow file I/O but reject canonicalization.
// Validate the empty copy before putting any manuscript bytes there. Keep
// the original folder name for manuscripts moved between machines.
fn verification_copy(
    name: &OsStr,
    scratch: &Path,
    fallback: Option<&Path>,
) -> std::io::Result<(TempDir, PathBuf)> {
    let create = |base: &Path| {
        let temp = tempfile::Builder::new()
            .prefix("fuzukue-tex-")
            .tempdir_in(base)?;
        let root = temp.path().join(name);
        fs::create_dir(&root)?;
        Ok((temp, root.canonicalize()?))
    };
    match create(scratch) {
        Err(error) => match fallback.filter(|p| p.is_absolute() && *p != scratch) {
            Some(dir) => create(dir),
            None => Err(error),
        },
        ok => ok,
    }
}

// Importing the same TeX on another day must not edit a published
// date. The original guide may have used the PDF's date. Older maps
// only contain the expanded title field and the generated token.
fn previous_day(previous: &Value) -> Option<chrono::NaiveDate> {
    if let Some(day) = previous["sync"]["day"].as_str() {
        return day.parse().ok();
    }
    if !previous["project"]["tokens"]
        .as_array()?
        .iter()
        .any(|s| s == r"\today()")
    {
        return None;
    }
    let date = previous["draft"]["source"]
        .as_str()?
        .lines()
        .find_map(|line| line.strip_prefix(r"\date: "))?
        .trim()
        .trim_end_matches('.');
    ["%Y年%m月%d日", "%B %d, %Y"]
        .iter()
        .find_map(|format| chrono::NaiveDate::parse_from_str(date, format).ok())
}

impl Import {
    pub fn open(
        project: &Project,
        entry: &str,
        figures: &[String],
        previous: &Value,
    ) -> Result<Self> {
        let options = TexExport {
            images: true,
            allow_missing: true,
            day: previous_day(previous),
            reusable_figures: figures,
            ..Default::default()
        };
        let draft = project.document_export_config(entry, String::new(), options)?;
        // A new pair and an upgrade of the converter on unchanged inputs
        // can use the same reference as /tex. Keep preview, normal edits,
        // round trips and current no-op syncs off the PDF measurement path.
        let current = &draft.2;
        let same_inputs = if current["project"]["inputs"].is_object() {
            ["inputs", "media", "entry"]
                .iter()
                .all(|&k| previous["project"][k] == current["project"][k])
        } else {
            previous["origin"] == current["origin"]
        };
        // A first import may be incomplete. On unchanged inputs, a transient
        // parent layout failure must not replace previously measured folios
        // with question marks during an unattended refresh.
        if same_inputs
            && previous["project"]["notes"]
                .as_array()
                .is_some_and(|notes| notes.iter().any(|note| note == normalize::FIXED_PAGES))
        {
            ensure!(
                normalize::pending_pages(&current["project"])
                    .is_subset(&normalize::pending_pages(&previous["project"])),
                "親原稿のページ番号を取得できませんでした。前回の番号を保持しています。もう一度同期してください"
            );
        }
        let upgraded = same_inputs
            && (previous["draft"]["revision"] != current["draft"]["revision"]
                || previous["origin"]["revision"] != current["origin"]["revision"]);
        let (folder, source, map) = if previous.is_null() || upgraded {
            project.automatic_reference(entry, draft, options)
        } else if same_inputs {
            project.renew_reference(entry, draft, options, previous)
        } else {
            draft
        };
        let (text, mut generated) = project.verify_export(&folder, &source, &map, true)?;
        for (name, text) in text {
            generated.insert(name, text.into_bytes());
        }
        Ok(Self {
            source,
            map,
            generated,
        })
    }

    pub fn inputs(&self) -> Result<BTreeMap<String, String>> {
        let mut inputs = BTreeMap::new();
        if let Some(project) = self.map.get("project") {
            for group in ["inputs", "media"] {
                if let Some(files) = project.get(group) {
                    inputs.extend(serde_json::from_value::<BTreeMap<String, String>>(
                        files.clone(),
                    )?);
                }
            }
        } else {
            let origin = &self.map["origin"];
            inputs.insert(
                origin["path"]
                    .as_str()
                    .context("原本がありません")?
                    .to_owned(),
                origin["revision"]
                    .as_str()
                    .context("原本の版がありません")?
                    .to_owned(),
            );
        }
        Ok(inputs)
    }

    pub fn capture(&self, project: &Project, entry: &str, batch: &mut Batch) -> Result<()> {
        let mut total = 0usize;
        for (path, hash) in self.inputs()? {
            let bytes = files::input(project, &path)?;
            ensure!(
                stamp(&bytes) == hash,
                "入力が更新されたか UTF-8 以外の原本です: {path}"
            );
            total += bytes.len();
            ensure!(total <= 192 << 20, "同期用の入力が大きすぎます");
            batch.pins.insert(path.clone(), Some(hash));
            batch.old.insert(path, bytes);
        }
        ensure!(batch.old.contains_key(entry), "親原稿を特定できません");
        Ok(())
    }

    fn render_pair(&self, target: &str) -> Result<[String; 2]> {
        let entry = leaf(
            self.map["draft"]["path"]
                .as_str()
                .context("原稿名がありません")?,
        );
        let mut files = BTreeMap::new();
        for (file, data) in &self.generated {
            if file.ends_with(".bib") {
                files.insert(file, std::str::from_utf8(data)?);
            }
        }
        let mut host = Host::launch("FUZUKUE_YUMARK_CANVAS", &["--latex-source"])?.for_batch();
        let result =
            host.request(json!({"entry":entry,"files":files,"sources":[&self.source,target]}))?;
        if let Some(error) = result["error"].as_str() {
            bail!("{error}");
        }
        Ok(serde_json::from_value(result["sources"].clone())?)
    }

    pub fn project(
        &self,
        project: &Project,
        entry: &str,
        batch: &Batch,
        target: &str,
    ) -> Result<(Import, Files)> {
        let leaves: Vec<Leaf> = serde_json::from_value(self.map["sync"]["leaves"].clone())?;
        let mut texts = BTreeMap::new();
        // Literal declarations may live in a captured style. Never include
        // package implementation text in prose or formula alignment.
        let styles = patch::definitions::styles(&self.map);
        for path in leaves.iter().map(|part| part.path.as_str()).chain(styles) {
            if !texts.contains_key(path) {
                let bytes = batch.old.get(path).context("読み込まれていない入力です")?;
                texts.insert(path.to_owned(), std::str::from_utf8(bytes)?.to_owned());
            }
        }
        let check = |before: &str, after: &str, tex| -> Result<(Import, Files)> {
            let edits = patch::transfer(before, after, &texts, &leaves, tex, &self.map)?;
            ensure!(!edits.is_empty(), "対応する TeX の変更がありません");
            let mut changed = BTreeMap::new();
            for edit in edits.into_iter().rev() {
                let new = changed
                    .entry(edit.path.clone())
                    .or_insert_with(|| texts[&edit.path].clone());
                new.replace_range(edit.start..edit.end, &edit.text);
            }
            let files: Files = changed
                .into_iter()
                .map(|(k, v)| (k, v.into_bytes()))
                .collect();
            self.roundtrip(project, entry, batch, files, target, tex)
        };
        // Small literal edits preserve arbitrary commands in the surrounding
        // text. A structural edit can require the AMS printer for both sides.
        match check(&self.source, target, false) {
            Ok(ok) => Ok(ok),
            Err(first) if patch::beamer::changed(&self.source, target) => {
                // Never project a change of the frame printer as body edits.
                Err(first.context("Beamer の数式書体を元の宣言に対応付けられません。元の TeX のクラスとフォントテーマを確認してください"))
            }
            Err(first) if patch::definitions::changed(&self.source, target, &self.map) => {
                Err(first
                    .context("マクロ定義を TeX に書き戻せないため、原本と呼び出しを保持しました"))
            }
            Err(first) if patch::columns::changed(&self.source, target) => {
                // The fallback printer may flatten a measured slide table
                // into text. Equality there does not verify its column widths.
                Err(first.context("表の列幅を元の TeX に対応付けられません。変更を保存したまま、元の列指定を確認してください"))
            }
            Err(first) => {
                let [before, after] = self
                    .render_pair(target)
                    .with_context(|| format!("TeX の差分に変換できません: {first}"))?;
                if before == after {
                    // A local spelling change already has the same structured
                    // TeX. Do not churn the coauthor's file or its line endings.
                    return Ok((
                        Import {
                            source: self.source.clone(),
                            map: self.map.clone(),
                            generated: self.generated.clone(),
                        },
                        Files::new(),
                    ));
                }
                // A Japanese word can change the *exporter's* choice of
                // engine, fonts and packages. Never push those incidental
                // changes into the author's preamble. The full document,
                // including the class and declarations, is still verified
                // by roundtrip before any edit can be committed.
                let after = match (
                    before.split_once(r"\begin{document}"),
                    after.split_once(r"\begin{document}"),
                ) {
                    (Some((a, _)), Some((b, body)))
                        if a.lines().next() != b.lines().next()
                            && a.starts_with("% !TeX program = ")
                            && b.starts_with("% !TeX program = ") =>
                    {
                        format!(r"{a}\begin{{document}}{body}")
                    }
                    _ => after,
                };
                check(&before, &after, true).with_context(|| {
                    if let Some(line) = detached_list_line(&self.source, target) {
                        return format!(
                            "Yumark の {line} 行目はリストの続きではなく別の段落になります。同じ項目を折り返す場合は、この行を項目の先頭より 1 段深く字下げしてください"
                        );
                    }
                    format!("原本を保ったまま変更できません: {first}")
                })
            }
        }
    }

    fn roundtrip(
        &self,
        project: &Project,
        entry: &str,
        batch: &Batch,
        changes: Files,
        target: &str,
        structural: bool,
    ) -> Result<(Import, Files)> {
        #[cfg(windows)]
        let fallback = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        #[cfg(not(windows))]
        let fallback: Option<PathBuf> = None;
        let (_temp, root) = verification_copy(
            project.root.file_name().context("作業フォルダが不正です")?,
            &std::env::temp_dir(),
            fallback.as_deref(),
        )
        .context("TeX の再変換を確認する一時フォルダを開けません")?;
        let mut inputs = self.inputs()?;
        for (path, revision) in &mut inputs {
            let bytes = changes.get(path).unwrap_or(&batch.old[path]);
            *revision = stamp(bytes);
            let dest = root.join(path);
            fs::create_dir_all(dest.parent().context("入力先が不正です")?)?;
            fs::write(dest, bytes)?;
        }
        // Reserve the same adjacent image names in both copies, including
        // numbers already in use by the author.
        let directory = entry.rsplit_once('/').map_or("", |p| p.0);
        let mut reuse = Vec::new();
        if self.map["project"]["media_outputs"].is_array() {
            let prefix = super::super::media::prefix(entry);
            for file in fs::read_dir(project.resolve(directory)?)? {
                let name = file?.file_name();
                let Some(name) = name.to_str() else { continue };
                if !name.starts_with(&format!("{prefix}figure-")) || !project_component(name) {
                    continue;
                }
                let dest = root.join(directory).join(name);
                if dest.exists() {
                    continue;
                }
                if let Some(bytes) = self.generated.get(name) {
                    fs::write(&dest, bytes)?;
                    reuse.push(name.to_owned());
                } else {
                    fs::File::create_new(dest)?;
                }
            }
        }
        let copy = Project {
            label: String::new(),
            private: root.join(".state"),
            root,
            library: None,
        };
        let fresh = Self::open(&copy, entry, &reuse, &self.map)?;
        ensure!(
            fresh.inputs()? == inputs,
            "依存ファイルの構成が変わる変更は自動反映できません"
        );
        if !equivalent(&fresh.source, target) {
            // Spacing within a formula, alternative ways to spell a dash,
            // etc. can normalize to different source with the same tree.
            // Compare the two complete, structured printouts in that case.
            let same = if structural {
                let [before, after] = fresh.render_pair(target)?;
                same_printout(&before, &after)
            } else {
                false
            };
            if !same {
                let n = fresh
                    .source
                    .lines()
                    .zip(target.lines())
                    .take_while(|(a, b)| a == b)
                    .count()
                    + 1;
                // Advise on a shared input only after a successful re-import.
                // Never hide an I/O, dependency or typesetting error.
                let mut seen = std::collections::BTreeSet::new();
                let leaves: Vec<Leaf> = serde_json::from_value(self.map["sync"]["leaves"].clone())?;
                for Leaf { path, start, end } in leaves {
                    if changes.contains_key(&path) && !seen.insert((path.clone(), start, end)) {
                        bail!("Yumark の {n} 行付近が再変換結果と一致しません。「{path}」には複数回読み込む箇所があります。元の TeX で編集するか、Yumark の再掲箇所も同じ内容にそろえてください");
                    }
                }
                bail!("書き戻した TeX を再変換しても同じ Yumark になりません（{n} 行付近）");
            }
        }
        Ok((fresh, changes))
    }
}

// A continuation line needs a deeper margin than its list marker. Only
// suggest indentation for a single recognizable wrap. Do not silently
// flatten a separate paragraph or change the author's manuscript.
fn detached_list_line(source: &str, target: &str) -> Option<usize> {
    let mut original = source.lines();
    let mut edited = target.lines().enumerate();
    while let (Some(old), Some((i, line))) = (original.next(), edited.next()) {
        if old == line {
            continue;
        }
        let body = line.trim_start_matches([' ', '\t']);
        let marker = body.split_ascii_whitespace().next()?;
        if marker != "-"
            && !marker
                .strip_suffix('.')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        let (_, next) = edited.next()?;
        let rest = next.trim_start_matches([' ', '\t']);
        return (!rest.is_empty()
            && next.len() - rest.len() <= line.len() - body.len()
            && old.strip_prefix(line)?.strip_prefix(' ')? == rest
            && original.eq(edited.map(|(_, s)| s)))
        .then_some(i + 2);
    }
    None
}

// Compare printed output, accounting for the AMS importer's display line.
// The actual TeX still has separate author declarations. Only adjacent,
// unadorned names before \maketitle can be joined for comparison.
fn same_printout(imported: &str, edited: &str) -> bool {
    if imported == edited {
        return true;
    }
    if ["verbatim", "lstlisting", "minted"]
        .iter()
        .any(|name| edited.contains(&format!("\\begin{{{name}}}")))
    {
        return false;
    }
    let mut original = imported.lines().map(str::trim_end);
    let mut target = edited.lines().map(str::trim_end).peekable();
    let mut ams = false;
    while let Some(line) = target.next() {
        if line.starts_with(r"\documentclass") {
            ams = line.ends_with("{amsart}") || line.ends_with("{amsbook}");
        } else if line == r"\maketitle" {
            ams = false;
        }
        let Some(old) = original.next() else {
            return false;
        };
        if line == old {
            continue;
        }
        if !ams || !old.starts_with(r"\author{") {
            return false;
        }
        fn plain(line: &str) -> Option<&str> {
            let name = line.strip_prefix(r"\author{")?.strip_suffix('}')?;
            (!name.is_empty() && !name.contains(['\\', '{', '}', '%', '$'])).then_some(name)
        }
        let Some(first) = plain(line) else {
            return false;
        };
        let mut authors = vec![first.to_owned()];
        while let Some(author) = target.peek().and_then(|s| plain(s)) {
            authors.push(author.to_owned());
            target.next();
        }
        if authors.len() < 2
            || super::super::normalize::author_line(&authors).as_deref() != plain(old)
        {
            return false;
        }
    }
    original.next().is_none()
}

// Whitespace around paragraph boundaries and editor comments can differ.
// Keep line boundaries, quoted strings and the contents of math intact.
pub(super) fn equivalent(a: &str, b: &str) -> bool {
    fn normal(s: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut blank = false;
        for line in s.lines().map(str::trim_end) {
            if line.trim_start().starts_with("//") {
                continue;
            }
            if line.is_empty() {
                blank = true;
                continue;
            }
            if blank && !out.is_empty() {
                out.push("");
            }
            blank = false;
            out.push(line);
        }
        out
    }
    a == b || normal(a) == normal(b)
}

#[test]
fn verification_uses_a_private_copy_even_when_temp_is_unavailable() -> std::io::Result<()> {
    let home = tempfile::tempdir()?;
    let base = home.path().canonicalize()?;
    let scratch = base.join("temp");
    let local = base.join("local");
    fs::create_dir(&local)?;
    fs::write(&scratch, "not a directory")?;
    let name = OsStr::new("分割 原稿");
    assert!(verification_copy(name, &scratch, None).is_err());
    assert!(verification_copy(name, &scratch, Some(Path::new("."))).is_err());
    let (guard, root) = verification_copy(name, &scratch, Some(&local))?;
    assert!(root.starts_with(&local));
    assert_eq!(root.file_name(), Some(name));
    assert_eq!(root, root.canonicalize()?);
    fs::write(root.join("proof.tex"), "edited")?;
    drop(guard);
    assert!(local.read_dir()?.next().is_none());
    assert_eq!(fs::read_to_string(&scratch)?, "not a directory");
    fs::remove_file(&scratch)?;
    fs::create_dir(&scratch)?;
    let (_guard, root) = verification_copy(name, &scratch, Some(&local))?;
    assert!(root.starts_with(&scratch));
    Ok(())
}
