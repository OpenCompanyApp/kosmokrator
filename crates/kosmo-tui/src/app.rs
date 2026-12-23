//! An interface on the real terminal.

use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

use rustix::process::{Signal, getpgrp, kill_process_group};
use tokio::signal::unix::{SignalKind, signal};

use crate::color::ColorDepth;
use crate::events::{Events, Input};
use crate::input::{Event, Reply};
use crate::screen::{Mode, Screen};
use crate::sheet::StyleSheet;
use crate::terminal::Terminal;
use crate::tty::Tty;
use crate::ui::Ui;

/// Faster than this nobody can see.
const FRAME: Duration = Duration::from_millis(16);

/// Something the application has to deal with.
#[derive(Debug, PartialEq)]
pub enum Step<M> {
    /// From a widget.
    Message(M),
    /// Not used by any widget.
    Event(Event),
    /// The terminal is gone.
    Closed,
}

/// A [`Ui`] with the terminal it is shown on. The terminal is given back when this is dropped.
pub struct App<M: 'static> {
    pub ui: Ui<M>,
    // Reading has to stop before the terminal is given back.
    events: Events,
    tty: Tty,
    screen: Screen,
    ready: VecDeque<Step<M>>,
    drawn: Option<Instant>,
}

impl<M: 'static> App<M> {
    /// Takes over the terminal. Has to be called within a tokio runtime.
    pub fn open(mode: Mode, sheet: StyleSheet) -> io::Result<Self> {
        let events = Events::new()?;
        let screen = Screen::new(mode, ColorDepth::detect(|name| std::env::var(name).ok()));
        Ok(Self { ui: Ui::new(sheet), events, tty: Tty::open(mode)?, screen, ready: VecDeque::new(), drawn: None })
    }

    /// Keeps the screen up to date until there is something to do. The future can be dropped at any time, so an
    /// application can wait for its own work as well, change the interface, and call this again.
    pub async fn next(&mut self) -> io::Result<Step<M>> {
        loop {
            // Everything that was typed goes first, or a burst of keys would draw a frame for each. But a key can
            // open or close something, and the next one belongs to what is there then.
            while self.ready.is_empty()
                && let Some(event) = self.events.try_next()
            {
                self.take(event)?;
            }
            if let Some(step) = self.ready.pop_front() {
                return Ok(step);
            }
            let due = self.drawn.map(|drawn| drawn + FRAME).filter(|due| *due > Instant::now());
            if due.is_none() {
                self.draw()?;
            }
            let wake = due.or(self.ui.next_frame());
            let sleep = async {
                match wake {
                    Some(wake) => tokio::time::sleep_until(wake.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                input = self.events.next() => match input {
                    Input::Event(event) => self.take(event)?,
                    Input::Resize => self.drawn = None,
                    Input::Closed => return Ok(Step::Closed),
                },
                () = sleep => {}
            }
        }
    }

    fn take(&mut self, event: Event) -> io::Result<()> {
        if event == Event::Reply(Reply::Keyboard) {
            self.events.set_kitty(true);
            return self.tty.use_kitty_keyboard();
        }
        let handled = self.ui.handle(&event, Instant::now());
        self.ready.extend(self.ui.take_messages().into_iter().map(Step::Message));
        if !handled {
            self.ready.push_back(Step::Event(event));
        }
        Ok(())
    }

    /// Draws now.
    pub fn draw(&mut self) -> io::Result<()> {
        let now = Instant::now();
        let frame = self.ui.frame(self.tty.size(), now);
        self.screen.draw(&frame, &mut self.tty)?;
        self.drawn = Some(now);
        Ok(())
    }

    /// Draws everything again, in case something else wrote to the terminal.
    pub fn redraw(&mut self) {
        self.screen.redraw();
        self.drawn = None;
    }

    pub fn terminal(&mut self) -> &mut Tty {
        &mut self.tty
    }

    fn leave(&mut self) -> io::Result<()> {
        self.events.pause();
        self.screen.finish(&mut self.tty)?;
        self.tty.suspend();
        Ok(())
    }

    fn come_back(&mut self) -> io::Result<()> {
        self.tty.resume()?;
        self.events.resume()?;
        self.drawn = None;
        Ok(())
    }

    /// Gives the terminal back while `work` runs, for example for an editor.
    pub fn outside<R>(&mut self, work: impl FnOnce() -> R) -> io::Result<R> {
        self.leave()?;
        let result = work();
        self.come_back()?;
        Ok(result)
    }

    /// Stops the program until it is continued, as Ctrl+Z does elsewhere.
    pub async fn stop(&mut self) -> io::Result<()> {
        let mut continued = signal(SignalKind::from_raw(Signal::CONT.as_raw()))?;
        self.leave()?;
        kill_process_group(getpgrp(), Signal::TSTP)?;
        // The signal may stop this thread a moment later. Without a shell to continue the program it never does.
        let _ = tokio::time::timeout(Duration::from_millis(100), continued.recv()).await;
        self.come_back()
    }

    /// Leaves the last frame on the terminal and the cursor below it.
    pub fn finish(mut self) -> io::Result<()> {
        self.draw()?;
        self.screen.finish(&mut self.tty)
    }
}
