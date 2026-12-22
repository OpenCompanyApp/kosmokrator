//! Copies of a folder for agents that change files, made with git worktrees.
//!
//! Nothing here touches the user's branches, index or stash. A copy starts from
//! a commit that belongs to no branch and contains the folder as it is, with
//! changes that are not committed. The work comes back as changes to files.

use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::symlink},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::Duration,
};

use kosmo_agent::{ChangeKind, FileChange};

/// Longer differences are cut.
const MAX_DIFF: usize = 100_000;

/// Files nobody means to share, even in projects that don't ignore them: byte
/// code differs in every copy, and a killed session leaves half-written files.
const LEFT_OUT: [&str; 4] = [
    ":(exclude,glob)**/__pycache__/**",
    ":(exclude,glob)**/*.pyc",
    ":(exclude,glob)**/.DS_Store",
    ":(exclude,glob)**/.*.kosmo-*",
];

/// Ignored files that a copy needs all the same. They are linked, so that
/// nothing has to be installed again.
const LINKED: [&str; 8] =
    ["node_modules", ".venv", "venv", ".kosmo", ".kosmokrator", "AGENTS.md", "CLAUDE.md", "KOSMOKRATOR.md"];

/// The copy of a folder in which one agent works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Copy {
    /// The repository the copy was made from, and gets its changes back to.
    source: PathBuf,
    /// The root of the copy.
    root: PathBuf,
    /// The folder in the copy that the agent works in.
    pub directory: PathBuf,
    /// The commit the copy was made from.
    pub base: String,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Merge {
    Done(Vec<FileChange>),
    /// The copy now has both versions of these files, with markers.
    Conflict(Vec<String>),
}

/// The repository around a folder, when there is one.
pub(crate) fn repository(folder: &Path) -> Option<PathBuf> {
    let root = PathBuf::from(line(git(folder).args(["rev-parse", "--show-toplevel"])).ok()?).canonicalize().ok()?;
    folder.canonicalize().ok()?.starts_with(&root).then_some(root)
}

impl Copy {
    /// Copies the repository around `folder` to `place`.
    pub fn create(folder: &Path, place: &Path) -> Result<Self, String> {
        let source = repository(folder).ok_or("The folder is not in a git repository.")?;
        let copy = Self::at(source, folder, place, String::new())?;
        if place.exists() {
            copy.remove();
        }
        let base = snapshot(&copy.source, None)?;
        fs::create_dir_all(place.parent().unwrap_or(place)).map_err(|error| error.to_string())?;
        run(git(&copy.source).args(["worktree", "add", "--quiet", "--detach"]).arg(place).arg(&base))?;
        copy.add_ignored();
        fs::create_dir_all(&copy.directory).map_err(|error| error.to_string())?;
        Ok(Self { base, ..copy })
    }

    /// A copy that was made before, when it is still there.
    pub fn find(folder: &Path, place: &Path, base: &str) -> Option<Self> {
        let copy = Self::at(repository(folder)?, folder, place, base.to_owned()).ok()?;
        (repository(place)? == place.canonicalize().ok()?).then_some(copy)
    }

    fn at(source: PathBuf, folder: &Path, place: &Path, base: String) -> Result<Self, String> {
        let folder = folder.canonicalize().map_err(|error| error.to_string())?;
        let inside = folder.strip_prefix(&source).map_err(|error| error.to_string())?;
        // Joining an empty path would add a slash.
        let directory = if inside.as_os_str().is_empty() { place.to_owned() } else { place.join(inside) };
        Ok(Self { source, root: place.to_owned(), directory, base })
    }

