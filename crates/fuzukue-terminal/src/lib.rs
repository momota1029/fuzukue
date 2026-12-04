//! Interactive shells for the local Windows desktop and its WSL distributions.
//!
//! A terminal runs with the desktop user's ordinary permissions. It is separate
//! from the execution policy and lifecycle of a Toryo job.

use std::{io, path::PathBuf};

#[cfg(windows)]
mod windows;

#[cfg(any(test, windows))]
mod launch;

/// The environment that owns the selected working directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TerminalTarget {
    /// An absolute Windows filesystem path for PowerShell.
    Native { working_directory: PathBuf },
    /// An absolute Linux path in the named or default WSL distribution.
    ///
    /// The distribution name must be a single token. The working directory
    /// can contain spaces and backslashes. Double quotes are unsupported by
    /// the `wsl.exe --cd` parser.
    Wsl {
        distribution: Option<String>,
        working_directory: String,
    },
}

/// Terminal dimensions in character cells.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalSize {
    columns: i16,
    rows: i16,
}

impl TerminalSize {
    pub fn new(columns: u16, rows: u16) -> io::Result<Self> {
        match (i16::try_from(columns), i16::try_from(rows)) {
            (Ok(columns), Ok(rows)) if columns > 0 && rows > 0 => Ok(Self { columns, rows }),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "terminal rows and columns must be between 1 and 32767",
            )),
        }
    }

    pub fn columns(self) -> u16 {
        self.columns as u16
    }

    pub fn rows(self) -> u16 {
        self.rows as u16
    }
}

impl Default for TerminalSize {
    fn default() -> Self {
        Self {
            columns: 80,
            rows: 24,
        }
    }
}

/// Data from one terminal. Consume events in order with a single reader.
#[derive(Debug)]
pub enum TerminalEvent {
    /// A chunk of the merged terminal byte stream, including VT sequences.
    /// A UTF-8 character or escape sequence can span multiple chunks.
    Output(Vec<u8>),
    /// The shell's exit code, delivered after its final output.
    Exited(u32),
}

/// Transport for one live terminal with a single output consumer.
///
/// Input and resize can run while the reader is waiting for output. A frontend
/// should send successive input events in order and drain output while the
/// session is open.
#[async_trait::async_trait]
pub trait TerminalTransport: Send + Sync {
    async fn read_event(&self) -> io::Result<Option<TerminalEvent>>;
    async fn write_input(&self, bytes: &[u8]) -> io::Result<()>;
    async fn resize(&self, size: TerminalSize) -> io::Result<()>;

    /// Request shutdown without waiting for the host process. This is idempotent.
    /// Buffered output may remain readable. New input and resize requests fail.
    fn close(&self);
}

/// Owns a transport and requests its shutdown when dropped.
pub struct TerminalSession {
    transport: Box<dyn TerminalTransport>,
}

impl TerminalSession {
    /// Open a terminal at the selected directory. Opening uses blocking OS APIs.
    pub fn open(target: TerminalTarget, size: TerminalSize) -> io::Result<Self> {
        #[cfg(windows)]
        {
            Ok(Self::from_transport(windows::ConPty::open(target, size)?))
        }
        #[cfg(not(windows))]
        {
            let _ = (target, size);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "opening a Windows or WSL terminal requires a Windows host",
            ))
        }
    }

    pub fn from_transport(transport: impl TerminalTransport + 'static) -> Self {
        Self {
            transport: Box::new(transport),
        }
    }

    /// Returns `None` at the end of the event stream.
    pub async fn read_event(&self) -> io::Result<Option<TerminalEvent>> {
        self.transport.read_event().await
    }

    pub async fn write_input(&self, bytes: &[u8]) -> io::Result<()> {
        self.transport.write_input(bytes).await
    }

    pub async fn resize(&self, size: TerminalSize) -> io::Result<()> {
        self.transport.resize(size).await
    }

    pub fn close(&self) {
        self.transport.close();
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.close();
    }
}
