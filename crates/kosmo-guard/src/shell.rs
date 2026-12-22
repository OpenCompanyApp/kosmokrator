//! Reads shell scripts well enough to know which programs they start.
//!
//! This is not a shell. What it can't follow is marked, so callers can treat it
//! with suspicion instead of guessing.

/// One word of a command after removing quotes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Word {
    pub text: String,
    /// The shell replaces parts of it: variables, substitutions or braces.
    pub expands: bool,
    /// It has unquoted wildcards or starts with `~`.
    pub pattern: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Invocation {
    pub words: Vec<Word>,
    /// Files that are opened by redirections.
    pub reads: Vec<Word>,
    pub writes: Vec<Word>,
}

impl Invocation {
    pub fn texts(&self) -> Vec<String> {
        self.words.iter().map(|word| word.text.clone()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    /// Every command, including those in substitutions and subshells.
    pub commands: Vec<Invocation>,
    /// Nothing but plain commands joined by `|`, `&&`, `||` and `;`: what the
    /// commands do is all the script does.
    pub plain: bool,
}

const MAX_DEPTH: usize = 16;

impl Script {
    pub fn parse(source: &str) -> Self {
        let mut parser = Parser {
            chars: source.chars().collect(),
            at: 0,
            script: Self { commands: Vec::new(), plain: true },
            heredocs: Vec::new(),
        };
        parser.list(None, 0);
        parser.script
    }

    /// All words that could name a file.
    pub fn words(&self) -> impl Iterator<Item = &Word> {
        self.commands.iter().flat_map(|command| command.words.iter().chain(&command.reads).chain(&command.writes))
    }
}

/// Words that introduce a command.
const BEFORE_COMMAND: [&str; 12] =
    ["if", "then", "elif", "else", "while", "until", "do", "!", "{", "time", "coproc", "}"];
const AFTER_COMMAND: [&str; 3] = ["fi", "done", "esac"];
/// Words whose line is not a command, such as `for x in a b`.
const NO_COMMAND: [&str; 4] = ["for", "case", "select", "function"];

struct Parser {
    chars: Vec<char>,
    at: usize,
    script: Script,
    /// End markers of here-documents that start on the next line, and whether
    /// their text is expanded.
    heredocs: Vec<(String, bool)>,
}

impl Parser {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    fn starts_with(&self, text: &str) -> bool {
        text.chars().enumerate().all(|(index, c)| self.peek(index) == Some(c))
    }

    /// Reads commands up to `end`, which is consumed.
    fn list(&mut self, end: Option<char>, depth: usize) {
        if depth > MAX_DEPTH {
            self.script.plain = false;
            self.at = self.chars.len();
            return;
        }
        let mut current = Invocation::default();
        while let Some(c) = self.peek(0) {
            if Some(c) == end {
                self.at += 1;
                self.flush(&mut current);
                return;
            }
            match c {
                ' ' | '\t' => self.at += 1,
                '\n' => {
                    self.at += 1;
                    self.flush(&mut current);
                    self.skip_heredocs(depth);
                }
                // Not a separator for bash, but suspicious enough.
                '\r' => {
                    self.at += 1;
                    self.script.plain = false;
                    self.flush(&mut current);
                }
                ';' => {
                    self.at += 1;
                    self.flush(&mut current);
                }
                '&' if self.starts_with("&&") => {
                    self.at += 2;
                    self.flush(&mut current);
                }
                '&' if self.starts_with("&>") => {
                    self.at += 1;
                    self.redirection(&mut current, depth);
                }
                '&' => {
                    self.at += 1;
                    self.script.plain = false;
                    self.flush(&mut current);
                }
                '|' => {
                    self.at += if self.starts_with("||") || self.starts_with("|&") { 2 } else { 1 };
                    self.flush(&mut current);
                }
                '(' => {
                    self.at += 1;
                    self.script.plain = false;
                    self.flush(&mut current);
                    self.list(Some(')'), depth + 1);
                }
                ')' | '`' => {
                    self.at += 1;
                    self.script.plain = false;
                    self.flush(&mut current);
                }
                '<' | '>' => self.redirection(&mut current, depth),
                '#' => {
                    while self.peek(0).is_some_and(|c| c != '\n') {
                        self.at += 1;
                    }
                }
                _ => {
                    let word = self.word(depth);
                    let is_descriptor =
                        matches!(self.peek(0), Some('<' | '>')) && word.text.chars().all(|c| c.is_ascii_digit());
                    if !is_descriptor {
                        self.push(&mut current, word);
                    }
                }
            }
        }
        if end.is_some() {
            self.script.plain = false;
        }
        self.flush(&mut current);
    }

    fn push(&mut self, current: &mut Invocation, word: Word) {
        if current.words.is_empty() {
            let text = word.text.as_str();
            if BEFORE_COMMAND.contains(&text) || AFTER_COMMAND.contains(&text) {
                self.script.plain = false;
                return;
            }
            if is_assignment(text) {
                // Variables such as PATH or LD_PRELOAD change what programs do.
                self.script.plain = false;
                return;
            }
        }
        current.words.push(word);
    }

    fn flush(&mut self, current: &mut Invocation) {
        let command = std::mem::take(current);
        if command.words.first().is_some_and(|word| NO_COMMAND.contains(&word.text.as_str())) {
            self.script.plain = false;
            return;
        }
        if command.words.iter().chain(&command.reads).any(|word| word.expands) || !command.writes.is_empty() {
            self.script.plain = false;
        }
        if command != Invocation::default() {
            self.script.commands.push(command);
        }
    }

    fn redirection(&mut self, current: &mut Invocation, depth: usize) {
        if self.starts_with("<(") || self.starts_with(">(") {
            self.at += 2;
            self.script.plain = false;
            self.list(Some(')'), depth + 1);
            current.words.push(Word { expands: true, ..Word::default() });
            return;
        }
        if self.starts_with("<<") && !self.starts_with("<<<") {
            self.at += 2;
            if self.peek(0) == Some('-') {
                self.at += 1;
            }
            self.skip_blanks();
            let start = self.at;
            let marker = self.word(depth).text;
            let quoted = self.chars[start..self.at].iter().any(|c| matches!(c, '\'' | '"' | '\\'));
            self.heredocs.push((marker, !quoted));
            self.script.plain = false;
            return;
        }
        let here_string = self.starts_with("<<<");
        let mut writes = false;
        let mut duplicates = false;
        while let Some(c @ ('<' | '>' | '&' | '|')) = self.peek(0) {
            writes |= c == '>';
            duplicates |= c == '&' && self.peek(1).is_some_and(|next| next.is_ascii_digit() || next == '-');
            self.at += 1;
        }
        self.skip_blanks();
        if self.peek(0).is_none_or(|c| "\n;&|<>()".contains(c)) {
            self.script.plain = false;
            return;
        }
        let target = self.word(depth);
        if here_string {
            self.script.plain &= !target.expands;
        } else if duplicates || (writes && target.text == "/dev/null") {
            // Merging or discarding output touches no files.
        } else if writes {
            current.writes.push(target);
        } else {
            current.reads.push(target);
        }
    }

    fn skip_blanks(&mut self) {
        while matches!(self.peek(0), Some(' ' | '\t')) {
            self.at += 1;
        }
    }

    fn skip_heredocs(&mut self, depth: usize) {
        for (marker, expands) in std::mem::take(&mut self.heredocs) {
            let start = self.at;
            let mut end = self.chars.len();
            while self.at < self.chars.len() {
                let line_start = self.at;
                while self.peek(0).is_some_and(|c| c != '\n') {
                    self.at += 1;
                }
                let line: String = self.chars[line_start..self.at].iter().collect();
                self.at = (self.at + 1).min(self.chars.len());
                if line.trim_start_matches('\t') == marker {
                    end = line_start;
                    break;
                }
            }
            if expands {
                let after = self.at;
                self.at = start;
                while self.at < end {
                    self.expansion(depth);
                }
                self.at = after;
            }
        }
    }

    fn word(&mut self, depth: usize) -> Word {
        let mut word = Word { pattern: self.peek(0) == Some('~'), ..Word::default() };
        let mut open_brace = false;
        while let Some(c) = self.peek(0) {
            match c {
                ' ' | '\t' | '\n' | '\r' | ';' | '&' | '|' | '<' | '>' | '(' | ')' => break,
                '\\' => {
                    self.at += 1;
                    match self.peek(0) {
                        Some('\n') => {}
                        Some(next) => word.text.push(next),
                        None => self.script.plain = false,
                    }
                    self.at += 1;
                }
                '\'' => {
                    self.at += 1;
                    self.single_quoted(&mut word);
                }
                '"' => {
                    self.at += 1;
                    self.double_quoted(&mut word, depth);
                }
                '$' if self.peek(1) == Some('\'') => {
                    self.at += 2;
                    self.escaped_quoted(&mut word);
                }
                '$' if self.peek(1) == Some('"') => self.at += 1,
                '$' | '`' => self.expand_into(&mut word, depth),
                _ => {
                    match c {
                        '*' | '?' | '[' => word.pattern = true,
                        '{' => open_brace = true,
                        ',' | '.' if open_brace => word.expands |= c == ',' || self.peek(1) == Some('.'),
                        _ => {}
                    }
                    word.text.push(c);
                    self.at += 1;
                }
            }
        }
        word
    }

    fn single_quoted(&mut self, word: &mut Word) {
        while let Some(c) = self.peek(0) {
            self.at += 1;
            if c == '\'' {
                return;
            }
            word.text.push(c);
        }
        self.script.plain = false;
    }

    /// `$'…'`, where backslashes write special characters.
    fn escaped_quoted(&mut self, word: &mut Word) {
        while let Some(c) = self.peek(0) {
            self.at += 1;
            if c == '\'' {
                return;
            }
            if c != '\\' {
                word.text.push(c);
                continue;
            }
            let Some(kind) = self.peek(0) else { break };
            self.at += 1;
            match kind {
                'n' => word.text.push('\n'),
                't' => word.text.push('\t'),
                'x' => self.code_point(word, 16, 2),
                'u' => self.code_point(word, 16, 4),
                'U' => self.code_point(word, 16, 8),
                '0'..='7' => {
                    self.at -= 1;
                    self.code_point(word, 8, 3);
                }
                other => word.text.push(other),
            }
        }
        self.script.plain = false;
    }

    fn code_point(&mut self, word: &mut Word, radix: u32, digits: usize) {
        let mut value = 0;
        for _ in 0..digits {
            let Some(digit) = self.peek(0).and_then(|c| c.to_digit(radix)) else { break };
            value = value * radix + digit;
            self.at += 1;
        }
        word.text.extend(char::from_u32(value));
    }

    fn double_quoted(&mut self, word: &mut Word, depth: usize) {
        while let Some(c) = self.peek(0) {
            match c {
                '"' => {
                    self.at += 1;
                    return;
                }
                '\\' => {
                    match self.peek(1) {
                        Some('\n') | None => {}
                        Some(next @ ('"' | '\\' | '$' | '`')) => word.text.push(next),
                        Some(next) => word.text.extend(['\\', next]),
                    }
                    self.at += 2;
                }
                '$' | '`' => self.expand_into(word, depth),
                _ => {
                    word.text.push(c);
                    self.at += 1;
                }
            }
        }
        self.script.plain = false;
    }

    fn expand_into(&mut self, word: &mut Word, depth: usize) {
        let start = self.at;
        word.expands |= self.expansion(depth);
        word.text.extend(&self.chars[start..self.at.min(self.chars.len())]);
    }

    /// Steps over a variable or substitution, or over any other single character.
    /// Returns whether it was something the shell replaces.
    fn expansion(&mut self, depth: usize) -> bool {
        let c = self.peek(0);
        let next = self.peek(1);
        self.at += 1;
        match (c, next) {
            (Some('`'), _) => {
                self.list(Some('`'), depth + 1);
                true
            }
            (Some('$'), Some('(')) => {
                self.at += 1;
                self.list(Some(')'), depth + 1);
                true
            }
            (Some('$'), Some('{')) => {
                self.at += 1;
                while let Some(c) = self.peek(0) {
                    if c == '}' {
                        self.at += 1;
                        return true;
                    }
                    self.expansion(depth);
                }
                true
            }
            (Some('$'), Some(next)) if next.is_alphanumeric() || "_@*#?-$!".contains(next) => {
                self.at += 1;
                while next.is_alphabetic() | (next == '_')
                    && self.peek(0).is_some_and(|c| c.is_alphanumeric() || c == '_')
                {
                    self.at += 1;
                }
                true
            }
            _ => false,
        }
    }
}

fn is_assignment(text: &str) -> bool {
    text.split_once('=').is_some_and(|(name, _)| {
        let name = name.strip_suffix('+').unwrap_or(name);
        let name = name.split('[').next().unwrap_or_default();
        name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_alphanumeric() || c == '_')
    })
}

/// Programs that run the command in their arguments.
const WRAPPERS: [&str; 32] = [
    "sudo",
    "doas",
    "env",
    "nohup",
    "time",
    "timeout",
    "nice",
    "ionice",
    "stdbuf",
    "setsid",
    "command",
    "builtin",
    "exec",
    "xargs",
    "find",
    "fd",
    "watch",
    "strace",
    "ltrace",
    "busybox",
    "parallel",
    "chroot",
    "flock",
    "unshare",
    "nsenter",
    "systemd-run",
    "chrt",
    "taskset",
    "caffeinate",
    "script",
    "entr",
    "direnv",
];

/// Programs that take a script as an argument.
const SHELLS: [&str; 11] = ["sh", "bash", "zsh", "dash", "ksh", "mksh", "ash", "fish", "eval", "su", "ssh"];

impl Script {
    /// Every command this script could start, as program and arguments, also
    /// through wrappers such as `sudo` and `bash -c`. Finds too many rather than
    /// too few. Program names come without their folder and in lower case.
    pub fn started(&self) -> Vec<Vec<String>> {
        let mut found = Vec::new();
        for command in &self.commands {
            unwrap(command.texts(), &mut found, 0);
        }
        found
    }
}

fn unwrap(mut words: Vec<String>, found: &mut Vec<Vec<String>>, depth: usize) {
    let Some(first) = words.first_mut() else { return };
    let program = first.rsplit('/').next().unwrap_or_default().to_lowercase();
    first.clone_from(&program);
    if program == "xargs" {
        // Stands for the arguments that xargs reads from its input.
        words.push("{}".to_owned());
    }
    if depth < 4 {
        if SHELLS.contains(&program.as_str()) {
            let joined = words[1..].join(" ");
            for script in words[1..].iter().chain([&joined]) {
                for command in Script::parse(script).commands {
                    unwrap(command.texts(), found, depth + 1);
                }
            }
        }
        if WRAPPERS.contains(&program.as_str()) {
            // Which argument starts the inner command depends on the wrapper, so
            // each of them is tried.
            for start in 1..words.len().min(40) {
                let inner = &words[start];
                let is_wrapper = WRAPPERS.contains(&inner.rsplit('/').next().unwrap_or_default());
                if !inner.is_empty() && !inner.starts_with('-') && !is_wrapper {
                    unwrap(words[start..].to_vec(), found, depth + 1);
                }
            }
        }
    }
    found.push(words);
}

/// Splits off the options that git accepts before its subcommand.
pub(crate) fn git_command(words: &[String]) -> (&[String], &[String]) {
    const WITH_VALUE: [&str; 7] =
        ["-C", "-c", "--git-dir", "--work-tree", "--namespace", "--config-env", "--attr-source"];
    let mut index = 1;
    while words.get(index).is_some_and(|word| word.starts_with('-')) {
        index += if WITH_VALUE.contains(&words[index].as_str()) { 2 } else { 1 };
    }
    let index = index.min(words.len());
    (&words[1.min(index)..index], &words[index..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands(source: &str) -> Vec<String> {
        Script::parse(source).commands.iter().map(|command| command.texts().join("·")).collect()
    }

    #[test]
    fn splits_plain_scripts() {
        let script = "cd 'my dir' && ls -la \"a b\" | grep x; echo a\\ b # note\npwd 2>/dev/null 2>&1";
        assert_eq!(commands(script), ["cd·my dir", "ls·-la·a b", "grep·x", "echo·a b", "pwd"]);
        assert!(Script::parse(script).plain);
        assert!(Script::parse("git log --grep='&&' < in").plain);
        assert_eq!(commands(r"echo $'a\x62\n'"), ["echo·ab\n"]);
    }

    #[test]
    fn finds_commands_everywhere() {
        for script in [
            "echo $(rm x)",
            "echo \"a `rm x` b\"",
            "echo \"$(echo \"$(rm x)\")\"",
            "diff <(rm x) y",
            "(cd a; rm x)",
            "{ rm x; }",
            "if true; then rm x; fi",
            "for f in *; do rm x; done",
            "case a in a) rm x;; esac",
            "f() { rm x; }; f",
            "while ! rm x; do :; done",
            "A=1 rm x",
            "echo ${a:-$(rm x)}",
            "cat <<END\n$(rm x)\nEND",
            "cat <<'END'\nhello\nEND\nrm x",
            "sleep 1 & rm x",
            "\\r\\m x",
            "r'm' x",
            "echo \"unfinished `rm x",
        ] {
            assert!(commands(script).iter().any(|command| command.starts_with("rm·x")), "{script}");
            assert!(!Script::parse(script).plain || script.contains("r'm'") || script.starts_with('\\'), "{script}");
        }
        assert_eq!(commands("cat <<'END'\n$(rm x)\nEND"), ["cat"]);
    }

    #[test]
    fn knows_what_is_not_plain() {
        for script in [
            "echo $HOME",
            "ls {a,b}",
            "ls {1..3}",
            "cat > x",
            "cat <> x",
            "echo x >> y",
            "ls &> y",
            "ls 2>/dev/nullx",
            "sleep 1 &",
            "PATH=. ls",
            "echo 'open",
            "git status\rrm x",
            "ls $(",
        ] {
            assert!(!Script::parse(script).plain, "{script}");
        }
        let words = Script::parse("cat ~/x *.rs '*' \"~\"").commands.remove(0).words;
        assert_eq!(words.iter().map(|word| word.pattern).collect::<Vec<_>>(), [false, true, true, false, false]);
    }

    #[test]
    fn sees_through_wrappers() {
        for script in [
            "sudo -u root rm x",
            "env A=1 timeout 5 rm x",
            "bash -lc 'cd a && rm x'",
            "sudo bash -c \"sh -c 'rm x'\"",
            "find . -exec rm x ;",
            "eval rm x",
            "/bin/RM x",
        ] {
            assert!(Script::parse(script).started().iter().any(|words| words[..] == ["rm", "x"]), "{script}");
        }
        assert!(Script::parse("ls | xargs rm").started().contains(&vec!["rm".to_owned(), "{}".to_owned()]));
    }

    #[test]
    fn deep_nesting_ends() {
        let script = "$(".repeat(5000);
        assert!(!Script::parse(&script).plain);
        let script = "bash -c ".repeat(50) + "x";
        assert!(!Script::parse(&script).started().is_empty());
    }
}
