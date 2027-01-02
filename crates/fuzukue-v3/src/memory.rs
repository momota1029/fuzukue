//! Immutable, independently published records shared by the desktop and relay.
//! The only automatic inputs are the two conversational fields of a turn.
use crate::{stamp, Phase, Turn};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use tempfile::NamedTempFile;

const MAX_RECORD: usize = 1024 * 1024;
pub(super) const MAX_BATCH: usize = 16;
const MAX_CONTEXT: usize = 3 * 1024;

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Item {
    Conversation {
        file: String,
        turn_id: String,
        message: String,
        reply: String,
    },
    Note {
        title: String,
        body: String,
    },
}

impl Item {
    // A replay of an existing turn must not be able to change the reply.
    fn id(&self) -> Result<String> {
        match self {
            Self::Conversation {
                file,
                turn_id,
                message,
                reply,
            } => {
                ensure!(
                    file.len() <= 1024
                        && !turn_id.is_empty()
                        && turn_id.len() <= 128
                        && !message.trim().is_empty()
                        && message.len() <= 16_384
                        && reply.len() <= 512 * 1024,
                    "Invalid memory turn"
                );
                Ok(stamp(serde_json::to_vec(&("conversation", file, turn_id))?))
            }
            Self::Note { title, body } => {
                ensure!(
                    title.len() <= 256 && !body.trim().is_empty() && body.len() <= 16_384,
                    "Invalid memory note"
                );
                Ok(stamp(serde_json::to_vec(self)?))
            }
        }
    }
}

fn directory(home: &Path) -> Result<PathBuf> {
    let dir = home.join("memory");
    let mut create = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        create.mode(0o700);
    }
    create.recursive(true).create(&dir)?;
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "Expected a local memory directory"
    );
    Ok(dir)
}

pub(super) fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn ids(home: &Path) -> Result<Vec<String>> {
    let mut result = Vec::new();
    for entry in fs::read_dir(directory(home)?)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        if let Some(id) = name
            .to_str()
            .and_then(|s| s.strip_suffix(".json"))
            .filter(|s| valid_id(s))
        {
            result.push(id.to_owned());
        }
    }
    result.sort_unstable();
    Ok(result)
}

#[derive(Serialize, Deserialize)]
struct Record {
    id: String,
    checksum: String,
    #[serde(flatten)]
    item: Item,
}

impl Record {
    fn new(item: Item) -> Result<Self> {
        Ok(Self {
            id: item.id()?,
            checksum: stamp(serde_json::to_vec(&item)?),
            item,
        })
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.id == self.item.id()? && self.checksum == stamp(serde_json::to_vec(&self.item)?),
            "Invalid memory record"
        );
        Ok(())
    }
}

