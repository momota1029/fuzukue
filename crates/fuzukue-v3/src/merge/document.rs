//! Treat a named setting as a single edit, even if an author wrote it
//! explicitly with the default value or moved it in the argument list.
use super::{merge_parts, Merge};
use crate::layout::document::Call;

fn read(text: &str) -> Option<Call<'_>> {
    let (head, _) = text.split_once("\n...\n")?;
    let call = Call::read(head)?;
    (call.call.len() <= 65536 && call.args.len() <= 512).then_some(call)
}

fn ordered<'a>(call: &Call<'a>) -> Vec<&'a str> {
    let mut keys: Vec<_> = call.args.keys().copied().collect();
    keys.sort_by_key(|name| call.args[name].start);
    keys
}

fn value<'a>(call: &Call<'a>, key: &str) -> Option<&'a str> {
    call.args.get(key).map(|item| item.raw)
}

// The final positional argument guarantees a trailing comma on every
// setting. Include its whitespace in a choice so deletion is always valid.
fn argument(key: &str, call: &Call<'_>, raw: Option<&str>) -> Option<String> {
    let Some(raw) = raw else {
        return Some(String::new());
    };
    let item = call.args.get(key)?;
    let end = item.value + item.raw.len();
    let next = call.head[end..]
        .trim_start()
        .strip_prefix(',')?
        .trim_start();
    let tail = &call.head[end..call.head.len() - next.len()];
    Some(format!("{}{raw}{tail}", &call.head[item.start..item.value]))
}

fn append(out: &mut Vec<Merge>, s: &str) {
    if let Some(Merge::Clean(text)) = out.last_mut() {
        text.push_str(s);
    } else if !s.is_empty() {
        out.push(Merge::Clean(s.to_owned()));
    }
}

pub(super) fn chunks(base: &str, local: &str, remote: &str) -> Option<Vec<Merge>> {
    let (a, b, c) = (read(base)?, read(local)?, read(remote)?);
    // Leave simple one-sided changes, writer changes, and custom
    // expressions outside the recognized template to the normal diff.
    if a.call == b.call || a.call == c.call || b.call == c.call {
        return None;
    }
    let name = a.call.split_once('(')?.0.trim_end();
    for side in [&b, &c] {
        if side.kind != a.kind || side.call.split_once('(')?.0.trim_end() != name {
            return None;
        }
    }

    let mut out = merge_parts(
        &base[..a.start],
        &local[..b.start],
        &remote[..c.start],
        true,
    );
    // Keep local order, indentation and spacing around '='. Append
    // incoming-only fields before manuscript::get(), in source order.
    let mut keys = ordered(&b);
    let first = keys.first().map_or(b.last, |key| b.args[key].start);
    append(&mut out, &local[b.start..first]);
    keys.extend(
        ordered(&c)
            .into_iter()
            .filter(|key| !b.args.contains_key(key)),
    );
    for key in keys {
        let (old, left, right) = (value(&a, key), value(&b, key), value(&c, key));
        let style = if left.is_some() { &b } else { &c };
        if left == right || right == old {
            append(&mut out, &argument(key, style, left)?);
        } else if left == old {
            append(&mut out, &argument(key, style, right)?);
        } else {
            out.push(Merge::Conflict {
                local: argument(key, style, left)?,
                remote: argument(key, style, right)?,
            });
        }
    }
    append(&mut out, &local[b.last..b.start + b.call.len()]);
    out.extend(merge_parts(
        &base[a.start + a.call.len()..],
        &local[b.start + b.call.len()..],
        &remote[c.start + c.call.len()..],
        true,
    ));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::{manuscript_chunks, Merge};
    use super::read;

    fn paper(options: &str, text: &str) -> String {
        format!("use std::mark::js::*\narticle({options}manuscript::get())\n...\n{text}\n")
    }

    fn resolve(parts: &[Merge], use_remote: bool) -> String {
        parts
            .iter()
            .map(|p| match p {
                Merge::Clean(s) => s.as_str(),
                Merge::Conflict { local, remote } => {
                    if use_remote {
                        remote
                    } else {
                        local
                    }
                }
            })
            .collect()
    }

    #[test]
    fn explicit_default_and_changed_option_produce_one_choice() {
        let base = paper("size=11, emergency_stretch=3, ", "Old");
        let saved = paper("size=11, emergency_stretch=3, lmodern=false, ", "Old");
        let fresh = paper("size=11, emergency_stretch=2, lmodern=true, ", "New");
        let p = manuscript_chunks(&base, &saved, &fresh);
        assert_eq!(
            p.iter()
                .filter(|v| matches!(v, Merge::Conflict { .. }))
                .count(),
            1
        );
        assert_eq!(resolve(&p, true), fresh);
        assert_eq!(
            resolve(&p, false),
            paper("size=11, emergency_stretch=2, lmodern=false, ", "New")
        );
    }

    #[test]
    fn independent_additions_and_nested_values_keep_local_spacing() {
        let base = paper("size=11, ", "Word");
        let local = paper(
            "size = 11, balance=line_balance(line=20, hyphen=30), ",
            "Other",
        );
        let fresh = paper("size=11, left_head=\"Latin, \\\"A\\\"\", ", "Word");
        let p = manuscript_chunks(&base, &local, &fresh);
        assert!(!p.iter().any(|v| matches!(v, Merge::Conflict { .. })));
        let text = resolve(&p, true);
        let parsed = read(&text).unwrap();
        assert_eq!(parsed.args.len(), 3);
        assert!(text.contains("size = 11, balance=line_balance("));
        assert!(text.contains("left_head=\"Latin, \\\"A\\\"\""));
        assert!(text.ends_with("Other\n"));
    }

    #[test]
    fn deletion_competing_with_edit_leaves_two_complete_calls() {
        let base = paper("margin=23, ", "First");
        let local = paper("lmodern=true, ", "First");
        let fresh = paper("margin=30, ", "Last");
        let p = manuscript_chunks(&base, &local, &fresh);
        assert_eq!(resolve(&p, false), paper("lmodern=true, ", "Last"));
        assert_eq!(
            resolve(&p, true),
            paper("lmodern=true, margin=30, ", "Last")
        );
    }
}
