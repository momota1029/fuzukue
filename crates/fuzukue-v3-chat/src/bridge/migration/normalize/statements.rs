//! A literal \newtheorem declaration owns a counter, shares one, or
//! restarts inside a section or chapter. A marked heading remains inside
//! its first paragraph, including math and its reference destination.
use super::{finish::Change, group, jsclasses, option, BTreeMap, Document, Result};
use serde_json::Value;

#[derive(Default)]
pub(super) struct Statements {
    declarations: BTreeMap<String, (String, String)>,
    blocks: BTreeMap<usize, (String, String)>,
    variants: BTreeMap<usize, &'static str>,
}

impl Statements {
    pub(super) fn reindex(&mut self, position: impl Fn(usize) -> usize) {
        self.blocks = std::mem::take(&mut self.blocks)
            .into_iter()
            .map(|(at, v)| (position(at), v))
            .collect();
        self.variants = std::mem::take(&mut self.variants)
            .into_iter()
            .map(|(at, v)| (position(at), v))
            .collect();
    }

    pub(super) fn declare(
        &mut self,
        kind: &str,
        title: &str,
        shared: Option<&str>,
        within: Option<&str>,
        star: bool,
    ) {
        if kind.is_empty()
            || kind.len() > 64
            || !kind
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'*'))
        {
            return;
        }
        let Some(title) = jsclasses::literal(title) else {
            return;
        };
        let family = if star {
            format!("texstar-{kind}")
        } else if let Some(name) = shared {
            let Some((_, family)) = self.declarations.get(name) else {
                return;
            };
            family.clone()
        } else {
            let prefix = match within {
                None => "texdoc",
                Some("section") => "texsec",
                Some("chapter") => "texchap",
                _ => return,
            };
            format!("{prefix}-{kind}")
        };
        self.declarations.insert(kind.into(), (title, family));
    }

    pub(super) fn has(&self, kind: &str) -> bool {
        self.declarations.contains_key(kind)
    }

    pub(super) fn apply(
        &self,
        old: &str,
        map: &Value,
        changes: &mut Vec<Change>,
        out: &mut String,
    ) {
        if self.blocks.is_empty() {
            return;
        }
        out.push_str(
            r#"my tex_statement(family: str, name: str, key: str, d: _ -> [typography] rows) =
    my body = fragment d
    my face = change current() {fonts:faces(heavy=1,1),}
    my heading = span {font:face,kind:"heading",content:name,target:cite family key}
    my end = span {font:face,kind:"statement-end",content:"",target:cite "layout" "after-statement"}
    case body.items:
        [p,..rest] ->
            if p.kind == "paragraph": rows {items:[tex_label "statement" p,heading] + rest + [end],}
            else: statement family name key body
        _ -> body
"#,
        );
        if self.variants.values().any(|&v| v == "tex_caption") {
            out.push_str(
                r#"my tex_caption(family: str, name: str, key: str, d: _ -> [typography] rows) =
    my body = fragment d
    my heading = span {font:current(),kind:"heading",content:name,target:cite family key}
    case body.items:
        [p,..rest] -> rows {items:[tex_label "caption" p,heading] + rest,}
        _ -> body
"#,
            );
        }
        if self.variants.values().any(|&v| v == "tex_long_caption") {
            out.push_str(
                r#"my tex_long_caption(family: str, name: str, key: str, d: _ -> [typography] rows) =
    my body = fragment d
    my heading = span {font:current(),kind:"heading",content:name,target:cite family key}
    my sep = span {font:current(),kind:"text",content:": ",target:cite "layout" "long-separator"}
    case body.items:
        [p,..rest] -> rows {items:[tex_label "long-caption" p,heading,sep] + rest,}
        _ -> body
"#,
            );
        }
        for item in map["items"].as_array().into_iter().flatten() {
            if item["kind"] != "theorem" {
                continue;
            }
            let Some((name, family)) = item["start"]
                .as_u64()
                .and_then(|at| self.blocks.get(&(at as usize)))
            else {
                continue;
            };
            let Some(start) = item["yu_start"].as_u64().map(|i| i as usize) else {
                continue;
            };
            let Some(tail) = old.get(start..).and_then(|s| s.strip_prefix(r"\theorem")) else {
                continue;
            };
            let (key, tail) = if let Some(t) = tail.strip_prefix(':') {
                let Some((key, rest)) = t.split_once('{') else {
                    continue;
                };
                if !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    continue;
                }
                (key, rest)
            } else if let Some(t) = tail.strip_prefix('{') {
                ("", t)
            } else {
                continue;
            };
            let rest = tail.strip_prefix('\n').unwrap_or(tail);
            let variant = item["start"]
                .as_u64()
                .and_then(|at| self.variants.get(&(at as usize)))
                .copied();
            let sep = if family.starts_with("texstar-") || variant.is_some() {
                ""
            } else {
                " "
            };
            let command = variant.unwrap_or("tex_statement");
            changes.push(Change {
                start,
                end: old.len() - rest.len(),
                insert: format!(r#"\{command}("{family}","{name}{sep}","{key}"){{"#),
            });
        }
    }
}

