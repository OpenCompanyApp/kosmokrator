use std::borrow::Cow;
use std::sync::Arc;
use std::time::Instant;

use crate::input::{Event, KeyKind, Mouse, MouseKind};
use crate::lines::Lines;
use crate::sheet::StyleSheet;
use crate::style::{Align, Style};
use crate::text::{Line, TextStyle};
use crate::tree::{Body, Handle, NodeId, Rect, Rendered, Scroll, Tree};
use crate::widget::{Cursor, EventCx, Widget};

const WHEEL_LINES: isize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub columns: usize,
    pub rows: usize,
}

/// What the screen should show.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub lines: Lines,
    pub cursor: Option<Cursor>,
}

/// Where an overlay floats.
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    pub horizontal: Align,
    pub vertical: Align,
    /// The widest it gets. It is never wider than its content needs.
    pub max_columns: usize,
    /// Free cells kept between the overlay and the edges.
    pub margin: usize,
    /// Keeps the keyboard inside the overlay while it is there.
    pub modal: bool,
}

impl Placement {
    /// A dialog in the middle of the screen.
    pub const DIALOG: Self =
        Self { horizontal: Align::Center, vertical: Align::Center, max_columns: 80, margin: 1, modal: true };
    /// A notice in the top right corner.
    pub const TOAST: Self =
        Self { horizontal: Align::End, vertical: Align::Start, max_columns: 60, margin: 1, modal: false };
}

struct Overlay {
    node: NodeId,
    placement: Placement,
    previous_focus: Option<NodeId>,
    rect: Rect,
}

/// The state of a scrolling container, as last drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollPosition {
    /// At the end, staying there when more is added.
    End,
    /// Somewhere earlier.
    Earlier,
}

/// A tree of widgets and everything needed to show it. `M` is the type of the messages widgets send.
pub struct Ui<M: 'static> {
    tree: Tree<M>,
    root: NodeId,
    overlays: Vec<Overlay>,
    focus: Option<NodeId>,
    messages: Vec<M>,
    /// Lines of the frame above the visible part.
    hidden_rows: usize,
}