    fn add_ignored(&self) {
        let ignored = ["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"];
        let Ok(output) = run(git(&self.source).args(ignored)) else { return };
        for path in output.stdout.split(|byte| *byte == 0).filter(|path| !path.is_empty()) {
            let path = Path::new(OsStr::from_bytes(path.strip_suffix(b"/").unwrap_or(path)));
            let Some(name) = path.file_name().and_then(OsStr::to_str) else { continue };
            let (from, to) = (self.source.join(path), self.root.join(path));
            // What is missing shows up when the agent needs it.
            if LINKED.contains(&name) || name == ".env" || name.starts_with(".env.") {
                let _ = to.parent().map(fs::create_dir_all);
                let _ = symlink(&from, &to);
            } else if name == "vendor" && from.is_dir() {
                // Composer finds the project from where its folder really is.
                let clone = if cfg!(target_os = "macos") { "-Rpc" } else { "-a" };
                let mut copy = Command::new("cp");
                copy.arg(clone).args(cfg!(target_os = "linux").then_some("--reflink=auto"));
                let _ = copy.arg("--").arg(&from).arg(&to).stdin(Stdio::null()).output();
            }
        }
    }

    /// The state of the copy as a commit.
    fn snapshot(&self) -> Result<String, String> {
        snapshot(&self.root, Some((&self.base, &self.source)))
    }

    /// What the agent changed.
    pub fn changes(&self) -> Result<Vec<FileChange>, String> {
        changes(&self.source, &self.base, &self.snapshot()?)
    }

    /// A path in the project the way people write it.
    pub fn name(&self, path: &Path) -> String {
        path.strip_prefix(&self.source).unwrap_or(path).display().to_string()
    }

    /// Brings the changes to the folder the copy was made from. Whoever changes
    /// that folder at the same time through another copy has to wait.
    pub fn merge(&mut self) -> Result<Merge, String> {
        let theirs = self.snapshot()?;
        // The user may be typing: a file that changed in between is merged again.
        let mut attempts = 0;
        loop {
            let ours = snapshot(&self.source, Some((&self.base, &self.source)))?;
            let mut merge = git(&self.source);
            merge.args(["merge-tree", "--write-tree", "--name-only", "--no-messages", "-z", &ours, &theirs]);
            let output = merge.output().map_err(|error| error.to_string())?;
            let mut lines = output.stdout.split(|byte| *byte == 0).filter(|line| !line.is_empty());
            let tree = lines.next().map(|tree| String::from_utf8_lossy(tree).into_owned());
            let (Some(tree), Some(0 | 1)) = (tree, output.status.code()) else { return Err(problem(&output)) };
            if output.status.success() {
                match apply(&self.source, &ours, &tree) {
                    Ok(()) => return changes(&self.source, &ours, &tree).map(Merge::Done),
                    Err(error) if attempts == 3 => return Err(error),
                    Err(_) => attempts += 1,
                }
                continue;
            }
            let files = lines.map(|file| String::from_utf8_lossy(file).into_owned()).collect();
            apply(&self.root, &theirs, &tree)?;
            // From now on the copy differs from the project as it is now.
            run(git(&self.root).args(["reset", "--quiet", "--mixed", &ours]))?;
            self.base = ours;
            return Ok(Merge::Conflict(files));
        }
    }

    /// Which of these files still have conflict markers.
    pub fn unresolved(&self, files: &[String]) -> Vec<String> {
        let marked = |file: &&String| {
            fs::read(self.root.join(file)).is_ok_and(|text| {
                let has = |mark: &[u8]| text.split(|byte| *byte == b'\n').any(|line| line.starts_with(mark));
                has(b"<<<<<<< ") && has(b">>>>>>> ")
            })
        };
        files.iter().filter(marked).cloned().collect()
    }

    /// Keeps the changes under a name in git, when there are any.
    pub fn keep(&self, name: &str) -> Option<String> {
        let snapshot = self.snapshot().ok()?;
        if changes(&self.source, &self.base, &snapshot).ok()?.is_empty() {
            return None;
        }
        run(git(&self.source).args(["update-ref", name, &snapshot])).ok()?;
        Some(name.to_owned())
    }

    /// Removes a copy that may be broken.
    pub fn discard(place: &Path) {
        if !place.exists() {
            return;
        }
        let _ = run(git(place).args(["worktree", "remove", "--force", "--force"]).arg(place));
        let _ = fs::remove_dir_all(place);
    }

