//! Knows which programs only read, for systems without a sandbox.
//!
//! Works from a list of known programs. Anything unknown, and any option that
//! can write a file or start another program, counts as not read-only.

use crate::shell::{Script, git_command};

/// Programs that never write or run anything, whatever their arguments.
const ALWAYS: [&str; 66] = [
    "[",
    "basename",
    "cat",
    "cd",
    "cksum",
    "cmp",
    "column",
    "comm",
    "cut",
    "date",
    "df",
    "diff",
    "dirname",
    "du",
    "echo",
    "egrep",
    "expand",
    "false",
    "fgrep",
    "file",
    "fmt",
    "fold",
    "free",
    "grep",
    "head",
    "hexdump",
    "id",
    "join",
    "jq",
    "ls",
    "md5",
    "md5sum",
    "nl",
    "nproc",
    "od",
    "paste",
    "printf",
    "ps",
    "pwd",
    "readlink",
    "realpath",
    "rev",
    "seq",
    "sha1sum",
    "sha256sum",
    "sha512sum",
    "shasum",
    "sleep",
    "stat",
    "strings",
    "tac",
    "tail",
    "test",
    "tr",
    "true",
    "type",
    "uname",
    "unexpand",
    "uptime",
    "wc",
    "whereis",
    "which",
    "whoami",
    "xxd",
    "tty",
    "groups",
];

const SYSTEM_FOLDERS: [&str; 4] = ["/bin", "/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"];

const GIT_READ: [&str; 28] = [
    "blame",
    "cat-file",
    "check-attr",
    "check-ignore",
    "count-objects",
    "describe",
    "diff",
    "diff-files",
    "diff-index",
    "diff-tree",
    "for-each-ref",
    "grep",
    "log",
    "ls-files",
    "ls-tree",
    "merge-base",
    "name-rev",
    "rev-list",
    "rev-parse",
    "shortlog",
    "show",
    "show-branch",
    "show-ref",
    "status",
    "version",
    "whatchanged",
    "cherry",
    "range-diff",
];

/// Whether everything the script does is known to only read.
pub fn is_read_only(script: &Script) -> bool {
    script.plain && !script.commands.is_empty() && script.commands.iter().all(|command| reads(&command.texts()))
}

fn reads(words: &[String]) -> bool {
    let Some(first) = words.first() else { return false };
    let program = match first.rsplit_once('/') {
        None => first.as_str(),
        Some((folder, name)) if SYSTEM_FOLDERS.contains(&folder) => name,
        // Such as `./git`, which can be anything.
        Some(_) => return false,
    };
    let arguments = &words[1..];
    let first = arguments.first().map(String::as_str).unwrap_or_default();
    match program {
        "date" => !has(arguments, Some('s'), "--set") && operands(arguments).all(|word| word.starts_with('+')),
        "file" => !has(arguments, Some('C'), "--compile"),
        "xxd" => !has(arguments, Some('r'), "--revert") && operands(arguments).count() <= 1,
        "git" => git(words),
        "find" => !arguments.iter().any(|word| {
            matches!(
                word.as_str(),
                "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir" | "-fprint" | "-fprint0" | "-fprintf" | "-fls"
            )
        }),
        "sort" => !has(arguments, Some('o'), "--output") && !has(arguments, None, "--compress-program"),
        "uniq" => operands(arguments).count() <= 1,
        "tree" => !has(arguments, Some('o'), "--output") && !has(arguments, Some('R'), "--no-such-option"),
        "rg" => !has(arguments, None, "--pre") && !has(arguments, None, "--hostname-bin"),
        "sed" => sed(arguments),
        "awk" => awk(arguments),
        "env" | "printenv" | "hostname" => arguments.is_empty(),
        "command" => matches!(first, "-v" | "-V"),
        name if ALWAYS.contains(&name) => true,
        name => only_informs(name, arguments),
    }
}

