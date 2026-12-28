//! Read-only cross-file navigation for an already synchronized pair.
//! Offsets refer to the saved UTF-8 bytes, never a new projection.
use super::super::book::Book;
use super::*;
use fuzukue_v3::math::Notation;

#[derive(Clone, Copy, Default, Deserialize)]
enum Encoding {
    #[default]
    #[serde(rename = "utf-16")]
    Utf16,
    #[serde(rename = "utf-8")]
    Utf8,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cursor {
    line: usize,
    character: usize,
    #[serde(default)]
    encoding: Encoding,
}

impl Cursor {
    fn next_line(text: &str) -> Option<&str> {
        let rest = &text[text.find(['\r', '\n'])?..];
        Some(rest.strip_prefix("\r\n").unwrap_or(&rest[1..]))
    }

    // Editor lines omit the BOM and line terminator. Reject half a surrogate
    // pair and offsets in the middle of a UTF-8 character.
    fn offset(&self, text: &str) -> Option<usize> {
        let mut rest = text.trim_start_matches('\u{feff}');
        for _ in 0..self.line {
            rest = Self::next_line(rest)?;
        }
        let row = rest.split(['\r', '\n']).next()?;
        let mut n = self.character;
        let mut at = text.len() - rest.len();
        for c in row.chars() {
            if n == 0 {
                break;
            }
            n = n.checked_sub(match self.encoding {
                Encoding::Utf16 => c.len_utf16(),
                Encoding::Utf8 => c.len_utf8(),
            })?;
            at += c.len_utf8();
        }
        (n == 0).then_some(at)
    }

    fn point(&self, text: &str, at: usize) -> Result<Value> {
        let prefix = text.get(..at).context("対応位置が本文の範囲外です")?;
        let mut row = prefix.trim_start_matches('\u{feff}');
        let mut line = 0;
        while let Some(rest) = Self::next_line(row) {
            line += 1;
            row = rest;
        }
        let character = match self.encoding {
            Encoding::Utf16 => row.encode_utf16().count(),
            Encoding::Utf8 => row.len(),
        };
        Ok(json!({"line":line, "character":character}))
    }

