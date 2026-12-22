use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use crate::color::Color;
use crate::style::{CursorShape, Direction, Style};
use crate::text::TextStyle;

/// What the cascade looks at in a widget.
pub(crate) struct Subject<'a> {
    pub kind: &'a str,
    pub classes: &'a [Cow<'static, str>],
    pub states: &'a [Cow<'static, str>],
}

type Rules = HashMap<String, Style>;

/// Styles by selector.
///
/// Selectors are `*`, a widget's kind (`text`), a class (`.warning`), a state (`:focus`) or a kind or class with a
/// state (`editor:focus`, `.warning:focus`). `kind::part` and `.class::part`, with or without a state, style a part a
/// widget draws itself, such as `select-list::selected`.
///
/// Later rules win in the order of that list, whatever order they were added in; then come the rules for wide
/// terminals, narrowest first, and last the widget's own style.
#[derive(Clone, Debug, Default)]
pub struct StyleSheet {
    rules: Rules,
    wide: BTreeMap<usize, Rules>,
}

impl StyleSheet {
    /// A sheet without any rules.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn rule(mut self, selector: &str, style: Style) -> Self {
        self.set(selector, style);
        self
    }

    /// A rule for terminals of at least `min_columns`.
    pub fn wide_rule(mut self, min_columns: usize, selector: &str, style: Style) -> Self {
        self.wide.entry(min_columns).or_default().insert(selector.into(), style);
        self
    }

    pub fn set(&mut self, selector: &str, style: Style) {
        self.rules.insert(selector.into(), style);
    }

    /// Adds the rules of `other`, replacing rules with the same selector.
    pub fn merge(&mut self, other: Self) {
        self.rules.extend(other.rules);
        for (columns, rules) in other.wide {
            self.wide.entry(columns).or_default().extend(rules);
        }
    }

    pub(crate) fn resolve(&self, subject: &Subject, columns: usize, own: Option<&Style>) -> Style {
        let mut style = Style::default();
        Self::cascade(&self.rules, subject, &mut style);
        for (_, rules) in self.wide.range(..=columns) {
            Self::cascade(rules, subject, &mut style);
        }
        if let Some(own) = own {
            style.merge(own);
        }
        style
    }

    fn cascade(rules: &Rules, subject: &Subject, style: &mut Style) {
        let mut key = String::with_capacity(48);
        let mut apply = |parts: &[&str]| {
            key.clear();
            key.extend(parts.iter().copied());
            if let Some(rule) = rules.get(&key) {
                style.merge(rule);
            }
        };
        apply(&["*"]);
        apply(&[subject.kind]);
        for class in subject.classes {
            apply(&[".", class]);
        }
        for state in subject.states {
            apply(&[":", state]);
            apply(&[subject.kind, ":", state]);
            for class in subject.classes {
                apply(&[".", class, ":", state]);
            }
        }
    }

    /// The style of a part of a widget.
    pub(crate) fn part(&self, subject: &Subject, part: &str) -> Style {
        let mut style = Style::default();
        let mut key = String::with_capacity(48);
        let states = std::iter::once(None).chain(subject.states.iter().map(Some));
        for state in states {
            let (colon, state) = state.map_or(("", ""), |state| (":", state.as_ref()));
            let subjects = std::iter::once(("", subject.kind)).chain(subject.classes.iter().map(|c| (".", c.as_ref())));
            for (dot, name) in subjects {
                key.clear();
                key.extend([dot, name, "::", part, colon, state]);
                if let Some(rule) = self.rules.get(&key) {
                    style.merge(rule);
                }
            }
        }
        style
    }

    /// The looks widgets have when nothing else is said.
    pub fn defaults() -> Self {
        let fg = |color| Style::new().fg(color);
        Self::new()
            .rule(".row", Style::new().direction(Direction::Horizontal))
            .rule(".columns", Style::new().direction(Direction::Horizontal).gap(2))
            .rule("loader::spinner", fg(Color::CYAN))
            .rule("loader::message", fg(Color::GRAY))
            .rule("progress::bar", fg(Color::CYAN))
            .rule("progress::rest", fg(Color::GRAY))
            .rule("input::cursor", Style::new().cursor(CursorShape::Block))
            .rule("input::placeholder", fg(Color::GRAY))
            .rule("editor::cursor", Style::new().cursor(CursorShape::Block))
            .rule("editor::frame", fg(Color::GRAY))
            .rule("editor::placeholder", fg(Color::GRAY))
            .rule("editor::paste", fg(Color::CYAN))
            .rule("select::selected", Style::new().bold())
            .rule("select::checked", fg(Color::GREEN))
            .rule("select::description", fg(Color::GRAY))
            .rule("select::scroll", fg(Color::GRAY))
            .rule("select::empty", fg(Color::YELLOW))
            .rule("select::match", fg(Color::CYAN))
            .rule("markdown::heading", fg(Color::CYAN).bold())
            .rule("markdown::link", fg(Color::BLUE).underline())
            .rule("markdown::url", fg(Color::GRAY))
            .rule("markdown::code", fg(Color::YELLOW))
            .rule("markdown::code-border", fg(Color::GRAY))
            .rule("markdown::quote", Style::new().italic())
            .rule("markdown::quote-border", fg(Color::GRAY))
            .rule("markdown::rule", fg(Color::GRAY))
            .rule("markdown::bullet", fg(Color::CYAN))
            .rule("markdown::table-border", fg(Color::GRAY))
            .rule("markdown::table-head", Style::new().bold())
            .rule("markdown::strong", Style::new().bold())
            .rule("markdown::emphasis", Style::new().italic())
            .rule("markdown::strike", Style::new().strike())
            .rule("markdown::keyword", fg(Color::MAGENTA))
            .rule("markdown::string", fg(Color::GREEN))
            .rule("markdown::number", fg(Color::YELLOW))
            .rule("markdown::comment", fg(Color::GRAY).italic())
            .rule("markdown::function", fg(Color::BLUE))
            .rule("markdown::type", fg(Color::CYAN))
            .rule("markdown::inserted", fg(Color::GREEN))
            .rule("markdown::deleted", fg(Color::RED))
            .rule("scroll::more", fg(Color::GRAY))
    }
}

