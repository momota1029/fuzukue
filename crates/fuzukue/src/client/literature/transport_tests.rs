use super::*;
use crate::document_browser::{document_roots, list_environment_files};
use fuzukue_server_protocol::{
    negotiation::Hello, Document, DocumentChunk, DocumentRoot, FileEntry,
};
use smol::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const HOST: &str = "mac-fixture";
const SHELF: &str = "/fixture/研究 資料";
const GENERATION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn document(id: &str, path: &str) -> Document {
    Document {
        id: id.into(),
        locator: DocumentLocator {
            toryo_id: HOST.into(),
            root_id: ENVIRONMENT_DOCUMENT_ROOT.into(),
            relative_path: format!("{SHELF}/{path}"),
        },
        display_name: path.rsplit('/').next().unwrap().into(),
        parent: None,
    }
}

fn reply(request: Request) -> Response {
    let files = [
        document("index", "Lantern.fuzukue-literature.json"),
        document(
            "detail",
            &format!("Lantern.literature-{GENERATION}/0/0.json"),
        ),
        document("card", "Lantern/pool/claims/図書.md"),
        document("other-host", "Lantern/src/other.md"),
    ];
    match request {
        Request::Hello { offer } => Response::HelloAck {
            ack: Hello::local(&[]).negotiate(&offer).unwrap(),
        },
        Request::ListEnvironments => Response::DocumentRoots {
            roots: vec![DocumentRoot {
                toryo_id: HOST.into(),
                root_id: ENVIRONMENT_DOCUMENT_ROOT.into(),
                name: "Mac fixture".into(),
            }],
        },
        Request::ListEnvironmentFiles { toryo_id, path } => {
            assert_eq!(toryo_id, HOST);
            let entries = files
                .iter()
                .filter(|file| {
                    file.locator.relative_path == path || (path == SHELF && file.id == "index")
                })
                .map(|file| FileEntry {
                    name: file.display_name.clone(),
                    relative_path: file.locator.relative_path.clone(),
                    is_directory: false,
                    document_id: Some(file.id.clone()),
                    size: None,
                    modified: None,
                })
                .collect();
            Response::FileEntries {
                toryo_id,
                relative_path: path,
                entries,
            }
        }
        Request::GetDocument { document_id } => {
            let mut document = files
                .into_iter()
                .find(|file| file.id == document_id)
                .unwrap();
            if document_id == "other-host" {
                document.locator.toryo_id = "wrong-host".into();
            }
            Response::Document { document }
        }
        Request::ReadDocumentRange {
            document_id,
            expected_locator,
            offset,
            length,
            revision,
        } => {
            assert_eq!(
                expected_locator.as_ref(),
                files
                    .iter()
                    .find(|file| file.id == document_id)
                    .map(|file| &file.locator)
            );
            let text = match document_id.as_str() {
                "index" => format!(r#"{{"format":"fuzukue-literature","version":1,"generation":"{GENERATION}","title":"Lantern","entries":[{{"id":"reader","kind":"claim","title":"Reader","class":"gap"}}]}}"#),
                "detail" => r#"{"id":"reader","kind":"claim","card":"pool/claims/図書.md","body":"雨の日","groups":{"supports":[],"against":[],"null":[],"context":[]}}"#.into(),
                "card" => "雨の日".into(),
                _ => panic!("Read an unverified document"),
            };
            let snapshot = fuzukue_server_protocol::DocumentSnapshot::new(text);
            assert!(revision
                .as_ref()
                .is_none_or(|revision| revision == &snapshot.revision));
            let total_bytes = snapshot.text.len();
            let end = snapshot.text.floor_char_boundary(offset + length);
            Response::DocumentRangeRead {
                document_id,
                chunk: DocumentChunk {
                    revision: snapshot.revision,
                    offset,
                    total_bytes,
                    text: snapshot.text[offset..end].into(),
                    has_more: end < total_bytes,
                },
            }
        }
        _ => panic!("Unexpected request from the Literature flow"),
    }
}

#[test]
fn literature_environment_files_open_details_and_references_over_wire() -> Result<()> {
    let address = "127.0.0.2:1".parse().unwrap();
    let serve = |stream: smol::Async<std::os::unix::net::UnixStream>| {
        smol::spawn(async move {
            let mut peer = BufReader::new(stream);
            let mut line = String::new();
            while peer.read_line(&mut line).await.unwrap_or_default() > 0 {
                let frame =
                    serde_json::to_string(&reply(serde_json::from_str(&line).unwrap())).unwrap();
                if peer
                    .get_mut()
                    .write_all(format!("{frame}\n").as_bytes())
                    .await
                    .is_err()
                {
                    break;
                }
                line.clear();
            }
        })
        .detach();
    };
    crate::wire::socket_fixture::run(address, serve, || {
        smol::block_on(timely(async {
            let roots = document_roots(address).await?;
            let root = &roots[0];
            assert_eq!(root.root_id, ENVIRONMENT_DOCUMENT_ROOT);
            let entries = list_environment_files(address, &root.toryo_id, SHELF).await?;
            let id = entries[0].document_id.clone().unwrap();
            // Files activation and tab restoration both reopen the listed ID.
            let Response::Document { document } =
                crate::wire::command(address, &Request::GetDocument { document_id: id }).await?
            else {
                anyhow::bail!("Missing document");
            };
            let file = DocumentFile::from(&document);
            let (location, index) = manifest(address, &file).await?;
            let entry = &index.entries[0];
            let detail = detail(
                address,
                location.detail(&index.generation, 0),
                &entry.id,
                entry.kind,
            )
            .await?;
            let locator = location
                .reference(detail.card.as_deref().unwrap(), Target::Claim)
                .unwrap();
            let card = resolve(address, locator).await?;
            assert_eq!(
                card.read_bounded_text(address, DETAIL_LIMIT).await?.text,
                "雨の日"
            );
            let text = reading::excerpt(
                fuzukue_i18n::Locale::JAPANESE,
                &location,
                entry,
                detail,
                None,
            );
            assert!(text.contains("Lantern/pool/claims/図書.md"));
            assert!(!text.contains(SHELF));
            let wrong_host = location.reference("src/other.md", Target::Source).unwrap();
            assert!(resolve(address, wrong_host).await.is_err());
            Ok(())
        }))
    })
}
