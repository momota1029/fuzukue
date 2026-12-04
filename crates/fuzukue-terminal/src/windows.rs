mod host;

use self::host::{Console, ConsolePipes, Launch, Process};
use crate::{TerminalEvent, TerminalSize, TerminalTarget, TerminalTransport};
use async_channel::{Receiver, Sender};
use std::{
    io::{self, Read, Write},
    sync::mpsc,
    thread,
    time::Duration,
};
use tokio::sync::oneshot;
use windows_sys::Win32::Foundation::{ERROR_BROKEN_PIPE, ERROR_NO_DATA};

const CHUNK_BYTES: usize = 8192;
const EXIT_POLL: Duration = Duration::from_millis(100);
const CLOSE_GRACE_MS: u32 = 1000;

type Event = io::Result<TerminalEvent>;

pub(super) struct ConPty {
    commands: mpsc::Sender<Command>,
    input: Sender<Input>,
    output: Receiver<Event>,
}

struct Input {
    bytes: Vec<u8>,
    reply: oneshot::Sender<io::Result<()>>,
}

enum Command {
    Resize(TerminalSize, oneshot::Sender<io::Result<()>>),
    Close,
}

impl ConPty {
    pub(super) fn open(target: TerminalTarget, size: TerminalSize) -> io::Result<Self> {
        let launch = Launch::new(target)?;
        let (ready, receive) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("fuzukue-terminal-host".into())
            .spawn(move || match Host::start(launch, size) {
                Ok((transport, host)) => {
                    let _ = ready.send(Ok(transport));
                    host.run();
                }
                Err(err) => {
                    let _ = ready.send(Err(err));
                }
            })?;
        receive.recv().map_err(|_| closed())?
    }
}

#[async_trait::async_trait]
impl TerminalTransport for ConPty {
    async fn read_event(&self) -> io::Result<Option<TerminalEvent>> {
        self.output.recv().await.ok().transpose()
    }

    async fn write_input(&self, bytes: &[u8]) -> io::Result<()> {
        if self.input.is_closed() {
            return Err(closed());
        }
        for chunk in bytes.chunks(CHUNK_BYTES) {
            let (reply, result) = oneshot::channel();
            self.input
                .send(Input {
                    bytes: chunk.to_vec(),
                    reply,
                })
                .await
                .map_err(|_| closed())?;
            result.await.map_err(|_| closed())??;
        }
        Ok(())
    }

    async fn resize(&self, size: TerminalSize) -> io::Result<()> {
        if self.input.is_closed() {
            return Err(closed());
        }
        let (reply, result) = oneshot::channel();
        self.commands
            .send(Command::Resize(size, reply))
            .map_err(|_| closed())?;
        result.await.map_err(|_| closed())?
    }

    fn close(&self) {
        self.input.close();
        // This unblocks a reader stalled on a full output queue. It continues
        // draining ConPTY's pipe while the host closes the pseudoconsole.
        if self.output.close() {
            let _ = self.commands.send(Command::Close);
        }
    }
}

impl Drop for ConPty {
    fn drop(&mut self) {
        self.close();
    }
}

struct Host {
    console: Console,
    process: Process,
    commands: mpsc::Receiver<Command>,
    input: Sender<Input>,
    status: mpsc::SyncSender<io::Result<u32>>,
}

impl Host {
    fn start(launch: Launch, size: TerminalSize) -> io::Result<(ConPty, Self)> {
        let (console, pipes) = Console::create(size)?;
        let ConsolePipes {
            input: writer,
            output: reader,
            console_input,
            console_output,
        } = pipes;
        let (commands, control) = mpsc::channel();
        let (input, requests) = async_channel::bounded(4);
        let (events, output) = async_channel::bounded(32);
        let (status, exit) = mpsc::sync_channel(1);
        let read_commands = commands.clone();

        // Always drain output on a separate thread, including during startup
        // and ClosePseudoConsole on versions of Windows where it can block.
        thread::Builder::new()
            .name("fuzukue-terminal-output".into())
            .spawn(move || read_output(reader, events, exit, read_commands))?;
        thread::Builder::new()
            .name("fuzukue-terminal-input".into())
            .spawn(move || write_input(writer, requests))?;
        let process = console.spawn(launch);
        drop((console_input, console_output));

        Ok((
            ConPty {
                commands,
                input: input.clone(),
                output,
            },
            Self {
                console,
                process: process?,
                commands: control,
                input,
                status,
            },
        ))
    }

