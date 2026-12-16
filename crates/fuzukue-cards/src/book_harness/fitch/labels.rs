//! Reversible editing labels for numbered proof rows. Labels are scoped to
//! each group and resolved against earlier rows only.
use super::*;

static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new("[0-9]+").unwrap());
static LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@\{([a-z][a-z0-9-]*)\}").unwrap());

pub(super) fn rewrite(text: &str, freeze: bool) -> Result<String> {
    let mut output = String::with_capacity(text.len());
    let mut labels = BTreeMap::<&str, String>::new();
    let mut repeated = BTreeMap::<String, usize>::new();
    let mut found = false;
    for (index, line) in text.split_inclusive('\n').enumerate() {
        let body = line.trim_end_matches(['\r', '\n']);
        let Some(row) = ROW.captures(body) else {
            ensure!(
                !body.starts_with('@') && !body.contains("@{") && !BROKEN.is_match(body),
                "malformed proof row at line {}",
                index + 1
            );
            labels.clear();
            repeated.clear();
            output.push_str(line);
            continue;
        };
        found = true;
        let (_, [key, expr, reason, rule]) = row.extract();
        ensure!(
            freeze != key.starts_with('@'),
            "mixed numbered and named proof rows"
        );
        let expected = (labels.len() + 1).to_string();
        let key = key.trim_start_matches('@');
        let title = if freeze {
            ensure!(expected == key, "nonconsecutive proof rows");
            let digest = pool::digest(format!("${expr}$　 [[{rule}]]").as_bytes());
            let base = format!("l-{}", &digest[..10]);
            let occurrence = repeated.entry(base.clone()).or_default();
            *occurrence += 1;
            if *occurrence == 1 {
                base
            } else {
                format!("{base}-{occurrence}")
            }
        } else {
            ensure!(!labels.contains_key(key), "duplicate row {key}");
            ensure!(
                !LABEL
                    .replace_all(reason, "")
                    .contains(|c: char| c == '@' || c.is_ascii_digit()),
                "literal or malformed citation in {key}"
            );
            expected
        };
        if freeze {
            output.push('@')
        }
        output.push_str(&title);
        let span = row.get(3).unwrap();
        output.push_str(&body[row.get(1).unwrap().end()..span.start()]);
        let pattern = if freeze { &*NUMBER } else { &*LABEL };
        let mut pos = 0;
        for hit in pattern.find_iter(reason) {
            output.push_str(&reason[pos..hit.start()]);
            let id = if freeze {
                hit.as_str()
            } else {
                &hit.as_str()[2..hit.len() - 1]
            };
            let target = labels
                .get(id)
                .with_context(|| format!("missing or forward line {id}"))?;
            if freeze {
                output.push_str("@{")
            }
            output.push_str(target);
            if freeze {
                output.push('}')
            }
            pos = hit.end();
        }
        output.push_str(&reason[pos..]);
        output.push_str(&line[span.end()..]);
        labels.insert(key, title);
    }
    ensure!(found, "no Fitch rows");
    Ok(output)
}
