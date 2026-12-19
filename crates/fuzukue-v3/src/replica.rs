//! Exchange immutable memory records, never the manuscript or app state.
//! Each direction uses the same pair of ID snapshots. A later pass picks up
//! concurrent additions and any batches interrupted by disconnection.

use crate::{memory, wire::Remote, Reply, Request};
use anyhow::{bail, ensure, Result};
use std::{collections::BTreeSet, path::Path};

pub fn sync(remote: &mut Remote, home: &Path) -> Result<()> {
    let local: BTreeSet<_> = memory::ids(home)?.into_iter().collect();
    let Reply::MemoryIds { ids } = remote.call(Request::MemoryIds)? else {
        bail!("Expected memory IDs");
    };
    let mut server = BTreeSet::new();
    for id in ids {
        ensure!(
            memory::valid_id(&id) && server.insert(id),
            "Invalid or duplicate memory ID"
        );
    }

    let pull: Vec<_> = server.difference(&local).cloned().collect();
    for batch in pull.chunks(memory::MAX_BATCH) {
        let Reply::Records { records } = remote.call(Request::MemoryExport {
            ids: batch.to_vec(),
        })?
        else {
            bail!("Expected exported memories");
        };
        // Validate membership as well as the checksums checked by import.
        let mut received: Vec<_> = records.iter().filter_map(|r| r["id"].as_str()).collect();
        received.sort_unstable();
        ensure!(
            records.len() == batch.len()
                && received
                    .iter()
                    .copied()
                    .eq(batch.iter().map(String::as_str)),
            "Incomplete or unexpected memory batch"
        );
        memory::import(home, &records)?;
    }

    let push: Vec<_> = local.difference(&server).cloned().collect();
    for batch in push.chunks(memory::MAX_BATCH) {
        let records = memory::export(home, batch)?;
        ensure!(
            matches!(
                remote.call(Request::MemoryImport { records })?,
                Reply::Accepted
            ),
            "Memory batch was not accepted"
        );
    }
    Ok(())
}
