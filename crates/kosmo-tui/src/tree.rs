//! The widgets, who contains whom, and how a tree of them becomes lines.

use std::any::Any;
use std::borrow::Cow;
use std::marker::PhantomData;
use std::sync::Arc;
use std::time::Instant;

use crate::lines::Lines;
use crate::sheet::{StyleSheet, Subject};
use crate::style::{Align, Direction, Style};
use crate::text::{Line, TextStyle};
use crate::widget::{Cursor, RenderCx, Widget};

/// A widget in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId {
    index: u32,
    generation: u32,
}

/// A widget in the tree whose type is known.
pub struct Handle<W> {
    id: NodeId,
    widget: PhantomData<fn() -> W>,
}

impl<W> Handle<W> {
    pub(crate) fn new(id: NodeId) -> Self {
        Self { id, widget: PhantomData }
    }

    pub fn id(self) -> NodeId {
        self.id
    }
}

impl<W> Clone for Handle<W> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<W> Copy for Handle<W> {}

impl<W> From<Handle<W>> for NodeId {
    fn from(handle: Handle<W>) -> Self {
        handle.id
    }
}

/// Where a widget is, counted from the top left of the frame or, in a cached rendering, of its parent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub row: usize,
    pub column: usize,
    pub columns: usize,
    pub rows: usize,
}

impl Rect {
    pub fn contains(&self, row: usize, column: usize) -> bool {
        (self.row..self.row + self.rows).contains(&row) && (self.column..self.column + self.columns).contains(&column)
    }
}

pub(crate) enum Body<M: 'static> {
    /// Children below or beside each other.
    Container {
        /// Keeps only about this many lines of a very long container.
        limit: Option<usize>,
        first: usize,
        columns: usize,
    },
    /// Children below each other, of which only a part is visible.
    Scroll(Scroll),
    Widget(Option<Box<dyn Widget<M>>>),
}

/// What part of a scrolling container shows.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Scroll {
    /// The child at the top and how many of its lines are above the edge; none to stay at the end.
    pub top: Option<(NodeId, usize)>,
    /// Lines still to move, down when positive.
    pub pending: isize,
}

pub(crate) struct Node<M: 'static> {
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub body: Body<M>,
    pub kind: &'static str,
    pub classes: Vec<Cow<'static, str>>,
    /// `root` and `focus` are kept here too, before the application's own states.
    pub states: Vec<Cow<'static, str>>,
    pub style: Option<Style>,
    /// Takes the rows its siblings leave.
    pub fill: bool,
    resolved: Option<Arc<Style>>,
    cache: Option<Cache>,
}

struct Cache {
    columns: usize,
    rows: usize,
    outer: TextStyle,
    rendered: Arc<Rendered>,
    /// Something changed since. What is on the screen is still this.
    stale: bool,
}

/// A widget as it was last drawn.
#[derive(Debug, Default)]
pub(crate) struct Rendered {
    pub lines: Lines,
    pub cursor: Option<Cursor>,
    /// The children that show, relative to this widget.
    pub children: Vec<(NodeId, Rect)>,
    /// The columns inside the border and padding.
    pub inner_columns: usize,
    /// Whether another number of available rows could change the result.
    rows_read: bool,
    /// When the result stops being good.
    pub wake: Option<Instant>,
}

struct Slot<M: 'static> {
    generation: u32,
    node: Option<Node<M>>,
}

pub(crate) struct Tree<M: 'static> {
    slots: Vec<Slot<M>>,
    free: Vec<u32>,
    pub sheet: StyleSheet,
    pub screen_columns: usize,
    pub now: Instant,
    pub motion: bool,
}

