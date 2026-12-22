use unicode_segmentation::UnicodeSegmentation;

use crate::input::{Event, KeyKind, MouseButton, MouseKind};
use crate::text::{Line, Span, TextStyle, width};
use crate::widget::{EventCx, RenderCx, Widget};
use crate::widgets::Bindings;

/// Labels wider than this no longer push the descriptions to the right.
const LABEL_COLUMNS: usize = 32;
/// Descriptions are only shown when at least this many columns are left for them.
const DESCRIPTION_COLUMNS: usize = 12;

/// A choice in a [`Select`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    label: String,
    description: String,
    /// Other words to find it by.
    keywords: String,
    checked: bool,
}

impl Choice {
    pub fn new(label: impl Into<String>) -> Self {
        Self { label: one_line(&label.into()), ..Self::default() }
    }

    pub fn description(mut self, text: impl Into<String>) -> Self {
        self.description = one_line(&text.into());
        self
    }

    pub fn keywords(mut self, text: impl Into<String>) -> Self {
        self.keywords = text.into();
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn is_checked(&self) -> bool {
        self.checked
    }
}

fn one_line(text: &str) -> String {
    text.split(['\r', '\n']).map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectAction {
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
    Check,
    Choose,
}

const KEYS: &[(SelectAction, &[&str])] = &[
    (SelectAction::Up, &["up", "ctrl+p"]),
    (SelectAction::Down, &["down", "ctrl+n"]),
    (SelectAction::PageUp, &["pageup"]),
    (SelectAction::PageDown, &["pagedown"]),
    (SelectAction::First, &["home"]),
    (SelectAction::Last, &["end"]),
    (SelectAction::Check, &["space"]),
    (SelectAction::Choose, &["enter"]),
];

impl Default for Bindings<SelectAction> {
    fn default() -> Self {
        Self::from_table(KEYS)
    }
}

/// A choice that matches the filter, and which of its label's characters did.
struct Found {
    index: usize,
    matched: Vec<usize>,
}

/// A list to choose from: one choice, or any number of them when it is [`multiple`](Self::multiple).
pub struct Select<M> {
    choices: Vec<Choice>,
    found: Vec<Found>,
    filter: String,
    selected: usize,
    rows: usize,
    first: usize,
    multiple: bool,
    empty: String,
    keys: Bindings<SelectAction>,
    on_choose: Option<Box<dyn Fn(usize) -> M>>,
    on_move: Option<Box<dyn Fn(usize) -> M>>,
}

impl<M> Select<M> {
    pub fn new(choices: impl IntoIterator<Item = Choice>) -> Self {
        let mut select = Self {
            choices: choices.into_iter().collect(),
            found: Vec::new(),
            filter: String::new(),
            selected: 0,
            rows: 8,
            first: 0,
            multiple: false,
            empty: "Nothing found".into(),
            keys: Bindings::default(),
            on_choose: None,
            on_move: None,
        };
        select.find();
        select
    }

    /// The most choices to show at once.
    pub fn rows(mut self, rows: usize) -> Self {
        self.rows = rows.max(1);
        self
    }

    /// Lets the space bar check choices. [`checked`](Self::checked) tells which are.
    pub fn multiple(mut self) -> Self {
        self.multiple = true;
        self
    }

    /// Shown when no choice matches the filter.
    pub fn empty(mut self, text: impl Into<String>) -> Self {
        self.empty = text.into();
        self
    }

    /// The message for when a choice is made, given its index.
    pub fn on_choose(mut self, message: impl Fn(usize) -> M + 'static) -> Self {
        self.on_choose = Some(Box::new(message));
        self
    }

    /// The message for when another choice is selected, given its index.
    pub fn on_move(mut self, message: impl Fn(usize) -> M + 'static) -> Self {
        self.on_move = Some(Box::new(message));
        self
    }

    pub fn keys(&mut self) -> &mut Bindings<SelectAction> {
        &mut self.keys
    }

    pub fn set_choices(&mut self, choices: impl IntoIterator<Item = Choice>) {
        self.choices = choices.into_iter().collect();
        self.find();
    }

    /// Shows only the choices with these characters in this order, the best matches first.
    pub fn set_filter(&mut self, filter: &str) {
        if filter != self.filter {
            self.filter = filter.to_owned();
            self.find();
        }
    }

    fn find(&mut self) {
        let mut found: Vec<(u32, Found)> = Vec::new();
        for (index, choice) in self.choices.iter().enumerate() {
            if let Some((cost, matched)) = fuzzy(&choice.label, &self.filter) {
                found.push((cost, Found { index, matched }));
            } else if let Some((cost, _)) = fuzzy(&choice.keywords, &self.filter) {
                found.push((cost + 1000, Found { index, matched: Vec::new() }));
            }
        }
        found.sort_by_key(|(cost, _)| *cost);
        self.found = found.into_iter().map(|(_, found)| found).collect();
        self.selected = 0;
        self.first = 0;
    }

    /// The index of the selected choice, if any matches the filter.
    pub fn selected(&self) -> Option<usize> {
        self.found.get(self.selected).map(|found| found.index)
    }

    /// Selects a choice by its index.
    pub fn select(&mut self, index: usize) {
        if let Some(place) = self.found.iter().position(|found| found.index == index) {
            self.selected = place;
        }
    }

    pub fn checked(&self) -> impl Iterator<Item = usize> {
        self.choices.iter().enumerate().filter(|(_, choice)| choice.checked).map(|(index, _)| index)
    }

    fn go(&mut self, action: SelectAction) {
        let last = self.found.len() - 1;
        self.selected = match action {
            SelectAction::Up => self.selected.checked_sub(1).unwrap_or(last),
            SelectAction::Down if self.selected == last => 0,
            SelectAction::Down => self.selected + 1,
            SelectAction::PageUp => self.selected.saturating_sub(self.rows),
            SelectAction::PageDown => (self.selected + self.rows).min(last),
            SelectAction::First => 0,
            SelectAction::Last => last,
            SelectAction::Check | SelectAction::Choose => self.selected,
        };
    }

    fn draw(&self, found: &Found, selected: bool, label_columns: usize, columns: usize, cx: &RenderCx) -> Line {
        let choice = &self.choices[found.index];
        let mut line = Line::plain(if selected { "→ " } else { "  " });
        if self.multiple {
            let (mark, style) =
                if choice.checked { ("● ", cx.part("checked")) } else { ("○ ", TextStyle::default()) };
            line.push(Span::new(mark, style));
        }
        let indent = line.width();
        for (index, grapheme) in choice.label.graphemes(true).enumerate() {
            let style = if found.matched.contains(&index) { cx.part("match") } else { TextStyle::default() };
            line.push(Span::new(grapheme, style));
        }
        let start = indent + label_columns + 2;
        if !choice.description.is_empty() && start + DESCRIPTION_COLUMNS <= columns {
            line = line.truncate(indent + label_columns, "…");
            line.pad(start, &TextStyle::default());
            line.push(Span::new(&choice.description, cx.part("description")));
        }
        let line = line.truncate(columns, "…");
        if selected { line.inside(&cx.part("selected")) } else { line }
    }
}

/// Finds the characters of `filter` in `text`, in order and whatever their case. The cost is lower for matches at
/// the start, at the start of words, and for characters next to each other.
fn fuzzy(text: &str, filter: &str) -> Option<(u32, Vec<usize>)> {
    let lower = |text: &str| text.graphemes(true).map(str::to_lowercase).collect::<Vec<_>>();
    let (text, filter) = (lower(text), lower(filter));
    let filter: Vec<_> = filter.into_iter().filter(|part| !part.trim().is_empty()).collect();
    let starts_word = |at: usize| at == 0 || !text[at - 1].chars().all(char::is_alphanumeric);
    let attempt = |start: usize| {
        let mut matched: Vec<usize> = Vec::new();
        let mut cost = 0;
        for wanted in &filter {
            let from = matched.last().map_or(start, |last| last + 1);
            let next = (from..text.len()).find(|at| text[*at] == *wanted)?;
            // The start of a later word is a better match than the middle of this one.
            let word = (next..text.len()).find(|at| text[*at] == *wanted && starts_word(*at));
            let place = if next == from && !matched.is_empty() { next } else { word.unwrap_or(next) };
            cost += match matched.last() {
                Some(last) if place == last + 1 => 0,
                _ if starts_word(place) => 2 + u32::from(place > 0),
                _ => 10 + place.min(20) as u32,
            };
            matched.push(place);
        }
        Some((cost, matched))
    };
    let first = filter.first().map_or(String::new(), Clone::clone);
    let starts = (0..text.len()).filter(|at| text[*at] == first).take(16);
    if filter.is_empty() { Some((0, Vec::new())) } else { starts.filter_map(attempt).min_by_key(|(cost, _)| *cost) }
}

impl<M: 'static> Widget<M> for Select<M> {
    fn kind(&self) -> &'static str {
        "select"
    }