    pub fn remove(&self) {
        let removed = run(git(&self.source).args(["worktree", "remove", "--force", "--force"]).arg(&self.root));
        if removed.is_err() && self.root.exists() {
            let _ = fs::remove_dir_all(&self.root);
            let _ = run(git(&self.source).args(["worktree", "prune"]));
        }
    }
}

/// Git looks inside files that may have changed in the same second as its index
/// was written. A copy with a newer time would make it miss such changes.
fn copy_index(from: &Path, to: &Path) -> io::Result<()> {
    // Read first: when git replaces the index meanwhile, the time is too old,
    // which only makes git look inside more files.
    let written = fs::metadata(from)?.modified()?;
    fs::copy(from, to)?;
    fs::File::options().write(true).open(to)?.set_modified(written)
}

/// A commit with everything in the folder that git doesn't ignore. In a copy,
/// `parent` also says where links to ignored files lead; those are left out.
fn snapshot(root: &Path, parent: Option<(&str, &Path)>) -> Result<String, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let own = PathBuf::from(line(git(root).args(["rev-parse", "--absolute-git-dir"]))?);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let index = Temporary(own.join(format!("kosmo-index-{}-{number}", std::process::id())));
    // Knowing the state of the files saves reading all of them.
    if own.join("index").exists() {
        copy_index(&own.join("index"), &index.0).map_err(|error| error.to_string())?;
    }
    let with_index = || {
        let mut command = git(root);
        command.env("GIT_INDEX_FILE", &index.0);
        command
    };
    // Git gives up when a file disappears while it looks, as the temporary files
    // of editors do. With code 1 it only left out files it can't read.
    let mut attempts = 0;
    loop {
        let mut add = with_index();
        add.args(["add", "--all", "--ignore-errors", "."]).args(LEFT_OUT);
        let output = add.output().map_err(|error| error.to_string())?;
        attempts += 1;
        match output.status.code() {
            Some(0) => break,
            Some(1) if attempts == 5 => break,
            _ if attempts == 5 => return Err(problem(&output)),
            _ => thread::sleep(Duration::from_millis(20)),
        }
    }
    if let Some((base, source)) = parent {
        let output = run(with_index().args(["diff-index", "--cached", "--raw", "-z", "--no-renames", base]))?;
        let mut fields = output.stdout.split(|byte| *byte == 0);
        while let (Some(info), Some(path)) = (fields.next(), fields.next()) {
            let path = OsStr::from_bytes(path);
            let is_link = info.starts_with(b":000000 120000 ");
            if is_link && fs::read_link(root.join(path)).is_ok_and(|to| to == source.join(path)) {
                run(with_index().args(["update-index", "--force-remove", "--"]).arg(path))?;
            }
        }
    }
    let tree = line(with_index().arg("write-tree"))?;
    let parent = match parent {
        Some((base, _)) => Some(base.to_owned()),
        // A new repository has no commit yet.
        None => line(git(root).args(["rev-parse", "--verify", "--quiet", "HEAD"])).ok(),
    };
    let mut commit = git(root);
    commit.args(["commit-tree", &tree, "-m", "The folder when KosmoKrator copied it"]);
    if let Some(parent) = parent {
        commit.args(["-p", &parent]);
    }
    line(&mut commit)
}

