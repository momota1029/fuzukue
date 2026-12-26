//! Admission and shutdown use one gate. A connection with no pending
//! request may stay open indefinitely without preventing a tray shutdown.
use crate::Server;
use fuzukue_v3::{wire, Request};
use std::{
    io::{self, Read, Write},
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Default)]
struct State {
    stopping: bool,
    active: usize,
    last: Option<Instant>,
}

#[derive(Clone, Default)]
pub(crate) struct Activity(Arc<Mutex<State>>);

pub(crate) struct Work(Arc<Mutex<State>>);

impl Drop for Work {
    fn drop(&mut self) {
        let mut state = self.0.lock().unwrap();
        state.active -= 1;
    }
}

impl Activity {
    pub(crate) fn begin(&self) -> Option<Work> {
        let mut state = self.0.lock().unwrap();
        if state.stopping {
            return None;
        }
        state.active += 1;
        Some(Work(self.0.clone()))
    }

    pub(super) fn stop(&self, server: &Server) -> bool {
        let mut state = self.0.lock().unwrap();
        // The scheduler enters the gate before locking the queue. As long
        // as the gate stays closed no new request or job can pass this test.
        if state.active != 0 || !server.idle() {
            return false;
        }
        state.stopping = true;
        true
    }

    pub(super) fn disconnected(&self) {
        self.0.lock().unwrap().last = Some(Instant::now());
    }

    pub(super) fn last(&self) -> Option<Instant> {
        self.0.lock().unwrap().last
    }
}

// Observe the first application byte rather than counting a TCP connection
// or waiting until a potentially large request has been completely decoded.
struct Watch {
    inner: wire::Pipe,
    activity: Activity,
    request: Arc<Mutex<Option<Work>>>,
}

impl Read for Watch {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n != 0 {
            let mut guard = self.request.lock().unwrap();
            if guard.is_none() {
                *guard = Some(
                    self.activity
                        .begin()
                        .ok_or(io::ErrorKind::ConnectionAborted)?,
                );
            }
        }
        Ok(n)
    }
}

impl Write for Watch {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub(crate) struct Connection {
    pub(crate) pipe: wire::Pipe,
    request: Arc<Mutex<Option<Work>>>,
}

impl Connection {
    pub(super) fn new(inner: wire::Pipe, activity: Activity) -> Self {
        let request = Arc::new(Mutex::new(None));
        let pipe = Box::new(Watch {
            inner,
            activity,
            request: request.clone(),
        });
        Self { pipe, request }
    }

    pub(crate) fn next(&mut self, copying: bool) -> anyhow::Result<Request> {
        // A folder transaction is work even between individual file frames.
        if !copying {
            self.request.lock().unwrap().take();
        }
        wire::next_request(&mut self.pipe)
    }
}
