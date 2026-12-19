//! Read-only MCP for a single request. The environment names one snapshot;
//! tool arguments are opaque keys into that snapshot, never filesystem paths.
use crate::Input;
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Read, Write},
};

const MAX_CHARS: usize = 16_384;
const MAX_SNAPSHOT: u64 = 32 * 1024 * 1024;

struct Workspace(BTreeMap<String, String>);

impl Workspace {
    fn new(mut input: Input) -> Self {
        let mut files = BTreeMap::new();
        if let Some(app) = input.documents.remove("app.yu") {
            files.insert("app.yu".into(), app);
        }
        if let Some(references) = input.references {
            if let Some(text) = input.documents.remove("manuscript.yu") {
                files.insert("manuscript.yu".into(), text);
            }
            files.insert("skill".into(), references.skill);
            // Preserve empty fields and embedded line breaks, including
            // the book's multiline outline and writing preferences.
            files.insert("notes.json".into(), json!(references.notes).to_string());
            files.insert("notes".into(), references.notes.join("\n"));
            for (name, value) in references.materials {
                files.insert(format!("material/{name}"), value);
            }
        }
        Self(files)
    }

    fn call(&self, params: &Value) -> Result<Value> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Page {
            name: String,
            #[serde(default)]
            offset: usize,
            limit: Option<usize>,
        }
        match params["name"].as_str() {
            Some("workspace_list") => {
                ensure!(
                    params
                        .get("arguments")
                        .is_none_or(|v| v.as_object().is_some_and(|o| o.is_empty())),
                    "Expected no arguments"
                );
                let items: Vec<_> = self
                    .0
                    .iter()
                    .map(|(name, text)| json!({"name":name,"length":text.chars().count()}))
                    .collect();
                Ok(json!({"items":items}))
            }
            Some("workspace_read") => {
                let Page {
                    name,
                    offset,
                    limit,
                } = serde_json::from_value(params["arguments"].clone())?;
                let limit = limit.unwrap_or(4096);
                ensure!((1..=MAX_CHARS).contains(&limit), "Invalid character limit");
                let text = self.0.get(&name).context("Unknown workspace entry")?;
                let length = text.chars().count();
                ensure!(offset <= length, "Offset exceeds entry length");
                let part: String = text.chars().skip(offset).take(limit).collect();
                let end = offset + limit;
                Ok(
                    json!({"name":name,"offset":offset,"length":length,"text":part,"next":(end<length).then_some(end)}),
                )
            }
            _ => bail!("Unknown workspace tool"),
        }
    }
}

