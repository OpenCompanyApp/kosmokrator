//! Colours for source code.

use crate::text::{Line, TextStyle};

/// How the kinds of words in source code look.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodeStyles {
    pub keyword: TextStyle,
    pub string: TextStyle,
    pub number: TextStyle,
    pub comment: TextStyle,
    pub function: TextStyle,
    pub type_name: TextStyle,
    pub inserted: TextStyle,
    pub deleted: TextStyle,
}

/// Colours code line by line. Code that grows, as when it is streamed, is only read from where it changed.
#[derive(Default)]
pub struct Highlighter {
    #[cfg(feature = "highlight")]
    last: Option<syntax::Reading>,
}

impl Highlighter {
    /// The lines of `code`, coloured when `language` (a name or a file extension) is known.
    pub fn highlight(&mut self, code: &str, language: &str, styles: &CodeStyles) -> Vec<Line> {
        #[cfg(feature = "highlight")]
        if let Some(lines) = self.read(code, language, styles) {
            return lines;
        }
        let _ = (language, styles);
        code.split('\n').map(Line::plain).collect()
    }
}

#[cfg(feature = "highlight")]
mod syntax {
    use std::sync::OnceLock;

    use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

    use super::{CodeStyles, Highlighter};
    use crate::text::{Line, Span, TextStyle};

    /// More than this takes too long to colour, and is rarely read.
    const MAX_BYTES: usize = 512 * 1024;
    const MAX_LINE: usize = 4096;

    pub struct Reading {
        language: String,
        styles: CodeStyles,
        /// The lines read so far, each with its line feed.
        code: String,
        lines: Vec<Line>,
        state: ParseState,
        stack: ScopeStack,
    }

    fn syntaxes() -> &'static SyntaxSet {
        static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();
        SYNTAXES.get_or_init(two_face::syntax::extra_newlines)
    }

    fn find(language: &str) -> Option<&'static SyntaxReference> {
        let name = match language.to_lowercase().as_str() {
            "" | "text" | "txt" | "plain" | "plaintext" => return None,
            "shell" | "console" | "zsh" | "shellscript" => "bash".into(),
            "jsonc" | "json5" => "json".into(),
            "patch" => "diff".into(),
            "golang" => "go".into(),
            name => name.to_owned(),
        };
        syntaxes().find_syntax_by_token(&name)
    }

    impl Highlighter {
        pub(super) fn read(&mut self, code: &str, language: &str, styles: &CodeStyles) -> Option<Vec<Line>> {
            if code.len() > MAX_BYTES {
                return None;
            }
            let goes_on =
                |last: &Reading| last.language == language && last.styles == *styles && code.starts_with(&last.code);
            let mut reading = match self.last.take().filter(goes_on) {
                Some(reading) => reading,
                None => Reading {
                    language: language.to_owned(),
                    styles: styles.clone(),
                    code: String::new(),
                    lines: Vec::new(),
                    state: ParseState::new(find(language)?),
                    stack: ScopeStack::new(),
                },
            };
            let mut rest = &code[reading.code.len()..];
            while let Some(end) = rest.find('\n') {
                let (line, after) = rest.split_at(end + 1);
                let line_shown = colour(line, &mut reading.state, &mut reading.stack, styles);
                reading.lines.push(line_shown);
                reading.code.push_str(line);
                rest = after;
            }
            // The last line may still grow, so it is read with copies.
            let mut lines = reading.lines.clone();
            lines.push(colour(rest, &mut reading.state.clone(), &mut reading.stack.clone(), styles));
            self.last = Some(reading);
            Some(lines)
        }
    }

    fn colour(line: &str, state: &mut ParseState, stack: &mut ScopeStack, styles: &CodeStyles) -> Line {
        let text = line.trim_end_matches('\n');
        let mut out = Line::new();
        if line.len() > MAX_LINE {
            return Line::plain(text);
        }
        let Ok(changes) = state.parse_line(line, syntaxes()) else { return Line::plain(text) };
        let mut start = 0;
        for (at, change) in changes {
            let at = at.min(text.len());
            if at > start {
                out.push(Span::new(&text[start..at], style(stack, styles)));
                start = at;
            }
            if stack.apply(&change).is_err() {
                break;
            }
        }
        out.push(Span::new(&text[start..], style(stack, styles)));
        out
    }

    const TYPES: &[&str] = &[
        "entity.name.type",
        "entity.name.class",
        "entity.name.struct",
        "entity.name.enum",
        "entity.name.trait",
        "entity.name.impl",
        "entity.name.tag",
        "support.type",
        "support.class",
        "meta.mapping.key",
    ];

    /// The style for the innermost scope that has one.
    fn style(stack: &ScopeStack, styles: &CodeStyles) -> TextStyle {
        for scope in stack.as_slice().iter().rev() {
            let name = scope.build_string();
            let is = |prefixes: &[&str]| {
                let within = |prefix: &&str| {
                    name.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
                };
                prefixes.iter().any(within)
            };
            let style = if is(&["comment", "punctuation.definition.comment"]) {
                &styles.comment
            } else if is(&["markup.inserted"]) {
                &styles.inserted
            } else if is(&["markup.deleted"]) {
                &styles.deleted
            } else if is(&["string", "constant.character", "punctuation.definition.string"]) {
                &styles.string
            } else if is(&["constant"]) {
                &styles.number
            } else if is(&["entity.name.function", "support.function", "variable.function"]) {
                &styles.function
            } else if is(TYPES) {
                &styles.type_name
            } else if is(&["keyword.operator"]) && !name.contains("word") {
                return TextStyle::default();
            } else if is(&["keyword", "storage"]) {
                &styles.keyword
            } else {
                continue;
            };
            return style.clone();
        }
        TextStyle::default()
    }
}