    fn render(&mut self, cx: &mut RenderCx) -> Vec<Line> {
        let columns = cx.columns();
        if self.found.is_empty() {
            return vec![Line::styled(format!("  {}", self.empty), cx.part("empty")).truncate(columns, "…")];
        }
        // The selected choice stays in the middle, as far as the ends of the list allow.
        self.first = self.selected.saturating_sub(self.rows / 2).min(self.found.len().saturating_sub(self.rows));
        let shown = &self.found[self.first..self.found.len().min(self.first + self.rows)];
        let widest = shown.iter().map(|found| width(&self.choices[found.index].label)).max().unwrap_or(0);
        let label_columns = widest.min(LABEL_COLUMNS);
        let mut lines: Vec<Line> = shown
            .iter()
            .enumerate()
            .map(|(row, found)| self.draw(found, self.first + row == self.selected, label_columns, columns, cx))
            .collect();
        if self.found.len() > self.rows {
            let place = format!("  ({}/{})", self.selected + 1, self.found.len());
            lines.push(Line::styled(place, cx.part("scroll")).truncate(columns, ""));
        }
        lines
    }

    fn handle(&mut self, event: &Event, cx: &mut EventCx<M>) -> bool {
        if self.found.is_empty() {
            return false;
        }
        let before = self.selected;
        let action = match event {
            Event::Key(key) if key.kind != KeyKind::Release => match self.keys.get(key) {
                Some(SelectAction::Check) if !self.multiple => return false,
                Some(action) => action,
                None => return false,
            },
            Event::Mouse(mouse) => match mouse.kind {
                MouseKind::WheelUp if self.selected > 0 => SelectAction::Up,
                MouseKind::WheelDown if self.selected + 1 < self.found.len() => SelectAction::Down,
                MouseKind::Press(MouseButton::Left) if mouse.row < self.rows.min(self.found.len()) => {
                    self.selected = self.first + mouse.row;
                    if self.multiple { SelectAction::Check } else { SelectAction::Choose }
                }
                _ => return false,
            },
            _ => return false,
        };
        self.go(action);
        let index = self.found[self.selected].index;
        if action == SelectAction::Check {
            self.choices[index].checked ^= true;
        }
        if let (true, Some(message)) = (self.selected != before, &self.on_move) {
            cx.emit(message(index));
        }
        if let (SelectAction::Choose, Some(message)) = (action, &self.on_choose) {
            cx.emit(message(index));
        }
        true
    }

    fn focusable(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_characters_in_order() {
        let matched = |text, filter| fuzzy(text, filter).map(|(_, matched)| matched);
        assert_eq!(matched("settings", "set"), Some(vec![0, 1, 2]));
        assert_eq!(matched("settings", "sts"), Some(vec![0, 2, 7]));
        assert_eq!(matched("settings", "x"), None);
        assert_eq!(matched("src/main_loop.rs", "ml"), Some(vec![4, 9]));
        assert_eq!(matched("reset the set", "set"), Some(vec![10, 11, 12]));
        assert_eq!(matched("Ünder", "üN"), Some(vec![0, 1]));
        assert_eq!(matched("anything", ""), Some(vec![]));
        assert_eq!(matched("", "a"), None);
    }

    #[test]
    fn better_matches_cost_less() {
        let cost = |text| fuzzy(text, "set").unwrap().0;
        assert!(cost("settings") < cost("reset"));
        assert!(cost("reset") < cost("s-x-e-xt"));
        assert!(cost("the set") < cost("reset"));
    }
}
