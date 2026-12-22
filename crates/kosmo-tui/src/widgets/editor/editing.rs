use crate::input::{Event, Key, KeyKind};
use crate::widgets::Bindings;

use super::document::Document;

/// What keys can do in an [`Editor`](super::Editor) or an [`Input`](crate::widgets::Input).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditAction {
    Up,
    Down,
    Left,
    Right,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    PageUp,
    PageDown,
    /// Moves to the next place where the character typed after it is.
    JumpForward,
    JumpBackward,
    DeleteLeft,
    DeleteRight,
    DeleteWordLeft,
    DeleteWordRight,
    DeleteLine,
    DeleteToLineStart,
    DeleteToLineEnd,
    NewLine,
    Submit,
    /// Puts back what was last deleted by word or line.
    Yank,
    /// Replaces what was just put back by what was deleted before it.
    YankPop,
    Undo,
    Redo,
}

const KEYS: &[(EditAction, &[&str])] = &[
    (EditAction::Up, &["up"]),
    (EditAction::Down, &["down"]),
    (EditAction::Left, &["left", "ctrl+b"]),
    (EditAction::Right, &["right", "ctrl+f"]),
    (EditAction::WordLeft, &["alt+left", "ctrl+left", "alt+b"]),
    (EditAction::WordRight, &["alt+right", "ctrl+right", "alt+f"]),
    (EditAction::LineStart, &["home", "ctrl+a"]),
    (EditAction::LineEnd, &["end", "ctrl+e"]),
    (EditAction::PageUp, &["pageup"]),
    (EditAction::PageDown, &["pagedown"]),
    (EditAction::JumpForward, &["ctrl+]"]),
    (EditAction::JumpBackward, &["ctrl+alt+]"]),
    (EditAction::DeleteLeft, &["backspace", "shift+backspace"]),
    (EditAction::DeleteRight, &["delete", "ctrl+d", "shift+delete"]),
    (EditAction::DeleteWordLeft, &["ctrl+w", "alt+backspace", "ctrl+backspace"]),
    (EditAction::DeleteWordRight, &["alt+d", "alt+delete", "ctrl+delete"]),
    (EditAction::DeleteLine, &["ctrl+shift+k"]),
    (EditAction::DeleteToLineStart, &["ctrl+u"]),
    (EditAction::DeleteToLineEnd, &["ctrl+k"]),
    // Terminals without the kitty protocol send Ctrl+J for Shift+Enter, or nothing of their own.
    (EditAction::NewLine, &["shift+enter", "ctrl+j", "alt+enter"]),
    (EditAction::Submit, &["enter"]),
    (EditAction::Yank, &["ctrl+y"]),
    (EditAction::YankPop, &["alt+y"]),
    (EditAction::Undo, &["ctrl+-"]),
    (EditAction::Redo, &["ctrl+shift+z"]),
];

impl Default for Bindings<EditAction> {
    fn default() -> Self {
        Self::from_table(KEYS)
    }
}

/// What an event did.
#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    /// Nothing: it is for somebody else.
    Ignored,
    /// It was for the text but changed nothing.
    Nothing,
    Changed,
    Submit,
    /// The cursor cannot go further up, or down.
    AtTop,
    AtBottom,
}

/// A document and the keys that change it.
#[derive(Default)]
pub(crate) struct Editing {
    pub document: Document,
    pub keys: Bindings<EditAction>,
    /// Waiting for the character to jump to, forward or not.
    jump: Option<bool>,
}

impl Editing {
    pub fn handle(&mut self, event: &Event, columns: usize, page: usize) -> Outcome {
        match event {
            Event::Paste(text) => {
                self.document.paste(text);
                Outcome::Changed
            }
            Event::Key(key) if key.kind != KeyKind::Release => self.handle_key(key, columns, page),
            _ => Outcome::Ignored,
        }
    }

    fn handle_key(&mut self, key: &Key, columns: usize, page: usize) -> Outcome {
        let action = self.keys.get(key);
        if let Some(forward) = self.jump.take() {
            if matches!(action, Some(EditAction::JumpForward | EditAction::JumpBackward)) {
                return Outcome::Nothing;
            }
            if let Some(char) = key.text {
                return changed(self.document.jump(char, forward));
            }
        }
        let Some(action) = action else {
            let Some(text) = key.text else { return Outcome::Ignored };
            self.document.type_text(text.encode_utf8(&mut [0; 4]));
            return Outcome::Changed;
        };
        let document = &mut self.document;
        let page = page as isize;
        changed(match action {
            EditAction::Up => return if document.move_rows(-1, columns) { Outcome::Changed } else { Outcome::AtTop },
            EditAction::Down => {
                return if document.move_rows(1, columns) { Outcome::Changed } else { Outcome::AtBottom };
            }
            EditAction::Left => document.move_left(),
            EditAction::Right => document.move_right(),
            EditAction::WordLeft => document.move_word_left(),
            EditAction::WordRight => document.move_word_right(),
            EditAction::LineStart => document.move_line_start(),
            EditAction::LineEnd => document.move_line_end(),
            EditAction::PageUp => document.move_rows(-page, columns),
            EditAction::PageDown => document.move_rows(page, columns),
            EditAction::JumpForward | EditAction::JumpBackward => {
                self.jump = Some(action == EditAction::JumpForward);
                false
            }
            EditAction::DeleteLeft => document.delete_left(),
            EditAction::DeleteRight => document.delete_right(),
            EditAction::DeleteWordLeft => document.delete_word_left(),
            EditAction::DeleteWordRight => document.delete_word_right(),
            EditAction::DeleteLine => document.delete_line(),
            EditAction::DeleteToLineStart => document.delete_to_line_start(),
            EditAction::DeleteToLineEnd => document.delete_to_line_end(),
            EditAction::NewLine => {
                document.new_line();
                true
            }
            EditAction::Submit => return Outcome::Submit,
            EditAction::Yank => document.yank(),
            EditAction::YankPop => document.yank_pop(),
            EditAction::Undo => document.undo(),
            EditAction::Redo => document.redo(),
        })
    }
}

fn changed(changed: bool) -> Outcome {
    if changed { Outcome::Changed } else { Outcome::Nothing }
}