impl<M: 'static> Ui<M> {
    /// `sheet` is added to the [default styles](StyleSheet::defaults).
    pub fn new(sheet: StyleSheet) -> Self {
        let mut styles = StyleSheet::defaults();
        styles.merge(sheet);
        let mut tree = Tree::new(styles, Instant::now());
        let root = tree.insert(None, "container", container());
        Self { tree, root, overlays: Vec::new(), focus: None, messages: Vec::new(), hidden_rows: 0 }
    }

    pub fn root(&self) -> NodeId {
        self.root
    }

    /// Adds rules, replacing those with the same selector.
    pub fn add_styles(&mut self, sheet: StyleSheet) {
        self.tree.sheet.merge(sheet);
        self.tree.restyle_all();
    }

    /// Whether things may move on their own.
    pub fn set_motion(&mut self, motion: bool) {
        if self.tree.motion != motion {
            self.tree.motion = motion;
            self.tree.restyle_all();
        }
    }

    // Building the tree

    /// Puts `widget` at the end of a container.
    pub fn add<W: Widget<M>>(&mut self, parent: impl Into<NodeId>, widget: W) -> Handle<W> {
        self.insert(parent, usize::MAX, widget)
    }

    /// Puts `widget` before the child that is at `position` now.
    pub fn insert<W: Widget<M>>(&mut self, parent: impl Into<NodeId>, position: usize, widget: W) -> Handle<W> {
        let kind = widget.kind();
        Handle::new(self.tree.insert(Some((parent.into(), position)), kind, Body::Widget(Some(Box::new(widget)))))
    }

    /// Adds a box for other widgets, below each other unless its style says otherwise.
    pub fn add_container(&mut self, parent: impl Into<NodeId>) -> NodeId {
        self.insert_container(parent, usize::MAX)
    }

    pub fn insert_container(&mut self, parent: impl Into<NodeId>, position: usize) -> NodeId {
        self.tree.insert(Some((parent.into(), position)), "container", container())
    }

    /// Adds a container that shows as much as fits and scrolls through the rest. It stays at the end until someone
    /// scrolls up. It takes the rows its siblings leave.
    pub fn add_scroll(&mut self, parent: impl Into<NodeId>) -> NodeId {
        let id = self.tree.insert(Some((parent.into(), usize::MAX)), "scroll", Body::Scroll(Scroll::default()));
        self.set_fill(id, true);
        id
    }

    pub fn remove(&mut self, id: impl Into<NodeId>) {
        let id = id.into();
        self.overlays.retain(|overlay| overlay.node != id);
        self.tree.remove(id);
        if self.focus.is_some_and(|focus| self.tree.get(focus).is_none()) {
            self.focus = None;
        }
    }

    /// Removes everything in a container.
    pub fn clear(&mut self, id: impl Into<NodeId>) {
        for child in self.children(id) {
            self.remove(child);
        }
    }

    pub fn children(&self, id: impl Into<NodeId>) -> Vec<NodeId> {
        self.tree.get(id.into()).map(|node| node.children.clone()).unwrap_or_default()
    }

    pub fn parent(&self, id: impl Into<NodeId>) -> Option<NodeId> {
        self.tree.get(id.into())?.parent
    }

    pub fn contains(&self, id: impl Into<NodeId>) -> bool {
        self.tree.get(id.into()).is_some()
    }

    // Widgets

    pub fn get<W: Widget<M>>(&self, handle: Handle<W>) -> Option<&W> {
        self.tree.widget(handle.id())
    }

    /// Changes a widget and has it drawn again.
    pub fn edit<W: Widget<M>, R>(&mut self, handle: Handle<W>, edit: impl FnOnce(&mut W) -> R) -> Option<R> {
        let result = self.tree.widget_mut(handle.id()).map(edit)?;
        self.tree.touch(handle.id());
        Some(result)
    }

    pub fn redraw(&mut self, id: impl Into<NodeId>) {
        self.tree.touch(id.into());
    }

    // Looks

    pub fn set_classes(&mut self, id: impl Into<NodeId>, classes: &[&'static str]) {
        let id = id.into();
        if let Some(node) = self.tree.get_mut(id) {
            node.classes = classes.iter().map(|class| Cow::Borrowed(*class)).collect();
        }
        self.tree.restyle(id);
    }

    pub fn set_class(&mut self, id: impl Into<NodeId>, class: &'static str, on: bool) {
        let id = id.into();
        let Some(node) = self.tree.get_mut(id) else { return };
        if node.classes.iter().any(|known| known == class) == on {
            return;
        }
        if on {
            node.classes.push(class.into());
        } else {
            node.classes.retain(|known| known != class);
        }
        self.tree.restyle(id);
    }

    /// Turns a state on or off that stylesheets see as `:state`.
    pub fn set_state(&mut self, id: impl Into<NodeId>, state: &'static str, on: bool) {
        self.tree.set_state(id.into(), state, on);
    }

    /// The widget's own style, which wins over every rule.
    pub fn set_style(&mut self, id: impl Into<NodeId>, style: Style) {
        let id = id.into();
        if let Some(node) = self.tree.get_mut(id) {
            node.style = Some(style);
        }
        self.tree.restyle(id);
    }

    pub fn set_hidden(&mut self, id: impl Into<NodeId>, hidden: bool) {
        let id = id.into();
        let Some(node) = self.tree.get_mut(id) else { return };
        let style = node.style.get_or_insert_default();
        if style.hidden != Some(hidden) {
            style.hidden = Some(hidden);
            self.tree.restyle(id);
        }
    }

    /// Has the widget take the rows its siblings leave.
    pub fn set_fill(&mut self, id: impl Into<NodeId>, fill: bool) {
        let id = id.into();
        if let Some(node) = self.tree.get_mut(id) {
            node.fill = fill;
        }
        self.tree.touch(id);
    }

    /// Lets a container drop its oldest children from the screen once it has more than about `lines`. What was
    /// written already stays in the terminal's scrollback; this limits what a change of width writes again.
    pub fn set_limit(&mut self, id: impl Into<NodeId>, lines: usize) {
        let id = id.into();
        if let Some(node) = self.tree.get_mut(id)
            && let Body::Container { limit, columns, .. } = &mut node.body
        {
            (*limit, *columns) = (Some(lines), 0);
        }
        self.tree.touch(id);
    }

    // Overlays

    /// Shows an empty container on top of everything and returns it.
    pub fn open_overlay(&mut self, placement: Placement) -> NodeId {
        let node = self.tree.insert(None, "overlay", container());
        self.overlays.push(Overlay { node, placement, previous_focus: self.focus, rect: Rect::default() });
        node
    }

    /// Closes an overlay. A dialog gives the keyboard back to the widget that had it.
    pub fn close_overlay(&mut self, node: NodeId) {
        let Some(position) = self.overlays.iter().position(|overlay| overlay.node == node) else { return };
        let overlay = self.overlays.remove(position);
        let had_focus = self.focus.is_some_and(|focus| self.top_of(focus) == node);
        self.remove(node);
        if had_focus {
            self.set_focus(overlay.previous_focus);
        }
    }

    pub fn has_dialog(&self) -> bool {
        self.overlays.iter().any(|overlay| overlay.placement.modal)
    }

    fn top_of(&self, mut id: NodeId) -> NodeId {
        while let Some(parent) = self.parent(id) {
            id = parent;
        }
        id
    }

    // The keyboard

    pub fn focused(&self) -> Option<NodeId> {
        self.focus
    }

    pub fn focus(&mut self, id: impl Into<NodeId>) {
        self.set_focus(Some(id.into()));
    }

    fn set_focus(&mut self, id: Option<NodeId>) {
        let id = id.filter(|id| self.tree.get(*id).is_some());
        if self.focus == id {
            return;
        }
        for (node, on) in [(self.focus, false), (id, true)] {
            if let Some(node) = node {
                self.tree.set_state(node, "focus", on);
            }
        }
        self.focus = id;
    }

    /// Gives the keyboard to the next widget that wants it, or the previous one.
    pub fn move_focus(&mut self, forward: bool) {
        let dialog = self.overlays.iter().rev().find(|overlay| overlay.placement.modal);
        let mut found = Vec::new();
        self.collect_focusable(dialog.map_or(self.root, |overlay| overlay.node), &mut found);
        if found.is_empty() {
            return;
        }
        let current = found.iter().position(|id| Some(*id) == self.focus);
        let next = match (current, forward) {
            (None, true) => 0,
            (None, false) => found.len() - 1,
            (Some(index), true) => (index + 1) % found.len(),
            (Some(index), false) => (index + found.len() - 1) % found.len(),
        };
        self.set_focus(Some(found[next]));
    }

    fn collect_focusable(&mut self, id: NodeId, found: &mut Vec<NodeId>) {
        if self.tree.is_hidden(id) {
            return;
        }
        let Some(node) = self.tree.get(id) else { return };
        if matches!(&node.body, Body::Widget(Some(widget)) if widget.focusable()) {
            found.push(id);
        }
        for child in node.children.clone() {
            self.collect_focusable(child, found);
        }
    }

    // Events

    /// Offers an event to the widget it is for, then to those around it. True when one of them used it.
    pub fn handle(&mut self, event: &Event, now: Instant) -> bool {
        self.tree.now = now;
        match event {
            Event::Key(key) if key.kind == KeyKind::Release => false,
            Event::Key(_) | Event::Paste(_) => {
                let mut next = self.focus;
                while let Some(id) = next {
                    if self.dispatch(id, event) {
                        return true;
                    }
                    next = self.parent(id);
                }
                false
            }
            Event::Mouse(mouse) => self.handle_mouse(mouse),
            Event::Active(_) | Event::Reply(_) => false,
        }
    }

    /// Offers an event to one widget, whoever has the keyboard. A list that is filtered by an input gets its keys so.
    pub fn offer(&mut self, id: impl Into<NodeId>, event: &Event) -> bool {
        self.dispatch(id.into(), event)
    }

    fn dispatch(&mut self, id: NodeId, event: &Event) -> bool {
        let columns = self.tree.rendered(id).map_or(0, |rendered| rendered.inner_columns);
        let now = self.tree.now;
        let Some(node) = self.tree.get_mut(id) else { return false };
        let handled = match &mut node.body {
            Body::Widget(Some(widget)) => {
                let mut cx = EventCx { now, columns, messages: &mut self.messages, changed: false };
                let handled = widget.handle(event, &mut cx);
                if cx.changed && !handled {
                    self.tree.touch(id);
                }
                handled
            }
            Body::Scroll(scroll) => {
                let lines = match event {
                    Event::Mouse(Mouse { kind: MouseKind::WheelUp, .. }) => -WHEEL_LINES,
                    Event::Mouse(Mouse { kind: MouseKind::WheelDown, .. }) => WHEEL_LINES,
                    _ => return false,
                };
                scroll.pending += lines;
                true
            }
            _ => false,
        };
        if handled {
            self.tree.touch(id);
        }
        handled
    }

    fn handle_mouse(&mut self, mouse: &Mouse) -> bool {
        let row = mouse.row + self.hidden_rows;
        let over = self.overlays.iter().rev().find(|overlay| overlay.rect.contains(row, mouse.column));
        let (top, rect) = match over {
            Some(overlay) => (overlay.node, overlay.rect),
            None if self.has_dialog() => return false,
            None => (self.root, Rect { columns: usize::MAX, rows: usize::MAX, ..Rect::default() }),
        };
        // From the outside in: every widget under the pointer and where its corner is.
        let mut path = vec![(top, rect.row, rect.column)];
        while let Some((id, top, left)) = path.last().copied() {
            let Some(rendered) = self.tree.rendered(id) else { break };
            let hit = |(_, rect): &&(NodeId, Rect)| row >= top && rect.contains(row - top, mouse.column - left);
            let Some((child, rect)) = rendered.children.iter().find(hit) else { break };
            path.push((*child, top + rect.row, left + rect.column));
        }
        if matches!(mouse.kind, MouseKind::Press(_)) {
            let mut wanted = path.iter().rev().map(|(id, ..)| *id);
            let focusable = wanted.find(|id| {
                matches!(self.tree.get(*id).map(|node| &node.body), Some(Body::Widget(Some(widget))) if widget.focusable())
            });
            if focusable.is_some() {
                self.set_focus(focusable);
            }
        }
        path.into_iter().rev().any(|(id, top, left)| {
            self.dispatch(id, &Event::Mouse(Mouse { row: row - top, column: mouse.column - left, ..*mouse }))
        })
    }

    /// What widgets told since the last call.
    pub fn take_messages(&mut self) -> Vec<M> {
        std::mem::take(&mut self.messages)
    }

    // Scrolling

    /// Moves a scrolling container, down when `lines` is positive.
    pub fn scroll_by(&mut self, id: NodeId, lines: isize) {
        if let Some(Body::Scroll(scroll)) = self.tree.get_mut(id).map(|node| &mut node.body) {
            scroll.pending += lines;
            self.tree.touch(id);
        }
    }

    /// Moves by almost a whole view, up when `pages` is negative.
    pub fn scroll_pages(&mut self, id: NodeId, pages: isize) {
        let rows = self.tree.rendered(id).map_or(1, |rendered| rendered.lines.len());
        self.scroll_by(id, pages * rows.saturating_sub(2).max(1) as isize);
    }

    pub fn scroll_to_end(&mut self, id: NodeId) {
        if let Some(Body::Scroll(scroll)) = self.tree.get_mut(id).map(|node| &mut node.body) {
            *scroll = Scroll::default();
            self.tree.touch(id);
        }
    }

    pub fn scroll_position(&self, id: NodeId) -> ScrollPosition {
        match self.tree.get(id).map(|node| &node.body) {
            Some(Body::Scroll(Scroll { top: Some(_), .. })) => ScrollPosition::Earlier,
            _ => ScrollPosition::End,
        }
    }

    // Drawing

    /// Lines for a screen of this size. There may be more of them than the screen has rows; the last ones show.
    pub fn frame(&mut self, size: Size, now: Instant) -> Frame {
        let size = Size { columns: size.columns.max(1), rows: size.rows.max(1) };
        self.tree.now = now;
        if self.tree.screen_columns != size.columns {
            self.tree.screen_columns = size.columns;
            self.tree.restyle_all();
        }
        let base = self.tree.render(self.root, size.columns, size.rows, &TextStyle::default());
        let mut frame = Frame { lines: base.lines.clone(), cursor: base.cursor };
        for index in 0..self.overlays.len() {
            let (node, placement) = (self.overlays[index].node, self.overlays[index].placement);
            let room = size.columns.saturating_sub(2 * placement.margin).min(placement.max_columns).max(1);
            let rows = size.rows.saturating_sub(2 * placement.margin).max(1);
            let columns = self.tree.content_width(node, room, rows);
            let part = self.tree.render(node, columns, rows, &TextStyle::default());
            let rect = lay_over(&mut frame, &part, columns, size, &placement);
            self.overlays[index].rect = rect;
        }
        self.hidden_rows = frame.lines.len().saturating_sub(size.rows);
        frame
    }

    /// When the next frame is due if nothing happens before.
    pub fn next_frame(&self) -> Option<Instant> {
        let nodes = self.overlays.iter().map(|overlay| overlay.node).chain([self.root]);
        nodes.filter_map(|node| self.tree.rendered(node)?.wake).min()
    }

    /// Where a widget was drawn, counted from the top of the frame.
    pub fn rect(&self, id: impl Into<NodeId>) -> Option<Rect> {
        let mut id = id.into();
        let mut found: Option<Rect> = None;
        while let Some(parent) = self.parent(id) {
            let (_, rect) = self.tree.rendered(parent)?.children.iter().find(|(child, _)| *child == id)?;
            let base = *rect;
            let inner = found.unwrap_or(Rect { row: 0, column: 0, ..base });
            found = Some(Rect { row: base.row + inner.row, column: base.column + inner.column, ..inner });
            id = parent;
        }
        let top = match self.overlays.iter().find(|overlay| overlay.node == id) {
            Some(overlay) => overlay.rect,
            None => {
                let lines = &self.tree.rendered(id)?.lines;
                Rect { columns: self.tree.screen_columns, rows: lines.len(), ..Rect::default() }
            }
        };
        let inner = found.unwrap_or(Rect { row: 0, column: 0, ..top });
        Some(Rect { row: top.row + inner.row, column: top.column + inner.column, ..inner })
    }
}

