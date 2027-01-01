//! Other manuscripts are read only on an explicit scope change. Do not
//! evaluate them. Resolve the selected byte against the newly opened version.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(super) struct External {
    pub file: String,
    pub app: String,
    pub revision: Arc<String>,
    pub offset: usize,
    pub kind: Kind,
    pub title: String,
    pub context: String,
    pub search: String,
}
#[derive(Default)]
pub(super) struct Scan {
    pub rows: Vec<External>,
    pub pending: bool,
    pub partial: bool,
}
fn lines(file: &str, app: &str, s: &str, out: &mut Scan) {
    let Some(start) = s
        .split_inclusive('\n')
        .scan(0, |at, l| {
            *at += l.len();
            Some((l, *at))
        })
        .find_map(|(l, at)| (l.trim_start_matches('\u{feff}').trim() == "...").then_some(at))
    else {
        return;
    };
    let mut offset = start;
    let hash = Arc::new(stamp(s));
    let mut section = String::new();
    let mut fence = false;
    let mut hidden_level = None;
    let first_line = s[..start].bytes().filter(|&b| b == b'\n').count() + 1;
    for (position, line) in s[start..].split_inclusive('\n').enumerate() {
        let at = offset + line.len() - line.trim_start().len();
        offset += line.len();
        let t = line.trim();
        if t.starts_with("```") {
            fence = !fence;
            continue;
        }
        if fence || t.is_empty() || t.starts_with("//") {
            continue;
        }
        let head = t.split_whitespace().next().unwrap_or("");
        let heading = head.starts_with('#');
        let display = if heading { t[head.len()..].trim() } else { t };
        let clue = crate::waypoints::is_clue(display);
        let answer = crate::waypoints::is_answer(display)
            || (heading
                && head
                    .split_once(':')
                    .is_some_and(|(_, k)| crate::waypoints::answer_key(k)));
        if heading {
            let depth = head.chars().take_while(|&c| c == '#').count();
            if hidden_level.is_some_and(|(n, _)| n >= depth) {
                hidden_level = None;
            }
            if hidden_level.is_none() && (answer || clue) {
                hidden_level = Some((depth, clue));
            }
            section = if hidden_level.is_none() {
                display.into()
            } else {
                String::new()
            };
        }
        let family = head
            .trim_start_matches('\\')
            .split([':', '(', '{'])
            .next()
            .unwrap_or("");
        let kind = if heading {
            Kind::Heading
        } else {
            Kind::detect(family, t)
        };
        if out.rows.len() >= 100_000 {
            out.partial = true;
            return;
        }
        // For an uncomposed file an actual source line is safer than a
        // guessed counter. Never put a hidden heading into the search index.
        let mask = hidden_level
            .map(|(_, hint)| hint)
            .or_else(|| (answer || clue).then_some(clue));
        let safe = mask.map(|hint| {
            format!(
                "{} · {}",
                if hint {
                    tr!("peek-hint")
                } else {
                    tr!("nav-answer-kind")
                },
                tr!("v3-edit-line", line = (first_line + position).to_string())
            )
        });
        let visible = safe.as_deref().unwrap_or(display);
        out.rows.push(External {
            file: file.into(),
            app: app.into(),
            revision: hash.clone(),
            offset: at,
            kind,
            title: short(visible, 145),
            context: short(visible, 1000),
            search: fold(&format!(
                "{} {} {} {}",
                file,
                short(&section, 80),
                kind.name(),
                short(safe.as_deref().unwrap_or(t), 1500)
            )),
        });
    }
}
fn collect(
    mut remote: fuzukue_v3::wire::Remote,
    mut paths: BTreeMap<String, String>,
    root: Option<String>,
    here: String,
) -> Scan {
    let mut out = Scan::default();
    let mut dirs: Vec<_> = root.into_iter().collect();
    let mut seen = HashSet::new();
    while let Some(dir) = dirs.pop() {
        if !seen.insert(dir.clone()) {
            continue;
        }
        if seen.len() > 4096 || paths.len() > 4096 {
            out.partial = true;
            break;
        }
        let Ok(Reply::Entries { entries }) = remote.call(Request::Browse { path: dir.clone() })
        else {
            out.partial = true;
            continue;
        };
        for e in entries {
            if e.name.starts_with('.') || e.name.contains(['/', '\\']) || e.name.is_empty() {
                continue;
            }
            let path = format!("{dir}/{}", e.name);
            if e.folder {
                dirs.push(path)
            } else if path.ends_with(".yu") {
                let app = match path.split('/').nth(1) {
                    Some("reading") => "reading",
                    Some("book") => "book",
                    Some("research") => "research",
                    _ => "studio",
                };
                paths.entry(path).or_insert_with(|| app.into());
            }
        }
    }
    paths.remove(&here);
    let mut remaining = 48 * 1024 * 1024;
    for (path, app) in paths {
        if !path.ends_with(".yu") || is_draft(&path) {
            continue;
        }
        let Ok(Reply::Material { bytes }) =
            remote.call(Request::ReadMaterial { path: path.clone() })
        else {
            out.partial = true;
            continue;
        };
        if bytes.len() > remaining {
            out.partial = true;
            break;
        }
        remaining -= bytes.len();
        let Some(s) = STANDARD
            .decode(bytes)
            .ok()
            .and_then(|v| String::from_utf8(v).ok())
        else {
            out.partial = true;
            continue;
        };
        lines(&path, &app, &s, &mut out);
        if out.rows.len() >= 100_000 {
            out.partial = true;
            break;
        }
    }
    out
}

