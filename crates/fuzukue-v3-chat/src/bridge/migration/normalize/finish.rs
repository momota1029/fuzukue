mod styles;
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
            "align",
            "overset",
            "underset",
            "dfrac",
            "tfrac",
            "binom",
            "dbinom",
            "tbinom",
            "stackon",
            "display",
            "inline",
            "script",
            "scriptscript",
        ]
        .into_iter()
        .filter(|name| {
            !used.is_some_and(|s| s.split(',').any(|v| v.trim() == *name))
                && (*name == "stackon" && !self.stacks.is_empty()
                    || self.markers.iter().any(|s| {
                        s.trim_start().starts_with(&format!("{name}("))
                            || *name == "align" && s.starts_with(r"\align{")
                    }))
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
        let mut helper = String::new();
        let nocite = self.markers.iter().any(|m| m.starts_with(r"\nocite("));
        for (command, name) in &self.stacks {
            helper.push_str(&format!("my {name} = {command}\n"));
        }
        for (name, command) in &self.index_styles {
            helper.push_str(&format!("my {name} = {command}\n"));
        }
        let automatic_date = if self.markers.iter().any(|s| s == r"\today()") {
            let day = self
                .day
                .or_else(|| {
                    let t = std::env::var("SOURCE_DATE_EPOCH").ok()?.parse().ok()?;
                    chrono::DateTime::from_timestamp(t, 0).map(|d| d.date_naive())
                })
                .unwrap_or_else(|| chrono::Local::now().date_naive());
            let japanese = self.layout.js.as_ref().is_some_and(|j| !j.xe && !j.english);
            let date = day.format(if japanese {
                "%Y年%-m月%-d日"
            } else {
                "%B %-d, %Y"
            });
            Some(date.to_string())
        } else {
            None
        };
        self.statements
            .apply(old, &reply["map"], &mut changes, &mut helper);
        let aligned = self.markers.iter().any(|m| m.starts_with(r"\align{"));
        let mut inline_spaces = BTreeSet::new();
        // The standard two-digit placeholder can be narrower than the
        // actual digits (e.g. 29). Keep room for page numbers after edits.
        let page_command = if self.layout.custom_head {
            r"\linked_page"
        } else {
            r"\page_ref"
        };
        if self.layout.custom_head && self.markers.iter().any(|m| m == r"\pageref") {
            if let Some(doc) = &self.layout.js {
                let [r, g, b] = doc.link;
                helper.push_str(&format!("my linked_page name = color(page_slot \"888\" name,rgb {{red:{r},green:{g},blue:{b}}})\n"));
            } else {
                helper.push_str("my linked_page name = color(with_size(page_slot \"888\" name, 8), rgb {red:34,green:92,blue:143})\n");
            }
        }
        let pictures = self.markers.iter().any(|s| s.starts_with(r"\fit(10){"));
        let native = self.layout.screen.classic || self.layout.theme.is_some();
        if pictures
            || !self.stacks.is_empty()
            || self.qr.count > 0
            || self.layout.rule.is_some()
            || self.layout.theme.is_some()
            || self
                .markers
                .iter()
                .any(|s| s.starts_with(r"\drawing(") || s.starts_with(r"\horizontal_rule("))
        {
            changes.push(Change{start:0,end:0,insert:"use std::mark::drawing::*\nuse std::mark::diagram::{*, box_node, connect, vector}\n".into()});
        }
        self.layout
            .style(old, &reply["map"], &self.markers, &mut changes, &mut helper);
        if let Some(name) = bib {
            if let Some(at) = old.find("my references = [\n") {
                let end = at + old[at..].find("\n]\n").context("Invalid bibliography")? + 3;
                changes.push(Change {
                    start: at,
                    end,
                    insert: format!("my references = {}\n", serde_json::to_string(name)?),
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
                            "\\fit({}){{\n\n",
                            if self.layout.custom_head { 9 } else { 8 }
                        ),
                    });
                    changes.push(Change {
                        start: end + 1,
                        end: end + 1,
                        insert: "\n}\n".into(),
                    });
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
                    if old[..at].ends_with(|c: char| {
                        // A preceding named atom already adds its trailing
                        // separator, including alphanumeric Greek or bold text.
                        (c.is_alphanumeric()
                            && (c.is_ascii() || fuzukue_v3::math::spelling(c).is_none()))
                            || matches!(c, ')' | ']' | '"' | '\'')
                    }) || old[..at].ends_with('/') && c == '∗'
                        || old[..at].ends_with(['<', '>', '!', '=', ':', '-'])
                            && insert.starts_with(['<', '>', '!', '=', '-'])
                    {
                        insert.insert(0, ' ');
                    }
                    if old[end..].starts_with(adjacent)
                        || old[end..].starts_with(['(', '"']) && !insert.ends_with(')')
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
                    .filter(|(s, _)| {
                        !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    })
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
            .match_indices("\\literal(\"")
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
            let insert = if insert == r"\today()" {
                automatic_date.clone().context("Missing date")?
            } else {
                insert
            };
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
                r"\pageref" | r"\number_ref" | r"\paren_ref"
            ) {
                // The normalized link is a plain \ref while its original
                // display convention travels in the preceding marker. Keep
                // the convention even if no live destination was found.
                const MISSING: &str = r#"\missing("ref","#;
                if !in_literal && rest.starts_with(MISSING) && insert != r"\number_ref" {
                    let kind = if insert == r"\paren_ref" {
                        "eqref"
                    } else {
                        "pageref"
                    };
                    changes.push(Change {
                        start: at,
                        end: old.len() - rest.len() + MISSING.len(),
                        insert: format!(r#"\missing("{kind}","#),
                    });
                    continue;
                }
                let resolved = !in_literal && rest.starts_with(r"\ref:");
                changes.push(Change {
                    start: at,
                    end: old.len() - rest.len() + if resolved { r"\ref".len() } else { 0 },
                    insert: if resolved {
                        if insert == r"\pageref" {
                            page_command.into()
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
                r"\flow(",
                r"\runin(",
                r"\noindent(",
                r"\end_size(",
                r"\clearpage(",
                r"\new_paragraph(",
                r"\frontmatter(",
                r"\mainmatter(",
                r"\backmatter(",
                r"\cell(",
                r"\vspace(",
                r"\vskip(",
                r"\smallskip(",
                r"\medskip(",
                r"\bigskip(",
                r"\appendix(",
                r"\body_size(",
                r"\horizontal_rule(",
                r"\other_column(",
                r"\newpage(",
            ]
            .iter()
            .any(|prefix| insert.starts_with(prefix));
            let insert = if !in_literal
                && !native
                && (standalone || insert.starts_with(r"\align{") || insert.starts_with(r"\items("))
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
                && !old[..at].ends_with("\\literal(\"");
            // A temporary quoted math atom supplies separators for identifiers.
            // Omit them next to a delimiter or a space, including the separator
            // already supplied when a following Unicode atom gains a name.
            let mut insert = insert;
            if quoted && !in_literal && !insert.trim().is_empty() {
                if insert.starts_with(' ') && old[..at - 1].ends_with(['(', '[', ' ', '\n']) {
                    insert.remove(0);
                }
                let next = &rest[1..];
                if insert.ends_with(' ')
                    && (next.starts_with([')', ']', ',', ' ', '\n', '^', '_'])
                        || next.chars().next().is_some_and(|c| {
                            !c.is_ascii() && fuzukue_v3::math::spelling(c).is_some()
                        }))
                {
                    insert.pop();
                }
            }
            // TeX font declarations apply to text. A paragraph consisting
            // solely of a generated list boundary has no font of its own.
            // Keeping a one-paragraph size wrapper here would close the list
            // before its first item and leave an empty paragraph at the end.
            if native
                && !in_literal
                && !quoted
                && !self.table_ends.contains(&id)
                && theme::native::structural(&insert)
            {
                if let Some((prefix, tail)) = old[..at].rsplit_once(r"\fit(") {
                    if let Some((n, blank)) = tail.split_once("){") {
                        let after = rest.trim_start();
                        if n.parse::<usize>().is_ok()
                            && blank.trim().is_empty()
                            && after.starts_with('}')
                            && (prefix.ends_with("\n\n") || prefix.ends_with("{\n"))
                        {
                            // A crowded frame may already have scheduled a
                            // replacement of this very font size.
                            let digit = prefix.len() + r"\fit(".len();
                            changes.retain(|c| !(c.start == digit && c.end == digit + n.len()));
                            changes.push(Change {
                                start: prefix.len(),
                                end: old.len() - after.len() + 1,
                                insert,
                            });
                            continue;
                        }
                    }
                }
            }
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
        for (at, _) in old.match_indices("\\literal(\"") {
            let body = &old[at + "\\literal(\"".len()..];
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
        let header = old.split_once("\n...\n").map_or(old, |p| p.0);
        if native {
            styles::block_sizes(old, &mut changes);
            theme::native::group_sizes(old, &mut changes);
        }
        if let Some(theme) = self.layout.theme.as_ref().filter(|t| t.precise()) {
            styles::blocks(theme, header, &mut changes, &mut helper);
        }
        if self.slides {
            styles::sizes(
                old,
                self.layout.screen.size as u8,
                header,
                &mut changes,
                &mut helper,
            );
        }
        styles::palette(
            &self.text[..self.preamble_end],
            header,
            &mut changes,
            &mut helper,
        );
        if !helper.is_empty() {
            let at = old
                .find("use std::mark::print::*\n\n")
                .map(|at| at + "use std::mark::print::*\n\n".len())
                .context("Missing Yumark declarations")?;
            changes.push(Change {
                start: at,
                end: at,
                insert: helper,
            });
        }
        changes.sort_by_key(|c| (c.start, c.end));
        if changes.is_empty() {
            return Ok(());
        }
        let mut source = String::new();
        let mut last = 0;
        let mut delta = Vec::new();
        for c in changes {
            source.push_str(old.get(last..c.start).with_context(|| {
                format!(
                    "Overlapping generated syntax at {}..{} after {last}",
                    c.start, c.end
                )
            })?);
            source.push_str(&c.insert);
            last = c.end;
            delta.push((last, source.len() as isize - last as isize));
        }
        source.push_str(&old[last..]);
        if let Some(path) = bib.filter(|_| nocite && !old.contains("my references = [\n")) {
            if self.slides {
                source.push_str(if native {
                    "\n\n\\frame[References]{"
                } else {
                    "\n\n\\slide[References]{"
                });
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
                if !source[i..j].contains("\\literal(") {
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