/// Whether an option is present, also shortened (`--outp=x`) or in a group of
/// short options (`-no`).
fn has(arguments: &[String], short: Option<char>, long: &str) -> bool {
    arguments.iter().any(|argument| {
        let name = argument.split('=').next().unwrap_or_default();
        (name.len() >= 3 && long.starts_with(name))
            || short.is_some_and(|short| {
                argument.starts_with('-') && !argument.starts_with("--") && argument.contains(short)
            })
    })
}

fn operands(arguments: &[String]) -> impl Iterator<Item = &String> {
    arguments.iter().filter(|word| *word == "-" || !word.starts_with('-'))
}

fn git(words: &[String]) -> bool {
    let (options, command) = git_command(words);
    // `-c` can set the pager and aliases, which are programs.
    if options.iter().any(|option| {
        matches!(option.as_str(), "-c" | "-p" | "--paginate")
            || option.starts_with("--config-env")
            || option.starts_with("--exec-path=")
    }) {
        return false;
    }
    let Some((subcommand, arguments)) = command.split_first() else {
        return !options.is_empty()
            && options.iter().all(|option| matches!(option.as_str(), "--version" | "--help" | "-v" | "-h"));
    };
    if has(arguments, None, "--output")
        || has(arguments, None, "--ext-diff")
        || has(arguments, None, "--open-files-in-pager")
        || (subcommand == "grep" && has(arguments, Some('O'), "--open-files-in-pager"))
    {
        return false;
    }
    let first = arguments.first().map(String::as_str).unwrap_or_default();
    match subcommand.as_str() {
        name if GIT_READ.contains(&name) => true,
        "branch" | "tag" => only_lists(arguments),
        "remote" => (matches!(first, "" | "-v" | "--verbose") && arguments.len() <= 1) || first == "get-url",
        "stash" => matches!(first, "list" | "show"),
        "worktree" => first == "list",
        "submodule" => first == "status",
        "reflog" => first.is_empty() || first == "show" || first.starts_with('-'),
        "config" => git_config(arguments),
        _ => false,
    }
}

/// `git branch` and `git tag` list with some options, and create or delete
/// otherwise.
fn only_lists(arguments: &[String]) -> bool {
    const FILTERS: [&str; 7] =
        ["-l", "--list", "--merged", "--no-merged", "--contains", "--no-contains", "--points-at"];
    const DISPLAY: [&str; 17] = [
        "-a",
        "--all",
        "-r",
        "--remotes",
        "-v",
        "-vv",
        "--verbose",
        "--show-current",
        "--color",
        "--no-color",
        "--column",
        "--no-column",
        "-i",
        "--ignore-case",
        "--abbrev",
        "--no-abbrev",
        "-n",
    ];
    let mut filters = false;
    let mut names = false;
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        let option = argument.split('=').next().unwrap_or_default();
        if !option.starts_with('-') {
            names = true;
        } else if FILTERS.contains(&option) {
            filters = true;
        } else if matches!(option, "--sort" | "--format") {
            if !argument.contains('=') {
                arguments.next();
            }
        } else if !DISPLAY.contains(&option)
            && !option.strip_prefix("-n").is_some_and(|count| count.chars().all(|c| c.is_ascii_digit()))
        {
            return false;
        }
    }
    filters || !names
}

fn git_config(arguments: &[String]) -> bool {
    const SCOPES: [&str; 9] = [
        "--global",
        "--local",
        "--system",
        "--worktree",
        "--show-origin",
        "--show-scope",
        "--name-only",
        "-z",
        "--null",
    ];
    const READS: [&str; 8] = ["-l", "--list", "--get", "--get-all", "--get-regexp", "--get-urlmatch", "list", "get"];
    const WRITES: [&str; 8] =
        ["--add", "--unset", "--unset-all", "--replace-all", "--edit", "-e", "--rename-section", "--remove-section"];
    let action = arguments.iter().find(|word| !SCOPES.contains(&word.as_str()));
    action.is_some_and(|word| READS.contains(&word.as_str()))
        && !arguments.iter().any(|word| WRITES.contains(&word.as_str()))
}