/// The text style of a rule, for parts that have no box of their own.
impl From<Style> for TextStyle {
    fn from(style: Style) -> Self {
        style.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Attr;

    fn resolve(sheet: &StyleSheet, classes: &[&'static str], states: &[&'static str], columns: usize) -> Style {
        let classes: Vec<_> = classes.iter().map(|class| Cow::Borrowed(*class)).collect();
        let states: Vec<_> = states.iter().map(|state| Cow::Borrowed(*state)).collect();
        sheet.resolve(&Subject { kind: "text", classes: &classes, states: &states }, columns, None)
    }

    #[test]
    fn specific_rules_win_whatever_the_order() {
        let sheet = StyleSheet::new()
            .rule(".warn:focus", Style::new().fg(Color::WHITE))
            .rule("text:focus", Style::new().fg(Color::CYAN).gap(5))
            .rule(":focus", Style::new().fg(Color::MAGENTA).gap(4))
            .rule(".warn", Style::new().fg(Color::YELLOW).gap(3))
            .rule("text", Style::new().fg(Color::GREEN).gap(2))
            .rule("*", Style::new().fg(Color::RED).gap(1).bold());
        let look = |classes: &[&'static str], states: &[&'static str]| {
            let style = resolve(&sheet, classes, states, 80);
            assert!(style.text.is(Attr::Bold));
            (style.text.fg.unwrap(), style.gap.unwrap())
        };
        assert_eq!(look(&[], &[]), (Color::GREEN, 2));
        assert_eq!(look(&["warn"], &[]), (Color::YELLOW, 3));
        assert_eq!(look(&[], &["focus"]), (Color::CYAN, 5));
        assert_eq!(look(&["warn"], &["focus"]), (Color::WHITE, 5));
    }

    #[test]
    fn later_classes_win_and_can_turn_things_off() {
        let sheet =
            StyleSheet::new().rule(".a", Style::new().bold().gap(1)).rule(".b", Style::new().attr(Attr::Bold, false));
        assert!(!resolve(&sheet, &["a", "b"], &[], 80).text.is(Attr::Bold));
        assert!(resolve(&sheet, &["b", "a"], &[], 80).text.is(Attr::Bold));
    }

    #[test]
    fn wide_rules_apply_from_their_width_on() {
        let sheet = StyleSheet::new()
            .rule(".a", Style::new().gap(1))
            .wide_rule(120, ".a", Style::new().gap(3))
            .wide_rule(80, ".a", Style::new().gap(2));
        for (columns, gap) in [(79, 1), (80, 2), (119, 2), (120, 3)] {
            assert_eq!(resolve(&sheet, &["a"], &[], columns).gap, Some(gap));
        }
    }

    #[test]
    fn parts_have_their_own_rules() {
        let sheet = StyleSheet::new()
            .rule("text", Style::new().gap(9))
            .rule("text::head", Style::new().fg(Color::RED))
            .rule(".x::head", Style::new().bold())
            .rule("text::head:focus", Style::new().fg(Color::BLUE));
        let classes = [Cow::Borrowed("x")];
        let focus = [Cow::Borrowed("focus")];
        let calm = sheet.part(&Subject { kind: "text", classes: &classes, states: &[] }, "head");
        assert_eq!((calm.text.fg, calm.gap), (Some(Color::RED), None));
        assert!(calm.text.is(Attr::Bold));
        let focused = sheet.part(&Subject { kind: "text", classes: &classes, states: &focus }, "head");
        assert_eq!(focused.text.fg, Some(Color::BLUE));
    }
}
