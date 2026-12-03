
mod w28_fixture {
    use super::*;
    use secretaire::store::{
        backup,
        front::{Access, Mutation, conversation, identity::Principal},
    };

    async fn enroll(public: &Public, device: [u8; 16], user: [u8; 16]) -> (H2Client, String) {
        let code = public.pairing.issue_enrollment(device, user, LIMIT).await.unwrap();
        let control = public.connect(Lane::Control).await;
        let mut request = registration(device, code);
        request.meta.as_mut().unwrap().destination_data_id = Some(public.db.identity().wire_data_id().unwrap());
        let device = registered(rpc(&control, None, "Register", request).await);
        (control, device.authorization_header().unwrap())
    }

    async fn history(
        public: &Public, link: &H2Client, bearer: &str, cursor: Option<Vec<u8>>,
    ) -> Outcome {
        let mut request = message([85; 16], Operation::ReadHistory(wire::ReadHistory {
            thread_id: Some(wire_id(THREAD)),
            page: Some(wire::PageRequest { after: cursor, limit: Some(1) }),
        }));
        request.meta.as_mut().unwrap().destination_data_id = Some(public.db.identity().wire_data_id().unwrap());
        rpc(link, Some(bearer), "ReadHistory", request).await
    }

    fn page(outcome: Outcome) -> wire::HistoryPage {
        let Outcome::Result(result) = outcome else { panic!("history reader returned an error") };
        let Some(Value::History(page)) = result.value else { panic!("missing history page") };
        page
    }

    async fn fetch(public: &Public, bearer: &str, path: &str) -> (StatusCode, Option<Bytes>) {
        let bulk = public.connect(Lane::Bulk).await;
        let request = Request::get(format!("https://{FRONT_NAME}{path}"))
            .header(header::AUTHORIZATION, bearer).body(()).unwrap();
        let (reply, _) = bulk.request(request, true).await.unwrap();
        let reply = timeout(LIMIT, reply).await.unwrap().unwrap();
        let status = reply.status();
        let bytes = if status == StatusCode::OK {
            Some(Bytes::from(read_unary(reply.into_body()).await.unwrap()))
        } else {
            None
        };
        (status, bytes)
    }

