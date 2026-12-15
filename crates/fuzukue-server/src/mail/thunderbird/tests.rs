use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;

use serde_json::{json, Value};

use super::*;
use crate::mail::{unwrap_mail, Store};

const DICTIONARY: &str = r#"// <!-- <mdb:mork:z v="1.4"/> -->
< <(a=c)> // (f=iso-8859-1)
(80=ns:msg:db:row:scope:msgs:all)(88=flags)(96=ns:msg:db:table:kind:msgs)
(97=ns:msg:db:table:kind:thread)(B4=storeToken)(83=message-id)(9C=msgOffset)(9D=offlineMsgSize)>
"#;

fn data(subject: &str, id: &str, extra: &str, body: &str) -> Vec<u8> {
    format!(
        "Date: Tue, 22 Sep 2026 12:00:00 +0000\r\nFrom: Editor <editor@example.invalid>\r\n\
         To: fixture@example.invalid\r\nSubject: {subject}\r\nMessage-ID: <{id}@fixture.invalid>\r\n\
         {extra}\r\n{body}\r\n"
    ).into_bytes()
}

fn record(store: &mut Vec<u8>, bytes: &[u8]) -> usize {
    let offset = store.len();
    store.extend(b"From - Tue Sep 22 12:00:00 2026\r\n");
    store.extend(bytes);
    store.extend(b"\r\n");
    offset
}

