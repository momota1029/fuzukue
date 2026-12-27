//! Give frequently used styles one editable name. Work only on the
//! writer's delimiters, never the author's text, math or code strings.
use super::*;

fn inline_color(text: &str) -> Option<theme::Color> {
    let mut values = text.split(',');
    let mut byte = || values.next()?.trim().parse::<u8>().ok();
    let rgb = [byte()?, byte()?, byte()?];
    values.next().is_none().then_some(rgb)
}

fn binding_available(header: &str, extra: &str, name: &str) -> bool {
    let matches = |s: &str| {
        s.lines().any(|line| {
            line.trim_start().strip_prefix("my ").and_then(|rest| {
                rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .next()
            }) == Some(name)
        })
    };
    !matches(header) && !matches(extra)
}

// The intermediate draft wraps each paragraph in a size scope. A
// block title has become an inline argument and ends on this line,
// while the body ends at the original environment boundary. Move the
// size scope inside the title without moving text or map coordinates.
pub(super) fn block_sizes(old: &str, edits: &mut Vec<Change>) {
    let block = |s: &str| {
        matches!(s, r"\block[" | r"\alertblock[" | r"\exampleblock[")
            || s.starts_with(r"\callout") && s.ends_with('[')
    };
    if !edits.iter().any(|c| block(&c.insert)) {
        return;
    }
    edits.sort_by_key(|c| (c.start, c.end));
    let mut add = Vec::new();
    let mut removed = BTreeSet::new();
    let mut current = None;
    for c in edits.iter() {
        if block(&c.insert) {
            current = Some(c);
        } else if c.insert == "]{" {
            let Some(first) = current.take() else {
                continue;
            };
            let Some((pre, columns)) = old[..first.start].rsplit_once(r"\fit(") else {
                continue;
            };
            let Some((digits, blank)) = columns.split_once("){") else {
                continue;
            };
            let Ok(mut n) = digits.parse::<u8>() else {
                continue;
            };
            if !blank.trim().is_empty() {
                continue;
            }
            let tail = old[c.end..].trim_start();
            if !tail.starts_with('}') {
                continue;
            }
            let number = pre.len() + r"\fit(".len();
            let m = edits.partition_point(|e| e.start < number);
            if let Some(change) = edits
                .get(m)
                .filter(|e| e.start == number && e.end == number + digits.len())
            {
                if let Ok(requested) = change.insert.parse() {
                    n = requested;
                    removed.insert(number);
                }
            }
            add.push(Change {
                start: pre.len(),
                end: first.start,
                insert: String::new(),
            });
            add.push(Change {
                start: c.end,
                end: old.len() - tail.len() + 1,
                insert: String::new(),
            });
            if first.end != c.start {
                add.push(Change {
                    start: first.end,
                    end: first.end,
                    insert: format!(r"\size({n})["),
                });
                add.push(Change {
                    start: c.start,
                    end: c.start,
                    insert: "]".into(),
                });
            }
        }
    }
    edits.retain(|c| !removed.contains(&c.start));
    edits.extend(add);
}

// Keep block headings and bodies together. Only the preamble knows
// about inks and rounded corners, including author-defined palettes.
pub(super) fn blocks(theme: &theme::Theme, header: &str, edits: &mut [Change], extra: &mut String) {
    for kind in ["block", "alertblock", "exampleblock"] {
        let opening = format!("\\{kind}[");
        if !edits.iter().any(|e| e.insert == opening) {
            continue;
        }
        let mut name = kind.to_owned();
        while !binding_available(header, extra, &name) {
            name.push('_');
        }
        if name != kind {
            for edit in edits.iter_mut().filter(|e| e.insert == opening) {
                edit.insert = format!("\\{name}[");
            }
        }
        let style = theme.block_style(kind);
        extra.push_str(&format!("my {name} = {style}\n"));
    }
}