#[cfg(all(test, feature = "highlight"))]
mod tests {
    use super::*;
    use crate::color::Color;

    fn styles() -> CodeStyles {
        let fg = |color| TextStyle::new().fg(color);
        CodeStyles { keyword: fg(Color::RED), string: fg(Color::GREEN), comment: fg(Color::GRAY), ..Default::default() }
    }

    fn coloured(lines: &[Line], style: &TextStyle) -> String {
        let spans = lines.iter().flat_map(Line::spans).filter(|span| &span.style == style);
        spans.map(|span| span.text().trim()).filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn knows_the_usual_languages() {
        let styles = styles();
        for (language, code, keyword) in [
            ("rust", "fn main() {}", "fn"),
            ("rs", "pub struct A;", "pub struct"),
            ("php", "<?php return 1;", "return"),
            ("python", "return 1", "return"),
            ("typescript", "const a = 1", "const"),
            ("ts", "return a", "return"),
            ("tsx", "return a", "return"),
            ("bash", "if true; then", "then"),
            ("go", "return a", "return"),
            ("sql", "SELECT a", "SELECT"),
        ] {
            let lines = Highlighter::default().highlight(code, language, &styles);
            assert_eq!(lines[0].text(), code);
            assert!(coloured(&lines, &styles.keyword).contains(keyword), "{language}: {:?}", lines[0].spans());
        }
        for language in ["json", "yaml", "toml", "dockerfile", "vue", "kotlin", "swift", "css", "html", "diff", "ini"] {
            assert_ne!(syntax_name(language), None, "{language}");
        }
        assert_eq!(Highlighter::default().highlight("fn", "nolang", &styles), [Line::plain("fn")]);
    }

    fn syntax_name(language: &str) -> Option<()> {
        Highlighter::default().read("x", language, &styles()).map(|_| ())
    }

    #[test]
    fn growing_code_gives_the_same_as_whole_code() {
        let code = "/* a\n b */ let x = \"s\n t\"; // c\nfn a() {}\n";
        let styles = styles();
        let mut growing = Highlighter::default();
        for end in (0..=code.len()).filter(|end| code.is_char_boundary(*end)) {
            let whole = Highlighter::default().highlight(&code[..end], "rust", &styles);
            assert_eq!(growing.highlight(&code[..end], "rust", &styles), whole, "{end}");
        }
        assert_eq!(coloured(&growing.highlight(code, "rust", &styles), &styles.comment), "/* a b */ // c");
    }
}
