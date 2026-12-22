use unicode_segmentation::UnicodeSegmentation;

use crate::text::is_cjk;

#[derive(PartialEq)]
enum Class {
    Space,
    Punctuation,
    /// Chinese, Japanese and Korean words have no spaces around them.
    Cjk,
    Word,
}

fn is_space(grapheme: &str) -> bool {
    grapheme.chars().all(char::is_whitespace)
}

fn class(grapheme: &str) -> Class {
    match grapheme.chars().next() {
        _ if is_space(grapheme) => Class::Space,
        Some(char) if is_punctuation(char) => Class::Punctuation,
        _ if is_cjk(grapheme) => Class::Cjk,
        _ => Class::Word,
    }
}

fn is_punctuation(char: char) -> bool {
    match char {
        '_' => false,
        '\0'..='\x7f' => char.is_ascii_punctuation(),
        '¡' | '§' | '«' | '¶' | '·' | '»' | '¿' => true,
        '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{205e}' | '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}' => true,
        '\u{3014}'..='\u{301f}' | '\u{ff01}'..='\u{ff0f}' | '\u{ff1a}'..='\u{ff20}' => true,
        '\u{ff3b}'..='\u{ff3d}' | '\u{ff5b}'..='\u{ff65}' => true,
        _ => false,
    }
}

/// Bytes to skip over blanks and then the word, or the run of punctuation, after them.
fn skip<'a>(graphemes: impl Iterator<Item = &'a str>) -> usize {
    let mut graphemes = graphemes.peekable();
    let mut bytes = 0;
    while let Some(grapheme) = graphemes.next_if(|grapheme| is_space(grapheme)) {
        bytes += grapheme.len();
    }
    if let Some(first) = graphemes.peek().map(|grapheme| class(grapheme)) {
        while let Some(grapheme) = graphemes.next_if(|grapheme| class(grapheme) == first) {
            bytes += grapheme.len();
        }
    }
    bytes
}

/// Where the word before `cursor` starts.
pub fn word_left(text: &str, cursor: usize) -> usize {
    cursor - skip(text[..cursor].graphemes(true).rev())
}

/// Where the word after `cursor` ends.
pub fn word_right(text: &str, cursor: usize) -> usize {
    cursor + skip(text[cursor..].graphemes(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_at_words_punctuation_and_scripts() {
        let stops = |text: &str| {
            let (mut right, mut at) = (Vec::new(), 0);
            while at < text.len() {
                at = word_right(text, at);
                right.push(at);
            }
            let mut left = Vec::new();
            while at > 0 {
                at = word_left(text, at);
                left.push(at);
            }
            (right, left)
        };
        assert_eq!(stops("hello world"), (vec![5, 11], vec![6, 0]));
        assert_eq!(stops("src/main_loop.rs"), (vec![3, 4, 13, 14, 16], vec![14, 13, 4, 3, 0]));
        assert_eq!(stops("  a  "), (vec![3, 5], vec![2, 0]));
        assert_eq!(stops("ab中文"), (vec![2, 8], vec![2, 0]));
        assert_eq!(stops("a, b"), (vec![1, 2, 4], vec![3, 1, 0]));
    }
}