/// Changes the files in a folder the way they differ between two trees. Does
/// all of it or nothing.
fn apply(root: &Path, from: &str, to: &str) -> Result<(), String> {
    let patch =
        run(git(root).args(["diff-tree", "-r", "-p", "--binary", "--full-index"]).args(PLAIN).args([from, to]))?;
    if patch.stdout.is_empty() {
        return Ok(());
    }
    let mut apply = git(root);
    apply
        .args(["apply", "--whitespace=nowarn", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = apply.spawn().map_err(|error| error.to_string())?;
    if let Some(mut input) = child.stdin.take() {
        // When it gives up early, its own message says more.
        let _ = input.write_all(&patch.stdout);
    }
    let output = child.wait_with_output().map_err(|error| error.to_string())?;
    if output.status.success() { Ok(()) } else { Err(problem(&output)) }
}

/// Differences without anything from the user's settings.
const PLAIN: [&str; 5] = ["--no-ext-diff", "--no-textconv", "--no-renames", "--src-prefix=a/", "--dst-prefix=b/"];

fn changes(root: &Path, from: &str, to: &str) -> Result<Vec<FileChange>, String> {
    let list = run(git(root).args(["diff-tree", "-r", "-z", "--name-status", "--no-renames", from, to]))?;
    let patch = run(git(root).args(["diff-tree", "-r", "-p"]).args(PLAIN).args([from, to]))?;
    let patch = String::from_utf8_lossy(&patch.stdout);
    let mut diffs = patch.split("\ndiff --git ").map(|diff| diff.strip_prefix("diff --git ").unwrap_or(diff));
    let mut fields = list.stdout.split(|byte| *byte == 0);
    let mut changes = Vec::new();
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        // A file that became a link is taken away and added.
        let mut diff = diffs.next().unwrap_or_default().to_owned();
        if status == b"T" {
            diff.push('\n');
            diff.push_str(diffs.next().unwrap_or_default());
        }
        // The part before the first change repeats the name.
        let mut diff = diff.find("\n--- ").map(|start| diff[start + 1..].to_owned()).unwrap_or_default();
        let body = diff.split_once("\n@@").map_or("", |(_, body)| body);
        let count = |sign| body.lines().filter(|line| line.starts_with(sign)).count();
        let (added, removed) = (count('+'), count('-'));
        if diff.len() > MAX_DIFF {
            diff.truncate(diff.floor_char_boundary(MAX_DIFF));
            diff.push_str("\n[cut]");
        }
        let kind = match status {
            b"A" => ChangeKind::Created,
            b"D" => ChangeKind::Deleted,
            _ => ChangeKind::Changed,
        };
        changes.push(FileChange { path: root.join(OsStr::from_bytes(path)), kind, diff, added, removed });
    }
    Ok(changes)
}

/// Runs git without hooks, questions or settings from the environment.
fn git(folder: &Path) -> Command {
    let mut command = Command::new("git");
    command.args([
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "advice.addEmbeddedRepo=false",
    ]);
    command.arg("-C").arg(folder).stdin(Stdio::null());
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_PREFIX", "GIT_OBJECT_DIRECTORY"] {
        command.env_remove(name);
    }
    command.envs([("GIT_TERMINAL_PROMPT", "0"), ("GIT_OPTIONAL_LOCKS", "0"), ("LC_ALL", "C")]);
    for name in ["AUTHOR", "COMMITTER"] {
        command.env(format!("GIT_{name}_NAME"), "KosmoKrator");
        command.env(format!("GIT_{name}_EMAIL"), "kosmokrator@localhost");
    }
    command
}

fn run(command: &mut Command) -> Result<Output, String> {
    let output = command.output().map_err(|error| format!("git can't be started: {error}"))?;
    if output.status.success() { Ok(output) } else { Err(problem(&output)) }
}

fn line(command: &mut Command) -> Result<String, String> {
    let output = run(command)?;
    String::from_utf8(output.stdout)
        .map(|text| text.trim_end_matches('\n').to_owned())
        .map_err(|error| error.to_string())
}

fn problem(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if text.is_empty() { format!("git ended with {}", output.status) } else { text }
}

struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_file(self.0.with_extension("lock"));
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    struct World {
        _temp: tempfile::TempDir,
        project: PathBuf,
        place: PathBuf,
    }

    impl World {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let project = root.join("project");
            fs::create_dir_all(project.join("app")).unwrap();
            run(git(&project).args(["init", "-q"])).unwrap();
            let world = Self { _temp: temp, project, place: root.join("copies/one") };
            world.write("app/main", "one\ntwo\nthree\nfour\nfive\n");
            world.write(".gitignore", "node_modules/\nvendor/\n.env\n");
            run(git(&world.project).args(["add", "."])).unwrap();
            run(git(&world.project).args(["commit", "-qm", "first"])).unwrap();
            world
        }

        fn write(&self, path: &str, text: &str) {
            write(&self.project, path, text);
        }

        fn read(&self, path: &str) -> String {
            fs::read_to_string(self.project.join(path)).unwrap()
        }

        fn status(&self) -> String {
            line(git(&self.project).args(["status", "--short"])).unwrap()
        }
    }

    fn write(root: &Path, path: &str, text: &str) {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::write(root.join(path), text).unwrap();
    }

    fn kinds(root: &Path, changes: &[FileChange]) -> Vec<(String, ChangeKind, usize, usize)> {
        let name = |change: &FileChange| change.path.strip_prefix(root).unwrap().to_str().unwrap().to_owned();
        changes.iter().map(|change| (name(change), change.kind.clone(), change.added, change.removed)).collect()
    }

    #[test]
    fn a_copy_has_everything_and_gives_its_changes_back() {
        let world = World::new();
        world.write("app/main", "one\ntwo\nthree\nfour\nfive!\n");
        world.write("staged", "s\n");
        run(git(&world.project).args(["add", "staged"])).unwrap();
        world.write("new file", "n\n");
        world.write("web/node_modules/lib/index.js", "lib");
        world.write("vendor/autoload.php", "php");
        world.write(".env", "A=1");
        let before = world.status();

        let mut copy = Copy::create(&world.project.join("app"), &world.place).unwrap();
        assert_eq!(copy.directory, world.place.join("app"));
        let read = |path: &str| fs::read_to_string(world.place.join(path)).unwrap();
        assert_eq!(read("app/main"), world.read("app/main"));
        assert_eq!(read("new file") + &read("staged"), "n\ns\n");
        assert_eq!(read("web/node_modules/lib/index.js") + &read(".env"), "libA=1");
        assert!(world.place.join("web/node_modules").is_symlink());
        assert!(!world.place.join("vendor").is_symlink());
        assert_eq!(copy.changes().unwrap(), []);
        assert_eq!(world.status(), before);

        write(&world.place, "app/main", "ONE\ntwo\nthree\nfour\nfive!\n");
        write(&world.place, "deep/er", "-- a\n++ b\n");
        fs::remove_file(world.place.join("staged")).unwrap();
        fs::write(world.place.join("picture"), [0, 159, 1, 2]).unwrap();
        symlink("app/main", world.place.join("link")).unwrap();
        // The user goes on in the meantime.
        world.write("app/other", "o\n");
        world.write("app/main", "one\ntwo\nthree\nfour\nfive?\n");
        let Merge::Done(changes) = copy.merge().unwrap() else { panic!("conflict") };
        let expected = [
            ("app/main", ChangeKind::Changed, 1, 1),
            ("deep/er", ChangeKind::Created, 2, 0),
            ("link", ChangeKind::Created, 1, 0),
            ("picture", ChangeKind::Created, 0, 0),
            ("staged", ChangeKind::Deleted, 0, 1),
        ];
        let expected: Vec<_> =
            expected.map(|(name, kind, added, removed)| (name.to_owned(), kind, added, removed)).into();
        assert_eq!(kinds(&world.project, &changes), expected);
        assert_eq!(world.read("app/main"), "ONE\ntwo\nthree\nfour\nfive?\n");
        assert_eq!(fs::read(world.project.join("picture")).unwrap(), [0, 159, 1, 2]);
        assert!(world.project.join("link").is_symlink() && !world.project.join("staged").exists());
        assert_eq!(copy.merge().unwrap(), Merge::Done(Vec::new()), "nothing is applied twice");

        copy.remove();
        assert!(!world.place.exists());
        assert_eq!(line(git(&world.project).args(["worktree", "list"])).unwrap().lines().count(), 1);
        assert_eq!(world.read("web/node_modules/lib/index.js"), "lib", "links are not followed");
    }

    #[test]
    fn caches_and_half_written_files_stay_in_the_copy() {
        let world = World::new();
        world.write("lib/__pycache__/a.pyc", "project");
        let mut copy = Copy::create(&world.project, &world.place).unwrap();
        assert!(!copy.root.join("lib/__pycache__").exists());
        for path in ["lib/__pycache__/a.pyc", "b.pyc", ".new.txt.kosmo-12-3", "lib/.x.kosmo-1-1", "new.txt"] {
            write(&copy.root, path, "copy");
        }
        write(&copy.root, "secret", "s");
        fs::set_permissions(copy.root.join("secret"), fs::Permissions::from_mode(0o000)).unwrap();
        let Merge::Done(mut changes) = copy.merge().unwrap() else { panic!() };
        // The superuser can read it.
        changes.retain(|change| !change.path.ends_with("secret"));
        assert_eq!(kinds(&world.project, &changes), [("new.txt".to_owned(), ChangeKind::Created, 1, 0)]);
        assert_eq!(world.read("lib/__pycache__/a.pyc"), "project");
    }

    #[test]
    fn conflicts_are_solved_in_the_copy() {
        let world = World::new();
        let mut copy = Copy::create(&world.project, &world.place).unwrap();
        write(&world.place, "app/main", "one\ntwo\nmine\nfour\nfive\n");
        write(&world.place, "extra", "e\n");
        world.write("app/main", "one\ntwo\nyours\nfour\nfive\n");
        let files = vec!["app/main".to_owned()];
        assert_eq!(copy.merge().unwrap(), Merge::Conflict(files.clone()));
        assert_eq!(world.read("app/main"), "one\ntwo\nyours\nfour\nfive\n");
        assert!(!world.project.join("extra").exists());
        assert_eq!(copy.unresolved(&files), files);
        let found = Copy::find(&world.project, &world.place, &copy.base).unwrap();
        assert_eq!(found, copy);
        write(&world.place, "app/main", "one\ntwo\nours\nfour\nfive\n");
        assert_eq!(copy.unresolved(&files), Vec::<String>::new());
        let Merge::Done(changes) = copy.merge().unwrap() else { panic!("conflict") };
        assert_eq!(changes.len(), 2);
        assert_eq!(world.read("app/main"), "one\ntwo\nours\nfour\nfive\n");
    }

    #[test]
    fn quick_changes_of_the_same_size_are_seen() {
        let world = World::new();
        let copy = Copy::create(&world.project, &world.place).unwrap();
        for digit in 0..5 {
            write(&world.place, "app/main", &format!("one\ntwo\nthree\nfour\nfiv{digit}\n"));
            run(git(&world.place).args(["add", "app/main"])).unwrap();
            write(&world.place, "app/main", &format!("one\ntwo\nthree\nfour\nfix{digit}\n"));
            let changes = copy.changes().unwrap();
            assert!(changes[0].diff.contains(&format!("+fix{digit}")), "{}", changes[0].diff);
        }
    }

    #[test]
    fn unmerged_work_is_kept() {
        let world = World::new();
        let copy = Copy::create(&world.project, &world.place).unwrap();
        assert_eq!(copy.keep("refs/kosmo/s/one"), None);
        write(&world.place, "extra", "e\n");
        copy.keep("refs/kosmo/s/one").unwrap();
        copy.remove();
        assert_eq!(line(git(&world.project).args(["show", "refs/kosmo/s/one:extra"])).unwrap(), "e");
        assert_eq!(line(git(&world.project).args(["branch", "--list"])).unwrap().lines().count(), 1);
        assert!(Copy::find(&world.project, &world.place, &copy.base).is_none());
    }

    #[test]
    fn a_new_repository_works_too() {
        let temp = tempfile::tempdir().unwrap();
        assert!(repository(temp.path()).is_none());
        run(git(temp.path()).args(["init", "-q"])).unwrap();
        write(temp.path(), "a", "a\n");
        let place = temp.path().join(".git/copies/x");
        let mut copy = Copy::create(temp.path(), &place).unwrap();
        write(&place, "b", "b\n");
        assert!(matches!(copy.merge().unwrap(), Merge::Done(changes) if changes.len() == 1));
        assert_eq!(fs::read_to_string(temp.path().join("b")).unwrap(), "b\n");
    }
}