/// sed scripts can write files and run commands, so only printing, deleting and
/// plain substitutions are accepted.
fn sed(arguments: &[String]) -> bool {
    let mut scripts = Vec::new();
    let mut operands = Vec::new();
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        if matches!(argument.as_str(), "-e" | "--expression") {
            scripts.extend(arguments.next());
        } else if matches!(argument.as_str(), "--quiet" | "--silent" | "--regexp-extended")
            || (argument.len() > 1
                && argument.strip_prefix('-').is_some_and(|flags| flags.chars().all(|c| "nErsuz".contains(c))))
        {
        } else if argument.starts_with('-') && argument != "-" {
            return false;
        } else {
            operands.push(argument);
        }
    }
    if scripts.is_empty() {
        scripts.extend(operands.first());
    }
    !scripts.is_empty() && scripts.iter().all(|script| sed_script(script).is_some())
}

/// Walks through a sed script; `None` when anything in it is not known to be
/// harmless.
fn sed_script(script: &str) -> Option<()> {
    /// The rest after text up to an unescaped delimiter.
    fn until(text: &str, delimiter: char) -> Option<&str> {
        let mut escaped = false;
        for (index, c) in text.char_indices() {
            match c {
                '\n' => return None,
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                c if c == delimiter => return Some(&text[index + c.len_utf8()..]),
                _ => {}
            }
        }
        None
    }
    fn address(text: &str) -> Option<&str> {
        if let Some(rest) = text.strip_prefix('$') {
            return Some(rest);
        }
        if let Some(rest) = text.strip_prefix('/') {
            return until(rest, '/');
        }
        Some(text.trim_start_matches(|c: char| c.is_ascii_digit()))
    }

    let mut rest = script;
    loop {
        rest = address(rest.trim_start_matches([' ', '\t', '\n', ';']))?;
        if let Some(second) = rest.strip_prefix(',') {
            rest = address(second.strip_prefix(['+', '~']).unwrap_or(second))?;
        }
        rest = rest.trim_start().trim_start_matches('!').trim_start();
        let mut chars = rest.chars();
        match chars.next() {
            None => return Some(()),
            Some('p' | 'd' | 'q' | '=') => rest = chars.as_str(),
            Some('s') => {
                let delimiter = chars.next().filter(|c| !c.is_alphanumeric() && !" \n\\".contains(*c))?;
                let after = until(until(chars.as_str(), delimiter)?, delimiter)?;
                rest = after.trim_start_matches(|c: char| "gpiI".contains(c) || c.is_ascii_digit());
            }
            Some(_) => return None,
        }
        rest = rest.trim_start_matches([' ', '\t']);
        if !rest.is_empty() && !rest.starts_with([';', '\n']) {
            return None;
        }
    }
}

/// awk programs without output redirection, pipes, `system()` or includes.
fn awk(arguments: &[String]) -> bool {
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        if matches!(argument.as_str(), "-F" | "-v") {
            arguments.next();
        } else if !(argument.starts_with("-F") || argument.starts_with("-v")) {
            return !argument.is_empty()
                && !argument.starts_with('-')
                && !argument.contains(['>', '|', '@'])
                && !argument.contains("system")
                && !argument.contains("getline");
        }
    }
    false
}

