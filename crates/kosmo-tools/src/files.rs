//! Changing files safely: whole or not at all, and never over something the
//! model hasn't seen.

use std::{
    collections::HashMap,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use kosmo_agent::{ChangeKind, FileChange, ToolError};
use similar::{ChangeTag, TextDiff};

const MAX_DIFF: usize = 100_000;
/// Files the model can sensibly edit as text.
const MAX_EDITABLE: u64 = 20 * 1024 * 1024;

/// Remembers the state in which an agent last saw each file.
#[derive(Clone, Default)]
pub struct SeenFiles(Arc<Mutex<HashMap<PathBuf, Stamp>>>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    length: u64,
}

impl Stamp {
    fn of(metadata: &Metadata) -> Self {
        Self { modified: metadata.modified().ok(), length: metadata.len() }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Seen {
    Never,
    /// It has changed since.
    Before,
    AsItIs,
}

impl SeenFiles {
    pub(crate) fn remember(&self, path: &Path) {
        if let Ok(metadata) = path.metadata() {
            let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            files.insert(real(path), Stamp::of(&metadata));
        }
    }

    pub(crate) fn check(&self, path: &Path) -> Seen {
        let files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match (files.get(&real(path)), path.metadata()) {
            (Some(stamp), Ok(metadata)) if *stamp == Stamp::of(&metadata) => Seen::AsItIs,
            (Some(_), _) => Seen::Before,
            (None, _) => Seen::Never,
        }
    }
}

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// Reads a text file for editing.
pub(crate) fn read_text(path: &Path, shown: &str) -> Result<String, ToolError> {
    let explain = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => ToolError(format!("{shown} does not exist.")),
        _ => ToolError(format!("Can't read {shown}: {error}.")),
    };
    let metadata = path.metadata().map_err(explain)?;
    if !metadata.is_file() {
        return Err(ToolError(format!("{shown} is not a regular file.")));
    }
    if metadata.len() > MAX_EDITABLE {
        return Err(ToolError(format!("{shown} is too large to edit; use a command instead.")));
    }
    String::from_utf8(fs::read(path).map_err(explain)?)
        .map_err(|_| ToolError(format!("{shown} is not a UTF-8 text file.")))
}

/// Replaces the content of a file in one step, so that nobody ever sees half of
/// it. Links are followed, and permissions stay as they are.
pub(crate) fn write(path: &Path, content: &str) -> io::Result<()> {
    let target = real(path);
    let existing = target.metadata().ok();
    if let Some(folder) = target.parent() {
        fs::create_dir_all(folder)?;
    }
    // Replacing a file would separate it from its other names.
    if existing.as_ref().is_some_and(|metadata| metadata.nlink() > 1) {
        return fs::write(&target, content);
    }
    match write_beside(&target, content, existing.as_ref()) {
        Ok(()) => Ok(()),
        // The folder may be closed while the file itself is not.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied && existing.is_some() => {
            fs::write(&target, content)
        }
        Err(error) => Err(error),
    }
}

fn write_beside(target: &Path, content: &str, existing: Option<&Metadata>) -> io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let name = target.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_string_lossy();
    let number = COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = target.with_file_name(format!(".{name}.kosmo-{}-{number}", process::id()));
    let result = (|| {
        let mut file: File = OpenOptions::new().write(true).create_new(true).open(&temporary)?;
        file.write_all(content.as_bytes())?;
        if let Some(metadata) = existing {
            file.set_permissions(metadata.permissions())?;
        }
        file.sync_data()?;
        fs::rename(&temporary, target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Describes a change. `None` stands for a file that isn't there.
pub(crate) fn change(path: &Path, old: Option<&str>, new: Option<&str>) -> FileChange {
    let kind = match (old, new) {
        (None, _) => ChangeKind::Created,
        (_, None) => ChangeKind::Deleted,
        _ => ChangeKind::Changed,
    };
    let diff = TextDiff::from_lines(old.unwrap_or_default(), new.unwrap_or_default());
    let count = |tag| diff.iter_all_changes().filter(|change| change.tag() == tag).count();
    let (added, removed) = (count(ChangeTag::Insert), count(ChangeTag::Delete));
    let mut text = diff.unified_diff().context_radius(3).to_string();
    if text.len() > MAX_DIFF {
        text.truncate(text.floor_char_boundary(MAX_DIFF));
        text.push_str("\n[The rest of the changes is left out.]\n");
    }
    FileChange { path: path.to_owned(), kind, diff: text, added, removed }
}

/// `+3 −1`, for the model.
pub(crate) fn counts(change: &FileChange) -> String {
    format!("+{} −{} lines", change.added, change.removed)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    #[test]
    fn writing_keeps_permissions_links_and_other_names() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        fs::write(path("script"), "old").unwrap();
        fs::set_permissions(path("script"), fs::Permissions::from_mode(0o750)).unwrap();
        symlink("script", path("link")).unwrap();
        write(&path("link"), "new").unwrap();
        assert!(path("link").is_symlink());
        assert_eq!(fs::read_to_string(path("script")).unwrap(), "new");
        assert_eq!(path("script").metadata().unwrap().permissions().mode() & 0o777, 0o750);

        fs::hard_link(path("script"), path("other")).unwrap();
        write(&path("script"), "both").unwrap();
        assert_eq!(fs::read_to_string(path("other")).unwrap(), "both");

        write(&path("a/b/c"), "deep").unwrap();
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 4, "no temporary files are left");
    }

    #[test]
    fn knows_what_was_seen() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a");
        let seen = SeenFiles::default();
        fs::write(&path, "one").unwrap();
        assert_eq!(seen.check(&path), Seen::Never);
        seen.remember(&path);
        assert_eq!(seen.check(&path), Seen::AsItIs);
        fs::write(&path, "three").unwrap();
        assert_eq!(seen.check(&path), Seen::Before);
    }

    #[test]
    fn counts_changed_lines() {
        let change = change(Path::new("a"), Some("a\nb\nc\n"), Some("a\nx\ny\nc\n"));
        assert_eq!((change.added, change.removed), (2, 1));
        assert!(change.diff.contains("-b\n+x\n+y\n"), "{}", change.diff);
    }
}