impl Document {
    // Figures, tables and user-defined counted callouts use the same
    // live numbering pass as theorems, but keep their own native styles.
    pub(super) fn numbered_head(
        &mut self,
        variant: &'static str,
        name: &str,
        family: &str,
        key: &str,
    ) {
        self.paragraph();
        let at = self.text.len();
        self.statements.variants.insert(at, variant);
        self.statements
            .blocks
            .insert(at, (name.to_owned(), family.to_owned()));
        self.text.push_str(r"\begin{theorem}");
        if !key.is_empty() {
            self.text.push_str(&format!("\\label{{{key}}}"));
        }
    }

    pub(super) fn js_caption<'a>(
        &mut self,
        caption: &str,
        tail: &'a str,
        depth: usize,
        long: bool,
    ) -> Result<&'a str> {
        let english = self
            .layout
            .js
            .as_ref()
            .is_some_and(|js| js.settings.contains(" english=true"));
        let (kind, name) = if long || self.caption_env == Some(true) {
            ("table", if english { "Table " } else { "表" })
        } else {
            ("figure", if english { "Fig. " } else { "図" })
        };
        let within = if self.chapters { "texchap" } else { "texdoc" };
        let mut key = "";
        let mut inner = caption.to_owned();
        let mut rest = tail;
        if let Some((begin, t)) = caption.split_once(r"\label") {
            if let Some((label, t)) = group(t) {
                key = label;
                inner = format!("{begin}{t}");
            }
        } else if let Some((label, t)) = tail.trim_start().strip_prefix(r"\label").and_then(group) {
            key = label;
            rest = t;
        }
        let variant = if long {
            "tex_long_caption"
        } else {
            "tex_caption"
        };
        self.numbered_head(variant, name, &format!("{within}-{kind}"), key);
        if !long {
            // jsclasses uses a 1zw gap, measured in the small CM font's quad.
            self.emit(r"\glue(900)");
        }
        self.render(inner.trim(), depth + 1)?;
        self.text.push_str(r"\end{theorem}");
        self.paragraph();
        Ok(rest)
    }

    pub(super) fn js_qed_line(&mut self) {
        if let Some(js) = &self.layout.js {
            let stroke = js.space("0.4pt").unwrap_or(399);
            self.paragraph();
            self.emit(format!(r#"\tex_start("qed-line {stroke}")"#));
            self.paragraph();
        }
    }

    // amsthm opens a trivlist. Its heading and the QED box both belong
    // to the running text, including when a proof starts on a new line.
    pub(super) fn js_proof(&mut self, body: &str, depth: usize) -> Result<()> {
        let js = self.layout.js.as_ref().unwrap();
        let name = js.proof_name.as_deref().unwrap_or("Proof");
        let (heading, body) = option(body).unwrap_or((name, body));
        let heading = heading.trim().to_owned();
        let body = body.trim();
        let top = js.space("6pt").unwrap_or(5978);
        // amsthm sets the heading and its final period in italics,
        // then inserts \labelsep in the normal body font.
        let dot = !heading.ends_with(['.', '!', '?']);
        let gap = js
            .space(if js.xe { "5pt" } else { "0.5zw" })
            .zip(js.space("1em"))
            .map_or(500, |(space, em)| (1000 * space + em / 2) / em.max(1));
        self.paragraph();
        self.emit(format!(r#"\tex_start("proof {top}")"#));
        self.paragraph();
        self.emit(r"\tex_italic[");
        if !heading.is_empty() {
            self.render_title(&heading, depth + 1)?;
        }
        if dot {
            self.emit(r#"\tex_char(".")"#);
        }
        self.emit("]");
        self.emit(format!(r"\glue({gap})"));
        let leading = body
            .strip_prefix(r"\begin")
            .and_then(group)
            .filter(|(kind, _)| matches!(*kind, "enumerate" | "itemize"))
            .and_then(|(kind, tail)| super::lists::Items::read(self, kind, tail));
        if let Some((mut list, rest)) = leading {
            list.lead(self, depth, true)?;
            self.paragraph();
            list.write(self, depth, 1)?;
            self.render(rest.trim(), depth + 1)?;
        } else {
            self.render(body, depth + 1)?;
        }
        if !body.contains(r"\qedhere") {
            if body.ends_with(r"\end{itemize}") || body.ends_with(r"\end{enumerate}") {
                // A list returns to vertical mode, so the final box
                // starts a fresh line at the full proof width.
                self.paragraph();
                self.emit(r#"\tex_start("qed-row")"#);
                self.paragraph();
            }
            self.emit(r"\tex_qed()");
        }
        self.paragraph();
        self.emit(format!(r#"\tex_start("after-proof {top}")"#));
        self.paragraph();
        Ok(())
    }

    pub(super) fn js_statement<'a>(
        &mut self,
        kind: &str,
        tail: &'a str,
        depth: usize,
    ) -> Result<Option<&'a str>> {
        let Some((body, after)) = tail.split_once(&format!("\\end{{{kind}}}")) else {
            return Ok(None);
        };
        if body.contains(&format!("\\begin{{{kind}}}")) {
            return Ok(None);
        }
        let (title, body) = option(body).unwrap_or(("", body));
        let (key, body) = body
            .trim_start()
            .strip_prefix(r"\label")
            .and_then(group)
            .unwrap_or(("", body));
        let body = self.crossrefs.after_aliases(key, body);
        self.paragraph();
        self.statements
            .blocks
            .insert(self.text.len(), self.statements.declarations[kind].clone());
        self.text.push_str(r"\begin{theorem}");
        if !key.is_empty() {
            self.text.push_str(&format!("\\label{{{key}}}"));
        }
        if !title.trim().is_empty() {
            if self.layout.js.as_ref().is_some_and(|j| j.xe) {
                // amsthm sets the leading space in the bold head font.
                self.emit(r"\glue(383)");
                self.emit(r#"\tex_char("(")"#);
            } else {
                self.emit(r#"\tex_char(" (")"#);
            }
            self.render_title(title, depth + 1)?;
            self.emit(r#"\tex_char(")")"#);
        }
        self.emit(r"\tex_strong[.]");
        let gap = self
            .layout
            .js
            .as_ref()
            .and_then(|js| js.space("5pt").zip(js.space("1em")))
            .map_or(500, |(space, em)| (1000 * space + em / 2) / em.max(1));
        self.emit(format!("\\glue({gap})"));
        // A numbered display has a separate anchor. Preserve its number
        // and link even when it is the first element of the proof.
        let body = body.trim();
        let leading = body
            .strip_prefix(r"\begin")
            .and_then(group)
            .filter(|(kind, _)| matches!(*kind, "enumerate" | "itemize"))
            .and_then(|(kind, tail)| super::lists::Items::read(self, kind, tail));
        if let Some((mut list, rest)) = leading {
            self.emit(r"\glue(200)");
            list.lead(self, depth, false)?;
            self.text.push_str(r"\end{theorem}");
            self.paragraph();
            list.write(self, depth, 1)?;
            self.render(rest.trim(), depth + 1)?;
            self.paragraph();
            return Ok(Some(after));
        }
        let cut = statement_end(body);
        self.render(&body[..cut], depth + 1)?;
        self.text.push_str(r"\end{theorem}");
        self.paragraph();
        if cut < body.len() {
            self.render(&body[cut..], depth + 1)?;
            self.paragraph();
        }
        Ok(Some(after))
    }
}

// Close the heading only at a complete block boundary. In particular,
// \begin{aligned} inside \[ ... \] must never split its enclosing formula.
fn statement_end(body: &str) -> usize {
    let mut rest = body;
    while !rest.is_empty() {
        if let Some(t) = super::opaque(rest) {
            rest = t;
            continue;
        }
        if let Some((l, inside, _, t)) = super::math(rest) {
            if matches!(
                l,
                r"\begin{equation}"
                    | r"\begin{align}"
                    | r"\begin{align*}"
                    | r"\begin{alignat}"
                    | r"\begin{alignat*}"
                    | r"\begin{gather}"
                    | r"\begin{gather*}"
                    | r"\begin{multline}"
                    | r"\begin{multline*}"
                    | r"\begin{eqnarray}"
                    | r"\begin{eqnarray*}"
            ) || super::numbering::tag(inside).is_some()
                || inside.contains(r"\label{")
            {
                return body.len() - rest.len();
            }
            rest = t;
        } else if let Some((cmd, t)) = super::command(rest) {
            if cmd == "begin"
                && group(t).is_some_and(|(kind, _)| {
                    matches!(kind, "enumerate" | "itemize" | "tabular" | "longtable")
                })
            {
                return body.len() - rest.len();
            }
            rest = t;
        } else {
            rest = &rest[rest.chars().next().unwrap().len_utf8()..];
        }
    }
    body.len()
}
