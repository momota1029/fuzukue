use super::*;
use std::{io::BufWriter, time::Duration};

fn write_thread(root: &Path, id: &str, count: usize, text: &str) -> Result<()> {
    let mut output = BufWriter::new(File::create(root.join(format!("{id}.md")))?);
    writeln!(output, "---\nid: {id}\ntitle: Synthetic\ncreated: 1\nupdated: 1\n---")?;
    for index in 0..count {
        writeln!(output, "{ENTRY}{{\"item\":\"msg-{index}\",\"actor\":{{\"kind\":\"claude\"}}}} -->\n## Claude\n\n{text}\n")?;
    }
    output.flush()?;
    Ok(())
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn process_memory_kib() -> (u64, u64, u64) {
    // Return unused glibc pages in this isolated test process before sampling.
    unsafe { libc::malloc_trim(0) };
    let rollup = fs::read_to_string("/proc/self/smaps_rollup").unwrap();
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let kib = |source: &str, field| source.lines().find_map(|line| line.strip_prefix(field))
        .unwrap().split_whitespace().next().unwrap().parse().unwrap();
    (kib(&rollup, "Rss:"), kib(&rollup, "Pss:"), kib(&status, "VmHWM:"))
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
#[ignore = "synthetic 283k-entry transcript memory and legacy replay measurement"]
fn synthetic_transcript_cache_memory() -> Result<()> {
    let project = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let root = project.path().join("threads");
    fs::create_dir(&root)?;
    let mut sizes = vec![
        ("thread-live".to_owned(), 25_000),
        ("thread-stale".to_owned(), 36_000),
        ("thread-dirty".to_owned(), 24_000),
        ("thread-unsaved".to_owned(), 9_000),
        ("thread-oversized".to_owned(), 65_000),
    ];
    let remainder = 283_087 - sizes.iter().map(|(_, count)| count).sum::<usize>();
    sizes.extend((0..21).map(|i| {
        (format!("thread-small-{i:02}"), remainder / 21 + usize::from(i < remainder % 21))
    }));
    let text = "x".repeat(1740_usize.saturating_sub(size_of::<Entry>() + 256));
    for (id, count) in &sizes {
        write_thread(&root, id, *count, &text)?;
    }
    let hub = crate::hub::Hub::with_timeline(state.path());
    hub.load_threads(project.path(), state.path());
    let base = process_memory_kib();
    let start = Instant::now();
    let (backlog, _) = hub.subscribe_client(0, true);
    let replay_ms = start.elapsed().as_millis();
    let replay_events = backlog.len();
    drop(backlog);
    let replay_cache = hub.try_cache_size().unwrap().1;
    let replay_memory = process_memory_kib();

    hub.publish(ServerEvent::TurnActivity { session: "thread-live".into(), running: true });
    let (warm, warm_memory) = hub.edit_threads(|store| {
        for (id, count) in &sizes {
            let slot = &store.threads[id].transcript;
            slot.check()?;
            assert_eq!(slot.items.len(), *count);
        }
        let past = Instant::now() - Duration::from_secs(180);
        for id in ["thread-live", "thread-stale"] {
            let thread = store.threads.get_mut(id).unwrap();
            thread.active = true;
            thread.transcript.last_activity = past;
            thread.transcript.accessed.set(past);
        }
        store.threads.get_mut("thread-dirty").unwrap().transcript.items.entry_mut(0).text.push('!');
        store.threads.get_mut("thread-unsaved").unwrap().transcript.source.take();
        store.threads["thread-oversized"].transcript.accessed.set(Instant::now());
        Ok((store.cache_size().transcript_source_bytes, process_memory_kib()))
    })?;
    hub.trim_idle_transcripts(Duration::from_secs(120));
    let retained = hub.try_cache_size().unwrap().1;
    let idle_memory = process_memory_kib();
    eprintln!(
        "synthetic transcripts=26 entries=283087 base_rss_pss_hwm_kib={base:?} legacy_events={replay_events} legacy_ms={replay_ms} legacy_cache_bytes={} legacy_rss_pss_hwm_kib={replay_memory:?} warm_bytes={warm} warm_rss_pss_hwm_kib={warm_memory:?} idle_entries={} idle_bytes={} idle_active_bytes={} idle_dirty_bytes={} idle_unsaved_bytes={} idle_evictable_bytes={} idle_rss_pss_hwm_kib={idle_memory:?}",
        replay_cache.transcript_source_bytes, retained.transcript_entries, retained.transcript_source_bytes,
        retained.transcript_active_bytes, retained.transcript_dirty_bytes, retained.transcript_unsaved_bytes,
        retained.transcript_evictable_bytes,
    );
    Ok(())
}

#[test]
fn legacy_replay_projects_cold_threads_without_warming_the_cache() -> Result<()> {
    let project = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let root = project.path().join("threads");
    fs::create_dir(&root)?;
    for id in ["thread-alfa", "thread-bravo"] {
        write_thread(&root, id, 2, "Saved message")?;
    }
    let hub = crate::hub::Hub::with_timeline(state.path());
    hub.load_threads(project.path(), state.path());
    let (events, _) = hub.subscribe_client(0, true);
    for id in ["thread-alfa", "thread-bravo"] {
        assert!(events.iter().any(|env| matches!(&env.event,
            ServerEvent::TextDelta { session, text, .. } if session == id && text == "Saved message")));
    }
    hub.read_threads(|store| {
        assert!(store.threads.values().all(|thread| thread.transcript.loaded.get().is_none()));
    });
    Ok(())
}

#[test]
fn idle_trim_keeps_writers_and_transcripts_with_unsaved_data() -> Result<()> {
    let project = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let root = project.path().join("threads");
    fs::create_dir(&root)?;
    let ids = ["thread-live", "thread-stale", "thread-dirty", "thread-unsaved", "thread-volatile"];
    for id in ids {
        write_thread(&root, id, 1, "Saved message")?;
    }
    let hub = crate::hub::Hub::with_timeline(state.path());
    hub.load_threads(project.path(), state.path());
    hub.publish(ServerEvent::TurnActivity { session: "thread-live".into(), running: true });
    hub.edit_threads(|store| {
        store.threads.get_mut("thread-stale").unwrap().active = true;
        store.threads.get_mut("thread-dirty").unwrap().transcript.items.entry_mut(0).text.push('!');
        store.threads["thread-unsaved"].transcript.check()?;
        store.threads.get_mut("thread-unsaved").unwrap().transcript.source.take();
        store.threads.get_mut("thread-volatile").unwrap().transcript.volatile_payloads = true;
        for id in ids {
            let thread = store.threads.get_mut(id).unwrap();
            let past = Instant::now() - Duration::from_secs(180);
            thread.transcript.check()?;
            thread.transcript.last_activity = past;
            thread.transcript.accessed.set(past);
        }
        Ok(())
    })?;
    hub.trim_idle_transcripts(Duration::from_secs(120));
    hub.read_threads(|store| {
        for id in ids.into_iter().filter(|&id| id != "thread-stale") {
            assert!(store.threads[id].transcript.loaded.get().is_some(), "{id}");
        }
        let stale = &store.threads["thread-stale"];
        assert!(stale.active);
        assert!(stale.transcript.loaded.get().is_none());
        assert_eq!(stale.transcript.items[0].text, "Saved message");
        assert_eq!(store.threads["thread-dirty"].transcript.items[0].text, "Saved message!");
    });
    Ok(())
}

#[test]
fn clean_payload_over_warm_limit_is_evicted_after_access() -> Result<()> {
    let project = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let root = project.path().join("threads");
    fs::create_dir(&root)?;
    write_thread(&root, "thread-hot", 1, "Saved message")?;
    let mut store = Store::load(project.path(), state.path(), &BTreeMap::new());
    let load = store.threads["thread-hot"].transcript.get();
    load.weight.set(Some(TRANSCRIPT_CACHE_BYTES + 1));
    store.trim_transcripts();
    let hot = &store.threads["thread-hot"].transcript;
    assert!(hot.loaded.get().is_some());
    hot.get().weight.set(Some(MAX_WARM_TRANSCRIPT_BYTES + 1));
    store.trim_transcripts();
    let hot = &store.threads["thread-hot"].transcript;
    assert!(hot.loaded.get().is_none());
    assert_eq!(hot.items[0].text, "Saved message");
    Ok(())
}
