//! The real terminal.

use std::io::{self, Write};
use std::sync::{Mutex, Once};

use rustix::stdio::{stdin, stdout};
use rustix::termios::{self, OptionalActions, Termios, isatty, tcgetattr, tcgetwinsize, tcsetattr};

use crate::screen::Mode;
use crate::terminal::Terminal;
use crate::ui::Size;

/// Bracketed paste and focus reports on; then two questions, answered by a [`Reply`](crate::Reply): does the terminal
/// know the kitty keyboard protocol, and what is its background colour?
const ENTER: &str = "\x1b[?2004h\x1b[?1004h\x1b[?u\x1b]11;?\x1b\\";
const LEAVE: &str = "\x1b[?1004l\x1b[?2004l";
const FULLSCREEN: &str = "\x1b[?1049h\x1b[?1000h\x1b[?1002h\x1b[?1006h";
const LEAVE_FULLSCREEN: &str = "\x1b[?1006l\x1b[?1002l\x1b[?1000l\x1b[?1049l";
/// Tells keys apart that look the same otherwise, such as Shift+Enter, and gives the shifted character with a key.
const KITTY: &str = "\x1b[>5u";
const LEAVE_KITTY: &str = "\x1b[<u";

/// How to get the terminal back as it was, for when the program ends unexpectedly.
struct Restore {
    termios: Termios,
    sequence: String,
}

static RESTORE: Mutex<Option<Restore>> = Mutex::new(None);
static PANIC_HOOK: Once = Once::new();

/// The terminal the program runs in, taken over until this is dropped.
pub struct Tty {
    mode: Mode,
    active: bool,
    kitty: bool,
}

impl Tty {
    /// Whether there is a terminal to use on both ends.
    pub fn is_available() -> bool {
        isatty(stdin()) && isatty(stdout())
    }

    /// Takes over the terminal. It is given back when this is dropped, and before a panic is reported.
    pub fn open(mode: Mode) -> io::Result<Self> {
        PANIC_HOOK.call_once(|| {
            let report = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                restore();
                report(info);
            }));
        });
        let mut tty = Self { mode, active: false, kitty: false };
        tty.resume()?;
        Ok(tty)
    }

    /// Takes the terminal back after [`suspend`](Self::suspend).
    pub fn resume(&mut self) -> io::Result<()> {
        if self.active {
            return Ok(());
        }
        let original = tcgetattr(stdin())?;
        let mut raw = original.clone();
        raw.make_raw();
        *lock() = Some(Restore { termios: original, sequence: String::new() });
        tcsetattr(stdin(), OptionalActions::Now, &raw)?;
        self.active = true;
        self.remember();
        if self.mode == Mode::Fullscreen {
            send(FULLSCREEN)?;
        }
        send(ENTER)?;
        if self.kitty {
            send(KITTY)?;
        }
        Ok(())
    }

    /// Gives the terminal back for a while, for example to an editor.
    pub fn suspend(&mut self) {
        if std::mem::take(&mut self.active) {
            restore();
        }
    }

    /// Turns on the kitty keyboard protocol, once the terminal said it knows it.
    pub fn use_kitty_keyboard(&mut self) -> io::Result<()> {
        if self.kitty || !self.active {
            return Ok(());
        }
        self.kitty = true;
        self.remember();
        send(KITTY)
    }

    pub fn set_title(&mut self, title: &str) -> io::Result<()> {
        send(&format!("\x1b]0;{}\x07", crate::text::clean(title)))
    }

    /// Rings the bell, which many terminals show as a notification.
    pub fn bell(&mut self) -> io::Result<()> {
        send("\x07")
    }

    /// Puts text in the clipboard, also from another machine. Terminals may not allow it, and don't say so.
    pub fn copy(&mut self, text: &str) -> io::Result<()> {
        send(&format!("\x1b]52;c;{}\x07", base64(text.as_bytes())))
    }

    fn remember(&self) {
        if let Some(restore) = lock().as_mut() {
            restore.sequence = [
                if self.kitty { LEAVE_KITTY } else { "" },
                LEAVE,
                if self.mode == Mode::Fullscreen { LEAVE_FULLSCREEN } else { "" },
                "\x1b[?2026l\x1b[0m\x1b[0 q\x1b[?25h",
            ]
            .concat();
        }
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        self.suspend();
    }
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let at = |index: usize| u32::from(chunk.get(index).copied().unwrap_or(0));
        let bits = at(0) << 16 | at(1) << 8 | at(2);
        for digit in 0..4 {
            let filled = digit <= chunk.len();
            text.push(if filled { DIGITS[(bits >> (18 - 6 * digit) & 63) as usize] as char } else { '=' });
        }
    }
    text
}

impl Terminal for Tty {
    fn size(&self) -> Size {
        size()
    }

    fn write(&mut self, data: &str) -> io::Result<()> {
        send(data)
    }
}

fn size() -> Size {
    let known = |value: u16| usize::from(value);
    let from_env = |name: &str| std::env::var(name).ok().and_then(|value| value.parse().ok());
    let (columns, rows) = match termios::tcgetwinsize(stdout()).or_else(|_| tcgetwinsize(stdin())) {
        Ok(size) => (known(size.ws_col), known(size.ws_row)),
        Err(_) => (0, 0),
    };
    let or = |value: usize, name, fallback| if value > 0 { value } else { from_env(name).unwrap_or(fallback) };
    Size { columns: or(columns, "COLUMNS", 80), rows: or(rows, "LINES", 24) }
}

fn lock() -> std::sync::MutexGuard<'static, Option<Restore>> {
    RESTORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn send(data: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(data.as_bytes())?;
    out.flush()
}

fn restore() {
    if let Some(restore) = lock().take() {
        let _ = send(&restore.sequence);
        // Answers and keys that are still on their way must not end up at the shell's prompt.
        let _ = tcsetattr(stdin(), OptionalActions::Flush, &restore.termios);
    }
}
