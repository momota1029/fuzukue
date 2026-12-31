//! Match a changed literal inside a generated math definition to its TeX
//! declaration. The map describes the flattened document: locate the named
//! declaration again in the original leaves, never use its flattened offset
//! as a file offset. Project::roundtrip verifies the entire manuscript.
use super::{tokens, BTreeMap, Leaf, Patch, Token};
use anyhow::{ensure, Context, Result};
use serde_json::Value;

// Keep the source address in the original leaf, including multi-byte
// text and the actual line endings before the declaration.
fn declarations<'s>(
    files: &'s BTreeMap<String, String>,
    leaves: &'s [Leaf],
    raw: &'s [Token<'_>],
) -> impl Iterator<Item = (&'s str, &'s str, usize, &'s str, usize)> {
    use super::super::super::normalize::math_declaration;
    raw.iter().filter_map(move |token| {
        if !matches!(
            token.value,
            r"\newcommand"
                | r"\providecommand"
                | r"\renewcommand"
                | r"\DeclareRobustCommand"
                | r"\DeclareMathOperator"
        ) {
            return None;
        }
        let leaf = &leaves[token.leaf];
        let file = &files[&leaf.path];
        let end = file.floor_char_boundary(leaf.end.min(token.offset + 16384));
        let (name, arity, body) = math_declaration(&file[token.offset..end])?;
        let offset = body.as_ptr().addr() - file.as_ptr().addr();
        Some((leaf.path.as_str(), name, arity, body, offset))
    })
}

// Only names recorded by this import, including dependencies loaded via
// RequirePackage or input. No directory scan and no editor-provided paths.
pub(in super::super) fn styles(map: &Value) -> impl Iterator<Item = &str> {
    map["project"]["styles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn rows(map: &Value) -> impl Iterator<Item = &Value> {
    map["math"]["definitions"].as_array().into_iter().flatten()
}

fn line<'s>(head: &'s str, row: &Value) -> Option<&'s str> {
    let at = |key: &str| usize::try_from(row[key].as_u64()?).ok();
    head.get(at("yu_start")?..at("yu_end")?)
}

// A printer can make a change to a *definition* appear to be edits to
// individual call sites, or omit it altogether on a sheet of examples.
// Neither is a valid fallback when the author edited the definition itself.
pub(in super::super) fn changed(before: &str, after: &str, map: &Value) -> bool {
    let (Some((head, _)), Some((other, _))) =
        (before.split_once("\n...\n"), after.split_once("\n...\n"))
    else {
        return false;
    };
    if head == other {
        return false;
    }
    let remaining: std::collections::BTreeSet<_> = other.lines().map(str::trim_end).collect();
    rows(map)
        .filter_map(|r| line(head, r))
        .any(|s| !remaining.contains(s.trim_end()))
}

struct Change<'s> {
    arity: u64,
    atoms: Vec<(&'s str, &'s str)>,
}

fn alphabet(name: &str) -> Option<&'static str> {
    Some(match name {
        "cal" => r"\mathcal",
        "bb" => r"\mathbb",
        "frak" => r"\mathfrak",
        "scr" => r"\mathscr",
        "bold" => r"\mathbf",
        "mono" => r"\mathtt",
        "sans" => r"\mathsf",
        "upright" => r"\mathrm",
        _ => return None,
    })
}

// Text, arguments, operators and punctuation outside the replaced atom
// remain byte-identical. For changes of alphabet, use only the known
// TeX command spellings. Literal changes cannot introduce a command.
fn change<'s>(old: &'s str, new: &'s str, row: &Value) -> Option<Change<'s>> {
    let (name, old) = old.split_once(" = '$")?;
    let (other, new) = new.split_once(" = '$")?;
    if name != other || old.len().max(new.len()) > 4096 {
        return None;
    }
    let a = tokens(old.strip_suffix('$')?, false).ok()?;
    let b = tokens(new.strip_suffix('$')?, false).ok()?;
    if a.len() != b.len() {
        return None;
    }
    let word = |s: &str| s.bytes().all(|c| c.is_ascii_alphabetic());
    let digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
    let mut atoms = Vec::new();
    for (x, y) in a.iter().zip(&b).filter(|(x, y)| x.value != y.value) {
        let (from, to) = (x.value, y.value);
        if from.len().max(to.len()) > 96
            || atoms.len() >= 32
            || !(word(from) && word(to) || digits(from) && digits(to))
        {
            return None;
        }
        let atom = if old[x.end()..].starts_with('(') {
            (alphabet(from)?, alphabet(to)?)
        } else {
            (from, to)
        };
        atoms.push(atom);
    }
    if atoms.is_empty() {
        return None;
    }
    Some(Change {
        arity: row["arity"].as_u64()?,
        atoms,
    })
}