    #[tokio::test]
    async fn w28_d13_attachment_history_and_generation_restore() {
        let inputs = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/w28/D13");
        let names: serde_json::Value = serde_json::from_slice(&fs::read(inputs.join("case.json")).unwrap()).unwrap();
        let source = StoreIdentity { generation: names["stale_generation"].as_i64().unwrap(), ..OWNER };
        let generation = names["generation"].as_i64().unwrap();
        let public = Public::start_on(source, &[]).await;
        let (control, bearer) = enroll(&public, DEVICE_ID, USER).await;
        let (other_link, other) = enroll(&public, [99; 16], OTHER).await;
        let bytes = Bytes::from(fs::read(inputs.join("attachment-a.txt")).unwrap());
        let mut request = message([50; 16], begin(THREAD, &bytes));
        request.meta.as_mut().unwrap().destination_data_id = Some(source.wire_data_id().unwrap());
        let upload = position(rpc(&control, Some(&bearer), "BeginUpload", request.clone()).await);
        assert_error(rpc(&other_link, Some(&other), "BeginUpload", request).await, ErrorCode::NotFound);
        let bulk = public.connect(Lane::Bulk).await;
        let result = put(&bulk, &bearer, &upload, bytes.clone(), None).await;
        assert_eq!(result.status, StatusCode::CREATED);
        let location = result.headers[header::LOCATION].to_str().unwrap().to_owned();
        let attachment = upload_id(&upload);
        assert_eq!(fetch(&public, &bearer, &location).await, (StatusCode::OK, Some(bytes.clone())));
        assert_eq!(fetch(&public, &other, &location).await, (StatusCode::NOT_FOUND, None));
        let id_path = format!("/bytes/v1/{}", handle_segment(attachment));
        assert_eq!(fetch(&public, &other, &id_path).await, (StatusCode::NOT_FOUND, None));

        let access = Access {
            principal: Principal { user_id: USER, authorization_generation: 1 },
            database_id: source.database_id, data_generation: source.generation,
        };
        let mutation = |id| Mutation { access, request_id: [id; 16] };
        let turn = [90; 16];
        conversation::start_turn(&public.db, mutation(91), THREAD, turn, 100).await.unwrap();
        let markdown = fs::read_to_string(inputs.join("legacy/threads/t-a.md")).unwrap();
        let legacy_text = markdown.split_once("## User\n\n").unwrap().1.trim().to_owned();
        for (index, (text, attachments)) in [
            (legacy_text.clone(), vec![attachment]), ("synthetic newest".into(), Vec::new()),
        ].into_iter().enumerate() {
            conversation::add_message(&public.db, mutation(92 + index as u8), THREAD, conversation::NewMessage {
                message_id: [94 + index as u8; 16], turn_id: turn, occurred_at_ms: 100,
                legacy_seq: None, kind: conversation::MessageKind::User, attachments, text, complete: true,
            }).await.unwrap();
        }
        let stored = conversation::history_page(&public.db, access, THREAD, None, 10).unwrap();
        assert_eq!(stored.items[1].attachments, [attachment]);
        let old_page = page(history(&public, &control, &bearer, None).await);
        let old_end = old_page.page.unwrap();
        let old_cursor = old_end.next.unwrap();
        let old_feed = old_end.at.unwrap();
        assert_eq!(old_feed.seq, stored.checkpoint.map(|row| row.last_seq));
        assert_error(history(&public, &other_link, &other, None).await, ErrorCode::NotFound);
        let old_item = page(history(&public, &control, &bearer, Some(old_cursor.clone())).await);
        assert_eq!(old_item.items[0].body, Some(wire::history_item::Body::Text(legacy_text.clone())));
        println!("D13 history storage resolves the attachment ID; public HistoryItem omits the attachment");

        let backup_dir = tempfile::tempdir().unwrap();
        let bundle = backup_dir.path().join("front.tar");
        let source_dir = public.shutdown().await;
        backup::backup(source_dir.path(), source, &bundle).unwrap();
        let restored_dir = tempfile::tempdir().unwrap();
        fs::remove_dir(restored_dir.path()).unwrap();
        let restored = backup::restore(&bundle, restored_dir.path(), source, source.generation, generation).unwrap();
        if let Some(artifacts) = std::env::var_os("W28_ARTIFACT_DIR") {
            let artifacts = std::path::PathBuf::from(artifacts);
            fs::create_dir_all(&artifacts).unwrap();
            fs::copy(&bundle, artifacts.join("front.tar")).unwrap();
        }
        let database = Arc::new(Store::open(restored_dir.path(), restored.identity, NonZeroUsize::MIN).unwrap());
        let restored_access = Access { data_generation: generation, ..access };
        let stored = conversation::history_page(&database, restored_access, THREAD, None, 10).unwrap();
        assert_eq!(stored.items[1].attachments, [attachment]);
        let public = Public::launch(restored_dir, database, &[]).await;
        let (control, bearer) = enroll(&public, [98; 16], USER).await;
        assert_error(history(&public, &control, &bearer, Some(old_cursor)).await, ErrorCode::InvalidArgument);
        let end = page(history(&public, &control, &bearer, None).await).page.unwrap();
        let feed = end.at.unwrap();
        assert_eq!(feed.feed_id, old_feed.feed_id);
        assert_eq!(feed.seq, old_feed.seq);
        assert_ne!(feed.epoch, old_feed.epoch);
        let older = page(history(&public, &control, &bearer, end.next).await);
        assert_eq!(older.items[0].body, Some(wire::history_item::Body::Text(legacy_text)));
        assert_eq!(fetch(&public, &bearer, &location).await, (StatusCode::NOT_FOUND, None));
        assert_eq!(fs::read(public.blob_path(&bytes)).unwrap().as_slice(), bytes.as_ref());
        println!("D13 restore preserves the blob and retires the old handle; the public history reader cannot reissue it");
        public.stop().await;
    }
}