impl<M: 'static> Tree<M> {
    pub fn new(sheet: StyleSheet, now: Instant) -> Self {
        Self { slots: Vec::new(), free: Vec::new(), sheet, screen_columns: 0, now, motion: true }
    }

    pub fn insert(&mut self, parent: Option<(NodeId, usize)>, kind: &'static str, body: Body<M>) -> NodeId {
        let node = Node {
            parent: parent.map(|(parent, _)| parent),
            children: Vec::new(),
            body,
            kind,
            classes: Vec::new(),
            states: if parent.is_none() { vec!["root".into()] } else { Vec::new() },
            style: None,
            fill: false,
            resolved: None,
            cache: None,
        };
        let index = self.free.pop().unwrap_or_else(|| {
            self.slots.push(Slot { generation: 0, node: None });
            (self.slots.len() - 1) as u32
        });
        let slot = &mut self.slots[index as usize];
        slot.node = Some(node);
        let id = NodeId { index, generation: slot.generation };
        if let Some((parent, position)) = parent {
            if let Some(parent) = self.get_mut(parent) {
                let position = position.min(parent.children.len());
                parent.children.insert(position, id);
            }
            self.touch(parent);
        }
        id
    }

    pub fn get(&self, id: NodeId) -> Option<&Node<M>> {
        let slot = self.slots.get(id.index as usize)?;
        if slot.generation == id.generation { slot.node.as_ref() } else { None }
    }

    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut Node<M>> {
        let slot = self.slots.get_mut(id.index as usize)?;
        if slot.generation == id.generation { slot.node.as_mut() } else { None }
    }

    /// Takes the widget and everything in it out of the tree.
    pub fn remove(&mut self, id: NodeId) {
        let Some(node) = self.get(id) else { return };
        if let Some(parent) = node.parent {
            self.touch(parent);
            if let Some(parent) = self.get_mut(parent) {
                parent.children.retain(|child| *child != id);
            }
        }
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            let slot = &mut self.slots[id.index as usize];
            if let Some(node) = slot.node.take() {
                pending.extend(node.children);
                slot.generation = slot.generation.wrapping_add(1);
                self.free.push(id.index);
            }
        }
    }

    /// Forgets how a widget was drawn, and with it everything it is part of.
    pub fn touch(&mut self, id: NodeId) {
        let mut next = Some(id);
        while let Some(node) = next.and_then(|id| self.get_mut(id)) {
            node.forget();
            next = node.parent;
        }
    }

    /// Like [`touch`](Self::touch), for changes a stylesheet can see.
    pub fn restyle(&mut self, id: NodeId) {
        if let Some(node) = self.get_mut(id) {
            node.resolved = None;
        }
        self.touch(id);
    }

    pub fn restyle_all(&mut self) {
        for node in self.slots.iter_mut().filter_map(|slot| slot.node.as_mut()) {
            node.resolved = None;
            node.forget();
        }
    }

    pub fn set_state(&mut self, id: NodeId, state: impl Into<Cow<'static, str>>, on: bool) {
        let state = state.into();
        let Some(node) = self.get_mut(id) else { return };
        let position = node.states.iter().position(|known| *known == state);
        match (position, on) {
            (None, true) => node.states.push(state),
            (Some(position), false) => {
                node.states.remove(position);
            }
            _ => return,
        }
        self.restyle(id);
    }

    pub fn widget<W: Widget<M>>(&self, id: NodeId) -> Option<&W> {
        match &self.get(id)?.body {
            Body::Widget(Some(widget)) => (widget.as_ref() as &dyn Any).downcast_ref(),
            _ => None,
        }
    }

    pub fn widget_mut<W: Widget<M>>(&mut self, id: NodeId) -> Option<&mut W> {
        match &mut self.get_mut(id)?.body {
            Body::Widget(Some(widget)) => (widget.as_mut() as &mut dyn Any).downcast_mut(),
            _ => None,
        }
    }

    /// How a node was last drawn, which is what people see until the next frame.
    pub fn rendered(&self, id: NodeId) -> Option<&Arc<Rendered>> {
        self.get(id)?.cache.as_ref().map(|cache| &cache.rendered)
    }

    pub fn style(&mut self, id: NodeId) -> Arc<Style> {
        let columns = self.screen_columns;
        let Some(node) = self.slots.get_mut(id.index as usize).and_then(|slot| slot.node.as_mut()) else {
            return Arc::default();
        };
        if let Some(style) = &node.resolved {
            return style.clone();
        }
        let subject = Subject { kind: node.kind, classes: &node.classes, states: &node.states };
        let style = Arc::new(self.sheet.resolve(&subject, columns, node.style.as_ref()));
        node.resolved = Some(style.clone());
        style
    }

    pub fn is_hidden(&mut self, id: NodeId) -> bool {
        self.style(id).hidden == Some(true)
    }

    /// Draws a widget in at most `columns`. `outer` is what its surroundings look like.
    pub fn render(&mut self, id: NodeId, columns: usize, rows: usize, outer: &TextStyle) -> Arc<Rendered> {
        let now = self.now;
        let Some(node) = self.get(id) else { return Arc::default() };
        if let Some(cache) = &node.cache
            && !cache.stale
            && cache.columns == columns
            && (cache.rows == rows || !cache.rendered.rows_read)
            && cache.outer == *outer
            && cache.rendered.wake.is_none_or(|wake| now < wake)
        {
            return cache.rendered.clone();
        }
        let style = self.style(id);
        let rendered = if style.hidden == Some(true) {
            Rendered::default()
        } else {
            self.render_visible(id, &style, columns.min(style.max_columns.unwrap_or(columns)).max(1), rows, outer)
        };
        let rendered = Arc::new(rendered);
        if let Some(node) = self.get_mut(id) {
            node.cache = Some(Cache { columns, rows, outer: outer.clone(), rendered: rendered.clone(), stale: false });
        }
        rendered
    }

    fn render_visible(
        &mut self,
        id: NodeId,
        style: &Style,
        columns: usize,
        rows: usize,
        outer: &TextStyle,
    ) -> Rendered {
        let chrome = style.chrome();
        let inner_columns = columns.saturating_sub(chrome.horizontal()).max(1);
        let inner_rows = rows.saturating_sub(chrome.vertical()).max(1);
        let children = self.get(id).map(|node| node.children.clone()).unwrap_or_default();
        let children: Vec<NodeId> = children.into_iter().filter(|child| !self.is_hidden(*child)).collect();
        let Some(node) = self.get_mut(id) else { return Rendered::default() };
        let (fill, is_root) = (node.fill, node.parent.is_none());
        let inside = style.text.inside(outer);
        let mut content = match &mut node.body {
            Body::Widget(widget) => match widget.take() {
                Some(mut widget) => {
                    let content = self.render_widget(id, widget.as_mut(), style, inner_columns, inner_rows);
                    if let Some(Node { body, .. }) = self.get_mut(id) {
                        *body = Body::Widget(Some(widget));
                    }
                    content
                }
                None => Rendered::default(),
            },
            Body::Scroll(scroll) => {
                let scroll = *scroll;
                self.render_scroll(id, scroll, &children, style, inner_columns, inner_rows, &inside)
            }
            Body::Container { .. } if style.direction == Some(Direction::Horizontal) => {
                self.render_row(&children, style, inner_columns, inner_rows, &inside)
            }
            Body::Container { .. } => self.render_stack(id, &children, style, inner_columns, inner_rows, &inside),
        };
        let height = content.lines.len();
        let is_box = !children.is_empty();
        if is_box && (fill || (is_root && style.vertical_align.is_some())) {
            content.rows_read = true;
            if height < inner_rows {
                let above = style.vertical_align.unwrap_or_default().offset(inner_rows - height);
                content = content.moved(above, 0);
                let below = inner_rows - height - above;
                content.lines.push(std::iter::repeat_n(Line::new(), below).collect());
            }
        }
        if let Some(align @ (Align::Center | Align::End)) = style.align.filter(|_| is_box) {
            let widest = content.lines.iter().map(Line::width).max().unwrap_or(0);
            content = content.moved(0, align.offset(inner_columns.saturating_sub(widest)));
        }
        let mut rendered = decorate(content, style, columns, outer);
        rendered.inner_columns = inner_columns;
        if rendered.lines.iter().any(|line| line.width() > columns) {
            let cut = |line: &Line| line.clone().truncate(columns, "");
            rendered.lines = rendered.lines.iter().map(cut).collect::<Vec<_>>().into();
        }
        rendered
    }

    fn render_widget(
        &self,
        id: NodeId,
        widget: &mut dyn Widget<M>,
        style: &Style,
        columns: usize,
        rows: usize,
    ) -> Rendered {
        let Some(node) = self.get(id) else { return Rendered::default() };
        let mut cx = RenderCx {
            columns,
            rows,
            now: self.now,
            motion: self.motion,
            style,
            sheet: &self.sheet,
            subject: Subject { kind: node.kind, classes: &node.classes, states: &node.states },
            rows_read: false,
            wake: None,
            cursor: None,
        };
        let lines = widget.render(&mut cx);
        Rendered {
            cursor: cx.cursor,
            rows_read: cx.rows_read || node.fill,
            wake: cx.wake,
            lines: lines.into(),
            ..Rendered::default()
        }
    }

    /// Children below each other. Those that fill share the rows the others leave.
    fn render_stack(
        &mut self,
        id: NodeId,
        children: &[NodeId],
        style: &Style,
        columns: usize,
        rows: usize,
        outer: &TextStyle,
    ) -> Rendered {
        let gap = style.gap.unwrap_or(0);
        let children = self.limited(id, children, gap, columns, rows, outer);
        let fills: Vec<bool> = children.iter().map(|id| self.get(*id).is_some_and(|node| node.fill)).collect();
        let filling = fills.iter().filter(|fills| **fills).count();
        let mut share = Vec::new();
        if filling > 0 {
            let gaps = gap * (children.len() - 1);
            let fixed: usize = children
                .iter()
                .zip(&fills)
                .filter(|(_, fills)| !**fills)
                .map(|(child, _)| self.render(*child, columns, rows, outer).lines.len())
                .sum();
            let free = rows.saturating_sub(gaps + fixed);
            share = (0..filling).map(|index| (free / filling + usize::from(index < free % filling)).max(1)).collect();
        }
        let mut share = share.into_iter();
        let gap: Arc<[Line]> = std::iter::repeat_n(Line::new(), gap).collect();
        let mut out = Rendered { rows_read: filling > 0, ..Rendered::default() };
        for (child, fills) in children.iter().zip(fills) {
            let space = if fills { share.next() } else { None };
            let part = self.render(*child, columns, space.unwrap_or(rows), outer);
            if space.is_none() && part.lines.is_empty() {
                out.note(&part);
                continue;
            }
            if !out.lines.is_empty() {
                out.lines.push(gap.clone());
            }
            let at = (out.lines.len(), 0);
            out.place(*child, &part, at, columns);
            if let Some(space) = space {
                let missing = space.saturating_sub(part.lines.len());
                out.lines.push(std::iter::repeat_n(Line::new(), missing).collect());
            }
        }
        out
    }

    /// Leaves out the oldest children of a container with a limit. Which ones is only decided anew when the width
    /// changes: until then lines that were already written keep their place.
    fn limited<'a>(
        &mut self,
        id: NodeId,
        children: &'a [NodeId],
        gap: usize,
        columns: usize,
        rows: usize,
        outer: &TextStyle,
    ) -> &'a [NodeId] {
        let Some(Node { body: Body::Container { limit: Some(limit), first, columns: known }, .. }) = self.get(id)
        else {
            return children;
        };
        let (limit, mut first) = (*limit, (*first).min(children.len()));
        if *known != columns {
            first = children.len();
            let mut lines = 0;
            while first > 0 && lines < limit {
                first -= 1;
                lines += self.render(children[first], columns, rows, outer).lines.len() + gap;
            }
            if let Some(Node { body: Body::Container { first: kept, columns: known, .. }, .. }) = self.get_mut(id) {
                (*kept, *known) = (first, columns);
            }
        }
        &children[first..]
    }

    /// Children beside each other.
    fn render_row(
        &mut self,
        children: &[NodeId],
        style: &Style,
        columns: usize,
        rows: usize,
        outer: &TextStyle,
    ) -> Rendered {
        let gap = style.gap.unwrap_or(0);
        let children = &children[..children.len().min(((columns + gap) / (1 + gap)).max(1))];
        let mut out = Rendered::default();
        if children.is_empty() {
            return out;
        }
        let widths = self.row_widths(children, columns.saturating_sub(gap * (children.len() - 1)).max(1), rows);
        let parts: Vec<Arc<Rendered>> =
            children.iter().zip(&widths).map(|(child, width)| self.render(*child, *width, rows, outer)).collect();
        let height = parts.iter().map(|part| part.lines.len()).max().unwrap_or(0);
        let align = style.vertical_align.unwrap_or_default();
        let mut lines = vec![Line::new(); height];
        let mut column = 0;
        for ((child, part), width) in children.iter().zip(&parts).zip(&widths) {
            let above = align.offset(height - part.lines.len());
            out.note(part);
            if part.lines.is_empty() {
                column += width + gap;
                continue;
            }
            out.children.push((*child, Rect { row: above, column, columns: *width, rows: part.lines.len() }));
            out.take_cursor(part, above, column);
            for (line, content) in lines[above..].iter_mut().zip(part.lines.iter()) {
                line.pad(column, &TextStyle::default());
                line.append(content.clone());
            }
            column += width + gap;
        }
        out.lines = lines.into();
        out
    }

    /// Shares the columns of a row: children with `flex: 0` take what they need, the others divide the rest.
    fn row_widths(&mut self, children: &[NodeId], columns: usize, rows: usize) -> Vec<usize> {
        let flex: Vec<Option<usize>> = children.iter().map(|child| self.style(*child).flex).collect();
        let count = children.len();
        if flex.iter().all(Option::is_none) {
            return (0..count).map(|index| (columns / count + usize::from(index < columns % count)).max(1)).collect();
        }
        let mut widths = vec![0; count];
        let mut weights = 0;
        let mut flexible = 0;
        for (index, flex) in flex.iter().enumerate() {
            match flex.unwrap_or(1) {
                0 => widths[index] = self.content_width(children[index], columns, rows),
                weight => {
                    weights += weight;
                    flexible += 1;
                }
            }
        }
        let budget = columns.saturating_sub(flexible);
        if widths.iter().sum::<usize>() > budget {
            shrink(&mut widths, budget);
        }
        let free = columns.saturating_sub(widths.iter().sum());
        let mut used = 0;
        let mut left = flexible;
        for (index, flex) in flex.iter().enumerate() {
            let weight = flex.unwrap_or(1);
            if weight > 0 {
                left -= 1;
                let share = if left == 0 {
                    free.saturating_sub(used)
                } else {
                    (free * weight / weights).min(free.saturating_sub(used + left))
                };
                widths[index] = share.max(1);
                used += widths[index];
            }
        }
        widths
    }

    /// The columns a widget needs for its content.
    pub fn content_width(&mut self, id: NodeId, columns: usize, rows: usize) -> usize {
        let style = self.style(id);
        let columns = columns.min(style.max_columns.unwrap_or(columns)).max(1);
        let chrome = style.chrome().horizontal();
        let inner = columns.saturating_sub(chrome).max(1);
        let Some(node) = self.get_mut(id) else { return 1 };
        let content = if let Body::Widget(widget) = &mut node.body {
            let Some(mut widget) = widget.take() else { return 1 };
            let rendered = self.render_widget(id, widget.as_mut(), &style, inner, rows);
            if let Some(node) = self.get_mut(id) {
                node.body = Body::Widget(Some(widget));
            }
            rendered.lines.iter().map(Line::width).max().unwrap_or(0)
        } else {
            let children = node.children.clone();
            let children: Vec<NodeId> = children.into_iter().filter(|child| !self.is_hidden(*child)).collect();
            let widths = children.iter().map(|child| self.content_width(*child, inner, rows));
            if style.direction == Some(Direction::Horizontal) {
                widths.sum::<usize>() + style.gap.unwrap_or(0) * children.len().saturating_sub(1)
            } else {
                widths.max().unwrap_or(0)
            }
        };
        (content + chrome).clamp(1, columns)
    }

    /// The visible part of children below each other. Only children that show, or are passed over, are drawn.
    #[allow(clippy::too_many_arguments)]
    fn render_scroll(
        &mut self,
        id: NodeId,
        scroll: Scroll,
        children: &[NodeId],
        style: &Style,
        columns: usize,
        rows: usize,
        outer: &TextStyle,
    ) -> Rendered {
        let gap = style.gap.unwrap_or(0);
        // A child's lines together with the gap above it.
        let height = |tree: &mut Self, index: usize| {
            let lines = tree.render(children[index], columns, rows, outer).lines.len();
            if lines == 0 || index == 0 { lines } else { lines + gap }
        };
        // What is at the top when the end shows.
        let mut bottom = (children.len(), 0);
        let mut missing = rows;
        while bottom.0 > 0 && missing > 0 {
            bottom.0 -= 1;
            let lines = height(self, bottom.0);
            bottom.1 = lines.saturating_sub(missing);
            missing = missing.saturating_sub(lines);
        }
        let top = scroll.top.and_then(|(child, line)| Some((children.iter().position(|id| *id == child)?, line)));
        let mut follow = top.is_none();
        let (mut index, mut line) = top.unwrap_or(bottom);
        if scroll.pending < 0 {
            let mut up = scroll.pending.unsigned_abs();
            while up > line && index > 0 {
                up -= line;
                index -= 1;
                line = height(self, index);
            }
            line = line.saturating_sub(up);
        } else {
            line += scroll.pending.unsigned_abs();
        }
        while index < children.len() {
            let lines = height(self, index);
            if line < lines || (index, line) >= bottom {
                break;
            }
            line -= lines;
            index += 1;
        }
        if scroll.pending < 0 && (index, line) < bottom {
            follow = false;
        }
        if follow || (index, line) >= bottom {
            follow = true;
            (index, line) = bottom;
        }
        if let Some(Node { body: Body::Scroll(scroll), .. }) = self.get_mut(id) {
            let top = children.get(index).filter(|_| !follow).map(|child| (*child, line));
            *scroll = Scroll { top, pending: 0 };
        }

        let mut out = Rendered { rows_read: true, ..Rendered::default() };
        let mut shown: Vec<Line> = Vec::new();
        for (position, child) in children.iter().enumerate().skip(index) {
            if shown.len() >= rows {
                break;
            }
            let part = self.render(*child, columns, rows, outer);
            out.note(&part);
            if part.lines.is_empty() {
                continue;
            }
            let above = if position == 0 { 0 } else { gap };
            let skip = if position == index { line } else { 0 };
            shown.extend(std::iter::repeat_n(Line::new(), above.saturating_sub(skip)));
            let hidden = skip.saturating_sub(above);
            let row = shown.len();
            shown.extend(part.lines.from(hidden).take(rows.saturating_sub(row)).cloned());
            let visible = shown.len() - row;
            // Rows count from the edge, so a child cut off at the top is only known by its visible part.
            if visible > 0 {
                out.children.push((*child, Rect { row, column: 0, columns, rows: visible }));
            }
            if let Some(cursor) = part.cursor.filter(|cursor| (hidden..hidden + visible).contains(&cursor.row)) {
                out.cursor = Some(Cursor { row: cursor.row - hidden + row, ..cursor });
            }
        }
        shown.truncate(rows);
        shown.resize(rows, Line::new());
        out.lines = shown.into();
        out
    }
}