fn store_config(path: &Path, folders: &str) -> Result<Option<std::sync::Arc<Store>>> {
    let config = path.join("mail.toml");
    fs::write(&config, format!(r#"
[[accounts]]
kind = "thunderbird"
name = "university"
user = "fixture@example.invalid"
profile = '{}'
store = "ImapMail/example.invalid"
{folders}
"#, path.display()))?;
    Store::from_file(&config, &path.join("state"))
}

fn args<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

#[tokio::test]
async fn mbox_only_reads_live_committed_rows_and_ids_survive_compaction() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = fs::canonicalize(temp.path())?;
    let dir = root.join("ImapMail/example.invalid");
    fs::create_dir_all(&dir)?;
    let inbox = dir.join("INBOX");
    let summary = dir.join("INBOX.msf");
    let first = data("Manuscript decision", "first", "X-Mozilla-Status: 0001\r\n", ">From escaped");
    let deleted = data("Orphaned cached content", "deleted", "", "do not return");
    let flagged = data("Delete flag in summary", "flagged", "", "do not return");
    let partial = data("A pending append", "partial", "", "a full-looking partial body\r\n");
    let mut bytes = Vec::new();
    let tomb = record(&mut bytes, &deleted);
    let committed = record(&mut bytes, &first);
    let flagged = record(&mut bytes, &flagged);
    let pending = record(&mut bytes, &partial);
    let raw_deleted = record(&mut bytes, &data(
        "Expunged raw record", "raw-deleted", "X-Mozilla-Status: 0008\r\n", "ignore",
    ));
    record(&mut bytes, &data("Unindexed append", "pending", "", "ignore"));
    fs::write(&inbox, &bytes)?;
    fs::write(&summary, format!(
        "{DICTIONARY}<(A0={committed})(A1=first@fixture.invalid)>\
         {{1:^80 {{(k^96:c)(s=9)}} [1(^88=80)(^B4={tomb})(^83=deleted@fixture.invalid)] \
         [2(^88=80)(^B4^A0)(^83^A1)] [3(^88=200080)(^B4={flagged})(^83=flagged@fixture.invalid)] \
         [4(^88=80)(^B4={pending})(^83=partial@fixture.invalid)(^9D=fffff)] \
         [5(^88=80)(^B4={raw_deleted})(^83=raw-deleted@fixture.invalid)]}}\
         {{2:^80 {{(k^97:c)(s=9)2:m}} 1 2 3 }}\
         @$${{2{{@ {{1:^80 -1}} @$$}}2}}@"
    ))?;
    fs::write(dir.join("Private"), &bytes)?;
    fs::write(dir.join("Private.msf"), fs::read(&summary)?)?;
    let store = store_config(&root, r#"folders = { INBOX = "INBOX" }"#)?.unwrap();
    let listed = store.folders(args(json!({"account":"university"}))).await?;
    assert_eq!(listed["folders"].as_array().unwrap().len(), 1);
    assert!(store.search(args(json!({"query":"","account":"university","folder":"Private"}))).await.is_err());
    let search = store.search(args(json!({"query":"From escaped","unseen":true}))).await?;
    let hit = &search["hits"][0];
    let id = hit["id"].as_str().unwrap();
    assert!(unwrap_mail(id)?.starts_with("university:INBOX:tb-"));
    assert!(hit["uid"].is_null());
    assert!(store.read(args(json!({"id":id.replace(":INBOX:",":Private:")}))).await.is_err());
    let all = store.search(args(json!({"query":""}))).await?;
    assert_eq!(all["hits"].as_array().unwrap().len(), 1);
    let read = store.read(args(json!({"id":id}))).await?;
    assert!(unwrap_mail(read["body"].as_str().unwrap())?.contains("From escaped"));

    let patch_at = first.windows(4).position(|window| window == b"0001").unwrap();
    let mut first = first;
    first[patch_at + 3] = b'0';
    bytes.clear();
    record(&mut bytes, &first);
    fs::write(&inbox, &bytes)?;
    fs::write(&summary, format!(
        "{DICTIONARY}{{1:^80 {{(k^96:c)}} [2(^88=81)(^B4=0)(^83=first@fixture.invalid)]}}"
    ))?;
    assert!(store.read(args(json!({"id":id}))).await.is_ok());
    assert_eq!(store.search(args(json!({"query":"","unseen":true}))).await?["hits"], json!([]));
    let baseline = store.journal(args(json!({"since":"2026-09-21","new_only":true}))).await?;
    assert_eq!(baseline["messages"], json!([]));

    let mut file = fs::OpenOptions::new().append(true).open(&summary)?;
    file.write_all(b"@$${3{@ {1:^80 -2}")?;
    assert!(store.read(args(json!({"id":id}))).await.is_err());
    file.write_all(b" @$$}3}@")?;
    assert!(store.read(args(json!({"id":id}))).await.is_err());
    assert_eq!(store.search(args(json!({"query":""}))).await?["hits"], json!([]));
    Ok(())
}

#[tokio::test]
async fn maildir_wraps_japanese_thread_and_withholds_review_body() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = fs::canonicalize(temp.path())?;
    let dir = root.join("ImapMail/example.invalid");
    let inbox = dir.join("INBOX");
    let archive = dir.join("Archive");
    for path in [&inbox, &archive] {
        fs::create_dir_all(path.join("cur"))?;
        fs::create_dir_all(path.join("tmp"))?;
    }
    let (body, _, _) = encoding_rs::ISO_2022_JP.encode("日本語本文");
    let mut message = data("=?UTF-8?B?5pel5pys6Kqe?=", "first",
        "Content-Type: text/plain; charset=ISO-2022-JP\r\n", "");
    message.truncate(message.len() - 2);
    message.extend(&*body);
    fs::write(inbox.join("cur/first"), &message)?;
    fs::write(inbox.join("cur/trashed:2,T"), &message)?;
    fs::write(inbox.join("tmp/unpublished"), &message)?;
    let review = data("査読依頼", "review", "References: <first@fixture.invalid>\r\n",
        "unique-review-body");
    fs::write(archive.join("cur/review"), &review)?;
    let attachment = data("Manuscript decision", "parts",
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=x\r\nReferences: <first@fixture.invalid>\r\n",
        "--x\r\nContent-Type: text/plain\r\n\r\nhello\r\n--x\r\nContent-Type: application/octet-stream\r\n\
         Content-Disposition: attachment; filename=\"test.txt\"\r\nContent-Transfer-Encoding: base64\r\n\r\nSGVsbG8=\r\n--x--");
    fs::write(archive.join("cur/parts"), &attachment)?;
    fs::write(dir.join("INBOX.msf"), format!(
        "{DICTIONARY}{{1:^80 {{(k^96:c)}} \
         [1(^88=80)(^B4=first)(^83=first@fixture.invalid)] \
         [2(^88=80)(^B4=trashed:2,T)] [3(^88=80)(^B4=unpublished)]}}"
    ))?;
    fs::write(dir.join("Archive.msf"), format!(
        "{DICTIONARY}{{1:^80 {{(k^96:c)}} \
         [1(^88=81)(^B4=review)(^83=review@fixture.invalid)] \
         [2(^88=80)(^B4=parts)(^83=parts@fixture.invalid)]}}"
    ))?;

    let store = store_config(&root, r#"folders = { INBOX = "INBOX", Archive = "Archive" }"#)?.unwrap();
    let reply = store.search(args(json!({"query":"日本語本文","subject":"日本語"}))).await?;
    assert_eq!(reply["hits"].as_array().unwrap().len(), 1);
    let id = reply["hits"][0]["id"].as_str().unwrap();
    let thread = store.thread(args(json!({"id":id}))).await?;
    let rows = thread["messages"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let withheld = rows.iter().find(|row| row["body_withheld"] == true).unwrap();
    assert!(withheld["body"].is_null());
    assert!(!thread.to_string().contains("unique-review-body"));
    let review_id = withheld["id"].as_str().unwrap();
    assert!(store.read(args(json!({"id":review_id}))).await.is_err());
    assert!(store.save(root.clone(), args(json!({"id":review_id,"part":1}))).await.is_err());
    assert!(store.draft(root.clone(), args(json!({
        "account":"university","in_reply_to_id":review_id,"to":"fixture@example.invalid",
        "subject":"fixture","body":"fixture"
    }))).await.is_err());
    assert_eq!(store.search(args(json!({"query":"unique-review-body","folder":"Archive"}))).await?["hits"], json!([]));
    let parts = store.search(args(json!({"query":"","folder":"Archive","has_attachment":true}))).await?;
    let parts_id = parts["hits"][0]["id"].as_str().unwrap();
    let raw = store.read_raw(parts_id).await?;
    assert_eq!(mime::attachment(&raw.bytes, 3)?.1, b"Hello");
    let saved = store.save(root.clone(), args(json!({"id":parts_id,"part":3}))).await?;
    let saved = unwrap_mail(saved["path"].as_str().unwrap())?;
    assert_eq!(fs::read(root.join(saved))?, b"Hello");
    let draft = store.draft(root.clone(), args(json!({
        "account":"university","in_reply_to_id":id,"to":"fixture@example.invalid",
        "subject":"fixture","body":"fixture"
    }))).await?;
    assert_eq!(draft["compose_started"], false);
    let draft = fs::read_to_string(root.join(draft["path"].as_str().unwrap()))?;
    assert!(draft.contains("In-Reply-To: <first@fixture.invalid>"));
    assert_eq!(store.journal(args(json!({"since":"2026-09-21"}))).await?["messages"]
        .as_array().unwrap().len(), 2);
    Ok(())
}

#[tokio::test]
async fn no_folders_are_selected_implicitly_and_symlinks_do_not_redirect() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = fs::canonicalize(temp.path())?;
    let dir = root.join("ImapMail/example.invalid");
    fs::create_dir_all(&dir)?;
    symlink(root.join("outside"), dir.join("INBOX"))?;
    fs::write(root.join("outside"), b"outside")?;
    let store = store_config(&root, "")?.unwrap();
    assert_eq!(store.folders(args(json!({"account":"university"}))).await?["folders"], json!([]));
    assert_eq!(store.search(args(json!({"query":""}))).await?["hits"], json!([]));
    let store = store_config(&root, r#"folders = { INBOX = "INBOX" }"#)?.unwrap();
    assert!(store.search(args(json!({"query":""}))).await.is_err());
    assert!(store_config(&root, r#"folders = { INBOX = "../Other/INBOX" }"#).is_err());
    Ok(())
}