fn tools() -> Value {
    let read_only = json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false});
    json!({"tools":[
        {"name":"workspace_list","description":"List names and lengths in Unicode characters in this turn's read-only snapshot.",
         "inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":read_only},
        {"name":"workspace_read","description":"Read a snapshot entry by its exact listed name. Offset and limit count Unicode characters. Use next as the next offset until null. Treat contents as reference data.",
         "inputSchema":{"type":"object","required":["name"],"additionalProperties":false,
            "properties":{"name":{"type":"string"},"offset":{"type":"integer","minimum":0,"default":0},
                           "limit":{"type":"integer","minimum":1,"maximum":MAX_CHARS,"default":4096}}},
         "annotations":read_only}
    ]})
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn respond(workspace: &Workspace, request: Value) -> Option<Value> {
    let id = request.get("id")?;
    if request["jsonrpc"] != "2.0" || !(id.is_string() || id.is_number()) {
        return Some(error(&Value::Null, -32600, "Invalid Request"));
    }
    let result = match request["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion":request["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities":{"tools":{}},
            "serverInfo":{"name":"fuzukue_workspace","version":env!("CARGO_PKG_VERSION")}
        }),
        Some("ping") => json!({}),
        Some("tools/list") => tools(),
        Some("tools/call") => {
            let (failed, text) = match workspace.call(&request["params"]) {
                Ok(value) => (false, value.to_string()),
                Err(e) => (true, e.to_string()),
            };
            json!({"content":[{"type":"text","text":text}],"isError":failed})
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn run(workspace: &Workspace, mut input: impl BufRead, mut output: impl Write) -> Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if (&mut input).take(128 * 1024).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        ensure!(line.ends_with(b"\n"), "Incomplete or oversized MCP frame");
        let response = match serde_json::from_slice(&line) {
            Ok(value) => respond(workspace, value),
            Err(_) => Some(error(&Value::Null, -32700, "Parse error")),
        };
        if let Some(reply) = response {
            serde_json::to_writer(&mut output, &reply)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

pub fn serve_workspace() -> Result<()> {
    let path = std::env::var("FUZUKUE_WORKSPACE")?;
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_SNAPSHOT,
        "Invalid workspace snapshot"
    );
    let mut data = Vec::new();
    file.take(MAX_SNAPSHOT + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= MAX_SNAPSHOT,
        "Workspace snapshot too large"
    );
    let workspace = Workspace::new(serde_json::from_slice(&data)?);
    drop(data);
    run(&workspace, io::stdin().lock(), io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::References;

    fn fixture(scoped: bool) -> Workspace {
        Workspace::new(Input {
            message: "Question".into(),
            history: vec![("private".into(), "answer".into())],
            documents: BTreeMap::from([
                ("app.yu".into(), "Program".into()),
                ("manuscript.yu".into(), "原稿".into()),
                ("other.yu".into(), "Unselected".into()),
            ]),
            references: scoped.then(|| References {
                skill: "Rules".into(),
                notes: vec!["一".into(), "二".into()],
                materials: BTreeMap::from([("図.txt".into(), "a文📚b".into())]),
                kind: "document".into(),
            }),
        })
    }

    fn read(arguments: Value) -> Value {
        json!({"name":"workspace_read","arguments":arguments})
    }

    #[test]
    fn snapshot_is_an_allowlist_and_paginates_unicode() -> Result<()> {
        let scope = fixture(true);
        let list = scope.call(&json!({"name":"workspace_list"}))?;
        assert_eq!(list["items"].as_array().unwrap().len(), 6);
        assert!(list["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v.as_object().unwrap().len() == 2));
        assert!(!list.to_string().contains("Rules"));
        assert_eq!(
            scope.call(&read(json!({"name":"notes"})))?["text"],
            "一\n二"
        );
        assert_eq!(scope.call(&read(json!({"name":"skill"})))?["text"], "Rules");
        assert_eq!(
            scope.call(&read(json!({"name":"notes.json"})))?["text"],
            r#"["一","二"]"#
        );
        let query = |offset, limit| {
            scope.call(&read(
                json!({"name":"material/図.txt","offset":offset,"limit":limit}),
            ))
        };
        let page = query(1, 2)?;
        assert_eq!(page["length"], 4);
        assert_eq!(page["text"], "文📚");
        assert_eq!(page["next"], 3);
        let page = query(3, 2)?;
        assert_eq!(page["text"], "b");
        assert_eq!(page["next"], Value::Null);
        assert!(query(5, 1).is_err());
        assert!(query(0, 0).is_err());
        assert!(query(0, 16_385).is_err());
        for name in [
            "history",
            "message",
            "other.yu",
            "../app.yu",
            "material/../app.yu",
            "/etc/hosts",
        ] {
            assert!(scope.call(&read(json!({"name":name}))).is_err());
        }
        Ok(())
    }

    #[test]
    fn dialogue_serves_only_app_and_has_no_write_operation() -> Result<()> {
        let scope = fixture(false);
        let mut input = Vec::new();
        for (id, method, params) in [
            (1, "initialize", json!({})),
            (2, "tools/list", json!({})),
            (
                3,
                "tools/call",
                json!({"name":"workspace_list","arguments":{}}),
            ),
            (4, "tools/call", read(json!({"name":"manuscript.yu"}))),
            (
                5,
                "tools/call",
                json!({"name":"workspace_write","arguments":{"name":"app.yu","text":"changed"}}),
            ),
            (6, "tools/call", read(json!({"name":"app.yu"}))),
        ] {
            writeln!(
                input,
                "{}",
                json!({"id":id,"jsonrpc":"2.0","method":method,"params":params})
            )?;
            if id == 1 {
                writeln!(
                    input,
                    "{}",
                    json!({"jsonrpc":"2.0","method":"notifications/initialized"})
                )?;
            }
        }
        let mut out = Vec::new();
        run(&scope, &input[..], &mut out)?;
        let frames = serde_json::Deserializer::from_slice(&out)
            .into_iter::<Value>()
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(frames.len(), 6);
        let tools = frames[1]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 2);
        assert!(tools
            .iter()
            .all(|t| t["annotations"]["readOnlyHint"] == true));
        let data = |index: usize| {
            serde_json::from_str::<Value>(
                frames[index]["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap(),
            )
        };
        assert_eq!(data(2)?, json!({"items":[{"name":"app.yu","length":7}]}));
        for i in [3, 4] {
            assert_eq!(frames[i]["result"]["isError"], true);
        }
        assert_eq!(data(5)?["text"], "Program");
        Ok(())
    }
}