fn container<M>() -> Body<M> {
    Body::Container { limit: None, first: 0, columns: 0 }
}

/// Draws `part` over the visible end of the frame.
fn lay_over(frame: &mut Frame, part: &Arc<Rendered>, columns: usize, size: Size, placement: &Placement) -> Rect {
    let margin = placement.margin;
    let rows = part.lines.len().min(size.rows);
    if rows == 0 {
        return Rect::default();
    }
    let across = |align: Align, all: usize, used: usize| {
        let room = all.saturating_sub(used);
        let margin = margin.min(room / 2);
        margin + align.offset(room - 2 * margin)
    };
    let column = across(placement.horizontal, size.columns, columns);
    let mut top = across(placement.vertical, size.rows.min(frame.lines.len().max(rows + 2 * margin)), rows);
    let missing = (top + rows).saturating_sub(frame.lines.len());
    frame.lines.push(std::iter::repeat_n(Line::new(), missing).collect());
    let hidden = frame.lines.len().saturating_sub(size.rows);
    top += hidden;

    // Only the covered lines are new, so that the rest still compares as unchanged.
    let old = std::mem::take(&mut frame.lines);
    let mut lines = old.take(0..top);
    let covered = old.from(top).zip(part.lines.iter()).map(|(under, over)| {
        let mut line = under.slice(0..column);
        line.pad(column, &TextStyle::default());
        line.append(over.clone().truncate(columns, ""));
        line.pad(column + columns, &TextStyle::default());
        line.append(under.slice(column + columns..usize::MAX));
        line
    });
    lines.push(covered.collect());
    lines.extend(&old.take(top + rows..old.len()));
    frame.lines = lines;
    let rect = Rect { row: top, column, columns, rows };
    if let Some(cursor) = part.cursor {
        frame.cursor = Some(Cursor { row: cursor.row + top, column: cursor.column + column, ..cursor });
    } else if frame.cursor.is_some_and(|cursor| placement.modal || rect.contains(cursor.row, cursor.column)) {
        frame.cursor = None;
    }
    rect
}