impl<M> Node<M> {
    fn forget(&mut self) {
        if let Some(cache) = &mut self.cache {
            cache.stale = true;
        }
    }
}

impl Rendered {
    /// Takes over what a child asks for beyond its lines.
    fn note(&mut self, part: &Self) {
        self.rows_read |= part.rows_read;
        self.wake = match (self.wake, part.wake) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }

    fn take_cursor(&mut self, part: &Self, row: usize, column: usize) {
        if let Some(cursor) = part.cursor {
            self.cursor = Some(Cursor { row: cursor.row + row, column: cursor.column + column, ..cursor });
        }
    }

    fn place(&mut self, child: NodeId, part: &Self, (row, column): (usize, usize), columns: usize) {
        self.note(part);
        self.take_cursor(part, row, column);
        self.children.push((child, Rect { row, column, columns, rows: part.lines.len() }));
        self.lines.extend(&part.lines);
    }

    /// Moves everything down and to the right.
    fn moved(mut self, rows: usize, columns: usize) -> Self {
        if columns > 0 {
            let shift = |line: &Line| {
                let mut out = Line::blank(columns);
                out.append(line.clone());
                out
            };
            self.lines = self.lines.iter().map(shift).collect::<Vec<_>>().into();
        }
        if rows > 0 {
            let mut lines = Lines::new();
            lines.push(std::iter::repeat_n(Line::new(), rows).collect());
            lines.extend(&self.lines);
            self.lines = lines;
        }
        self.shift(rows, columns);
        self
    }