pub(super) fn edits(
    head: &str,
    other: &str,
    map: &Value,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    raw: &[Token<'_>],
) -> Result<Vec<Patch>> {
    const UNSUPPORTED: &str = "この定義の変更は元の TeX で編集してください";
    let definitions: BTreeMap<_, _> = rows(map)
        .filter_map(|r| Some((line(head, r)?, r)))
        .collect();
    let mut todo = BTreeMap::new();
    let mut new = other.lines();
    for old in head.lines() {
        let next = new.next().context(UNSUPPORTED)?.trim_end();
        if old.trim_end() == next {
            continue;
        }
        let row = definitions.get(old.trim_end()).context(UNSUPPORTED)?;
        let name = row["name"].as_str().context(UNSUPPORTED)?;
        let edit = change(old.trim_end(), next, row)
            .with_context(|| format!(r"\{name}: {UNSUPPORTED}"))?;
        ensure!(
            todo.insert(name, edit).is_none() && todo.len() <= 256,
            "{UNSUPPORTED}"
        );
    }
    ensure!(new.next().is_none(), "{UNSUPPORTED}");
    // Tokens in a style file have their own source coordinate space.
    // Keep them out of both the manuscript diff and navigation anchors.
    let mut package_leaves = Vec::new();
    let mut package_tokens = Vec::new();
    for path in styles(map) {
        let text = files.get(path).context("スタイルの原本を読み取れません")?;
        let begin = package_tokens.len();
        super::lex(text, 0, package_leaves.len(), true, &mut package_tokens)?;
        let mut end = text.len();
        if let Some(n) = package_tokens[begin..]
            .iter()
            .position(|t| t.value == r"\endinput")
        {
            end = package_tokens[begin + n].offset;
            package_tokens.truncate(begin + n);
        }
        package_leaves.push(Leaf {
            path: path.to_owned(),
            start: 0,
            end,
        });
    }
    let mut found = BTreeMap::new();
    let mut patches = Vec::new();
    let packages = declarations(files, &package_leaves, &package_tokens);
    for (path, name, arity, body, offset) in declarations(files, leaves, raw).chain(packages) {
        let Some(edit) = todo.get(name) else {
            continue;
        };
        if let Some(prior) = found.insert(name, (path, offset)) {
            ensure!(
                prior == (path, offset),
                r"\{name} が複数の場所で定義されています"
            );
            continue;
        }
        ensure!(
            edit.arity == arity as u64 && body.len() <= 4096,
            r"\{name}: {UNSUPPORTED}"
        );
        let parts = tokens(body, true)?;
        for &(from, to) in &edit.atoms {
            // \times_1 and #1 contain the same digit. A parameter reference
            // is not an editable literal. Keep escaped or doubled hashes
            // ambiguous and require a unique remaining source location.
            let parameter =
                matches!(from.as_bytes(), [n @ b'1'..=b'9'] if (n - b'0') as usize <= arity);
            let mut candidates = parts.iter().enumerate().filter_map(|(i, t)| {
                if t.value != from {
                    return None;
                }
                if parameter && i > 0 {
                    let prev = parts[i - 1];
                    if prev.value == "#"
                        && prev.end() == t.offset
                        && !body[..prev.offset].ends_with('#')
                    {
                        return None;
                    }
                }
                Some(t)
            });
            let at = candidates
                .next()
                .with_context(|| format!(r"\{name}: {UNSUPPORTED}"))?
                .offset;
            ensure!(
                candidates.next().is_none() && !body[..at].ends_with('#'),
                r"\{name} の置換位置を一意に特定できません"
            );
            let start = offset + at;
            patches.push(Patch {
                path: path.into(),
                start,
                end: start + from.len(),
                text: to.into(),
            });
        }
    }
    for name in todo.keys() {
        ensure!(
            found.contains_key(name),
            r"\{name} の宣言を読み込んだ TeX 内に特定できません"
        );
    }
    Ok(patches)
}

// A title on two covers can be a single literal argument of \newcommand.
// Only project the common spelling when it accounts for the entire edit.
// Replacing the printed title on one page must not change all other pages.
pub(super) fn repeated_text(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    raw: &[Token<'_>],
) -> Option<Patch> {
    let first = before
        .bytes()
        .zip(after.bytes())
        .position(|(x, y)| x != y)?;
    let plain = |s: &str| {
        !s.is_empty()
            && s.len() <= 1024
            && s == s.trim()
            && s.chars()
                .all(|c| c.is_alphanumeric() || " 、。・：，．（）()/:,.!?-".contains(c))
    };
    let mut found = None;
    for (path, name, arity, body, offset) in declarations(files, leaves, raw) {
        if arity != 0 || name.is_empty() || body.len() < 4 || !plain(body) {
            continue;
        }
        let a = before.floor_char_boundary(first.saturating_sub(body.len()));
        let b = before.ceil_char_boundary((first + body.len()).min(before.len()));
        if !before[a..b].contains(body) {
            continue;
        }
        let mut occurrences = before.match_indices(body);
        let (Some((at, _)), Some(_)) = (occurrences.next(), occurrences.next()) else {
            continue;
        };
        let count = 2 + occurrences.count();
        let fixed = before.len() - body.len() * count;
        let Some(total) = after.len().checked_sub(fixed) else {
            continue;
        };
        if total % count != 0 {
            continue;
        }
        let Some(new) = after.get(at..at + total / count) else {
            continue;
        };
        if !plain(new) || before.replace(body, new) != after {
            continue;
        }
        let patch = Patch {
            path: path.to_owned(),
            start: offset,
            end: offset + body.len(),
            text: new.into(),
        };
        if found.as_ref().is_some_and(|other| *other != patch) {
            return None;
        }
        found = Some(patch);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::{source_tokens, transfer};
    use super::*;
    use serde_json::json;

    #[test]
    fn literal_subscript_is_distinct_from_a_parameter_number() -> Result<()> {
        let before = r"my Gm arg = '$Gamma^(times_1 infinity)_(\arg;)$";
        let after = before.replace("times_1", "times_2");
        let map = json!({"math":{"definitions":[{
            "yu_start":0,"yu_end":before.len(),"name":"Gm","arity":1
        }]}});
        let path = "macros.tex";
        let try_body = |body: &str| -> Result<Vec<Patch>> {
            let text = format!("% 前置き\r\n\\newcommand{{\\Gm}}[1]{{{body}}}\r\n");
            let leaves = [Leaf {
                path: path.into(),
                start: 0,
                end: text.len(),
            }];
            let files = BTreeMap::from([(path.to_owned(), text)]);
            let (raw, _) = source_tokens(&files, &leaves)?;
            edits(before, &after, &map, &files, &leaves, &raw)
        };
        let prefix = "% 前置き\r\n\\newcommand{\\Gm}[1]{\\Gamma^{\\times_";
        assert_eq!(
            try_body(r"\Gamma^{\times_1\infty}_{#1}")?,
            [Patch {
                path: path.into(),
                start: prefix.len(),
                end: prefix.len() + 1,
                text: "2".into(),
            }]
        );
        // A parameter alone cannot be edited. Neither can a pair of real
        // literals or the number following an escaped hash be disambiguated.
        assert!(try_body(r"\Gamma_{#1}").is_err());
        assert!(try_body(r"\Gamma^{\times_1\infty}_{#1,1}").is_err());
        assert!(try_body(r"\Gamma^{\times_1\infty}_{#1,\#1}").is_err());
        Ok(())
    }

    #[test]
    fn alphabet_changes_use_the_declaration_in_the_right_leaf() -> Result<()> {
        let header = "use std::mark::*\n";
        let code = "my Meas = '$cal(M)^(+)$";
        let before = format!("{header}{code}\namsart(manuscript::get())\n...\n使用 $ \\Meas; $");
        let after = before.replace("cal(M)", "bb(M)");
        // Map offsets refer to a flattened, normalized source, not a
        // physical leaf. A leading comment changes the local offset.
        let map = json!({"math":{"definitions":[{
            "yu_start":header.len(),"yu_end":header.len()+code.len(),"name":"Meas","arity":0,
            "start":1200,"end":1231
        }]}});
        assert!(changed(&before, &after, &map));
        assert!(!changed(&before, &before.replace("使用", "用例"), &map));
        let body = "% \\newcommand{\\Meas}{\\mathcal M^{+}}\r\n% 説明\r\n\\newcommand{\\Meas}{\\mathcal M^{+}}\r\n";
        let path = "parts/pre.tex";
        let files = BTreeMap::from([
            (path.to_owned(), body.to_owned()),
            ("main.tex".to_owned(), "使用 $\\Meas$".to_owned()),
        ]);
        let leaf = |path: &str| Leaf {
            path: path.into(),
            start: 0,
            end: files[path].len(),
        };
        let leaves = [leaf(path), leaf("main.tex"), leaf(path)];
        let edits = transfer(&before, &after, &files, &leaves, false, &map)?;
        let start = body.rfind(r"\mathcal").unwrap();
        assert_eq!(
            edits,
            [Patch {
                path: path.into(),
                start,
                end: start + r"\mathcal".len(),
                text: r"\mathbb".into()
            }]
        );

        let roman = before.replace("cal(M)", "upright(M)");
        let edits = transfer(&before, &roman, &files, &leaves, false, &map)?;
        assert_eq!(
            edits,
            [Patch {
                path: path.into(),
                start,
                end: start + r"\mathcal".len(),
                text: r"\mathrm".into()
            }]
        );
        let other = BTreeMap::from([(path.into(), body.repeat(2))]);
        let repeated = [Leaf {
            path: path.into(),
            start: 0,
            end: body.len() * 2,
        }];
        assert!(transfer(&before, &after, &other, &repeated, false, &map).is_err());
        let injected = before.replace("cal(M)", r#"op("unknown")"#);
        assert!(transfer(&before, &injected, &files, &leaves, false, &map).is_err());
        Ok(())
    }

    #[test]
    fn repeated_prose_requires_all_copies_to_agree() -> Result<()> {
        let path = "title.tex";
        let title = "ボックス距離による定式化";
        let next = "新しい距離による定式化";
        let source = format!(
            "資料\n\\newcommand{{\\subtitle}}{{{title}}}% {title}\n\\subtitle\\par\\subtitle"
        );
        let before = format!("\\large[{title}）]\n\n\\large[{title}]\n");
        let after = before.replace(title, next);
        for copies in [1, 2] {
            let text = source.repeat(copies);
            let leaves = [Leaf {
                path: path.into(),
                start: 0,
                end: text.len(),
            }];
            let files = BTreeMap::from([(path.into(), text.clone())]);
            let (raw, _) = source_tokens(&files, &leaves)?;
            let project = |other: &str| repeated_text(&before, other, &files, &leaves, &raw);
            assert!(project(&before.replacen(title, next, 1)).is_none());
            assert!(project(&format!("{after} extra")).is_none());
            assert!(project(&before.replace(title, r"\begin{document}")).is_none());
            if copies == 1 {
                let patch = project(&after).unwrap();
                assert_eq!(patch.start, text.find(title).unwrap());
                assert_eq!(patch.end, patch.start + title.len());
                assert_eq!(patch.text, next);
            } else {
                assert!(project(&after).is_none());
            }
        }
        Ok(())
    }
}
