//! Commands that can do damage nobody can undo.

use std::path::{Path, PathBuf};

use crate::{
    paths::{glob, normalize},
    shell::{Script, git_command},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Danger {
    /// Never allowed, because it destroys a system or a home folder.
    Forbidden(String),
    /// Asked about even when it stays inside the project.
    Careful(String),
}

/// Folders that builds create again.
const DISPOSABLE: [&str; 14] = [
    "target",
    "node_modules",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    "coverage",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".cache",
];

/// The places a command line is judged against.
#[derive(Debug, Clone)]
pub struct Places {
    pub project: PathBuf,
    pub home: Option<PathBuf>,
}

/// The worst thing the script would do, if anything.
pub fn danger(script: &Script, places: &Places) -> Option<Danger> {
    let mut careful = None;
    let targets = script.commands.iter().flat_map(|command| &command.writes);
    if targets.clone().any(|target| is_disk(&target.text)) {
        return Some(Danger::Forbidden("It overwrites a disk.".to_owned()));
    }
    for words in script.started() {
        match judge(&words, places) {
            Some(Danger::Careful(reason)) => careful = Some(Danger::Careful(reason)),
            None => {}
            forbidden => return forbidden,
        }
    }
    careful
}

fn judge(words: &[String], places: &Places) -> Option<Danger> {
    let careful = |reason: &str| Some(Danger::Careful(reason.to_owned()));
    let forbidden = |reason: &str| Some(Danger::Forbidden(reason.to_owned()));
    let arguments = &words[1..];
    let has = |short: Option<char>, long: &str| flag(arguments, short, long);
    let first = arguments.first().map(String::as_str).unwrap_or_default();

    match words[0].as_str() {
        "rm" if has(Some('r'), "--recursive") || has(Some('R'), "--recursive") => {
            let targets: Vec<&String> = arguments.iter().filter(|word| !word.starts_with('-')).collect();
            if targets.iter().any(|target| is_vital(target, places)) {
                forbidden("It deletes a system folder, your home folder or everything around the project.")
            } else if !targets.is_empty() && targets.iter().all(|target| is_disposable(target, places)) {
                None
            } else {
                careful("It deletes folders.")
            }
        }
        name if name == "mkfs" || name.starts_with("mkfs.") || matches!(name, "wipefs" | "fdisk" | "parted") => {
            forbidden("It changes a disk.")
        }
        "dd" | "shred" | "tee" | "cp" | "truncate"
            if arguments.iter().any(|word| is_disk(word.strip_prefix("of=").unwrap_or(word))) =>
        {
            forbidden("It overwrites a disk.")
        }
        "chmod" | "chown" | "chgrp" if has(Some('R'), "--recursive") => {
            if arguments.iter().any(|word| is_vital(word, places)) {
                forbidden("It changes who may use system or home folders.")
            } else {
                careful("It changes permissions of whole folders.")
            }
        }
        "shred" | "truncate" => careful("It destroys the content of files."),
        "find" if arguments.iter().any(|word| word == "-delete") => careful("It deletes files."),
        "sudo" | "doas" | "su" | "pkexec" => careful("It runs with administrator rights."),
        "git" => git(words),
        "docker" | "podman" if arguments.iter().any(|word| word == "prune") => {
            careful("It deletes containers or images.")
        }
        "kubectl" | "helm" if matches!(first, "delete" | "uninstall") => careful("It deletes things in a cluster."),
        "terraform" | "tofu" if matches!(first, "apply" | "destroy") => careful("It changes infrastructure."),
        "npm" | "pnpm" | "yarn" | "cargo" | "gem" | "poetry" | "bun"
            if matches!(first, "publish" | "yank" | "push") =>
        {
            careful("It publishes a package.")
        }
        "gh" if matches!(first, "release" | "repo" | "secret")
            && arguments.get(1).is_some_and(|word| matches!(word.as_str(), "delete" | "create" | "set")) =>
        {
            careful("It changes something on GitHub.")
        }
        _ => None,
    }
}

fn git(words: &[String]) -> Option<Danger> {
    let (_, command) = git_command(words);
    let (subcommand, arguments) = command.split_first()?;
    let has = |short: Option<char>, long: &str| flag(arguments, short, long);
    let first = arguments.first().map(String::as_str).unwrap_or_default();
    let reason = match subcommand.as_str() {
        "push"
            if has(Some('f'), "--force")
                || has(None, "--force-with-lease")
                || has(None, "--mirror")
                || arguments.iter().any(|word| word.starts_with('+')) =>
        {
            "It overwrites the history of a remote repository."
        }
        "push" => "It pushes to a remote repository.",
        "reset" if has(None, "--hard") || has(None, "--merge") => "It throws away uncommitted changes.",
        "clean" if has(Some('f'), "--force") => "It deletes files that are not in git.",
        "checkout" if has(Some('f'), "--force") || arguments.iter().any(|word| word == "--" || word == ".") => {
            "It throws away uncommitted changes."
        }
        "switch" if has(Some('f'), "--force") || has(None, "--discard-changes") => {
            "It throws away uncommitted changes."
        }
        "restore" if !has(Some('S'), "--staged") || has(Some('W'), "--worktree") => {
            "It throws away uncommitted changes."
        }
        "stash" if matches!(first, "drop" | "clear") => "It deletes stashed changes.",
        "branch" if has(Some('D'), "--delete") || has(Some('d'), "--delete") => "It deletes a branch.",
        "worktree" if first == "remove" && has(Some('f'), "--force") => "It deletes a worktree with its changes.",
        "reflog" if matches!(first, "expire" | "delete") => "It deletes history.",
        "filter-branch" | "filter-repo" | "update-ref" | "replace" => "It rewrites history.",
        _ => return None,
    };
    Some(Danger::Careful(reason.to_owned()))
}

/// Whether an option is there, also shortened (`--forc`) or in a group (`-xdf`).
fn flag(arguments: &[String], short: Option<char>, long: &str) -> bool {
    arguments.iter().take_while(|argument| *argument != "--").any(|argument| {
        let name = argument.split('=').next().unwrap_or_default();
        if name.starts_with("--") {
            name.len() > 3 && long.starts_with(name)
        } else {
            short.is_some_and(|short| name.starts_with('-') && name.contains(short))
        }
    })
}

fn resolve(target: &str, places: &Places) -> PathBuf {
    let home = places.home.as_deref().unwrap_or(Path::new("/"));
    let target = ["$HOME", "${HOME}", "~"]
        .iter()
        .find_map(|prefix| target.strip_prefix(prefix))
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        .map(|rest| format!("{}{rest}", home.display()))
        .unwrap_or_else(|| target.to_owned());
    normalize(&places.project.join(target))
}

/// Whether deleting this would take the system, the home folder or the project
/// with it.
fn is_vital(target: &str, places: &Places) -> bool {
    // `folder/*` empties the folder, which is as bad.
    let folder = match target {
        "*" => ".",
        _ => target.strip_suffix('*').filter(|rest| rest.ends_with('/')).unwrap_or(target),
    };
    let path = resolve(folder, places);
    let depth = path.components().count();
    // The root and what is directly in it, such as /usr.
    (depth <= 2 && path != Path::new("/tmp"))
        || places.project.parent().is_some_and(|parent| parent.starts_with(&path))
        || places.home.as_ref().is_some_and(|home| home.starts_with(&path))
}

fn is_disposable(target: &str, places: &Places) -> bool {
    if target.contains('$') || target.contains('`') || target.contains("..") {
        return false;
    }
    let path = resolve(target, places);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if path.starts_with(&places.project) {
        return DISPOSABLE.contains(&&*name);
    }
    path.starts_with("/tmp") && path != Path::new("/tmp") && !target.contains('*') && !places.project.starts_with(&path)
}

fn is_disk(path: &str) -> bool {
    ["/dev/sd*", "/dev/nvme*", "/dev/hd*", "/dev/vd*", "/dev/xvd*", "/dev/mmcblk*", "/dev/disk*", "/dev/rdisk*"]
        .iter()
        .any(|pattern| glob(pattern, path))
        || glob("/dev/mapper/*", path)
}

/// Whether a command starts with the words of a rule, such as `git push`. Options
/// in the rule can stand anywhere in the command; `*` stands for one word, or for
/// everything that follows at the end.
pub fn follows_rule(rule: &str, words: &[String]) -> bool {
    let words: Vec<String> = if words.first().is_some_and(|word| word == "git") {
        std::iter::once("git".to_owned()).chain(git_command(words).1.iter().cloned()).collect()
    } else {
        words.to_vec()
    };
    let Some(command) = Script::parse(rule).commands.into_iter().next() else { return false };
    let mut plain = words.iter().filter(|word| !word.starts_with('-'));
    command.texts().iter().all(|part| {
        if let Some(long) = part.strip_prefix("--") {
            let (name, value) = long.split_once('=').map_or((long, None), |(name, value)| (name, Some(value)));
            words.iter().any(|word| {
                word.strip_prefix("--").is_some_and(|word| match value {
                    None => glob(name, word.split('=').next().unwrap_or_default()),
                    Some(_) => glob(long, word),
                })
            })
        } else if let Some(letters) = part.strip_prefix('-').filter(|letters| !letters.is_empty()) {
            letters.chars().all(|letter| {
                words.iter().any(|word| word.starts_with('-') && !word.starts_with("--") && word.contains(letter))
            })
        } else if part == "*" {
            plain.next();
            true
        } else if part.starts_with('*') {
            plain.any(|word| glob(part, word))
        } else {
            plain.next().is_some_and(|word| glob(part, word))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(script: &str) -> &'static str {
        let places = Places { project: "/home/me/code/app".into(), home: Some("/home/me".into()) };
        match danger(&Script::parse(script), &places) {
            Some(Danger::Forbidden(_)) => "forbidden",
            Some(Danger::Careful(_)) => "careful",
            None => "fine",
        }
    }

    #[test]
    fn forbids_destroying_the_system() {
        for script in [
            "rm -rf /",
            "rm -rf /*",
            "rm -fr ~",
            "rm -r -f $HOME",
            "rm --recursive --force \"$HOME\"/",
            "rm -rf ..",
            "rm -rf ../*",
            "rm -rf ../..",
            "rm -rf /etc",
            "rm -rf /home/me/code",
            "sudo rm -rf /usr",
            "cd / && sudo env X=1 rm -rf /*",
            "bash -c 'rm -rf ~/'",
            "/bin/rm -rf /",
            "echo x | xargs rm -rf /",
            "find . -exec rm -rf / ;",
            "mkfs.ext4 /dev/sda1",
            "dd if=/dev/zero of=/dev/nvme0n1",
            "cat x > /dev/sda",
            "chmod -R 777 /",
            "echo $(rm -rf /)",
        ] {
            assert_eq!(check(script), "forbidden", "{script}");
        }
    }

    #[test]
    fn asks_about_losing_work() {
        for script in [
            "rm -rf src",
            "rm -rf .",
            "rm -rf target src",
            "rm -rf target/../src",
            "rm -rf $X",
            "ls | xargs rm -r",
            "git reset --hard",
            "git -C sub reset --har",
            "git clean -xdf",
            "git push",
            "git push origin main --force",
            "git push origin +main",
            "git checkout -- a",
            "git checkout .",
            "git restore a",
            "git stash drop",
            "git branch -D x",
            "find . -name x -delete",
            "sudo ls",
            "docker system prune -a",
            "kubectl delete pod x",
            "chown -R me src",
            "npm publish",
        ] {
            assert_eq!(check(script), "careful", "{script}");
        }
    }

    #[test]
    fn leaves_ordinary_work_alone() {
        for script in [
            "rm file",
            "rm -rf target",
            "rm -rf ./node_modules /tmp/test-1",
            "git commit -m 'rm -rf /'",
            "git checkout -b x",
            "git restore --staged a",
            "git clean -n",
            "git reset HEAD~1",
            "cargo build && cargo test",
            "chmod +x run.sh",
            "dd if=/dev/zero of=disk.img",
            "echo 'git push'",
        ] {
            assert_eq!(check(script), "fine", "{script}");
        }
    }

    #[test]
    fn rules_match_programs_subcommands_and_options() {
        let check =
            |rule: &str, command: &str| Script::parse(command).started().iter().any(|words| follows_rule(rule, words));
        for (rule, command) in [
            ("git push", "git push origin main"),
            ("git push --force", "git push origin main --force"),
            ("git push --force*", "git -C sub push --force-with-lease=x"),
            ("rm -rf *", "rm -f -r x"),
            ("npm run *", "npm run build --if-present"),
            ("dd *of=*", "dd if=a of=b"),
            ("docker compose up", "sudo docker compose -f x up || true"),
        ] {
            let expected = !command.contains("-f x");
            assert_eq!(check(rule, command), expected, "{rule} / {command}");
        }
        for (rule, command) in [
            ("git push", "git pull"),
            ("git push", "echo git push"),
            ("git push --force", "git push origin main"),
            ("npm run build", "npm run deploy"),
            ("", "ls"),
        ] {
            assert!(!check(rule, command), "{rule} / {command}");
        }
    }
}