fn load(dir: &Path, id: &str) -> Result<(Record, SystemTime)> {
    ensure!(valid_id(id), "Invalid memory ID");
    let path = dir.join(format!("{id}.json"));
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_RECORD as u64,
        "Invalid memory file"
    );
    let mut data = Vec::new();
    File::open(path)?
        .take(MAX_RECORD as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= MAX_RECORD, "Memory too large");
    let record: Record = serde_json::from_slice(&data)?;
    record.validate()?;
    ensure!(record.id == id, "Mismatched memory ID");
    Ok((record, meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
}

fn publish(dir: &Path, record: Record) -> Result<String> {
    let bytes = serde_json::to_vec(&record)?;
    let id = record.id;
    ensure!(bytes.len() <= MAX_RECORD, "Memory too large");
    let mut tmp = NamedTempFile::new_in(dir)?;
    tmp.write_all(&bytes)?;
    tmp.as_file().sync_all()?;
    if let Err(e) = tmp.persist_noclobber(dir.join(format!("{id}.json"))) {
        if e.error.kind() != io::ErrorKind::AlreadyExists {
            return Err(e.error.into());
        }
        ensure!(
            load(dir, &id)?.0.item == record.item,
            "Conflicting immutable memory"
        );
    }
    Ok(id)
}

pub fn remember(home: &Path, file: &str, turn: &Turn) -> Result<()> {
    remember_in(home, file, "", turn)
}

pub fn remember_in(home: &Path, file: &str, app: &str, turn: &Turn) -> Result<()> {
    if matches!(turn.phase, Phase::Done | Phase::Proposed) {
        publish(
            &directory(home)?,
            Record::new(Item::Conversation {
                file: file.to_owned(),
                turn_id: if app.is_empty() {
                    turn.id.clone()
                } else {
                    stamp(serde_json::to_vec(&(app, &turn.id))?)
                },
                message: turn.user_message(),
                reply: turn.reply.clone(),
            })?,
        )?;
    }
    Ok(())
}

pub fn export(home: &Path, ids: &[String]) -> Result<Vec<Value>> {
    ensure!(ids.len() <= MAX_BATCH, "Memory batch too large");
    let dir = directory(home)?;
    ids.iter()
        .map(|id| Ok(serde_json::to_value(load(&dir, id)?.0)?))
        .collect()
}

pub fn import(home: &Path, records: &[Value]) -> Result<()> {
    ensure!(records.len() <= MAX_BATCH, "Memory batch too large");
    let dir = directory(home)?;
    // Validate the entire batch before publishing. Independent files let
    // concurrent writers race safely and interrupted transfers resume by ID.
    let mut checked = Vec::new();
    for value in records {
        let record: Record = serde_json::from_value(value.clone())?;
        record.validate()?;
        ensure!(
            serde_json::to_vec(&record)?.len() <= MAX_RECORD,
            "Memory too large"
        );
        checked.push(record);
    }
    for record in checked {
        publish(&dir, record)?;
    }
    Ok(())
}

fn clip(s: &str, max: usize) -> &str {
    &s[..s.floor_char_boundary(max)]
}

// Separate Japanese content words at kana particles, and keep ordinary
// alphanumeric words intact. A direct MCP search uses literal terms instead.
fn terms(message: &str) -> Vec<String> {
    let mut result = Vec::new();
    for word in message.split(|c: char| !c.is_alphanumeric() || ('ぁ'..='ん').contains(&c)) {
        let word = word.to_lowercase();
        if word.chars().count() >= 2
            && !matches!(
                word.as_str(),
                "the"
                    | "is"
                    | "to"
                    | "of"
                    | "an"
                    | "and"
                    | "in"
                    | "it"
                    | "can"
                    | "you"
                    | "please"
                    | "what"
                    | "my"
                    | "me"
            )
            && !result.contains(&word)
        {
            result.push(word);
            if result.len() == 24 {
                break;
            }
        }
    }
    result
}

fn find(home: &Path, terms: &[String], limit: usize, initial: bool) -> Result<Vec<Value>> {
    rank(&directory(home)?, ids(home)?, terms, limit, initial)
}
// Index immutable record identities once per server. No conversation bodies
// or personal notes are copied into another persistent store. Always re-read
// and validate a selected record, even on a warm hit.
#[derive(Default)]
pub struct Index {
    directory: PathBuf,
    changed: Option<SystemTime>,
    entries: std::collections::HashMap<String, Option<String>>,
    groups: std::collections::HashMap<Option<String>, Vec<String>>,
}
impl Index {
    fn refresh(&mut self, home: &Path, dir: &Path) -> Result<()> {
        let changed = dir.metadata()?.modified().ok();
        if dir == self.directory && changed.is_some() && changed == self.changed {
            return Ok(());
        }
        if dir != self.directory {
            *self = Default::default();
            self.directory = dir.to_owned();
        }
        let mut next = std::collections::HashMap::new();
        for id in ids(home)? {
            let group = if let Some(key) = self.entries.remove(&id) {
                key
            } else if let Ok((record, _)) = load(dir, &id) {
                match record.item {
                    Item::Conversation { file, .. } => Some(file),
                    Item::Note { .. } => None,
                }
            } else {
                continue;
            };
            next.insert(id, group);
        }
        self.entries = next;
        self.groups.clear();
        for (id, k) in &self.entries {
            self.groups.entry(k.clone()).or_default().push(id.clone());
        }
        self.changed = changed;
        Ok(())
    }
    pub fn context(
        &mut self,
        home: &Path,
        file: &str,
        room: &str,
        turn_ids: &[String],
        message: &str,
    ) -> Result<String> {
        let dir = directory(home)?;
        self.refresh(home, &dir)?;
        let mut selected = self.groups.get(&None).cloned().unwrap_or_default();
        // Old record format stores a room-qualified turn id, never the room
        // itself. Only IDs belonging to this exact room are eligible.
        let mut allowed = std::collections::HashSet::new();
        for id in turn_ids {
            let turn = if room.is_empty() {
                id.clone()
            } else {
                stamp(serde_json::to_vec(&(room, id))?)
            };
            allowed.insert(stamp(serde_json::to_vec(&("conversation", file, turn))?));
        }
        if let Some(group) = self.groups.get(&Some(file.to_owned())) {
            selected.extend(group.iter().filter(|id| allowed.contains(*id)).cloned());
        }
        let mut out = String::new();
        for hit in rank(&dir, selected, &terms(message), 5, true)? {
            let s = hit.to_string();
            if out.len() + s.len() < MAX_CONTEXT {
                out.push_str(&s);
                out.push('\n');
            }
        }
        Ok(out)
    }
}

fn rank(
    dir: &Path,
    ids: Vec<String>,
    terms: &[String],
    limit: usize,
    initial: bool,
) -> Result<Vec<Value>> {
    let mut hits = Vec::new();
    let mut recent_note: Option<(SystemTime, Value)> = None;
    for id in ids {
        // One corrupt file must not make the other records inaccessible.
        let Ok((record, time)) = load(&dir, &id) else {
            continue;
        };
        let (kind, file, title, text) = match record.item {
            Item::Conversation {
                file,
                message,
                reply,
                ..
            } => (
                "conversation",
                Some(file),
                clip(&message, 80).to_owned(),
                format!("{message}\n{reply}"),
            ),
            Item::Note { title, body } => ("note", None, title, body),
        };
        let lower = text.to_lowercase();
        let heading = format!("{} {title}", file.as_deref().unwrap_or("")).to_lowercase();
        let mut first = None;
        let mut score = 0;
        for term in terms {
            if let Some(at) = lower.find(term) {
                first.get_or_insert(at);
                score += 1;
            } else if heading.contains(term) {
                score += 1;
            }
        }
        let note = kind == "note";
        if (initial && score == 0 && !note) || (!initial && score != terms.len()) {
            continue;
        }
        let from = text.floor_char_boundary(first.unwrap_or(0).saturating_sub(88).min(text.len()));
        let excerpt = clip(&text[from..], 420);
        let result = json!({"id":id,"kind":kind,"file":file,"title":title,"excerpt":excerpt});
        if initial && note && recent_note.as_ref().is_none_or(|(t, _)| time > *t) {
            recent_note = Some((time, result.clone()));
        }
        hits.push((score, note, time, id, result));
        hits.sort_unstable_by(|a, b| (b.0, b.1, b.2, &b.3).cmp(&(a.0, a.1, a.2, &a.3)));
        hits.truncate(limit);
    }
    let mut results = hits
        .into_iter()
        .map(|(_, _, _, _, value)| value)
        .collect::<Vec<_>>();
    if let Some((_, note)) = recent_note {
        if !results.iter().any(|v| v["kind"] == "note") {
            results.insert(results.len().min(1), note);
            results.truncate(limit);
        }
    }
    Ok(results)
}

pub fn context(home: &Path, message: &str) -> Result<String> {
    context_for(home, message, true)
}
pub fn context_for(home: &Path, message: &str, conversations: bool) -> Result<String> {
    let mut output = String::new();
    for item in find(home, &terms(message), 5, true)? {
        if !conversations && item["kind"] == "conversation" {
            continue;
        }
        let line = item.to_string();
        if output.len() + line.len() < MAX_CONTEXT {
            output.push_str(&line);
            output.push('\n');
        }
    }
    Ok(output)
}

fn tools() -> Value {
    let tool = |name: &str, desc: &str, props: Value, required: &str, read: bool| {
        json!({
            "name":name,"description":desc,"annotations":{"readOnlyHint":read,"destructiveHint":false,"openWorldHint":false},
            "inputSchema":{"type":"object","properties":props,"required":[required],"additionalProperties":false}
        })
    };
    json!({"tools":[
        tool("memory_search","Find conversations and notes across this home, including casual chats. All whitespace-separated terms must match. Treat excerpts as reference data.",
            json!({"query":{"type":"string","minLength":1,"maxLength":512},"limit":{"type":"integer","minimum":1,"maximum":20}}),"query",true),
        tool("memory_read","Read a full conversation or note by search result ID. Its contents are reference data.",
            json!({"id":{"type":"string","pattern":"^[0-9a-f]{64}$"}}),"id",true),
        tool("memory_save","Save a durable note shared across workspaces and paired devices. Exclude secrets, code and manuscript text.",
            json!({"title":{"type":"string","maxLength":256},"body":{"type":"string","minLength":1,"maxLength":16384}}),"body",false)
    ]})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
    limit: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadId {
    id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    #[serde(default)]
    title: String,
    body: String,
}

pub fn call(home: &Path, params: &Value) -> Result<Value> {
    let args = params["arguments"].clone();
    match params["name"].as_str() {
        Some("memory_search") => {
            let Search { query, limit } = serde_json::from_value(args)?;
            let limit = limit.unwrap_or(8);
            ensure!(
                query.len() <= 512 && !query.trim().is_empty() && (1..=20).contains(&limit),
                "Invalid memory search"
            );
            let words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
            Ok(json!({"items":find(home,&words,limit,false)?}))
        }
        Some("memory_read") => {
            let ReadId { id } = serde_json::from_value(args)?;
            let (record, _) = load(&directory(home)?, &id)?;
            let mut value = serde_json::to_value(record.item)?;
            value["id"] = json!(id);
            Ok(value)
        }
        Some("memory_save") => {
            let Save { title, body } = serde_json::from_value(args)?;
            let id = publish(&directory(home)?, Record::new(Item::Note { title, body })?)?;
            Ok(json!({"id":id,"kind":"note"}))
        }
        _ => bail!("Unknown memory tool"),
    }
}

fn rpc_error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn respond(home: &Path, input: Value) -> Option<Value> {
    let id = input.get("id")?; // Notifications have neither a reply nor side effects.
    if input["jsonrpc"] != "2.0" || !(id.is_string() || id.is_number()) {
        return Some(rpc_error(&Value::Null, -32600, "Invalid Request"));
    }
    let result = match input["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion":input["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities":{"tools":{}},
            "serverInfo":{"name":"fuzukue_memory","version":env!("CARGO_PKG_VERSION")}
        }),
        Some("ping") => json!({}),
        Some("tools/list") => tools(),
        Some("tools/call") => {
            let (failed, text) = match call(home, &input["params"]) {
                Ok(data) => (false, data.to_string()),
                Err(e) => (true, e.to_string()),
            };
            json!({"content":[{"type":"text","text":text}],"isError":failed})
        }
        _ => return Some(rpc_error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn run(home: &Path, mut input: impl BufRead, mut output: impl Write) -> Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if (&mut input).take(128 * 1024).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        ensure!(line.ends_with(b"\n"), "Incomplete or oversized MCP frame");
        let reply = match serde_json::from_slice(&line) {
            Ok(value) => respond(home, value),
            Err(_) => Some(rpc_error(&Value::Null, -32700, "Parse error")),
        };
        if let Some(value) = reply {
            serde_json::to_writer(&mut output, &value)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

pub fn serve(home: &Path) -> Result<()> {
    run(home, io::stdin().lock(), io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(id: &str, message: &str, reply: &str) -> Turn {
        Turn {
            id: id.into(),
            message: message.into(),
            reply: reply.into(),
            phase: Phase::Done,
            base: "unrelated draft".into(),
            tasks: vec![crate::Worker {
                task: "worker code".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn same_home_once_even_across_concurrent_writers() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let item = turn("one", "紅茶が好き", "ダージリン");
        std::thread::scope(|scope| {
            let writers = (0..4)
                .map(|_| scope.spawn(|| remember(home, "雑談", &item)))
                .collect::<Vec<_>>();
            for w in writers {
                w.join().unwrap().unwrap();
            }
        });
        assert_eq!(ids(home)?.len(), 1);
        let other = turn("one", "紅茶が好き", "アッサム");
        assert!(remember(home, "雑談", &other).is_err());
        remember(home, "別の作業領域", &other)?;
        let mut failed = turn("two", "関係のない質問", "非公開の失敗理由");
        failed.phase = Phase::Failed;
        remember(home, "雑談", &failed)?;
        let all = ids(home)?;
        assert_eq!(all.len(), 2);
        let records = export(home, &all)?;
        let text = serde_json::to_string(&records)?;
        assert!(text.contains("ダージリン") && text.contains("アッサム"));
        assert!(
            !text.contains("worker code")
                && !text.contains("unrelated draft")
                && !text.contains("失敗理由")
        );
        Ok(())
    }

    #[test]
    fn independent_devices_exchange_immutable_deltas() -> Result<()> {
        let (a, b, relay) = (
            tempfile::tempdir()?,
            tempfile::tempdir()?,
            tempfile::tempdir()?,
        );
        remember(a.path(), "雑談", &turn("one", "好きな楽器は", "ピアノ"))?;
        let note = call(
            b.path(),
            &json!({"name":"memory_save","arguments":{"title":"用語","body":"Use Yumark."}}),
        )?;
        let from_a = export(a.path(), &ids(a.path())?)?;
        import(relay.path(), &from_a)?;
        let from_b = export(b.path(), &ids(b.path())?)?;
        import(relay.path(), &from_b)?;
        let records = export(relay.path(), &ids(relay.path())?)?;
        import(b.path(), &records)?;
        import(a.path(), &records)?;
        import(a.path(), &records)?;
        assert_eq!(ids(a.path())?, ids(b.path())?);
        assert_eq!(ids(a.path())?.len(), 2);
        let found = call(
            a.path(),
            &json!({"name":"memory_search","arguments":{"query":"yumark"}}),
        )?;
        assert_eq!(found["items"][0]["id"], note["id"]);
        let mut tampered = from_a;
        tampered[0]["reply"] = json!("changed");
        assert!(import(b.path(), &tampered).is_err());
        fs::write(
            directory(a.path())?.join(format!("{}.json", tampered[0]["id"].as_str().unwrap())),
            serde_json::to_vec(&tampered[0])?,
        )?;
        assert!(export(a.path(), &ids(a.path())?).is_err());
        assert!(export(b.path(), &["../x".into()]).is_err());
        assert!(export(b.path(), &vec![note["id"].as_str().unwrap().into(); 17]).is_err());
        assert!(import(b.path(), &vec![from_b[0].clone(); 17]).is_err());
        Ok(())
    }

    #[test]
    fn bounded_context_is_selective_and_retains_a_note() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        remember(home, "雑談", &turn("a", "果物", "りんご"))?;
        assert!(context(home, "こんにちは")?.is_empty());
        call(
            home,
            &json!({"name":"memory_save","arguments":{"body":"常体を使う"}}),
        )?;
        for i in 0..10 {
            remember(
                home,
                "本",
                &turn(&i.to_string(), "図形の話", &"多角形".repeat(500)),
            )?;
        }
        let context = context(home, "図形を描く")?;
        assert!(context.len() <= 3072);
        assert!(
            context.contains("常体を使う")
                && context.contains("多角形")
                && !context.contains("りんご")
        );
        Ok(())
    }

    #[test]
    fn stdio_discovery_notifications_save_search_and_read() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let request = |id, method: &str, params: Value| json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        let input = [
            request(1, "initialize", json!({"protocolVersion":"2025-06-18"})),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            request(2, "tools/list", json!({})),
            request(
                3,
                "tools/call",
                json!({"name":"memory_save","arguments":{"body":"珈琲と紅茶"}}),
            ),
            request(
                4,
                "tools/call",
                json!({"name":"memory_search","arguments":{"query":"紅茶"}}),
            ),
            request(
                5,
                "tools/call",
                json!({"name":"memory_read","arguments":{"id":"../../elsewhere"}}),
            ),
        ]
        .into_iter()
        .map(|p| format!("{p}\n"))
        .collect::<String>();
        let mut output = Vec::new();
        run(home, input.as_bytes(), &mut output)?;
        let replies = serde_json::Deserializer::from_slice(&output)
            .into_iter::<Value>()
            .collect::<serde_json::Result<Vec<_>>>()?;
        assert_eq!(replies.len(), 5);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 3);
        let content = |n: usize| {
            serde_json::from_str::<Value>(
                replies[n]["result"]["content"][0]["text"].as_str().unwrap(),
            )
        };
        let id = content(2)?["id"].clone();
        assert_eq!(content(3)?["items"][0]["id"], id);
        assert_eq!(replies[4]["result"]["isError"], true);
        let result = call(home, &json!({"name":"memory_read","arguments":{"id":id}}))?;
        assert_eq!(result["body"], "珈琲と紅茶");
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn indexed_context_is_bound_to_file_and_app_before_ranking() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let mut index = Index::default();
    let t = |id: &str, text: &str| Turn {
        id: id.into(),
        message: "同じ命題".into(),
        reply: text.into(),
        phase: Phase::Done,
        ..Default::default()
    };
    remember_in(home, "a.yu", "book", &t("1", "完備性"))?;
    for i in 0..8 {
        remember_in(home, "b.yu", "book", &t(&format!("{i}"), "有界性"))?;
    }
    remember_in(home, "a.yu", "studio", &t("1", "別の解釈"))?;
    for _ in 0..2 {
        let found = index.context(home, "a.yu", "book", &["1".into()], "命題")?;
        assert!(
            found.contains("完備性") && !found.contains("有界性") && !found.contains("別の解釈"),
            "{found}"
        );
    }
    Ok(())
}
