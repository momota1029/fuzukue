use super::{error, missing, send, Server};
use crate::store::compaction::{Admission, Claim, Outcome};
use anyhow::Result;
use fuzukue_server_protocol::Response;
use tokio::io::AsyncWrite;

struct Operation<'a> {
    server: &'a Server,
    claim: Claim,
    finished: bool,
}

impl Operation<'_> {
    fn finish(&mut self, outcome: Outcome) -> Result<()> {
        self.server.store.finish_compaction(&self.claim, outcome)?;
        self.finished = true;
        self.server.announce_changes();
        Ok(())
    }

    async fn run(mut self) -> Result<()> {
        let outcome = self.server.desk.compact(self.server, &self.claim).await.unwrap_or_else(|error| {
            eprintln!("fuzukue-server compaction in {}: {error:#}", self.claim.thread);
            Outcome::Failed
        });
        self.finish(outcome)
    }
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        // A cancelled connection task (e.g. enrollment expiry) must release
        // admission even if the provider never delivered a terminal event.
        if !self.finished {
            if let Err(error) = self.finish(Outcome::Failed) {
                eprintln!("Could not release context compaction: {error:#}");
            }
        }
    }
}

impl Server {
    pub(super) async fn compact_context(
        &self, thread: &str, revision: &str, output: &mut (impl AsyncWrite + Unpin),
    ) -> Result<()> {
        let response = match self.store.claim_compaction(thread, revision)? {
            Admission::Missing => missing(),
            Admission::Busy => error("busy", "The desk is busy"),
            Admission::Unavailable => error("unsupported_compaction", "No supported desk session"),
            Admission::Stale => error("stale_context", "The desk context has changed"),
            Admission::Started(claim) => {
                let accepted = Response::Accepted { thread_id: thread.to_owned(), cursor: claim.cursor };
                let operation = Operation { server: self, claim, finished: false };
                self.announce_changes();
                // Hold the service's request permit through completion. The
                // client gets a quick ack. A lost ack cannot cancel or retry
                // this operation, and every watcher sees the OpenWork result.
                let (sent, completed) = tokio::join!(send(output, accepted), operation.run());
                completed?;
                return sent;
            }
        };
        send(output, response).await
    }
}
