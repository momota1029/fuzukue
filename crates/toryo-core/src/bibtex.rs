//! BibTeX parser shared with the workspace bibliography checker.
use std::{collections::BTreeMap, ops::Range};

use anyhow::{ensure, Context, Result};

pub struct Entry {
    pub kind: String,
    pub fields: BTreeMap<String, String>,
    /// UTF-8 bytes from the opening @ through the closing brace or parenthesis.
    pub span: Range<usize>,
    /// The key token alone, excluding delimiters, whitespace and comments.
    pub key_span: Range<usize>,
}

pub fn parse(input: &str) -> Result<BTreeMap<String, Entry>> {
    let mut entries = BTreeMap::new();
    visit(input, |key, entry| {
        ensure!(!entries.contains_key(&key), "duplicate BibTeX key: {key}");
        entries.insert(key, entry);
        Ok(())
    })?;
    Ok(entries)
}

/// Keep every definition for citation navigation, including ambiguous keys.
pub(crate) fn visit(input: &str, mut add: impl FnMut(String, Entry) -> Result<()>) -> Result<()> {
    let mut parser = Parser {
        len: input.len(),
        rest: input,
        strings: [
            "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        ]
        .into_iter()
        .map(|month| (month.to_owned(), month.to_owned()))
        .collect(),
    };
    while let Some(next) = parser.rest.find(['@', '%']) {
        parser.rest = &parser.rest[next..];
        if parser.rest.starts_with('%') {
            parser.skip_space();
            continue;
        }
        parser.rest = &parser.rest[1..];
        parser.entry(&mut add).with_context(|| {
            let offset = input.len() - parser.rest.len();
            let line = 1 + input[..offset].bytes().filter(|&b| b == b'\n').count();
            format!("line {line}")
        })?;
    }
    Ok(())
}

struct Parser<'a> {
    len: usize,
    rest: &'a str,
    strings: BTreeMap<String, String>,
}

impl<'a> Parser<'a> {
    fn entry(&mut self, add: &mut impl FnMut(String, Entry) -> Result<()>) -> Result<()> {
        let start = self.len - self.rest.len() - 1; // consumed @
        let kind = self.token()?.to_ascii_lowercase();
        let end = if self.eat('{') {
            Some('}')
        } else if self.eat('(') {
            Some(')')
        } else {
            None
        };
        if kind == "comment" {
            if let Some(end) = end {
                self.literal(end)?;
            }
            return Ok(());
        }
        let end = end.context("expected { or ( after BibTeX entry type")?;

        match kind.as_str() {
            "preamble" => {
                self.value()?;
                self.eat(',');
                self.expect(end)?;
            }
            "string" => {
                let (name, value) = self.field()?;
                self.eat(',');
                self.expect(end)?;
                self.strings.insert(name, value);
            }
            _ => {
                let key = self.token()?.to_owned();
                let key_end = self.len - self.rest.len();
                let key_span = key_end - key.len()..key_end;
                let mut fields = BTreeMap::new();
                while !self.eat(end) {
                    self.expect(',')?;
                    if self.eat(end) {
                        break;
                    }
                    let (name, value) = self.field()?;
                    // BibTeX uses the first occurrence of a repeated field.
                    fields.entry(name).or_insert(value);
                }
                let span = start..self.len - self.rest.len();
                add(
                    key,
                    Entry {
                        kind,
                        fields,
                        span,
                        key_span,
                    },
                )?;
            }
        }
        Ok(())
    }

    fn field(&mut self) -> Result<(String, String)> {
        let name = self.token()?.to_ascii_lowercase();
        self.expect('=')?;
        Ok((name, self.value()?))
    }

    fn value(&mut self) -> Result<String> {
        let mut value = String::new();
        loop {
            self.skip_space();
            if let Some(rest) = self.rest.strip_prefix('{') {
                self.rest = rest;
                value.push_str(self.literal('}')?);
            } else if let Some(rest) = self.rest.strip_prefix('"') {
                self.rest = rest;
                value.push_str(self.literal('"')?);
            } else {
                let token = self.token()?;
                if token.bytes().all(|b| b.is_ascii_digit()) {
                    value.push_str(token);
                } else if let Some(expanded) = self.strings.get(&token.to_ascii_lowercase()) {
                    value.push_str(expanded);
                }
            }
            if !self.eat('#') {
                return Ok(value);
            }
        }
    }

    fn literal(&mut self, end: char) -> Result<&'a str> {
        let mut braces = 0;
        let mut parens = 0;
        let mut chars = self.rest.char_indices();
        while let Some((index, ch)) = chars.next() {
            match ch {
                ch if ch == end && braces == 0 && parens == 0 => {
                    let value = &self.rest[..index];
                    self.rest = chars.as_str();
                    return Ok(value);
                }
                '\\' => {
                    chars.next();
                }
                '{' => braces += 1,
                '}' if braces > 0 => braces -= 1,
                '}' if end == '"' => anyhow::bail!("unbalanced brace in quoted BibTeX value"),
                '(' if end == ')' && braces == 0 => parens += 1,
                ')' if end == ')' && braces == 0 => parens -= 1,
                _ => {}
            }
        }
        anyhow::bail!("missing closing {end}")
    }

    fn token(&mut self) -> Result<&'a str> {
        self.skip_space();
        let len = self
            .rest
            .find(|ch: char| {
                ch.is_whitespace()
                    || matches!(
                        ch,
                        '"' | '#' | '%' | '\'' | '(' | ')' | ',' | '=' | '{' | '}'
                    )
            })
            .unwrap_or(self.rest.len());
        ensure!(len > 0, "expected BibTeX identifier");
        let (token, remaining) = self.rest.split_at(len);
        self.rest = remaining;
        Ok(token)
    }

    fn skip_space(&mut self) {
        self.rest = self.rest.trim_start();
        while self.rest.starts_with('%') {
            self.rest = self
                .rest
                .split_once('\n')
                .map_or("", |(_, rest)| rest.trim_start());
        }
    }

    fn eat(&mut self, ch: char) -> bool {
        self.skip_space();
        if let Some(rest) = self.rest.strip_prefix(ch) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, ch: char) -> Result<()> {
        ensure!(self.eat(ch), "expected {ch}");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn writing_bibtex_spans_are_exact_utf8_byte_ranges() {
        let entry = "@Article( % key next\r\n  山2026 , title = {空 (青)} )";
        let input = format!("% @misc{{ignored}}\n@string{{a = \"海\"}}\n{entry} @misc{{ k }}");
        let entries = super::parse(&input).unwrap();
        assert_eq!(entries.len(), 2);
        for (key, text) in [("山2026", entry), ("k", "@misc{ k }")] {
            assert_eq!(&input[entries[key].span.clone()], text);
            assert_eq!(&input[entries[key].key_span.clone()], key);
        }
    }

    #[test]
    fn writing_bibtex_keeps_keys_and_expands_string_fields() {
        let entries = super::parse(
            r#"
            @string{press = "Example"}
            @Book{Key-A, title = {山と海}, publisher = press, year = 2026}
        "#,
        )
        .unwrap();
        let book = &entries["Key-A"];
        assert_eq!(book.kind, "book");
        assert_eq!(book.fields["title"], "山と海");
        assert_eq!(book.fields["publisher"], "Example");
        assert_eq!(book.fields["year"], "2026");
        assert!(super::parse("@misc{k} @misc{k}").is_err());
    }
}
