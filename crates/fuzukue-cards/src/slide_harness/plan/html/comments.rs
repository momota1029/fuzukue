//! Read historical sidecars only for an explicitly private review snapshot.
//! The browser's DOM signature is distinct from the version of the source frame.
use super::{preview::escape, *};
use std::fmt::Write;

#[derive(Deserialize)]
pub(super) struct Note {
    slide: String,
    #[serde(default)]
    target: String,
    version: String,
    state: String,
    created: Option<String>,
    text: String,
    #[serde(default)]
    quote: String,
    point: Option<[f64; 2]>,
}

pub(super) fn load(workspace: &Path, dir: &Path) -> Result<BTreeMap<String, Vec<Note>>> {
    let mut notes: BTreeMap<String, Vec<Note>> = BTreeMap::new();
    let name = Path::new("reviews/html-comments");
    let root = workspace_paths::resolve(workspace, dir, name)?;
    ensure!(
        dir.join(name) == root,
        "use the original HTML comments directory"
    );
    if !root.try_exists()? {
        return Ok(notes);
    }
    let mut total = 0;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        ensure!(
            entry.file_type()?.is_file(),
            "expected regular comment file"
        );
        let size = entry.metadata()?.len();
        total += size;
        ensure!(
            size <= 65536 && total <= 8 * 1024 * 1024,
            "comment archive too large"
        );
        let note: Note = serde_json::from_slice(&fs::read(&path)?)
            .with_context(|| format!("invalid HTML comment {}", path.display()))?;
        if note.state == "deleted" {
            continue;
        }
        ensure!(
            matches!(note.state.as_str(), "open" | "resolved")
                && note.version.len() == 16
                && note.version.bytes().all(|c| c.is_ascii_hexdigit())
                && note
                    .point
                    .is_none_or(|point| point.iter().all(|x| (0.0..=1.0).contains(x))),
            "invalid HTML comment {}",
            path.display()
        );
        notes.entry(note.slide.clone()).or_default().push(note);
    }
    for records in notes.values_mut() {
        records.sort_by(|a, b| a.created.cmp(&b.created));
    }
    Ok(notes)
}

pub(super) fn append(
    out: &mut String,
    notes: &[Note],
    revision: &str,
    targets: &BTreeMap<String, String>,
) -> Result<()> {
    for note in notes {
        let state = if note.state == "open" {
            "未解決"
        } else {
            "解決済み"
        };
        let status = if !note.target.is_empty() && !targets.contains_key(&note.target) {
            "対象なし"
        } else if note.version == revision {
            "スライド同版"
        } else {
            "別版のコメント"
        };
        write!(out, "<aside><strong>{state} · {status}</strong> ")?;
        if targets.contains_key(&note.target) {
            // Both IDs belong to this already validated frame.
            write!(
                out,
                r##"<a href="#{}.{}">{}</a>"##,
                note.slide, note.target, note.target
            )?;
        } else {
            out.push_str(&escape(&note.target));
        }
        if let Some([x, y]) = note.point {
            write!(out, "（左から {:.1}%、上から {:.1}%）", x * 100., y * 100.)?;
        }
        if !note.quote.is_empty() {
            write!(out, "<blockquote>{}</blockquote>", escape(&note.quote))?;
        }
        write!(out, "<p>{}</p></aside>", escape(&note.text))?;
        ensure!(
            out.len() <= 96 * 1024 * 1024,
            "preview exceeds output limit"
        );
    }
    Ok(())
}