pub(super) fn palette(preamble: &str, header: &str, edits: &mut [Change], extra: &mut String) {
    let mut uses = BTreeMap::<_, Vec<usize>>::new();
    let mut fills = BTreeMap::<_, Vec<(usize, bool)>>::new();
    for (i, edit) in edits.iter().enumerate() {
        if let Some(body) = edit.insert.strip_suffix(")[") {
            if let Some(rgb) = body.strip_prefix(r"\textcolor(").and_then(inline_color) {
                uses.entry(rgb).or_default().push(i);
            } else if let Some(arg) = body.strip_prefix(r"\colorbox(") {
                let strut = arg.strip_prefix("strut=true, ");
                if let Some(rgb) = strut
                    .unwrap_or(arg)
                    .strip_prefix('(')
                    .and_then(|v| v.strip_suffix(')'))
                    .and_then(inline_color)
                {
                    fills.entry(rgb).or_default().push((i, strut.is_some()));
                }
            }
        }
    }
    uses.retain(|_, indices| indices.len() >= 3);
    fills.retain(|_, indices| indices.len() >= 2);
    if uses.is_empty() && fills.is_empty() {
        return;
    }
    let defined = preamble.split(r"\definecolor{").skip(1).filter_map(|s| {
        let (name, t) = s.split_once('}')?;
        (name.len() <= 48
            && name.starts_with(|c: char| c.is_ascii_alphabetic())
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
        .then_some(())?;
        let (model, t) = group(t)?;
        let (value, _) = group(t)?;
        Some((name, theme::explicit(model, value)?))
    });
    // A name from TeX may already be a Yulang keyword, constructor,
    // function or author's formula. Keep well-known, unambiguous names
    // short. Give custom names their own suffix.
    let common = [
        "red",
        "blue",
        "green",
        "black",
        "white",
        "yellow",
        "gray",
        "lightgray",
        "darkgray",
        "cyan",
        "magenta",
        "brown",
        "lime",
        "olive",
        "orange",
        "pink",
        "purple",
        "teal",
        "violet",
        "navy",
        "muted",
        "rose",
        "night",
        "bright",
        "amber",
        "accent",
        "tsteal",
        "tsgrey",
        "tsamber",
    ];
    let defaults = common
        .into_iter()
        .filter_map(|key| Some((key, theme::color(preamble, key)?)));
    for (key, rgb) in defined.chain(defaults) {
        if uses.is_empty() && fills.is_empty() {
            break;
        }
        if let Some(indices) = fills.remove(&rgb) {
            let name = format!("{key}_fill");
            if binding_available(header, extra, &name) {
                let [r, g, b] = rgb;
                extra.push_str(&format!("my {name} = ({r}, {g}, {b})\n"));
                for (index, strut) in indices {
                    let flag = if strut { "strut=true, " } else { "" };
                    edits[index].insert = format!(r"\colorbox({flag}{name})[");
                }
            }
        }
        let Some(indices) = uses.remove(&rgb) else {
            continue;
        };
        let name = if common.contains(&key) && binding_available(header, extra, key) {
            key.to_string()
        } else {
            format!("{key}_text")
        };
        if !binding_available(header, extra, &name) {
            continue;
        }
        let [r, g, b] = rgb;
        extra.push_str(&format!("my {name} = textcolor({r}, {g}, {b})\n"));
        let open = format!("\\{name}[");
        for index in indices {
            edits[index].insert.clone_from(&open);
        }
    }
}

// Only the writer's complete openings are eligible. Avoid changing the
// user's examples or treating arbitrary content as a program fragment.
pub(super) fn boxes(
    header: &str,
    edits: &mut [Change],
    extra: &mut String,
    names: &BTreeMap<String, String>,
) {
    let mut uses = BTreeMap::<String, Vec<usize>>::new();
    for (i, edit) in edits.iter().enumerate() {
        let Some(spec) = edit
            .insert
            .strip_prefix(r"\callout(")
            .and_then(|s| s.strip_suffix(")["))
        else {
            continue;
        };
        if spec.len() < 512
            && spec
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b",. =()".contains(&c))
        {
            uses.entry(spec.into()).or_default().push(i);
        }
    }
    let mut groups = uses
        .into_iter()
        .filter(|(s, set)| set.len() > 1 || s.len() > 64 || names.contains_key(&format!("({s})")))
        .collect::<Vec<_>>();
    groups.sort_by_key(|(_, set)| (std::cmp::Reverse(set.len()), set[0]));
    for (spec, set) in groups.into_iter().take(24) {
        let root = if let Some(name) = names.get(&format!("({spec})")) {
            name.as_str()
        } else if spec.contains("bar=true") {
            "side_note"
        } else {
            "note_box"
        };
        let Some(name) = (1..=48)
            .map(|i| {
                if i == 1 {
                    root.to_owned()
                } else {
                    format!("{root}_{i}")
                }
            })
            .find(|name| binding_available(header, extra, name))
        else {
            continue;
        };
        extra.push_str(&format!("my {name} = callout({spec})\n"));
        for index in set {
            edits[index].insert = format!(r"\{name}[");
        }
    }
}