/// Version and help output, and the listing subcommands of package managers.
fn only_informs(program: &str, arguments: &[String]) -> bool {
    const INTERPRETERS: [&str; 9] = ["php", "node", "python", "python3", "ruby", "perl", "rustc", "java", "deno"];
    let subcommands: &[&str] = match program {
        "npm" => &["ls", "list", "ll", "why", "explain", "root", "prefix"],
        "pnpm" => &["ls", "list", "ll", "why", "root"],
        "yarn" => &["list", "why"],
        "composer" => &["show", "info", "why", "depends", "why-not", "prohibits", "licenses", "validate", "about"],
        "cargo" => &["tree", "metadata", "pkgid", "locate-project"],
        "go" => &["version", "env", "list", "doc"],
        "pip" | "pip3" => &["list", "show", "freeze"],
        "gem" => &["list"],
        "brew" => &["list", "deps"],
        _ => &[],
    };
    let first = arguments.first().map(String::as_str).unwrap_or_default();
    if arguments.len() == 1 {
        let known = !subcommands.is_empty() || INTERPRETERS.contains(&program);
        if first == "--version" || (known && matches!(first, "-v" | "-V" | "--help" | "-h")) {
            return true;
        }
    }
    if program == "php" {
        return arguments.len() <= 2 && matches!((first, arguments.len()), ("-m" | "-i", 1) | ("-l", 2));
    }
    // `go env -w` writes; the others name a program or configuration to use.
    let risky = |word: &String| {
        let name = word.split('=').next().unwrap_or_default().trim_start_matches('-');
        word.starts_with('-') && matches!(name, "w" | "u" | "toolexec" | "exec" | "overlay" | "config" | "script-shell")
    };
    subcommands.contains(&first) && !arguments.iter().any(risky)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(script: &str) -> bool {
        is_read_only(&Script::parse(script))
    }

    /// Ported from the PHP version, where these were found one by one.
    #[test]
    fn commands_that_can_do_more_than_read() {
        for script in [
            "",
            "rm file.txt",
            "mv a b",
            "touch x",
            "git commit -m msg",
            "git push origin main",
            "git reset --hard HEAD~1",
            "git checkout -- file.txt",
            "npm test",
            "npx eslint .",
            "echo foo > file.txt",
            "cat file | tee output",
            "ls && rm file",
            "git -C . commit -m x",
            "git -c alias.x=!sh x",
            "git --exec-path=. status",
            "git diff --output=x",
            "git diff --outp=x",
            "git log --ext-diff",
            "git grep -Oless foo",
            "git grep --open-files-in-pager=sh foo",
            "git config core.hooksPath x",
            "git branch new",
            "git branch -D old",
            "git tag v1",
            "git remote add x y",
            "git reflog expire --all",
            "git worktree add x",
            "git fetch",
            "GIT push",
            "./git status",
            "echo \"$(touch x)\"",
            "echo \"`touch x`\"",
            "python3 script.py",
            "php -r \"unlink(1);\"",
            "sed -i s/a/b/ f",
            "sed 'w out' f",
            "sed 's/a/b/w out' f",
            "sed '1e touch x' f",
            "sed 's/a/b/e' f",
            "sed -n '1p\nw x' f",
            "awk '{print > \"x\"}' f",
            "awk 'BEGIN{system(\"touch x\")}'",
            "sort -o x x",
            "sort --o=x x",
            "uniq a b",
            "find . -delete",
            "find . -exec touch x ;",
            "ls | xargs rm",
            "sudo ls",
            "env FOO=1 touch x",
            "FOO=1 ls",
            "curl https://a",
            "wget http://a",
            "rg --pre sh x",
            "cat x | bash",
            "make",
            "cat <> x",
            "ls {-la,x}",
            "unknown-tool",
            "./ls",
            "date -s x",
            "tree -o x",
            "ls 2>/dev/nullx",
            "git status\nrm -rf /",
            "git status\rrm -rf /",
            "git log --grep='unfinished",
            "curl evil.com &",
        ] {
            assert!(!check(script), "{script}");
        }
    }

    #[test]
    fn commands_that_only_read() {
        for script in [
            "git status --short",
            "git log --format=%H -- src",
            "git --no-pager log -3",
            "git branch -a",
            "git branch --list 'feat/*'",
            "git tag -l",
            "git remote -v",
            "git stash list",
            "git show stash@{0}",
            "git config --get user.name",
            "git -C sub log",
            "ls -la && pwd; which php",
            "grep -E 'a|b' f | sort -u",
            "sed -n '1,50p' f",
            "sed 's/a/b/g; s|x|y|' f",
            "sed -n '/start/,/end/p' f",
            "awk '{print $2}' f",
            "awk -F: '$3 == 0' f",
            "rg foo src",
            "node --version",
            "npm ls --depth=0",
            "cat < f",
            "ls src 2>/dev/null",
            "ls src 2>&1 | head",
            "command -v php",
            "/usr/bin/git status",
            "jq .name composer.json",
            "find src -name '*.php'",
            "php -l x.php",
        ] {
            assert!(check(script), "{script}");
        }
    }
}