    fn run(self) {
        let result = self.serve();
        let Self {
            console,
            process,
            commands,
            input,
            status,
        } = self;
        input.close();
        drop(commands);
        let exit = match result {
            Ok(Some(code)) => {
                drop(console);
                Ok(code)
            }
            Ok(None) => close_process(console, &process),
            Err(err) => {
                let _ = close_process(console, &process);
                Err(err)
            }
        };
        let _ = status.send(exit);
    }

    fn serve(&self) -> io::Result<Option<u32>> {
        loop {
            if let Some(code) = self.process.wait(0)? {
                return Ok(Some(code));
            }
            match self.commands.recv_timeout(EXIT_POLL) {
                Ok(Command::Resize(size, reply)) => {
                    let result = if self.input.is_closed() {
                        Err(closed())
                    } else {
                        self.console.resize(size)
                    };
                    let _ = reply.send(result);
                }
                Ok(Command::Close) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

fn write_input(mut writer: impl Write, requests: Receiver<Input>) {
    while let Ok(Input { bytes, reply }) = requests.recv_blocking() {
        if requests.is_closed() {
            break;
        }
        let result = writer.write_all(&bytes);
        let failed = result.is_err();
        let _ = reply.send(result);
        if failed {
            break;
        }
    }
    requests.close();
    // Drop outstanding replies so their waiters see the closed session.
    while requests.try_recv().is_ok() {}
}

fn read_output(
    mut reader: impl Read,
    events: Sender<Event>,
    exit: mpsc::Receiver<io::Result<u32>>,
    commands: mpsc::Sender<Command>,
) {
    let mut buffer = [0; CHUNK_BYTES];
    let result = loop {
        match reader.read(&mut buffer) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                if !events.is_closed() {
                    let _ = events.send_blocking(Ok(TerminalEvent::Output(buffer[..n].to_vec())));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) if broken_pipe(&err) => break Ok(()),
            Err(err) => break Err(err),
        }
    };
    drop(reader);

    match result {
        Ok(()) => {
            if let Ok(status) = exit.recv() {
                let _ = events.send_blocking(status.map(TerminalEvent::Exited));
            }
        }
        Err(err) => {
            let _ = commands.send(Command::Close);
            let _ = events.send_blocking(Err(err));
        }
    }
    events.close();
}

fn broken_pipe(err: &io::Error) -> bool {
    err.raw_os_error()
        .is_some_and(|code| code as u32 == ERROR_BROKEN_PIPE || code as u32 == ERROR_NO_DATA)
}

fn close_process(console: Console, process: &Process) -> io::Result<u32> {
    let mut console = Some(console);
    thread::scope(|scope| {
        // Let the console hang up its clients. ClosePseudoConsole can block
        // on older Windows versions, so wait and terminate independently.
        // If the thread cannot start, release the console after stopping the process.
        let _ = thread::Builder::new()
            .name("fuzukue-terminal-close".into())
            .spawn_scoped(scope, || drop(console.take()));
        stop_process(process)
    })
}

fn stop_process(process: &Process) -> io::Result<u32> {
    if let Some(code) = process.wait(CLOSE_GRACE_MS)? {
        return Ok(code);
    }
    if let Err(err) = process.terminate() {
        // The child can exit between the wait and TerminateProcess.
        return process.wait(0)?.ok_or(err);
    }
    process
        .wait(CLOSE_GRACE_MS)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "waiting for the terminal to close"))
}

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "terminal session is closed")
}