pub(super) fn badges(preamble: &str, header: &str, edits: &mut [Change], extra: &mut String) {
    let mut names = BTreeMap::new();
    for part in preamble.split(r"\definecolor{").skip(1) {
        let Some((key, t)) = part.split_once('}') else {
            continue;
        };
        if key.len() > 32
            || !key.starts_with(|c: char| c.is_ascii_alphabetic())
            || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            continue;
        }
        if let Some((model, t)) = group(t) {
            if let Some([r, g, b]) = group(t).and_then(|(v, _)| theme::explicit(model, v)) {
                names.entry(format!("fill=({r},{g},{b})")).or_insert(key);
            }
        }
    }
    let mut aliases = BTreeMap::<String, String>::new();
    for edit in edits {
        let Some((style, label)) = edit
            .insert
            .strip_prefix(r"\badge(")
            .and_then(|s| s.strip_suffix(')'))
            .and_then(|s| s.rsplit_once(", "))
        else {
            continue;
        };
        let Some(label) = label
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .filter(|s| (1..=3).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        else {
            continue;
        };
        let fill = style.split_once(", ").map_or(style, |p| p.0);
        let Some(key) = names.get(fill) else {
            continue;
        };
        if !aliases.contains_key(style) {
            if aliases.len() >= 24 {
                continue;
            }
            let name = format!("{key}_badge");
            if !binding_available(header, extra, &name)
                || !style.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'(' | b')' | b' ' | b'=' | b',')
                })
            {
                continue;
            }
            extra.push_str(&format!("my {name} = badge({style})\n"));
            aliases.insert(style.to_owned(), name);
        }
        edit.insert = format!(r#"\{}("{label}")"#, aliases[style]);
    }
}

// The Beamer importer has already chosen a design size for each
// paragraph. Recover its class-relative name after layout has finished
// merging adjacent paragraphs and resizing any crowded frames.
pub(super) fn sizes(
    old: &str,
    base: u8,
    header: &str,
    edits: &mut Vec<Change>,
    extra: &mut String,
) {
    if !(8..=12).contains(&base) {
        return;
    }
    let mut declarations = BTreeMap::new();
    let mut name = |n: u8| {
        let i = slide_spacing::size_steps(base)
            .iter()
            .position(|&v| v == n)?;
        let key = slide_spacing::SIZE_NAMES[i];
        if !binding_available(header, extra, key) {
            return None;
        }
        if font(key) != Some(n) {
            declarations.insert(n, key);
        }
        Some(key)
    };

    edits.sort_by_key(|c| (c.start, c.end));
    let mut openings = vec![];
    let block = |key: Option<&'static str>, n| {
        key.map_or_else(|| format!(r"\size({n})"), |key| format!(r"\{key}"))
    };
    for (at, token) in old.match_indices("\n\\fit(") {
        let start = at + 1;
        let value = at + token.len();
        let Some((digits, _)) = old[value..].split_once("){\n") else {
            continue;
        };
        let Some(n) = digits.parse::<u8>().ok().filter(|_| digits.len() <= 2) else {
            continue;
        };
        let end = value + digits.len() + 1;
        let k = edits
            .partition_point(|edit| edit.start < start || edit.start == start && edit.end == start);
        if k > 0 && edits[k - 1].end > start {
            continue;
        }
        if let Some(edit) = edits.get_mut(k).filter(|edit| edit.start < end) {
            // A crowded frame can resize just these digits. Extend that
            // edit, preserving its final size and a single rebasing pass.
            if edit.start == value && edit.end == end - 1 {
                if let Ok(n) = edit.insert.parse::<u8>() {
                    edit.start = start;
                    edit.end = end;
                    edit.insert = block(name(n), n);
                }
            }
            continue;
        }
        openings.push(Change {
            start,
            end,
            insert: block(name(n), n),
        });
    }
    // The layout pass also generates complete block openings, e.g. a
    // drawing with its own size. Do not search inside quotes or code.
    for edit in &mut *edits {
        if !edit.insert.contains(r"\fit(") {
            continue;
        }
        let mut result = String::new();
        for line in edit.insert.split_inclusive('\n') {
            if let Some(n) = line
                .strip_prefix(r"\fit(")
                .and_then(|t| t.strip_suffix("){\n"))
                .and_then(|v| v.parse::<u8>().ok())
            {
                result.push_str(&block(name(n), n));
                result.push_str("{\n");
            } else {
                result.push_str(line);
            }
        }
        edit.insert = result;
    }
    // A single marker may open an inline phrase. Distinguish those from
    // literal text, headings, code examples and authored macro bodies.
    for edit in &mut *edits {
        let text = &edit.insert;
        let Some(cmd) = text.strip_prefix('\\').and_then(|s| s.strip_suffix('[')) else {
            continue;
        };
        if let Some(n) =
            font(cmd).or_else(|| cmd.strip_prefix("size(")?.strip_suffix(')')?.parse().ok())
        {
            if let Some(key) = name(n) {
                edit.insert = format!("\\{key}[");
            } else if matches!(
                cmd,
                "tiny" | "scriptsize" | "footnotesize" | "small" | "normalsize" | "huge" | "Huge"
            ) {
                edit.insert = format!(r"\size({n})[");
            }
        }
    }
    edits.extend(openings);
    for (n, key) in declarations {
        extra.push_str(&format!("my {key} = size {n}\n"));
    }
}