impl Desk {
    pub(super) fn scan(&self, project: bool, state: Rc<RefCell<Scan>>, cx: &mut Cx) {
        let here = self.file.clone();
        let root = project
            .then(|| here.split_once('/').map(|(s, _)| s.to_owned()))
            .flatten();
        let mut paths = BTreeMap::new();
        for app in &self.apps {
            for path in self.tabs.open(&app.key) {
                if !project
                    || path
                        .split_once('/')
                        .is_some_and(|(s, _)| Some(s) == root.as_deref())
                {
                    paths.entry(path.clone()).or_insert_with(|| app.key.clone());
                }
            }
        }
        let remote = self.config.endpoint.connection();
        state.borrow_mut().pending = true;
        cx.spawn(async move |desk, cx| {
            let result = smol::unblock(move || collect(remote, paths, root, here)).await;
            *state.borrow_mut() = result;
            let _ = desk.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }
}

#[test]
fn cross_file_search_preserves_source_byte_positions_and_ignores_examples() {
    let s = "use abc\n...\r\n#:sample 本文\r\n\r\n\\proof{二回目の計算。}\n\n```\n# sample\n```\n";
    let mut out = Scan::default();
    lines("book/example.yu", "book", s, &mut out);
    assert_eq!(out.rows.len(), 2);
    assert_eq!(out.rows[0].kind, Kind::Heading);
    assert_eq!(out.rows[1].kind, Kind::Proof);
    assert_eq!(out.rows[1].offset, s.find("\\proof").unwrap());
    assert!(out.rows[1].search.contains("二回目"));
}

#[test]
fn uncomposed_files_keep_answer_locations_without_exposing_the_contents() {
    let source="...\n##:right-answer 結論を点検\n#:answers 演習の解答\n##:first 秘密の解法\n秘密の答え\n#:next 新しい章";
    let mut out = Scan::default();
    lines("a.yu", "book", source, &mut out);
    assert!(out.rows[0].title.contains("結論"));
    assert!(out.rows[2].title.contains('4'));
    assert!(!out
        .rows
        .iter()
        .any(|r| r.search.contains("秘密") || r.context.contains("秘密")));
    assert!(out.rows.last().unwrap().title.contains("新しい章"));
}
