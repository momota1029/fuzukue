//! In-process transport for hosts that own a single Toryo runtime.
use super::{agent::OwnerKey, serve_connection};
use crate::{ActorId, CommandSession, ToryoCore};
use std::{io, sync::Arc};
use tokio::io::{duplex, split, DuplexStream};

/// A private owner connection. No endpoint or owner key file is created.
#[derive(Clone)]
pub struct Embedded {
    session: CommandSession,
    key: Arc<OwnerKey>,
}

impl Embedded {
    pub fn new(core: ToryoCore, actor: ActorId) -> io::Result<Self> {
        Ok(Self {
            session: CommandSession::new(core, actor),
            key: Arc::new(OwnerKey::generate()?),
        })
    }

    pub fn owner_key(&self) -> &str {
        self.key.expose()
    }

    /// Preserve the local protocol's framing, negotiation and cancellation.
    /// Dropping the returned half signals disconnect to the same dispatcher
    /// used by LocalServer.
    pub fn connect(&self) -> DuplexStream {
        let (client, host) = duplex(64 * 1024);
        let (reader, writer) = split(host);
        tokio::spawn(serve_connection(
            reader,
            writer,
            true,
            self.session.clone(),
            Some(self.key.clone()),
        ));
        client
    }
}
