//! Keeps the output of a command within bounds: the start and the end stay in
//! memory, and all of it goes to a file when it does not fit.

use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const HEAD: usize = 20_000;
const TAIL: usize = 30_000;
/// A command that never stops writing should not fill the disk.
const MAX_FILE: u64 = 200 * 1024 * 1024;

pub(crate) struct Capture {
    folder: PathBuf,
    head: Vec<u8>,
    tail: VecDeque<u8>,
    total: u64,
    file: Option<(File, PathBuf)>,
}

impl Capture {
    /// Output that doesn't fit is written to a new file in `folder`.
    pub fn new(folder: &Path) -> Self {
        Self { folder: folder.to_owned(), head: Vec::new(), tail: VecDeque::new(), total: 0, file: None }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        let before = self.total;
        self.total += bytes.len() as u64;
        if self.file.is_none() && self.total > (HEAD + TAIL) as u64 {
            // Nothing has been dropped yet, so the file starts complete.
            self.file = self.create_file().ok();
        }
        if let Some((file, _)) = &mut self.file
            && before < MAX_FILE
            && file.write_all(bytes).is_err()
        {
            self.file = None;
        }

        let (head, rest) = bytes.split_at(bytes.len().min(HEAD - self.head.len()));
        self.head.extend_from_slice(head);
        self.tail.extend(rest);
        let excess = self.tail.len().saturating_sub(TAIL);
        self.tail.drain(..excess);
    }

    fn create_file(&self) -> io::Result<(File, PathBuf)> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        create_private_folder(&self.folder)?;
        let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        let name = format!("{time}-{}-{}.log", process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
        let path = self.folder.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path)?;
        file.write_all(&self.head)?;
        let (a, b) = self.tail.as_slices();
        file.write_all(a)?;
        file.write_all(b)?;
        Ok((file, path))
    }

    /// The last lines, to show while the command runs.
    pub fn latest(&self, lines: usize) -> String {
        let mut end: Vec<u8> = self.tail.iter().rev().take(4000).copied().collect();
        end.reverse();
        if end.len() < 4000 && self.tail.len() < 4000 {
            let missing = self.head.len().min(4000 - end.len());
            end.splice(..0, self.head[self.head.len() - missing..].iter().copied());
        }
        let text = plain(&end);
        let all: Vec<&str> = text.trim_end().lines().collect();
        all[all.len().saturating_sub(lines)..].join("\n")
    }

    pub fn finish(self) -> String {
        let kept = (self.head.len() + self.tail.len()) as u64;
        let mut tail = Vec::from(self.tail);
        if self.total == kept {
            let mut all = self.head;
            all.append(&mut tail);
            return plain(&all).trim_end().to_owned();
        }
        // Begin the second part at the start of a line.
        let start = tail.iter().position(|byte| *byte == b'\n').map_or(0, |position| position + 1);
        let place = match &self.file {
            Some((_, path)) if self.total <= MAX_FILE => format!("; all of it is in {}", path.display()),
            Some((_, path)) => format!("; the first part is in {}", path.display()),
            None => String::new(),
        };
        format!(
            "{}\n\n[{} of {} KB left out{place}]\n\n{}",
            plain(&self.head).trim_end(),
            (self.total - kept + start as u64).div_ceil(1000),
            self.total.div_ceil(1000),
            plain(&tail[start..]).trim_end(),
        )
    }
}

/// What a running command wrote last.
pub(crate) fn latest(capture: &Mutex<Capture>, lines: usize) -> String {
    capture.lock().unwrap_or_else(PoisonError::into_inner).latest(lines)
}

/// Everything so far; what comes later starts from nothing.
pub(crate) fn take(capture: &Mutex<Capture>, folder: &Path) -> String {
    let mut capture = capture.lock().unwrap_or_else(PoisonError::into_inner);
    std::mem::replace(&mut *capture, Capture::new(folder)).finish()
}

fn create_private_folder(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/// What a terminal would leave on screen: no escape sequences, and only the last
/// state of lines that were redrawn, such as progress bars.
fn plain(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut result = String::with_capacity(text.len());
    let mut line_start = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => skip_escape(&mut chars),
            '\r' if matches!(chars.peek(), None | Some('\n' | '\r')) => {}
            '\r' => result.truncate(line_start),
            '\n' => {
                result.push(c);
                line_start = result.len();
            }
            '\t' => result.push(c),
            '\u{8}' if result.len() > line_start => {
                result.pop();
            }
            c if c.is_control() => {}
            c => result.push(c),
        }
    }
    result
}

fn skip_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.next() {
        // Control sequences end with a letter or one of `@[\]^_`{|}~`.
        Some('[') => {
            while let Some(c) = chars.peek() {
                if !c.is_ascii() || c.is_ascii_control() {
                    return;
                }
                if matches!(chars.next(), Some('@'..='~')) {
                    return;
                }
            }
        }
        // Strings such as window titles and links end with BEL or `ESC \`.
        Some(']' | 'P' | '_' | '^' | 'X') => {
            while let Some(c) = chars.next() {
                if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                    return;
                }
            }
        }
        // Selecting a character set takes one more character.
        Some('(' | ')' | '#' | '%') => {
            chars.next();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_terminal_output() {
        assert_eq!(plain(b"\x1b[1;31mred\x1b[0m \x1b]8;;http://x\x1b\\link\x1b]8;;\x07!"), "red link!");
        assert_eq!(plain(b"10%\r50%\r100%\r\ndone\r\n"), "100%\ndone\n");
        assert_eq!(plain(b"ab\x08c\x00\x1b(Bd"), "acd");
        assert_eq!(plain("é\x1b[".as_bytes()), "é");
    }

    #[test]
    fn short_output_needs_no_file() {
        let folder = tempfile::tempdir().unwrap();
        let mut capture = Capture::new(&folder.path().join("outputs"));
        capture.push(b"one\ntwo\n");
        assert_eq!(capture.latest(1), "two");
        assert_eq!(capture.finish(), "one\ntwo");
        assert!(!folder.path().join("outputs").exists());
    }

    #[test]
    fn long_output_keeps_both_ends_and_a_complete_file() {
        let folder = tempfile::tempdir().unwrap();
        let mut capture = Capture::new(folder.path());
        let mut everything = Vec::new();
        for number in 0..20_000 {
            let line = format!("line {number}\n");
            capture.push(line.as_bytes());
            everything.extend_from_slice(line.as_bytes());
        }
        assert_eq!(capture.latest(2), "line 19998\nline 19999");
        let text = capture.finish();
        assert!(text.starts_with("line 0\n") && text.ends_with("\nline 19999"), "{text}");
        assert!(text.len() < HEAD + TAIL + 500 && text.contains("KB left out"));
        let file = fs::read_dir(folder.path()).unwrap().next().unwrap().unwrap().path();
        assert!(text.contains(file.to_str().unwrap()));
        assert_eq!(fs::read(file).unwrap(), everything);
    }
}
