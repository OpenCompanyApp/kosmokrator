//! Boxes on top of the conversation: lists to choose from, questions for one line, and pages to read.

use kosmo_agent::AgentId;
use kosmo_tui::{
    Handle, Line, NodeId, Placement, Style, Ui,
    widgets::{Choice, Input, Markdown, Select, Text},
};

use super::{Msg, dashboard::Dashboard, dock::ViewBar, errands::Service};

const LIST_ROWS: usize = 12;

/// `provider/model`, and whether there is a key.
pub type ModelId = (String, bool);

/// What a dialog is for, with what its choices stand for.
#[derive(Debug, Clone, PartialEq)]
pub enum Purpose {
    /// Commands and recipes, as they are written.
    Everything(Vec<String>),
    Model(Vec<ModelId>),
    Effort,
    Session(Vec<String>),
    /// Names of settings.
    Settings,
    /// The values of the setting at this place.
    Option(usize, Vec<String>),
    /// Another value for it.
    Value(usize),
    /// Ids of memories.
    Memories(Vec<i64>),
    Memory(i64),
    /// The project's config files, to be trusted.
    Trust,
    /// Providers that take a key or a login.
    Provider(Vec<String>),
    Key(String),
    /// Names of MCP servers.
    Servers(Vec<String>),
    Server(String),
    /// A login that waits for the user.
    Visit(Service),
    /// What to tell an agent.
    Tell(AgentId),
    Agents,
    Read,
}

#[derive(Clone, Copy)]
enum Body {
    List { select: Handle<Select<Msg>> },
    Entry { input: Handle<Input<Msg>> },
    Page { scroll: NodeId },
    Agents { dashboard: Handle<Dashboard> },
}

pub struct Dialog {
    pub purpose: Purpose,
    node: NodeId,
    body: Body,
}

impl Dialog {
    fn open(ui: &mut Ui<Msg>, columns: usize, title: &str) -> NodeId {
        let node = ui.open_overlay(Placement { max_columns: columns, ..Placement::DIALOG });
        ui.set_classes(node, &["dialog"]);
        let title = ui.add(node, Text::new(title));
        ui.set_classes(title, &["title"]);
        node
    }

    fn hint(ui: &mut Ui<Msg>, node: NodeId, hint: &str) {
        let hint = ui.add(node, Text::new(hint));
        ui.set_classes(hint, &["hint"]);
    }

    /// A list that is filtered by what is typed. `selected` is where it starts.
    pub fn list(
        ui: &mut Ui<Msg>,
        purpose: Purpose,
        title: &str,
        choices: Vec<Choice>,
        selected: Option<usize>,
        hint: &str,
    ) -> Self {
        let node = Self::open(ui, 100, title);
        let input = Input::new().prompt(Line::plain("❯ ")).placeholder("Type to filter").on_change(Msg::Filter);
        let input = ui.add(node, input);
        // All rows from the start, so that the box keeps its size while it is filtered.
        let rows = choices.len().clamp(1, LIST_ROWS);
        let mut select = Select::new(choices).rows(rows).on_choose(Msg::Pick);
        if let Some(selected) = selected {
            select.select(selected);
        }
        // Up here these belong to the text that filters.
        for key in ["home", "end", "space"] {
            if let Ok(key) = key.parse() {
                select.keys().unbind(key);
            }
        }
        let select = ui.add(node, select);
        let columns = Style::new().padding(kosmo_tui::Edges::new(0, 0, 1, 0));
        ui.set_style(select, columns);
        Self::hint(ui, node, hint);
        ui.focus(input);
        Self { purpose, node, body: Body::List { select } }
    }

    /// Asks for one line.
    pub fn entry(ui: &mut Ui<Msg>, purpose: Purpose, title: &str, text: &str, secret: bool, hint: &str) -> Self {
        let node = Self::open(ui, 80, title);
        let mut input = Input::new().prompt(Line::plain("❯ ")).on_submit(Msg::Entered);
        if secret {
            input = input.mask('•');
        }
        input.set_text(text);
        let input = ui.add(node, input);
        Self::hint(ui, node, hint);
        ui.focus(input);
        Self { purpose, node, body: Body::Entry { input } }
    }

    /// Where to log in, and a line for the address the browser ends up at.
    pub fn visit(ui: &mut Ui<Msg>, purpose: Purpose, title: &str, text: &str, paste: bool, hint: &str) -> Self {
        if !paste {
            return Self::page(ui, purpose, title, text, hint);
        }
        let node = Self::open(ui, 100, title);
        ui.add(node, Markdown::new(text));
        let input = Input::new().prompt(Line::plain("❯ ")).placeholder("Address").on_submit(Msg::Entered);
        let input = ui.add(node, input);
        Self::hint(ui, node, hint);
        ui.focus(input);
        Self { purpose, node, body: Body::Entry { input } }
    }

    /// Something to read, in Markdown.
    pub fn page(ui: &mut Ui<Msg>, purpose: Purpose, title: &str, text: &str, hint: &str) -> Self {
        let node = Self::open(ui, 100, title);
        let scroll = ui.add_scroll(node);
        ui.set_fill(scroll, false);
        // Not for its keys, but so that nothing below gets them.
        ui.focus(scroll);
        ui.add(scroll, Markdown::new(text));
        ui.scroll_by(scroll, isize::MIN / 2);
        Self::hint(ui, node, hint);
        Self { purpose, node, body: Body::Page { scroll } }
    }

    pub fn agents(ui: &mut Ui<Msg>, dashboard: Dashboard) -> Self {
        let node = ui.open_overlay(Placement { max_columns: 160, ..Placement::DIALOG });
        let dashboard = ui.add(node, dashboard);
        ui.focus(dashboard);
        Self { purpose: Purpose::Agents, node, body: Body::Agents { dashboard } }
    }

    /// The conversation of another agent, and where it goes.
    pub fn view(ui: &mut Ui<Msg>, bar: ViewBar) -> (Self, NodeId) {
        let node = ui.open_overlay(Placement { max_columns: 160, ..Placement::DIALOG });
        ui.set_classes(node, &["dialog"]);
        ui.add(node, bar);
        let scroll = ui.add_scroll(node);
        ui.focus(scroll);
        (Self { purpose: Purpose::Read, node, body: Body::Page { scroll } }, scroll)
    }

    pub fn node(&self) -> NodeId {
        self.node
    }

    pub fn close(self, ui: &mut Ui<Msg>) {
        ui.close_overlay(self.node);
    }

    pub fn select(&self) -> Option<Handle<Select<Msg>>> {
        match self.body {
            Body::List { select } => Some(select),
            _ => None,
        }
    }

    pub fn dashboard(&self) -> Option<Handle<Dashboard>> {
        match self.body {
            Body::Agents { dashboard } => Some(dashboard),
            _ => None,
        }
    }

    pub fn scroll(&self) -> Option<NodeId> {
        match self.body {
            Body::Page { scroll } => Some(scroll),
            _ => None,
        }
    }

    /// Says that what was entered can't be used.
    pub fn complain(&self, ui: &mut Ui<Msg>, problem: &str) {
        let children = ui.children(self.node);
        // The hint is last.
        if let Some(hint) = children.last() {
            ui.remove(*hint);
        }
        let text = ui.add(self.node, Text::new(problem));
        ui.set_classes(text, &["problem"]);
        if let Body::Entry { input } = self.body {
            ui.focus(input);
        }
    }
}
