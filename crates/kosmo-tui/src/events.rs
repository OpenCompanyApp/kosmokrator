//! Reads the terminal for async programs.

use std::collections::VecDeque;
use std::io;
use std::os::fd::OwnedFd;
use std::thread::JoinHandle;
use std::time::Instant;

use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::Errno;
use rustix::stdio::stdin;
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::mpsc;

use crate::input::{Event, InputParser};

/// Something to react to.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Event(Event),
    /// The terminal has another size.
    Resize,
    /// The terminal is gone.
    Closed,
}

/// What comes from the terminal, read by a thread of its own so that a slow program never loses keys.
pub struct Events {
    parser: InputParser,
    ready: VecDeque<Event>,
    data: mpsc::UnboundedReceiver<Vec<u8>>,
    resized: Signal,
    reader: Option<Reader>,
}

struct Reader {
    /// Closing this end stops the thread.
    stop: OwnedFd,
    thread: JoinHandle<()>,
}

impl Events {
    /// Starts reading. Has to be called within a tokio runtime.
    pub fn new() -> io::Result<Self> {
        let remote = std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some();
        let (reader, data) = Reader::start()?;
        Ok(Self {
            parser: InputParser::new(remote),
            ready: VecDeque::new(),
            data,
            resized: signal(SignalKind::window_change())?,
            reader: Some(reader),
        })
    }

    /// Tells that the terminal now uses the kitty keyboard protocol.
    pub fn set_kitty(&mut self, on: bool) {
        self.parser.kitty = on;
    }

    /// Stops reading, so that another program can.
    pub fn pause(&mut self) {
        if let Some(Reader { stop, thread }) = self.reader.take() {
            drop(stop);
            let _ = thread.join();
        }
    }

    pub fn resume(&mut self) -> io::Result<()> {
        if self.reader.is_none() {
            let (reader, data) = Reader::start()?;
            self.reader = Some(reader);
            self.data = data;
        }
        Ok(())
    }

    /// Waits for the next thing to react to. Nothing is lost when the future is dropped.
    pub async fn next(&mut self) -> Input {
        loop {
            if let Some(event) = self.ready.pop_front() {
                return Input::Event(event);
            }
            let deadline = self.parser.deadline();
            let settle = async {
                match deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                data = self.data.recv() => match data {
                    Some(data) => self.ready.extend(self.parser.feed(&data, Instant::now())),
                    None => return Input::Closed,
                },
                _ = self.resized.recv() => return Input::Resize,
                () = settle => self.ready.extend(self.parser.tick(Instant::now())),
            }
        }
    }

    /// What is there already, without waiting.
    pub fn try_next(&mut self) -> Option<Event> {
        while self.ready.is_empty() {
            let data = self.data.try_recv().ok()?;
            self.ready.extend(self.parser.feed(&data, Instant::now()));
        }
        self.ready.pop_front()
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        self.pause();
    }
}

impl Reader {
    fn start() -> io::Result<(Self, mpsc::UnboundedReceiver<Vec<u8>>)> {
        let (stopped, stop) = io::pipe()?;
        let (stopped, stop) = (OwnedFd::from(stopped), OwnedFd::from(stop));
        let (sender, receiver) = mpsc::unbounded_channel();
        let thread =
            std::thread::Builder::new().name("terminal-input".into()).spawn(move || read(&stopped, &sender))?;
        Ok((Self { stop, thread }, receiver))
    }
}

fn read(stopped: &OwnedFd, sender: &mpsc::UnboundedSender<Vec<u8>>) {
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let mut ready = [PollFd::from_borrowed_fd(stdin(), PollFlags::IN), PollFd::new(stopped, PollFlags::IN)];
        match poll(&mut ready, None) {
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(_) => return,
        }
        if !ready[1].revents().is_empty() {
            return;
        }
        if ready[0].revents().is_empty() {
            continue;
        }
        match rustix::io::read(stdin(), &mut buffer) {
            Ok(0) => return,
            Ok(length) => {
                if sender.send(buffer[..length].to_vec()).is_err() {
                    return;
                }
            }
            Err(Errno::INTR | Errno::AGAIN) => {}
            Err(_) => return,
        }
    }
}
