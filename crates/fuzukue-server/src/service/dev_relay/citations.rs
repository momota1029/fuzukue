#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "set FUZUKUE_EDIT_TEST_BRIDGE to the local toryo-server executable"]
async fn dev_relay_citations_round_trip() -> Result<()> {
    use std::{fs, process::Command};
    use toryo_core::{local::LocalServer, ActorId, CopyBackend, ProcessRunner, ToryoCore};

    let home = tempfile::tempdir()?;
    let root = home.path().join("paper");
    fs::create_dir(&root)?;
    ensure!(Command::new("git")
        .args(["init", "--quiet", "--template="])
        .current_dir(&root)
        .status()?
        .success());
    fs::write(root.join("main.tex"), r"\input{chapter}\bibliography{book}")?;
    fs::write(root.join("chapter.tex"), r"\citep{known,unknown}")?;
    fs::write(
        root.join("book.bib"),
        "@book{known, title={Ocean}}\n@misc{unused}",
    )?;
    for dir in ["pool/claims", "pool/records", "src"] {
        fs::create_dir_all(root.join(dir))?;
    }
    fs::write(root.join("pool/claims/water.md"),
        "---\nid: water\nkind: claim\nsupports: [r]\n---\n## Statement\nOcean sample.\n")?;
    fs::write(root.join("pool/records/data.yaml"),
        "- {id: r, src: book, src_release: '1', loc: Table 2}\n")?;
    fs::write(root.join("src/book.md"), "---\nid: book\nkind: source\nbibkey: known\nrelease: '2'\n---\n")?;
    fs::write(root.join("pool/reviews.yaml"), "water: {result: pass, date: 2026-05-01}\n")?;
    let core = ToryoCore::with_components(
        home.path().join("toryo"),
        Arc::new(CopyBackend),
        Arc::new(ProcessRunner),
        Default::default(),
    )?;
    let actor = ActorId("fixture".into());
    let workspace = core
        .register_workspace(
            &actor,
            &toryo_core::RequestId("register".into()),
            &root,
            Default::default(),
        )?
        .accepted
        .id;
    let mut toryo = LocalServer::bind(core, actor)?;
    let key_file = home.path().join("owner-key");
    fs::write(&key_file, toryo.enable_agent_access()?)?;
    let bridge = std::env::var("FUZUKUE_EDIT_TEST_BRIDGE")?;
    let mut server = super::super::document_tests::fixture(home.path())?;
    server.settings = toml::from_str(&format!("port = 0\n[models]\nfront = 'fixture'\n[[toryo]]\nhost = 'fixture-pc'\ndistro = 'fixture'\nuser = 'fixture'\nbridge = {bridge:?}\nsocket = {:?}\nowner_key_file = {key_file:?}\nproject_workspace = {:?}\nproject_model = 'fixture'\n", toryo.socket_path(), workspace.0))?;
    let serving = tokio::spawn(toryo.serve());
    let Response::FileEntries { entries, .. } = server
        .document_request(Request::ListFiles {
            toryo_id: "fixture-pc".into(),
            relative_path: String::new(),
        })
        .await
    else {
        anyhow::bail!("listing failed")
    };
    let document = entries
        .into_iter()
        .find(|e| e.name == "main.tex")
        .unwrap()
        .document_id
        .unwrap();
    let keys = tempfile::tempdir()?;
    let (auth, device, seed) = dev::fixture(keys.path())?;
    let session = instance(&device, [8; 32]);
    let (acceptor, pin) = Instance::acceptor()?;
    let (zno, win) = duplex(16384);
    let (relay, wsl) = duplex(16384);
    let windows = async {
        let (outer, id) = auth
            .authenticate_peer(win, &device.peer, async { Ok(true) })
            .await?;
        let inner = session.connect(relay, pin, Kind::Client);
        dev::publication::route(&auth, id, outer, None, inner).await
    };
    let backend = async {
        let (kind, mut stream) = session.accept(&acceptor, wsl).await?;
        session.confirm(&mut stream, kind).await?;
        serve_client(&server, &RwLock::new(false), &session, stream).await
    };
    let client = async {
        let mut io = BufReader::new(tls::authenticate(zno, &device.settings, &seed).await?);
        for request in [
            Request::Hello {
                offer: Hello::local(&[negotiation::CITATIONS, negotiation::CITATION_LOCATIONS, negotiation::CITATION_LITERATURE]),
            },
            Request::SearchCitations {
                document: document.clone(),
                query: "ocean".into(),
                limit: 1,
            },
            Request::ListCitationLocations {
                document: document.clone(),
                key: "known".into(),
                bib_file: Some("book.bib".into()),
                offset: 0,
            },
            Request::ListCitationLiterature {
                document: document.clone(),
                key: "known".into(),
                bib_file: "book.bib".into(),
                offset: 0,
            },
            Request::CheckCitations {
                document: document.clone(),
            },
        ] {
            io.write_all(format!("{}\n", serde_json::to_string(&request)?).as_bytes())
                .await?;
            io.flush().await?;
            let mut line = String::new();
            io.read_line(&mut line).await?;
            match (request, serde_json::from_str::<Response>(&line)?) {
                (Request::Hello { .. }, Response::HelloAck { ack }) => {
                    assert!(ack.writing().citations && ack.writing().citation_literature)
                }
                (Request::SearchCitations { .. }, Response::CitationMatches { matches }) => {
                    assert_eq!(matches.len(), 1);
                    assert_eq!(matches[0].key, "known");
                    assert_eq!(matches[0].usage.unwrap().count, 1);
                }
                (Request::ListCitationLocations { .. }, Response::CitationLocations(list)) => {
                    assert_eq!(list.root, "main.tex");
                    assert_eq!(list.definitions, ["book.bib"]);
                    assert_eq!(list.locations[0].file, "chapter.tex");
                    assert_eq!(list.locations[0].column, 8);
                }
                (Request::ListCitationLiterature { .. }, Response::CitationLiterature(page)) => {
                    use fuzukue_server_protocol::citations::LiteratureItem;
                    assert!(page.issues.is_empty());
                    let [LiteratureItem::Claim { id, record_release, source_release, review: Some(review), .. }] = &page.items[..] else {
                        anyhow::bail!("expected one claim with historical review")
                    };
                    assert_eq!(id, "water");
                    assert_eq!(record_release.as_deref(), Some("1"));
                    assert_eq!(source_release.as_deref(), Some("2"));
                    assert_eq!(review.reviewer, None);
                    assert_eq!(review.result.as_deref(), Some("pass"));
                    assert!(!root.join(".kyogo").exists());
                }
                (Request::CheckCitations { .. }, Response::CitationDiagnostics(result)) => {
                    assert_eq!(result.undefined[0].key, "unknown");
                    assert_eq!(result.undefined[0].file, "chapter.tex");
                    assert_eq!(result.undefined[0].line, Some(1));
                    assert_eq!(result.undefined[0].column, Some(14));
                    assert_eq!(result.unused[0].key, "unused");
                    assert_eq!(result.unused[0].bib_file, "book.bib");
                    assert_eq!(result.unused[0].line, Some(2));
                }
                _ => anyhow::bail!("unexpected reply {line}"),
            }
        }
        // End the session with the same local-only challenge as the other relay test.
        io.write_all(b"{\"op\":\"running_work_challenge\",\"local\":true}\n")
            .await?;
        io.flush().await?;
        let mut result = String::new();
        io.read_line(&mut result).await?;
        assert!(result.contains("unauthorized"));
        assert_eq!(io.read(&mut [0u8]).await?, 0);
        Ok::<_, anyhow::Error>(())
    };
    timeout(Duration::from_secs(12), async {
        tokio::try_join!(client, windows, backend)
    })
    .await??;
    serving.abort();
    Ok(())
}