    fn shift(&mut self, rows: usize, columns: usize) {
        for (_, rect) in &mut self.children {
            rect.row += rows;
            rect.column += columns;
        }
        if let Some(cursor) = &mut self.cursor {
            cursor.row += rows;
            cursor.column += columns;
        }
    }
}

/// Puts padding, border and base style around a widget's content.
fn decorate(mut content: Rendered, style: &Style, columns: usize, outer: &TextStyle) -> Rendered {
    let chrome = style.chrome();
    let mut padding = style.padding.unwrap_or_default();
    let mut border = style.border;
    let has_box = chrome.horizontal() + chrome.vertical() > 0;
    if !has_box && style.text.is_plain() && style.text_align.is_none() {
        return content;
    }
    if content.lines.is_empty() && chrome.vertical() == 0 {
        return content;
    }
    if let Some(border) = &mut border {
        border.width.left = border.width.left.min(columns - 1);
        border.width.right = border.width.right.min(columns - 1 - border.width.left);
    }
    let border_width = border.map(|border| border.width).unwrap_or_default();
    let inner = (columns - border_width.horizontal()).max(1);
    padding.left = padding.left.min(inner - 1);
    padding.right = padding.right.min(inner - 1 - padding.left);
    let room = inner - padding.horizontal();
    let widest = content.lines.iter().map(|line| line.width().min(room)).max().unwrap_or(0);
    let shift = padding.left + style.text_align.unwrap_or_default().offset(room - widest);

    let blank = Line::blank(inner).inside(&style.text);
    let mut lines = Vec::with_capacity(content.lines.len() + padding.vertical());
    lines.extend(std::iter::repeat_n(blank.clone(), padding.top));
    for line in content.lines.iter() {
        let mut padded = Line::blank(shift);
        padded.append(line.clone().truncate(room, "…"));
        padded.pad(inner, &TextStyle::default());
        lines.push(padded.inside(&style.text));
    }
    lines.extend(std::iter::repeat_n(blank, padding.bottom));
    if let Some(border) = &border {
        lines = border.wrap(lines, inner, &style.text, outer);
    }
    content.lines = lines.into();
    content.shift(padding.top + border_width.top, shift + border_width.left);
    content
}

/// Brings `widths` down to `budget` together, each in proportion and none below one.
fn shrink(widths: &mut [usize], budget: usize) {
    let total: usize = widths.iter().sum();
    let budget = budget.max(widths.iter().filter(|width| **width > 0).count());
    let mut carry = 0;
    for width in widths.iter_mut().filter(|width| **width > 0) {
        carry += *width * budget;
        let share = carry / total;
        carry -= share * total;
        *width = share.max(1);
    }
    while widths.iter().sum::<usize>() > budget {
        let Some(widest) = widths.iter_mut().rev().max_by_key(|width| **width).filter(|width| **width > 1) else {
            break;
        };
        *widest -= 1;
    }
}
