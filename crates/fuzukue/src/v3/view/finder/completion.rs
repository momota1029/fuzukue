use super::*;
use fuzukue_v3::layout::source_labels;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Format {
    #[default]
    Number,
    Name,
    Both,
    Custom,
}

pub(super) fn prefix(s: &str, at: usize) -> Option<&'static str> {
    let line = s.get(..at)?.rsplit('\n').next()?;
    [
        source_labels::THEOREM,
        source_labels::LEMMA,
        source_labels::PROPOSITION,
        source_labels::DEFINITION,
        source_labels::COROLLARY,
        source_labels::EQUATION,
        source_labels::FIGURE,
        source_labels::TABLE,
        source_labels::EXERCISE,
    ]
    .into_iter()
    .find(|w| line.ends_with(w))
}

fn safe_phrase(s: &str) -> bool {
    !s.trim().is_empty()
        && !s.contains(['\\', '[', ']', '{', '}', '$', '\n', '\r', '`'])
        && !s.chars().any(char::is_control)
}
fn make(
    s: &str,
    mut range: Range<usize>,
    row: &Row,
    style: Format,
    custom: &str,
    replace: bool,
) -> Option<(Range<usize>, String)> {
    let selected = s.get(range.clone())?;
    let key = row.key();
    if key.is_empty()
        || !key
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
    {
        return None;
    }
    if !s[..range.start]
        .lines()
        .any(|l| l.trim_start_matches('\u{feff}').trim() == "...")
        || article::inside_code_fence(s, range.start, range.end)
    {
        return None;
    }
    if !replace && !selected.is_empty() && !safe_phrase(selected) {
        return None;
    }
    let title = row.title.trim();
    let name = if row.kind == Kind::Heading {
        title
            .split_once(char::is_whitespace)
            .map_or(title, |(_, rest)| rest.trim())
    } else {
        title
            .strip_prefix(&row.number)
            .unwrap_or(title)
            .trim()
            .split('　')
            .next()
            .unwrap_or(title)
    };
    let link = |phrase: &str| {
        safe_phrase(phrase).then(|| format!(r#"\std::mark::print::link_to("{key}")[{phrase}]"#))
    };
    let auto = format!(r#"\std::mark::typeset::ref("{key}")"#);
    let numbered = !key.starts_with("point-") && !key.starts_with("bib-");
    if row.kind == Kind::Citation
        && matches!(style, Format::Number | Format::Both)
        && key.starts_with("bib-")
    {
        return Some((
            range,
            format!(r#"\std::mark::print::bibref("{}")"#, &key[4..]),
        ));
    }
    let out = match style {
        Format::Number if numbered => auto,
        Format::Number | Format::Name => link(name)?,
        Format::Both if numbered => format!("{auto}（{}）", link(name)?),
        Format::Both => link(name)?,
        Format::Custom => link(if custom.is_empty() && !replace {
            selected
        } else {
            custom
        })?,
    };
    if !replace && range.is_empty() && style != Format::Custom {
        if let Some(word) = prefix(s, range.start).filter(|word| row.title.starts_with(*word)) {
            range.start -= word.len()
        }
    }
    Some((range, out))
}

// A qualified print command also needs the module loaded. Import no names
// and keep the prefix and the insertion in the same undo transaction.
fn load_print(source: &str, range: Range<usize>, code: String) -> (Range<usize>, String) {
    if !code.contains(r"\std::mark::print::")
        || source
            .trim_start_matches('\u{feff}')
            .lines()
            .take_while(|l| l.trim() != "...")
            .any(|l| {
                l.trim_start()
                    .strip_prefix("use")
                    .is_some_and(|tail| tail.trim_start().starts_with("std::mark::print::"))
            })
    {
        return (range, code);
    }
    let nl = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let (start, mut prefix) =
        super::super::insert::import_prefix(source, range.start, nl, "use std::mark::print::{}");
    prefix.push_str(&code);
    (start..range.end, prefix)
}

impl Desk {
    pub(super) fn insert_nav(
        &mut self,
        i: usize,
        style: Format,
        custom: &str,
        replacement: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !self.can_insert(cx)
            || !self.navigator.writing
            || !self.nav_live(cx)
            || w.has_marked_text(cx)
            || self.paper.read(cx).composing()
        {
            return;
        }
        let src = text(&self.source, cx);
        let Some(row) = self.navigator.index.rows.get(i) else {
            return;
        };
        let replace = replacement.is_some();
        let range = replacement.unwrap_or_else(|| self.source.read(cx).selected_range());
        let Some((range, out)) = make(&src, range, row, style, custom, replace) else {
            self.status = tr!("nav-invalid").into();
            cx.notify();
            return;
        };
        let (range, out) = load_print(&src, range, out);
        let end = range.start + out.len();
        self.source.update(cx, |e, cx| {
            e.replace_range_atomically(range, &out, w, cx);
            e.set_selected_range(end..end, cx);
            e.focus(w, cx);
        });
        self.invalidate();
        cx.notify()
    }
}

pub(super) fn replaceable(raw: &str, key: &str) -> bool {
    if key.is_empty() {
        return false;
    }
    let cmd = raw
        .strip_prefix(r"\std::mark::")
        .and_then(|s| s.split_once("::").map(|(_, t)| t))
        .or_else(|| raw.strip_prefix('\\'));
    let Some(cmd) = cmd else { return false };
    cmd == format!("{key};")
        || ["ref", "eqref", "number_ref"]
            .into_iter()
            .any(|name| cmd == format!(r#"{name}("{key}")"#))
        || [
            ("link_to", key),
            ("jump", key.strip_prefix("point-").unwrap_or(key)),
        ]
        .iter()
        .any(|(name, k)| {
            cmd.strip_prefix(&format!(r#"{name}("{k}")["#))
                .and_then(|s| s.strip_suffix(']'))
                .is_some_and(safe_phrase)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_links_load_print_once_without_importing_names() {
        let s = "\u{feff}use std::mark::format::*\r\n...\r\n\r\nここで和";
        let link = r#"\std::mark::print::link_to("sum")[和]"#;
        let pos = s.find('和').unwrap()..s.len();
        let (r, inserted) = load_print(s, pos.clone(), link.into());
        let mut out = s.to_owned();
        out.replace_range(r, &inserted);
        assert_eq!(
            out,
            format!(
                "\u{feff}use std::mark::print::{{}}\r\n{}{link}",
                &s[3..pos.start]
            )
        );
        for src in [out, format!("use std::mark::print::{{link_colors}}\n...\n")] {
            let at = src.len()..src.len();
            assert_eq!(
                load_print(&src, at.clone(), link.into()),
                (at, link.to_string())
            );
        }
        let number = r#"\std::mark::typeset::ref("sum")"#;
        assert_eq!(
            load_print(s, pos.clone(), number.into()),
            (pos, number.into())
        );
    }

    #[test]
    fn inserts_real_yumark_without_a_double_prefix_or_an_extra_edit() {
        let part=serde_json::from_value(serde_json::json!({"targets":[
            {"id":1,"level":null,"sites":[{"page":0,"left":1,"top":2,"right":5,"bottom":6}],"labels":["mean"],"contents":[],"uses":[],"family":"theorem","number":"定理4.2","title":"定理4.2　収束　条件を仮定する。"}
        ]})).unwrap();
        let index = Index::new(vec![part], String::new(), 1, 100., 100.);
        let row = &index.rows[0];
        let s = "...\n\nここで定理";
        let (pos, insert) = make(s, s.len()..s.len(), row, Format::Number, "", false).unwrap();
        assert_eq!(
            format!("{}{}より", &s[..pos.start], insert),
            "...\n\nここで\\std::mark::typeset::ref(\"mean\")より"
        );
        let (span, _) = make(s, s.len()..s.len(), row, Format::Name, "", false).unwrap();
        assert_eq!(&s[span], source_labels::THEOREM);
        assert!(replaceable(&insert, "mean"));
        assert!(!replaceable(&insert, "other"));
        let (pos, manual) = make(s, pos.clone(), row, Format::Custom, "", false).unwrap();
        assert_eq!(&s[pos], source_labels::THEOREM);
        assert!(manual.ends_with("[定理]"));
        assert!(make(s, 0..0, row, Format::Number, "", false).is_none());
        assert!(make(s, s.len()..s.len(), row, Format::Custom, "[x]", false).is_none());
        assert!(make(s, s.len()..s.len(), row, Format::Name, "", false)
            .unwrap()
            .1
            .ends_with("[収束]"));
    }
}