    fn target(
        &self,
        opened: &str,
        draft: &str,
        source: &str,
        texts: &BTreeMap<String, String>,
        anchors: &patch::Positions,
        includes: &patch::Spans,
    ) -> Result<Value> {
        let reverse = opened == draft;
        let original = if reverse {
            source
        } else {
            texts
                .get(opened)
                .context("原稿本文の位置を指定してください")?
        };
        let at = self
            .offset(original)
            .context("文字の境界を指定してください")?;
        let mut rank = (true, true, usize::MAX);
        let mut best = None;
        for (kind, spans) in [
            ("command", &anchors.commands),
            ("include", includes),
            ("text", &anchors.spans),
        ] {
            // An include jumps into the first word of its expansion. A
            // return jump on that word goes to its source, never the wrapper.
            if reverse && kind == "include" {
                continue;
            }
            for (path, lines) in spans {
                if !reverse && path != opened {
                    continue;
                }
                for &[a, b, c, d] in lines {
                    let (left, right, start, end) =
                        if reverse { (c, d, a, b) } else { (a, b, c, d) };
                    if at < left || at > right {
                        continue;
                    }
                    let score = (at == right, kind == "text", start);
                    if score >= rank {
                        continue;
                    }
                    rank = score;
                    let (start, end) = if kind == "text" {
                        let offset = start + (at - left);
                        (offset, offset)
                    } else {
                        (start, end)
                    };
                    best = Some((
                        if reverse { path.as_str() } else { draft },
                        kind,
                        start,
                        end,
                    ));
                }
            }
        }
        let Some((path, kind, start, end)) = best else {
            return Ok(Value::Null);
        };
        let text = if reverse { &texts[path] } else { source };
        Ok(json!({"path":path,"kind":kind,"revision":stamp(text),
            "start":self.point(text,start)?,"end":self.point(text,end)?}))
    }
}

pub(super) fn saved(
    project: &Project,
    opened: &str,
    source: &str,
    previous: &Value,
    status: &Value,
    cursor: Option<Cursor>,
) -> Result<Value> {
    ensure!(
        status["changed"] == json!([])
            && status["missing"] == json!([])
            && status["local"] == false,
        "同期後に変更があります。両方の原稿を同期してから対応位置を取得してください"
    );
    let entry = status["entry"].as_str().context("同期元がありません")?;
    let draft = status["draft"].as_str().context("同期先がありません")?;
    // Recover paths and ranges from the author's files. Never follow
    // leaves or substitute input text from a received map.
    let mut book = Book::read_with_options(project, entry, true)?;
    let manifest = book.manifest(entry);
    // The watcher can race with a checkout between status() and reading
    // the expanded manuscript, including any parent macro definitions.
    let (_, known) = watch::recorded(entry, previous)?;
    ensure!(
        manifest["inputs"].as_object().is_some_and(|files| files
            .iter()
            .all(|(path, digest)| { known.get(path).is_some_and(|saved| digest == saved) })),
        "原稿の構成が変わりました。再同期してください"
    );
    if book.parent.is_some() {
        // A chapter uses the parent's definitions but its own body. The
        // parent's inclusion ranges index the unfiltered expansion.
        book.leaves.retain(|leaf| leaf.path == entry);
        book.inclusions.clear();
    }
    let mut texts = BTreeMap::new();
    let mut revisions = BTreeMap::new();
    for leaf in book
        .leaves
        .iter()
        .chain(book.inclusions.iter().map(|(site, _)| site))
    {
        if !texts.contains_key(&leaf.path) {
            let text = project.tex(&leaf.path)?;
            let revision = stamp(&text);
            ensure!(
                manifest["inputs"][&leaf.path] == revision,
                "読み込み中に原稿が変更されました"
            );
            revisions.insert(leaf.path.as_str(), revision);
            texts.insert(leaf.path.clone(), text);
        }
    }
    ensure!(
        !ends(opened, ".tex") || opened == entry || texts.contains_key(opened),
        "選んだ節が現在の親原稿にありません"
    );
    let revision = stamp(source);
    // Keep verified macro offsets through a BOM or CRLF change. A local
    // spelling or a comment can move them independently of literal text.
    let commands = if previous["draft"]["source"] == fuzukue_v3::layout::normalize(source) {
        previous
    } else {
        &Value::Null
    };
    let notation = Notation::on_disk(source);
    let mut positions = patch::positions(&notation, &texts, &book.leaves, commands)?;
    positions.contacts(&notation.text, &texts, &book.leaves, entry);
    let includes = positions.include_targets(&book.inclusions);
    if let Some(cursor) = cursor {
        let target = cursor.target(opened, draft, source, &texts, &positions, &includes)?;
        let opened_revision = if opened == draft {
            revision.clone()
        } else {
            revisions
                .get(opened)
                .context("本文を開いてください")?
                .clone()
        };
        return Ok(json!({"status":"positions","entry":entry,"draft":draft,
            "revision":revision, "opened_revision":opened_revision,
            "inputs":status["inputs"], "target":target}));
    }
    Ok(json!({
        "status":"positions","entry":entry,"draft":draft,"offsets":"utf8-bytes",
        "revision":revision,"originals":revisions,"spans":positions.spans,
        "commands":positions.commands,"includes":includes,
    }))
}

#[test]
fn cursor_columns_use_the_requested_encoding_and_saved_line_endings() {
    let text = "\u{feff}題\r\n友😀人\r\n";
    let mut pos = Cursor {
        line: 1,
        character: 3,
        encoding: Encoding::Utf16,
    };
    let next = text.find('人').unwrap();
    assert_eq!(pos.offset(text), Some(next));
    assert_eq!(
        pos.point(text, next).unwrap(),
        json!({"line":1,"character":3})
    );
    pos.character = 2;
    assert_eq!(pos.offset(text), None);
    pos.encoding = Encoding::Utf8;
    pos.character = 7;
    assert_eq!(pos.offset(text), Some(next));
    assert_eq!(
        pos.point(text, next).unwrap(),
        json!({"line":1,"character":7})
    );
    pos.character = 1;
    assert_eq!(pos.offset(text), None);
    pos.line = 3;
    pos.character = 0;
    assert_eq!(pos.offset(text), None);
    pos.line = 0;
    assert_eq!(pos.offset(text), Some(3));
    let mixed = "甲\r\n乙\r丙\n丁";
    for (n, c) in "甲乙丙丁".chars().enumerate() {
        pos.line = n;
        let at = mixed.find(c).unwrap();
        assert_eq!(pos.offset(mixed), Some(at));
        assert_eq!(
            pos.point(mixed, at).unwrap(),
            json!({"line":n, "character":0})
        );
    }
}
