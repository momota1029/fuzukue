//! Review the final projection, after placeholders, figures and bibliography
//! entries have been resolved. A literal in a code sample is not a failed
//! conversion. Only inspect blocks marked as literal by the TeX reader.
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(super) fn record(reply: &mut Value) {
    let Some(text) = reply["source"].as_str() else {
        return;
    };
    let mut commands = BTreeMap::<&str, (usize, Vec<usize>)>::new();
    let mut total = 0usize;
    for (i, block) in reply["map"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        if !block["review"]
            .as_array()
            .is_some_and(|r| r.iter().any(|v| v == "literal TeX"))
        {
            continue;
        }
        let Some((a, b)) = block["yu_start"].as_u64().zip(block["yu_end"].as_u64()) else {
            continue;
        };
        let Some(body) = text.get(a as usize..b as usize) else {
            continue;
        };
        // A raw control word starts a literal operand. Doubled backslashes
        // in a quoted program or a literal percent escape cannot start one.
        const MARK: &str = r#"\literal("\\"#;
        for (j, _) in body.match_indices(MARK) {
            if j > 0 && body.as_bytes()[j - 1] == b'\\' {
                continue;
            }
            let tail = &body[j + MARK.len()..];
            let len = tail
                .bytes()
                .take_while(|c| c.is_ascii_alphabetic() || *c == b'@')
                .count();
            if len == 0 {
                continue;
            }
            let (count, ids) = commands.entry(&tail[..len]).or_default();
            if ids.last() != Some(&i) {
                ids.push(i);
            }
            *count += 1;
            total += 1;
        }
    }
    if total != 0 {
        let names = commands
            .into_iter()
            .map(|(name, (count, items))| {
                json!({
                    "name":name,"count":count,"items":items
                })
            })
            .collect::<Vec<_>>();
        reply["map"]["literal_commands"] = json!({"total":total,"commands":names});
    }
}

#[test]
fn only_unconverted_control_words_are_reported_by_item() {
    let a = r#"字 \literal("\\Legacy{one}") \literal("\\Legacy") \literal("[") \literal("\u{22}")"#;
    let b = r#"\literal("\\CodeExample")"#;
    let c = r#"\literal("\\Legacy") \literal("\\Inner@Name{value}")"#;
    let mut reply = json!({"source":format!("{a}{b}{c}"),"map":{"items":[
        {"yu_start":0,"yu_end":a.len(),"review":["literal TeX"]},
        {"yu_start":a.len(),"yu_end":a.len()+b.len()},
        {"yu_start":a.len()+b.len(),"yu_end":a.len()+b.len()+c.len(),"review":["literal TeX"]}
    ]}});
    record(&mut reply);
    assert_eq!(
        reply["map"]["literal_commands"],
        json!({"total":4,"commands":[
            {"name":"Inner@Name","count":1,"items":[2]},
            {"name":"Legacy","count":3,"items":[0,2]}
        ]})
    );
}
