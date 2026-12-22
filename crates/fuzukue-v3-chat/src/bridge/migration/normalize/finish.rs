use super::*;
use fuzukue_v3::stamp;
use serde_json::{json, Value};

pub(super) struct Change {
    pub start: usize,
    pub end: usize,
    pub insert: String,
}
impl Document {
    /// Apply generated syntax and rebase *all* nested Yumark spans. Keep
    /// half-open UTF-8 ranges usable by the independent --check-map reader.
    pub fn finish(&mut self, reply: &mut Value, bib: Option<&str>) -> Result<()> {
        let old = reply["source"].as_str().context("Missing draft")?;
        let mut changes = Vec::new();
        let numbers = self.numbering.resolve(
            old,
            &reply["map"],
            &self.text[..self.preamble_end],
            self.layout.custom_head
                || self
                    .layout
                    .js
                    .as_ref()
                    .is_some_and(|j| j.class == jsclasses::Class::Article),
            &mut changes,
        );
        // Generated math atoms can call AMS functions even when the
        // source uses only a shorthand macro. Share the existing import.
        let imports = "use std::mark::ams::math::{*, ";
        let used = old
            .split_once(imports)
            .and_then(|(_, t)| t.split_once('}'))
            .map(|(s, _)| s);
        let extra = [
            "overset", "underset", "dfrac", "tfrac", "binom", "dbinom", "tbinom",
        ]
        .into_iter()
        .filter(|name| {
            !used.is_some_and(|s| s.split(',').any(|v| v.trim() == *name))
                && self
                    .markers
                    .iter()
                    .any(|s| s.trim_start().starts_with(&format!("{name}(")))
        })
        .collect::<Vec<_>>();
        if !extra.is_empty() {
            let additions = extra.join(", ");
            if let Some(at) = old.find(imports) {
                let start = at + imports.len();
                changes.push(Change {
                    start,
                    end: start,
                    insert: format!("{additions}, "),
                });
            } else {
                changes.push(Change {
                    start: 0,
                    end: 0,
                    insert: format!("{imports}{additions}}}\n"),
                });
            }
        }
        let mut helper = self.qr.helpers.clone();
        if self
            .markers
            .iter()
            .any(|m| m.starts_with(r"\tex_appendix("))
        {
            helper.push_str(r#"my tex_appendix(level: str) = rows {items:[span {font:standard,kind:"statement-end",content:"",target:cite "tex-appendix" level}],}
"#);
        }
        if self.markers.iter().any(|m| m.starts_with(r"\tex_point(")) {
            helper.push_str(r#"my tex_point(key: str) = phrase {items:[span {font:standard,kind:"caption",content:"",target:cite "texpoint" ("point-" + key)}],}
my tex_point_page(key: str) = page_slot "8" ("point-" + key)
"#);
        }
        let nocite = self.markers.iter().any(|m| m.starts_with(r"\tex_nocite("));
        if nocite {
            // A non-printing citation still affects first-mention order.
            // Keep the requested keys in the editable document.
            helper.push_str(r#"my tex_nocite(names: str) = phrase {items:[span {font:standard,kind:"statement-end",content:"",target:cite "layout" ("nocite " + names)}],}
"#);
        }
        if self.markers.iter().any(|s| s.starts_with(r"\tex_line(")) {
            helper.push_str(r#"my tex_line(t: str, d: _ -> [typography] phrase) =
    my body = d(paper {site:"",})
    my mark name = span {font:standard,kind:"statement-end",content:"",target:cite "layout" ("line " + name)}
    phrase {items:[mark t] + body.items + [mark "end"],}
"#);
        }
        for (spec, name) in &self.stacks {
            helper.push_str(&format!(r#"my {name}(a: math,b: math) = math {{mathml:"<mover data-yu='{spec}'><mrow>" + a.mathml + "</mrow><mrow>" + b.mathml + "</mrow></mover>",}}
"#));
        }
        if self.markers.iter().any(|s| s == r"\tex_today()") {
            let day = self
                .day
                .or_else(|| {
                    let t = std::env::var("SOURCE_DATE_EPOCH").ok()?.parse().ok()?;
                    chrono::DateTime::from_timestamp(t, 0).map(|d| d.date_naive())
                })
                .unwrap_or_else(|| chrono::Local::now().date_naive());
            let japanese = self
                .layout
                .js
                .as_ref()
                .is_some_and(|j| !j.xe && !j.settings.contains(" english=true"));
            let date = day.format(if japanese {
                "%Y年%-m月%-d日"
            } else {
                "%B %-d, %Y"
            });
            helper.push_str(&format!(
                "my tex_today() = (paper {{site:\"\",}}).render_inline \"{date}\"\n"
            ));
        }
        for (name, display, level) in [
            ("display", true, 0),
            ("inline", false, 0),
            ("script", false, 1),
            ("sscript", false, 2),
        ] {
            let start = format!(" {name}(");
            if self.markers.iter().any(|s| s == &start) {
                helper.push_str(&format!("my {name}(x: math) = math {{mathml:\"<mrow displaystyle='{display}' scriptlevel='{level}'>\" + x.mathml + \"</mrow>\",}}\n"));
            }
        }
        if self
            .markers
            .iter()
            .any(|s| s.starts_with(r"\tex_external("))
        {
            helper.push_str("my tex_external(key: str, value: str) = (paper {site:\"\",}).render_inline value\n");
        }
        if self.manual.active() {
            helper.push_str(manual::HELPERS);
        }
        self.statements
            .apply(old, &reply["map"], &mut changes, &mut helper);
        let mut scaled = self.markers.iter().any(|m| m.starts_with(r"\place("));
        let aligned = self.markers.iter().any(|m| m.starts_with(r"\tex_align{"));
        let mut inline_spaces = BTreeSet::new();
        // The standard two-digit placeholder can be narrower than the
        // actual digits (e.g. 29). Keep room for page numbers after edits.
        if self.markers.iter().any(|m| m == r"\pageref") {
            if let Some(doc) = &self.layout.js {
                let [r, g, b] = if self.layout.custom_head {
                    doc.link
                } else {
                    [0; 3]
                };
                helper.push_str(&format!("my tex_page name = color(page_slot \"888\" name,rgb {{red:{r},green:{g},blue:{b}}})\n"));
            } else {
                helper.push_str(if self.layout.custom_head {
                "my tex_page name = color(with_size(page_slot \"888\" name, 8), rgb {red:34,green:92,blue:143})\n"
            } else {
                "my tex_page name = page_slot \"8888\" name\n"
            });
            }
        }
        let pictures = self.markers.iter().any(|s| s.starts_with(r"\tex_pic{"));
        if pictures {
            helper.push_str("my tex_pic(d: _ -> [typography] rows) = with_size(fragment d,10)\n");
        }
        if pictures
            || self.layout.rule.is_some()
            || self.layout.theme.is_some()
            || self
                .markers
                .iter()
                .any(|s| s.starts_with(r"\drawing(") || s.starts_with(r"\tex_hrule("))
        {
            changes.push(Change{start:0,end:0,insert:"use std::mark::drawing::*\nuse std::mark::diagram::{*, box_node, connect, vector}\n".into()});
        }
        self.layout
            .style(old, &reply["map"], &self.markers, &mut changes, &mut helper);
        if self.markers.iter().any(|m| m.starts_with(r"\tex_size")) {
            helper.push_str("my tex_size(n: int, d: _ -> [typography] phrase) = with_size(d(paper {site:\"\",}), n)\n");
        }
        if self.markers.iter().any(|m| m.starts_with(r"\tex_strong")) {
            helper.push_str("my tex_strong(d: _ -> [typography] phrase) = with_family(d(paper {site:\"\",}), faces(heavy=1,1))\n");
        }
        if self.markers.iter().any(|m| m == r"\tex_italic[") {
            helper.push_str(
                "my tex_italic(d: _ -> [typography] phrase) = with_body(d(paper {site:\"\",}), 2)\n",
            );
        }
        if self.markers.iter().any(|m| m == r"\tex_sans[") {
            helper.push_str(
                "my tex_sans(d: _ -> [typography] phrase) = with_body(d(paper {site:\"\",}), 10)\n",
            );
        }
        if self.markers.iter().any(|m| m.starts_with(r"\tex_char")) {
            helper.push_str("my tex_char(s: str) = (paper {site:\"\",}).render_inline s\n");
        }
        if self.markers.iter().any(|m| m.starts_with(r"\tex_code")) {
            helper.push_str(if self.slides {
                "my tex_code(s: str) = with_size((paper {site:\"\",}).render_inline s,7)\n"
            } else {
                "my tex_code(s: str) = with_size((paper {site:\"\",}).render_inline s,9)\n"
            });
        }
        if !helper.is_empty() {
            let at = old
                .find("my tex_literal")
                .context("Missing Yumark declarations")?;
            changes.push(Change {
                start: at,
                end: at,
                insert: helper,
            });
        }
        if let Some(name) = bib {
            if let Some(at) = old.find("my tex_books = [\n") {
                let end = at + old[at..].find("\n]\n").context("Invalid bibliography")? + 3;
                changes.push(Change {
                    start: at,
                    end,
                    insert: format!("my tex_books = {}\n", serde_json::to_string(name)?),
                });
            }
        }
        // Spell math atoms, never quoted text, editorial notes or failed formulas.
        for kind in ["definitions", "formulas"] {
            for formula in reply["map"]["math"][kind].as_array().into_iter().flatten() {
                if formula["reason"].is_string() {
                    continue;
                }
                let start = formula["yu_start"]
                    .as_u64()
                    .context("Missing formula start")? as usize;
                let end = formula["yu_end"].as_u64().context("Missing formula end")? as usize;
                let formula = old.get(start..end).context("Invalid formula range")?;
                if self.layout.custom_head && formula.chars().count() <= 192 {
                    for (offset, _) in formula.match_indices('\u{e000}') {
                        inline_spaces.insert(start + offset);
                    }
                }
                if !self.slides
                    && self.layout.js.is_none()
                    && !aligned
                    && !self.layout.roomy
                    && formula.starts_with("$$")
                    && formula.ends_with("$$")
                    && formula.chars().count() >= 115
                    && old[..start].ends_with("\n\n")
                    && old[end..].starts_with("\n\n")
                {
                    changes.push(Change {
                        start,
                        end: start,
                        insert: format!(
                            "\\tex_fit({}){{\n\n",
                            if self.layout.custom_head { 9 } else { 8 }
                        ),
                    });
                    changes.push(Change {
                        start: end + 1,
                        end: end + 1,
                        insert: "\n}\n".into(),
                    });
                    scaled = true;
                }
                let mut quoted = false;
                for (pos, c) in old
                    .get(start..end)
                    .context("Invalid formula range")?
                    .char_indices()
                {
                    if c == '"' {
                        quoted = !quoted;
                    }
                    if c.is_ascii() || quoted {
                        continue;
                    }
                    let Some(mut insert) = fuzukue_v3::math::spelling(c) else {
                        continue;
                    };
                    let at = start + pos;
                    let end = at + c.len_utf8();
                    let adjacent = |ch: char| {
                        ch.is_alphanumeric()
                            || ch == '∗'
                            || !ch.is_ascii() && fuzukue_v3::math::spelling(ch).is_some()
                    };
                    if old[..at].ends_with(|c: char| c.is_ascii_alphabetic())
                        || old[..at].ends_with('/') && c == '∗'
                    {
                        insert.insert(0, ' ');
                    }
                    if old[end..].starts_with(adjacent)
                        || old[end..].starts_with('(') && !insert.ends_with(')')
                    {
                        insert.push(' ');
                    }
                    changes.push(Change {
                        start: at,
                        end,
                        insert,
                    });
                }
            }
        }
        if scaled && !old.contains("my tex_fit(") {
            let at = old
                .find("my tex_literal")
                .context("Missing article helpers")?;
            changes.push(Change {
                start: at,
                end: at,
                insert:
                    "my tex_fit(n: int, d: _ -> [typography] rows) = with_size(fragment d, n)\n"
                        .into(),
            });
        }
        if self.claims > 0 {
            // In a fragment a colon label on a theorem is parsed as
            // another document argument. Pass its ref option by name.
            for item in reply["map"]["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["kind"] == "lemma")
            {
                let start = item["yu_start"].as_u64().context("Missing lemma start")? as usize;
                if let Some((label, body)) = old[start..]
                    .strip_prefix(r"\lemma:")
                    .and_then(|s| s.split_once('{'))
                    .filter(|(s, _)| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
                {
                    changes.push(Change {
                        start: start + r"\lemma".len(),
                        end: old.len() - body.strip_prefix('\n').unwrap_or(body).len(),
                        insert: format!(r#"(ref="{label}"){{"#),
                    });
                }
            }
        }
        let mut seen = vec![false; self.markers.len()];
        let mut literals = old
            .match_indices("\\tex_literal(\"")
            .map(|(at, prefix)| {
                let start = at + prefix.len();
                start..start + old[start..].find("\")").unwrap_or(old.len() - start)
            })
            .peekable();
        for (at, _) in old.match_indices('\u{e000}') {
            let tail = &old[at + '\u{e000}'.len_utf8()..];
            let (id, rest) = tail
                .split_once('\u{e001}')
                .context("Broken generated token")?;
            let id = id.parse::<usize>()?;
            let insert = self
                .markers
                .get(id)
                .context("Unexpected generated token")?
                .clone();
            ensure!(
                !std::mem::replace(&mut seen[id], true),
                "Repeated generated token"
            );
            // A rejected formula lives inside a Yulang string. Never put
            // control sequences from a syntax marker into that string.
            while literals.peek().is_some_and(|r| r.end <= at) {
                literals.next();
            }
            let in_literal = literals.peek().is_some_and(|range| range.contains(&at));
            if self.numbering.links.contains(&id) {
                let value = numbers.get(&insert).cloned().unwrap_or(insert);
                changes.push(Change {
                    start: at,
                    end: old.len() - rest.len(),
                    insert: value,
                });
                continue;
            }
            if matches!(
                insert.as_str(),
                r"\pageref" | r"\tex_number" | r"\tex_paren"
            ) {
                // The normalized link is a plain \ref while its original
                // display convention travels in the preceding marker. Keep
                // the convention even if no live destination was found.
                const MISSING: &str = r#"\tex_unresolved("ref","#;
                if !in_literal && rest.starts_with(MISSING) && insert != r"\tex_number" {
                    let kind = if insert == r"\tex_paren" {
                        "eqref"
                    } else {
                        "pageref"
                    };
                    changes.push(Change {
                        start: at,
                        end: old.len() - rest.len() + MISSING.len(),
                        insert: format!(r#"\tex_unresolved("{kind}","#),
                    });
                    continue;
                }
                let resolved = !in_literal && rest.starts_with(r"\ref:");
                changes.push(Change {
                    start: at,
                    end: old.len() - rest.len() + if resolved { r"\ref".len() } else { 0 },
                    insert: if resolved {
                        if insert == r"\pageref" {
                            r"\tex_page".into()
                        } else {
                            insert
                        }
                    } else {
                        String::new()
                    },
                });
                continue;
            }
            let insert = if self.breakable_gaps.contains(&id) && !inline_spaces.contains(&at) {
                " \\ ".to_owned()
            } else {
                insert
            };
            // The generic proof parser folds paragraph separators into
            // spaces. Restore boundaries for structural layout commands.
            let standalone = [
                r"\tex_start(",
                r"\tex_appendix(",
                r"\tex_space(",
                r"\tex_body(",
                r"\tex_hrule(",
                r"\tex_other(",
                r"\tex_newpage(",
            ]
            .iter()
            .any(|prefix| insert.starts_with(prefix));
            let insert = if !in_literal
                && (standalone
                    || insert.starts_with(r"\tex_align{")
                    || insert.starts_with(r"\tex_items("))
            {
                let before = if old[..at].trim_end_matches([' ', '\t']).ends_with("\n\n") {
                    ""
                } else {
                    "\n\n"
                };
                let after =
                    if standalone && !rest.trim_start_matches([' ', '\t']).starts_with("\n\n") {
                        "\n\n"
                    } else {
                        ""
                    };
                format!("{before}{insert}{after}")
            } else if !in_literal
                && matches!(insert.as_str(), "1. " | "- ")
                && rest.trim_start().starts_with("$$")
            {
                // An item can consist solely of a display. Give the native
                // list marker a zero-width inline body before that display.
                format!("{insert}\\glue(0)")
            } else {
                insert
            };
            let insert = if in_literal {
                insert.replace('\\', r"\\").replace('"', r"\u{22}")
            } else {
                insert
            };
            let quoted = old[..at].ends_with('"')
                && rest.starts_with('"')
                && !old[..at].ends_with("\\tex_literal(\"");
            changes.push(Change {
                start: at - usize::from(quoted),
                end: old.len() - rest.len() + usize::from(quoted),
                insert,
            });
        }
        ensure!(
            seen.into_iter().all(|found| found),
            "変換中に装飾の位置を特定できませんでした"
        );
        // A leading "(" or "1. " needs escaping only at a block boundary.
        // In a slide heading and after a bullet it is ordinary text.
        for (at, _) in old.match_indices("\\tex_literal(\"") {
            let body = &old[at + "\\tex_literal(\"".len()..];
            if let Some((text, _)) = body.split_once("\")") {
                if text.is_empty()
                    || text.contains([
                        '\\', '"', '$', '[', ']', '{', '}', '#', '%', '*', '/', '\u{e000}',
                    ])
                {
                    continue;
                }
                let end = old.len() - body.len() + text.len() + 2;
                if old[..at].ends_with("\\slide[")
                    || old[..at].ends_with("• ")
                    || old[..at].ends_with("． ")
                {
                    changes.push(Change {
                        start: at,
                        end,
                        insert: text.into(),
                    });
                } else if let Some((n, label)) = text.split_once(". ") {
                    if n.parse::<usize>().is_ok() && !label.is_empty() {
                        changes.push(Change {
                            start: at,
                            end,
                            insert: format!("{n}． {label}"),
                        });
                    }
                }
            }
        }
        changes.sort_by_key(|c| (c.start, c.end));
        if changes.is_empty() {
            return Ok(());
        }
        let mut source = String::new();
        let mut last = 0;
        let mut delta = Vec::new();
        for c in changes {
            source.push_str(
                old.get(last..c.start)
                    .context("Overlapping generated syntax")?,
            );
            source.push_str(&c.insert);
            last = c.end;
            delta.push((last, source.len() as isize - last as isize));
        }
        source.push_str(&old[last..]);
        if let Some(path) = bib.filter(|_| nocite && !old.contains("my tex_books = [\n")) {
            if self.slides {
                source.push_str("\n\n\\slide[References]{");
            }
            source.push_str(&format!(
                "\n\n\\bibliography({})\n",
                serde_json::to_string(path)?
            ));
            if self.slides {
                source.push_str("}\n");
            }
        }
        let shift = |v: &mut Value| -> Result<()> {
            let byte = v.as_u64().context("Invalid source map offset")? as usize;
            let n = delta.partition_point(|(end, _)| *end <= byte);
            if n > 0 {
                *v = json!(byte
                    .checked_add_signed(delta[n - 1].1)
                    .context("Invalid shifted offset")?);
            }
            Ok(())
        };
        let spans = |v: &mut Value| -> Result<()> {
            shift(&mut v["yu_start"])?;
            shift(&mut v["yu_end"])
        };
        let map = &mut reply["map"];
        let mut bytes = Vec::new();
        for block in map["items"].as_array_mut().context("Missing items")? {
            spans(block)?;
            for key in ["start", "end", "yu_start", "yu_end"] {
                bytes.extend_from_slice(
                    &block[key]
                        .as_u64()
                        .context("Invalid map span")?
                        .to_be_bytes(),
                );
            }
            let i = block["yu_start"].as_u64().unwrap() as usize;
            let j = block["yu_end"].as_u64().unwrap() as usize;
            if let Some(reasons) = block["review"].as_array_mut() {
                if !source[i..j].contains("\\tex_literal(") {
                    reasons.retain(|v| v != "literal TeX");
                }
            }
            if bib.is_some() {
                if let Some(reasons) = block["review"].as_array_mut() {
                    reasons.retain(|v| v != "bibliography placeholder");
                }
            }
        }
        map["spans_revision"] = json!(stamp(bytes));
        if let Some(math) = map.get_mut("math") {
            for kind in ["definitions", "formulas"] {
                for f in math[kind].as_array_mut().context("Invalid math map")? {
                    spans(f)?;
                    for u in f["uses"].as_array_mut().context("Invalid macro use")? {
                        spans(u)?;
                    }
                }
            }
            math.as_object_mut()
                .context("Invalid math index")?
                .remove("revision");
            math.sort_all_objects();
            math["revision"] = json!(stamp(math.to_string()));
        }
        map["draft"]["source"] = json!(source);
        map["draft"]["revision"] = json!(stamp(&source));
        reply["source"] = json!(source);
        Ok(())
    }
}
