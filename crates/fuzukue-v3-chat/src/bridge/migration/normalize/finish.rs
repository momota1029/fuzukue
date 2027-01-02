mod arguments;
mod indent;
mod literals;
mod styles;
use super::*;
use fuzukue_v3::stamp;
use serde_json::{json, Value};

pub(super) struct Change {
    pub start: usize,
    pub end: usize,
    pub insert: String,
}
enum Pass<'a> {
    Delimit,
    Expand { suffix: &'a str, bibliography: bool },
    Indent,
}

impl Document {
    /// Apply generated syntax and rebase *all* nested Yumark spans. Keep
    /// half-open UTF-8 ranges usable by the independent --check-map reader.
    pub fn finish(&mut self, reply: &mut Value, bib: Option<&str>) -> Result<()> {
        self.delimit_arguments(reply)?;
        self.resolve_links(&reply["map"]);
        let old = reply["source"].as_str().context("Missing draft")?;
        let mut changes = Vec::new();
        let numbers = self.numbering.resolve(
            old,
            &reply["map"],
            &self.text[..self.preamble_end],
            &self.layout,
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
            "brack",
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
        if self.alternatives_used {
            helper.push_str("my second_version = false\nmy alternate_text(a: _ -> [typography] phrase, b: _ -> [typography] phrase) =\n    if second_version: in_text b else: in_text a\n\n");
        }
        let nocite = self.markers.iter().any(|m| m.starts_with(r"\nocite("));
        for (command, name) in &self.stacks {
            helper.push_str(&format!("my {name} = {command}\n"));
        }
        for (name, command) in &self.local_styles {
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
            self.day = Some(day);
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
        self.statements.apply(
            old,
            &reply["map"],
            &mut changes,
            &mut helper,
            self.layout.ams.is_some() || self.layout.js.is_some(),
        );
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
        if let Some(at) = old
            .find("use std::mark::print::*")
            .filter(|_| self.markers.iter().any(|s| s.starts_with(r"\anchor(")))
        {
            let start = at + "use std::mark::print::".len();
            changes.push(Change {
                start,
                end: start + 1,
                insert: "{*, anchor}".into(),
            });
        }
        if pictures
            || !self.stacks.is_empty()
            || self.qr.count > 0
            || self.layout.rule.is_some()
            || self.layout.ink.is_some()
            || self.layout.theme.is_some()
            || self.markers.iter().any(|s| {
                s.starts_with(r"\drawing(")
                    || s.starts_with(r"\framed_plot(")
                    || s.starts_with(r"\horizontal_rule(")
                    || (s.starts_with(r"\place(") || s.starts_with(r"\overlay("))
                        && s.contains(r"\drawing(")
            })
        {
            changes.push(Change{start:0,end:0,insert:"use std::mark::drawing::*\nuse std::mark::diagram::{*, box_node, connect, vector}\n".into()});
        }
        if self.markers.iter().any(|s| s.starts_with(r"\framed_plot(")) {
            let mut insert = String::from("use std::mark::plot::*\n");
            let math: Vec<_> = ["exponential", "square"]
                .into_iter()
                .filter(|f| {
                    self.markers
                        .iter()
                        .any(|s| s.starts_with(r"\framed_plot(") && s.contains(&format!("{f}(")))
                })
                .collect();
            if !math.is_empty() {
                insert.push_str(&format!(
                    "use std::stats::numeric::{{{}}}\n",
                    math.join(", ")
                ));
            }
            changes.push(Change {
                start: 0,
                end: 0,
                insert,
            });
        }
        if !self.slides
            && self.layout.js.is_none()
            && self
                .markers
                .iter()
                .any(|s| s.starts_with(r"\table(") || s.starts_with(r"\table["))
        {
            let mut names = vec!["*", "table", "row", "cells", "cell"];
            for (marker, name) in [
                (r"\aligned_cell(", "aligned_cell"),
                (r"\column_style(", "column_style"),
                (r"\multicolumn(", "multicolumn"),
            ] {
                if self.markers.iter().any(|s| s.starts_with(marker)) {
                    names.push(name);
                }
            }
            names.push("shortstack");
            changes.push(Change {
                start: 0,
                end: 0,
                insert: format!("use std::mark::tabular::{{{}}}\n", names.join(", ")),
            });
        }
        if self.markers.iter().any(|s| s.starts_with(r"\sketch")) {
            let mut names = vec!["*", "sketch"];
            for key in [
                "segment",
                "join_pin",
                "vertical_at",
                "tcy",
                "panel",
                "brace_line",
                "ring",
                "oval",
                "quadratic",
                "cubic",
                "plot",
                "ribbon",
                "pin",
                "block_at",
                "pin_line",
                "next_to",
                "on_connector",
                "connector",
            ] {
                if self.markers.iter().any(|s| {
                    s.strip_prefix('\\').is_some_and(|v| {
                        v.strip_prefix(key)
                            .is_some_and(|t| t.starts_with(['(', '[', '{']))
                    })
                }) {
                    names.push(key);
                }
            }
            changes.push(Change {
                start: 0,
                end: 0,
                insert: format!("use std::mark::sketch::{{{}}}\n", names.join(", ")),
            });
        }
        if self.markers.iter().any(|s| s.starts_with(r"\commute")) {
            changes.push(Change {
                start: 0,
                end: 0,
                insert: "use std::mark::cd::{*, commute, object, morphism, between, edge, arrow_label}\n".into(),
            });
        }
        if !self.slides
            && self.layout.js.is_none()
            && self.layout.ams.is_none()
            && self.markers.iter().any(|s| {
                [
                    r"\newpage(",
                    r"\clearpage(",
                    r"\thispagestyle(",
                    r"\vskip(",
                    r"\vspace(",
                ]
                .iter()
                .any(|name| s.starts_with(name))
            })
        {
            changes.push(Change {
                start: 0,
                end: 0,
                insert: "use std::mark::page::*\n".into(),
            });
        }
        self.layout
            .style(old, &reply["map"], &self.markers, &mut changes, &mut helper);
        // Select the formatter on the bibliography call. The bibliography
        // and field citations still share a single, editable database.
        let named;
        let bibliography = if let Some(style) = self.bib_style {
            named = if style == "amsplain"
                && self.layout.ams.is_some()
                && self.macros.contains_key("bysame")
            {
                // Some journals require an explicit name for repeated
                // authors. Preserve the tie between initials and surname.
                let (arity, body) = &self.macros["bysame"];
                let label = body.trim();
                if *arity == 0
                    && !label.is_empty()
                    && !label.contains(['\\', '{', '}', '$', '#', '&', '_', '^', '\t', '\r', '\n'])
                {
                    let label = serde_json::to_string(&label.replace('~', "\u{a0}"))?;
                    format!(r#"\bibtex(bysame={label}, "{style}", "#)
                } else {
                    self.notes.insert(
                        r"\bysame の再定義を解釈できないため、amsplain の標準の横線を使用".into(),
                    );
                    format!(r#"\bibtex("{style}", "#)
                }
            } else {
                format!(r#"\bibtex("{style}", "#)
            };
            named.as_str()
        } else if self.layout.js.as_ref().map_or_else(
            || self.layout.ams.is_some() || !old.chars().any(jsclasses::japanese),
            |js| js.english,
        ) {
            r"\bibliography_as(english_reference, "
        } else {
            r"\bibliography("
        };
        if let Some(name) = bib {
            let file = serde_json::to_string(name)?;
            let references = if self.bib_fields.is_empty() {
                format!("my references = {file}\n")
            } else {
                format!("my references = read_bib({file})\n")
            };
            if let Some(at) = old.find("my references = [\n") {
                let end = at + old[at..].find("\n]\n").context("Invalid bibliography")? + 3;
                changes.push(Change {
                    start: at,
                    end,
                    insert: references,
                });
                let call = r"\bibliography(references)";
                if bibliography != r"\bibliography(" {
                    if let Some(at) = old.rfind(call) {
                        changes.push(Change {
                            start: at,
                            end: at + r"\bibliography(".len(),
                            insert: bibliography.into(),
                        });
                    }
                }
            } else if !self.bib_fields.is_empty() {
                helper.push_str(&references);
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
                    && self.layout.ams.is_none()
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
        let live = self
            .numbering
            .math_links(old, &reply["map"], self, &mut changes);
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
            if let Some((cmd, options)) = insert
                .strip_prefix("title-argument:")
                .and_then(|s| s.split_once(':'))
            {
                // The next item owns the inline title and all its math spans.
                // Replace just the heading record, up to that exact boundary.
                let start = old[..at].rfind('\n').map_or(0, |n| n + 1);
                let prefix = old[start..at].trim_end();
                let suffix = prefix.trim_start_matches('#');
                ensure!(
                    prefix.len() > suffix.len() && !in_literal,
                    "Missing generated title"
                );
                let mut args = options.to_owned();
                if let Some(key) = suffix.strip_prefix(':') {
                    if !args.is_empty() {
                        args.push_str(", ");
                    }
                    args.push_str(&format!("ref={}", serde_json::to_string(key)?));
                }
                let args = if args.is_empty() {
                    String::new()
                } else {
                    format!("({args})")
                };
                changes.push(Change {
                    start,
                    end: old.len() - rest.trim_start_matches('\n').len(),
                    insert: format!("\\{cmd}_title{args}["),
                });
                continue;
            }
            if let Some(&form) = self.numbering.links.get(&id) {
                if live.contains(&at) {
                    continue;
                }
                let value = if let Some(caption) = self.numbering.captions.get(&id) {
                    caption.clone()
                } else if let Some(value) = numbers.get(&insert) {
                    if form == numbering::MathLink::EqRef {
                        value.clone()
                    } else {
                        value
                            .strip_prefix('(')
                            .and_then(|n| n.strip_suffix(')'))
                            .unwrap_or(value)
                            .to_owned()
                    }
                } else {
                    insert
                };
                changes.push(Change {
                    start: at,
                    end: old.len() - rest.len(),
                    insert: value,
                });
                continue;
            }
            if matches!(
                insert.as_str(),
                r"\pageref"
                    | r"\page_number"
                    | r"\number_ref"
                    | r"\plain_ref"
                    | r"\paren_ref"
                    | r"\Cref"
                    | r"\cref"
            ) {
                // The normalized link is a plain \ref while its original
                // display convention travels in the preceding marker. Keep
                // the convention even if no live destination was found.
                if let Some((insert, span)) = self
                    .crossrefs
                    .group(id, &insert, rest)
                    .filter(|_| !in_literal)
                {
                    changes.push(Change {
                        start: at,
                        end: old.len() - rest.len() + span,
                        insert,
                    });
                    continue;
                }
                const MISSING: &str = r#"\missing("ref","#;
                if !in_literal
                    && rest.starts_with(MISSING)
                    && matches!(
                        insert.as_str(),
                        r"\pageref" | r"\page_number" | r"\paren_ref"
                    )
                {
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
                // Beamer identifies page and equation numbers itself.
                // For starred commands, replace the resolved command only,
                // keeping its target and the distinction from linked numbers.
                let command = match insert.as_str() {
                    r"\page_number" if rest.starts_with(r"\page_ref:") => r"\page_ref",
                    r"\plain_ref" if rest.starts_with(r"\number_ref:") => r"\number_ref",
                    _ => r"\ref",
                };
                let resolved = !in_literal
                    && rest
                        .strip_prefix(command)
                        .is_some_and(|s| s.starts_with(':'));
                changes.push(Change {
                    start: at,
                    end: old.len() - rest.len() + if resolved { command.len() } else { 0 },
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
                r"\qed_here(",
                r"\heading_break(",
                r"\runin(",
                r"\noindent(",
                r"\need_lines(",
                r"\enlarge_page(",
                r"\end_size(",
                r"\clearpage(",
                r"\new_paragraph(",
                r"\frontmatter(",
                r"\mainmatter(",
                r"\backmatter(",
                r"\cell(",
                r"\aligned_cell(",
                r"\column_style(",
                r"\multicolumn(",
                r"\shortstack(",
                r"\vspace(",
                r"\vskip(",
                r"\smallskip(",
                r"\medskip(",
                r"\bigskip(",
                r"\appendix(",
                r"\body_size(",
                r"\body_font(",
                r"\hrule(",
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
                && (insert == "- "
                    || insert
                        .strip_suffix(". ")
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
                && (rest.trim_start().starts_with("$$")
                    || self
                        .markers
                        .get(id + 1)
                        .is_some_and(|v| v.starts_with("\n\n\\textcolor("))
                        && rest
                            .trim_start()
                            .starts_with(&format!("\u{e000}{}\u{e001}", id + 1)))
            {
                // An item can consist solely of a display. Give the native
                // list marker a zero-width inline body before that display.
                format!("{insert}\\glue(0)")
            } else {
                insert
            };
            // A theorem or proof may have folded every original blank
            // line into a space. Keep the list wrapper, each item and
            // its closing brace on separate block boundaries.
            let insert = if !in_literal
                && self.list_boundaries.contains(&id)
                && !old[..at].trim_end_matches([' ', '\t']).ends_with("\n\n")
            {
                format!("\n\n{insert}")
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
            // Restoring punctuation can create a new argument list
            // across two markers, e.g. \space before a parenthesis or
            // \inst after a styled author. Separate it at the boundary.
            let insert = if insert == "("
                && !in_literal
                && (changes
                    .last()
                    .is_some_and(|c| c.end == at && c.insert.ends_with([')', ']']))
                    || old[..at].ends_with(r#"")"#)
                        && [r#"\missing(""#, r#"\literal(""#, r#"\bib(""#]
                            .iter()
                            .any(|prefix| {
                                old[..at].rsplit_once(prefix).is_some_and(|(_, tail)| {
                                    tail.ends_with(r#"")"#) && !tail[..tail.len() - 2].contains(')')
                                })
                            }))
            {
                ";(".into()
            } else {
                insert
            };
            let mut insert = insert;
            // Inline markers such as \citation("..."), \thinspace() or
            // the closing ] of \citations[...] precede literal punctuation.
            // A trailing ':' would otherwise open a new indented argument.
            // A literal ';' immediately following the command would itself
            // be consumed as its terminator. Keep that punctuation in prose.
            if !quoted
                && !in_literal
                && (rest.starts_with(';') || rest.trim_start_matches([' ', '\t']).starts_with(':'))
                && (matches!(insert.as_str(), "]" | "}")
                    || insert.starts_with('\\') && insert.ends_with([')', ']', '}']))
            {
                insert.push(';');
            }
            if quoted && !in_literal && !insert.trim().is_empty() {
                if insert.starts_with(' ') && old[..at - 1].ends_with(['(', '[', ' ', '\n']) {
                    insert.remove(0);
                }
                // TeX discards spaces before a temporary text atom. When
                // its quotes disappear, keep e.g. \qquad\left. as wide lr(.
                // A preceding Unicode spelling already ends in a separator.
                if insert.starts_with(char::is_alphabetic)
                    && old[..at - 1].ends_with(|c: char| {
                        c.is_alphanumeric()
                            && (c.is_ascii() || fuzukue_v3::math::spelling(c).is_none())
                    })
                {
                    insert.insert(0, ' ');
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
            if self.slides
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
            let mut start = at - usize::from(quoted);
            if quoted && !in_literal && matches!(insert.as_str(), "multline(" | "gather(") {
                // A multline has one group header even without a number.
                // Labelled equations already have $$:name on the first line.
                let header = old[..start].trim_end();
                if header.ends_with("$$") {
                    start = header.len();
                    let opening = if insert == "multline(" { ":\n" } else { "\n" };
                    insert.insert_str(0, opening);
                }
            }
            changes.push(Change {
                start,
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
        let mut settings = self.crossrefs.settings(&self.macros);
        settings.extend(self.statements.prefix_settings());
        settings.extend(self.layout.link_colors.iter().cloned());
        settings.extend(self.layout.bookmarks.iter().cloned());
        if !settings.is_empty() && header.len() < old.len() {
            let at = header.len() + "\n...\n".len();
            changes.push(Change {
                start: at,
                end: at,
                insert: format!("\n{}\n", settings.join("\n\n")),
            });
        }
        if self.slides {
            styles::block_sizes(old, &mut changes);
        }
        if native || self.layout.frames.values().any(|f| f.fraction.is_some()) {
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
        styles::boxes(header, &mut changes, &mut helper, &self.box_names);
        styles::badges(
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
        let mut suffix = String::new();
        if let Some(path) = bib.filter(|_| {
            (nocite || !self.bib_fields.is_empty()) && !old.contains("my references = [\n")
        }) {
            if self.slides {
                suffix.push_str(if native {
                    "\n\n\\frame[References]{"
                } else {
                    "\n\n\\slide[References]{"
                });
            }
            suffix.push_str(&format!(
                "\n\n{bibliography}{})\n",
                if self.bib_fields.is_empty() {
                    serde_json::to_string(path)?
                } else {
                    "references".into()
                }
            ));
            if self.slides {
                suffix.push_str("}\n");
            }
        }
        if !self.bib_fields.is_empty() {
            let mut keys = self.bib_fields.clone();
            keys.extend(
                reply["map"]["citation_keys"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned),
            );
            reply["map"]["citation_keys"] = json!(keys);
        }
        Self::rewrite(
            reply,
            changes,
            Pass::Expand {
                suffix: &suffix,
                bibliography: bib.is_some(),
            },
        )?;
        let source = reply["source"].as_str().context("Missing draft")?;
        let mut changes = indent::manuscript(source, &reply["map"])?;
        numbering::anonymous_groups(source, &reply["map"], &mut changes);
        Self::rewrite(reply, changes, Pass::Indent)?;
        // A nested display gets its final margin only after its enclosing
        // block is indented. Its rows share that margin on continuation.
        let source = reply["source"].as_str().context("Missing draft")?;
        let changes = indent::spacing(source, &reply["map"]);
        Self::rewrite(reply, changes, Pass::Indent)?;
        literals::record(reply);
        Ok(())
    }

    fn rewrite(reply: &mut Value, mut changes: Vec<Change>, pass: Pass<'_>) -> Result<()> {
        let (suffix, bibliography) = match pass {
            Pass::Expand {
                suffix,
                bibliography,
            } => (suffix, bibliography),
            Pass::Delimit | Pass::Indent => ("", false),
        };
        changes.sort_by_key(|c| (c.start, c.end));
        if changes.is_empty() && suffix.is_empty() {
            return Ok(());
        }
        let old = reply["source"].as_str().context("Missing draft")?;
        let mut source = String::with_capacity(old.len());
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
            delta.push((
                last,
                c.start == c.end,
                source.len() as isize - last as isize,
            ));
        }
        source.push_str(&old[last..]);
        source.push_str(suffix);
        let offset = |v: &Value, before_insert: bool| -> Result<usize> {
            let byte = v.as_u64().context("Invalid source map offset")? as usize;
            let n = delta.partition_point(|&(end, insert, _)| {
                end < byte || (end == byte && !(before_insert && insert))
            });
            byte.checked_add_signed(if n == 0 { 0 } else { delta[n - 1].2 })
                .context("Invalid shifted offset")
        };
        let shift = |v: &mut Value, before_insert: bool| -> Result<()> {
            *v = json!(offset(v, before_insert)?);
            Ok(())
        };
        let spans = |v: &mut Value| -> Result<()> {
            shift(&mut v["yu_start"], false)?;
            shift(&mut v["yu_end"], false)
        };
        let map = &mut reply["map"];
        let items = map["items"].as_array_mut().context("Missing items")?;
        let mut ranges = items
            .iter()
            .map(|item| {
                Ok((
                    offset(&item["yu_start"], false)?,
                    offset(&item["yu_end"], false)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        if matches!(pass, Pass::Indent) && !indent::delimiters(&source, &mut ranges) {
            // If several markers would have to share a single byte, keep
            // the explicit arguments and the verified ranges intact.
            return Ok(());
        }
        let mut bytes = Vec::new();
        for (block, (i, j)) in items.iter_mut().zip(ranges) {
            block["yu_start"] = json!(i);
            block["yu_end"] = json!(j);
            for key in ["start", "end", "yu_start", "yu_end"] {
                bytes.extend_from_slice(
                    &block[key]
                        .as_u64()
                        .context("Invalid map span")?
                        .to_be_bytes(),
                );
            }
            if let Some(reasons) = block["review"].as_array_mut() {
                if !source[i..j].contains("\\literal(") {
                    reasons.retain(|v| v != "literal TeX");
                }
            }
            if bibliography {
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
                        // A call ends before a label or tag inserted at its
                        // right boundary. Adjacent blocks share that boundary,
                        // so their endpoints still use the same affinity.
                        shift(&mut u["yu_start"], false)?;
                        shift(&mut u["yu_end"], true)?;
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
