//! Puts the interface together: takes what agents and the user do, and shows it.

use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    mem,
    path::Path,
    process::Command,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use kosmo_agent::{AgentCommand, AgentEvent, AgentId, Envelope, InputSource, SegmentReason, TurnOutcome};
use kosmo_llm::Message;
use kosmo_tui::{Chord, Event, Handle, Key, KeyCode, KeyKind, MouseKind, NodeId, Reply, ScrollPosition, Ui};
use tokio::sync::mpsc::UnboundedSender;

use super::{
    Exit, Msg,
    ask::{Asking, Panel, What},
    banner::Banner,
    block::Block,
    commands::COMMANDS,
    composer::{Completion, Composer},
    crew::Crew,
    dialogs::Dialog,
    dock::{Status, Strip, Tasks, ViewBar, Working},
    errands::{Errands, News},
    theme,
    theogony::Theogony,
    transcript::{Shared, Transcript},
};
use crate::{
    session::Session,
    text::{self, Spent},
};

/// A question waits this long after the last key, so that nobody answers it by accident.
const HANDS_OFF: Duration = Duration::from_millis(700);
const HINT: Duration = Duration::from_secs(3);
/// Lines that are written again when the width changes, when the conversation is in the terminal's scrollback.
const INLINE_LINES: usize = 2000;
const HISTORY: usize = 500;

/// Things to do that are not in the interface itself.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Bell,
    Title(String),
    Copy(String),
    /// Opens this text in the user's editor.
    Editor(String),
    Redraw,
    /// Until the shell continues the program.
    Stop,
    /// Finds the files that can be mentioned.
    Scan,
    Quit,
    /// Starts again, with this session or a new one.
    Restart(Option<String>),
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// The conversation stays in the terminal's own scrollback.
    pub inline: bool,
    pub motion: bool,
}

/// What one of the other agents did.
#[derive(Default)]
struct Log {
    kept: Vec<Arc<Envelope>>,
    /// Parts of the answer that is being written.
    live: Vec<Arc<Envelope>>,
}

/// The conversation of another agent.
struct View {
    agent: AgentId,
    node: NodeId,
    scroll: NodeId,
    transcript: Transcript,
}

struct Queued {
    /// What the agent gets.
    prompt: String,
    block: Handle<Block>,
}

pub struct Desk {
    pub(super) session: Session,
    pub(super) shared: Shared,
    pub(super) options: Options,
    stage: NodeId,
    dock: NodeId,
    /// Scrolls, unless the conversation is in the terminal's scrollback.
    scroll: NodeId,
    pub(super) main: Transcript,
    banner: Handle<Banner>,
    view: Option<View>,
    logs: HashMap<AgentId, Log>,

    tasks: Handle<Tasks>,
    strip: Handle<Strip>,
    work: NodeId,
    working: Option<Handle<Working>>,
    queue: NodeId,
    queued: VecDeque<Queued>,
    seat: NodeId,
    panel: Option<Handle<Panel>>,
    pub(super) composer: Handle<Composer>,
    status: Handle<Status>,

    asking: VecDeque<Asking>,
    pub(super) dialog: Option<Dialog>,
    /// A model to go on with once its key is there.
    pub(super) wanted: Option<String>,
    pub(super) errands: Errands,
    theogony: Option<Handle<Theogony>>,

    pub(super) spent: Spent,
    pub(super) has_goal: bool,
    /// What the terminal says about its background.
    light: Option<bool>,
    active: bool,
    typed: Option<Instant>,
    hint_until: Option<Instant>,
    leaving: bool,
    scanned: bool,
    /// Something was said, so the session is saved.
    used: bool,
    title: String,
    acts: Vec<Act>,
}

impl Desk {
    pub fn new(ui: &mut Ui<Msg>, mut session: Session, options: Options, news: UnboundedSender<News>) -> Self {
        ui.set_motion(options.motion);
        let root = ui.root();
        let stage = ui.add_container(root);
        let scroll = if options.inline {
            let node = ui.add_container(stage);
            ui.set_limit(node, INLINE_LINES);
            node
        } else {
            ui.set_fill(stage, true);
            ui.add_scroll(stage)
        };
        let folder: Rc<Path> = Rc::from(session.workshop.folders.current.as_path());
        let recipes = Rc::new(mem::take(&mut session.recipes));
        let shared = Shared { crew: Rc::new(RefCell::default()), recipes, folder };

        let dock = ui.add_container(root);
        let tasks = ui.add(dock, Tasks::default());
        let strip = ui.add(dock, Strip(shared.crew.clone()));
        let work = ui.add_container(dock);
        let queue = ui.add_container(dock);
        let seat = ui.add_container(dock);
        let mut composer = Composer::new(words(&shared));
        composer.set_history(earlier_texts(&session, &shared));
        let composer = ui.add(seat, composer);
        let workshop = &session.workshop;
        let place = place(&shared.folder);
        let status = Status {
            model: workshop.choice().model.label().to_owned(),
            effort: workshop.effort(),
            context: Default::default(),
            cost: None,
            prometheus: workshop.guard.prometheus(),
            read_only: workshop.read_only,
            place: place.clone(),
            earlier: false,
            hint: None,
        };
        let status = ui.add(dock, status);

        let new = session.history.is_empty();
        let big = new && workshop.config().switch("ui.intro") != Some(false);
        let facts = format!("{} · {} · {place}", env!("CARGO_PKG_VERSION"), session.model);
        let banner = ui.add(scroll, Banner::new(big, false, facts));
        let main = Transcript::new(scroll, shared.clone(), false);

        let (history, notices) = (mem::take(&mut session.history), mem::take(&mut session.notices));
        let mut desk = Self {
            session,
            shared,
            options,
            stage,
            dock,
            scroll,
            main,
            banner,
            view: None,
            logs: HashMap::new(),
            tasks,
            strip,
            work,
            working: None,
            queue,
            queued: VecDeque::new(),
            seat,
            panel: None,
            composer,
            status,
            asking: VecDeque::new(),
            dialog: None,
            wanted: None,
            errands: Errands::new(news),
            theogony: None,
            spent: Spent::default(),
            has_goal: false,
            light: None,
            active: true,
            typed: None,
            hint_until: None,
            leaving: false,
            scanned: false,
            used: !new,
            title: String::new(),
            acts: Vec::new(),
        };
        desk.look(ui);
        for envelope in history {
            desk.learn(ui, &Arc::new(envelope));
        }
        // What was going on back then isn't any more.
        desk.main.settle(ui);
        desk.stop_working(ui);
        desk.asking.clear();
        desk.acts.clear();
        for notice in notices {
            desk.main.note(ui, notice);
        }
        ui.focus(composer);
        if !desk.session.workshop.choice().is_ready() {
            desk.setup(ui);
        }
        desk.refresh(ui);
        desk
    }

    /// What there is to do outside of the interface.
    pub fn acts(&mut self) -> Vec<Act> {
        mem::take(&mut self.acts)
    }

    pub(super) fn act(&mut self, act: Act) {
        self.acts.push(act);
    }

    /// The session, when it can be continued later.
    pub fn saved_session(&self) -> Option<&str> {
        self.session.id.as_deref().filter(|_| self.used)
    }

    // What agents do

    pub fn take(&mut self, ui: &mut Ui<Msg>, envelopes: &[Arc<Envelope>]) {
        for envelope in envelopes {
            self.learn(ui, envelope);
        }
        self.refresh(ui);
    }

    fn learn(&mut self, ui: &mut Ui<Msg>, envelope: &Arc<Envelope>) {
        let agent = &envelope.agent;
        let is_main = *agent == AgentId::main();
        let changed = self.shared.crew.borrow_mut().update(envelope, &self.shared.folder);
        if let AgentEvent::Spawned { brief } = &envelope.event {
            if brief.parent == AgentId::main() {
                self.main.spawned(ui, agent);
            } else {
                self.logs.entry(brief.parent.clone()).or_default().kept.push(envelope.clone());
                if let Some(view) = self.view.as_mut().filter(|view| view.agent == brief.parent) {
                    view.transcript.spawned(ui, agent);
                }
            }
        }
        if changed {
            self.main.crew_changed(ui);
            ui.redraw(self.strip);
            if let Some(view) = &self.view {
                view.transcript.crew_changed(ui);
                ui.redraw(view.node);
                for child in ui.children(view.node) {
                    ui.redraw(child);
                }
            }
            if let Some(dashboard) = self.dialog.as_ref().and_then(Dialog::dashboard) {
                ui.redraw(dashboard);
            }
        }
        match &envelope.event {
            AgentEvent::UsageChanged { total, cost, context } => {
                self.spent.set(agent, *total, *cost);
                let cost = self.spent.total().1;
                ui.edit(self.status, |status| {
                    status.cost = cost;
                    if is_main {
                        status.context = *context;
                    }
                });
            }
            AgentEvent::ApprovalRequested { id, request } => {
                self.ask(agent, id, What::Approval(request.clone()));
            }
            AgentEvent::QuestionAsked { id, question } => self.ask(agent, id, What::Question(question.clone())),
            AgentEvent::ApprovalResolved { id, .. } | AgentEvent::QuestionAnswered { id, .. } => {
                self.asking.retain(|asking| asking.agent != *agent || asking.id != *id);
            }
            // Its questions ended with its turn.
            AgentEvent::TurnFinished { .. } => self.asking.retain(|asking| asking.agent != *agent),
            _ => {}
        }
        if is_main {
            self.main.show(ui, envelope);
            self.main_event(ui, envelope);
            return;
        }
        self.keep(envelope);
        if let Some(view) = self.view.as_mut().filter(|view| view.agent == *agent) {
            view.transcript.show(ui, envelope);
        }
    }

    fn keep(&mut self, envelope: &Arc<Envelope>) {
        let log = self.logs.entry(envelope.agent.clone()).or_default();
        if envelope.event.is_durable() {
            if matches!(envelope.event, AgentEvent::Appended { .. } | AgentEvent::TurnFinished { .. }) {
                log.live.clear();
            }
            log.kept.push(envelope.clone());
        } else {
            if matches!(envelope.event, AgentEvent::Retrying { .. }) {
                log.live.clear();
            }
            log.live.push(envelope.clone());
        }
    }

    fn main_event(&mut self, ui: &mut Ui<Msg>, envelope: &Envelope) {
        match &envelope.event {
            AgentEvent::TurnStarted => {
                self.stop_working(ui);
                self.working = Some(ui.add(self.work, Working::new(envelope.at_ms)));
            }
            AgentEvent::Compacting => self.edit_working(ui, |working| working.summarize()),
            AgentEvent::SegmentStarted { reason: SegmentReason::Compacted, .. } => {
                self.edit_working(ui, |working| working.think());
            }
            AgentEvent::Retrying { delay_ms, reason, .. } => {
                let text = format!("Trying again in {} s: {reason}", delay_ms.div_ceil(1000));
                self.edit_working(ui, |working| working.set_trouble(text));
            }
            AgentEvent::TextDelta { .. } | AgentEvent::ReasoningDelta { .. } | AgentEvent::ToolCallDelta { .. } => {
                if self.working.and_then(|working| ui.get(working)).is_some_and(Working::is_in_trouble) {
                    self.edit_working(ui, |working| working.think());
                }
            }
            AgentEvent::Appended { message, .. } => {
                self.used = true;
                if let Message::User { text } = message
                    && let Some(place) = self.queued.iter().position(|queued| queued.prompt == *text)
                    && let Some(queued) = self.queued.remove(place)
                {
                    ui.remove(queued.block);
                }
            }
            AgentEvent::TasksChanged { tasks } => drop(ui.edit(self.tasks, |list| list.0.clone_from(tasks))),
            AgentEvent::GoalChanged { goal } => self.has_goal = goal.is_some(),
            AgentEvent::TurnFinished { outcome } => {
                self.stop_working(ui);
                if ui.get(self.tasks).is_some_and(Tasks::is_over) {
                    ui.edit(self.tasks, |list| list.0.clear());
                }
                if !matches!(outcome, TurnOutcome::Interrupted) && !self.session.swarm.is_active() {
                    self.ring();
                }
                // The agent may have made files, or changed the branch.
                if self.scanned {
                    self.act(Act::Scan);
                }
            }
            _ => {}
        }
    }

    fn edit_working(&self, ui: &mut Ui<Msg>, edit: impl FnOnce(&mut Working)) {
        if let Some(working) = self.working {
            ui.edit(working, edit);
        }
    }

    fn stop_working(&mut self, ui: &mut Ui<Msg>) {
        if let Some(working) = self.working.take() {
            ui.remove(working);
        }
    }

    fn ask(&mut self, agent: &AgentId, id: &str, what: What) {
        self.asking.push_back(Asking { agent: agent.clone(), id: id.to_owned(), what });
        self.ring();
    }

    /// Calls the user back, when they are looking at something else.
    fn ring(&mut self) {
        if !self.active && self.session.workshop.config().switch("ui.bell") != Some(false) {
            self.act(Act::Bell);
        }
    }

    // What the user does

    pub fn message(&mut self, ui: &mut Ui<Msg>, message: Msg) {
        match message {
            Msg::Submit(text) => self.submit(ui, &text),
            Msg::Typed => {
                self.typed = Some(Instant::now());
                self.leaving = false;
                if !self.scanned && ui.get(self.composer).is_some_and(Composer::wants_files) {
                    self.scanned = true;
                    self.act(Act::Scan);
                }
            }
            Msg::Open(agent) => self.open_view(ui, &agent),
            Msg::Back => self.back(ui),
            Msg::Dashboard => self.dashboard(ui, None),
            Msg::Do(deed, agent) => self.control(ui, deed, &agent),
            Msg::StopAll => self.stop_agents(ui),
            Msg::Resolve(answer) => self.resolve(answer),
            Msg::Words(words) => {
                if let Some(answer) = self.panel.and_then(|panel| ui.get(panel)?.say(&words)) {
                    self.resolve(answer);
                }
            }
            Msg::Filter(text) => {
                if let Some(select) = self.dialog.as_ref().and_then(Dialog::select) {
                    ui.edit(select, |select| select.set_filter(&text));
                }
            }
            Msg::Pick(index) => self.pick(ui, index),
            Msg::Entered(text) => self.entered(ui, &text),
        }
        self.refresh(ui);
    }

    /// An event that no widget used.
    pub fn event(&mut self, ui: &mut Ui<Msg>, event: &Event) {
        match event {
            Event::Active(active) => self.active = *active,
            Event::Reply(Reply::Background(colour)) => {
                self.light = Some(theme::is_light(*colour));
                self.look(ui);
            }
            Event::Mouse(mouse) if self.dialog.is_none() => match mouse.kind {
                MouseKind::WheelUp => ui.scroll_by(self.current(), -3),
                MouseKind::WheelDown => ui.scroll_by(self.current(), 3),
                _ => {}
            },
            Event::Key(key) if key.kind != KeyKind::Release => self.key(ui, key, event),
            _ => {}
        }
        self.refresh(ui);
    }

    fn key(&mut self, ui: &mut Ui<Msg>, key: &Key, event: &Event) {
        let ctrl = |char| key.is(Chord::ctrl(char));
        let is = |code| key.is(Chord::key(code));
        if !ctrl('c') {
            self.leaving = false;
        }
        if ctrl('l') {
            return self.act(Act::Redraw);
        } else if ctrl('z') {
            return self.act(Act::Stop);
        }
        if self.dialog.is_some() {
            if is(KeyCode::Escape) || ctrl('c') || ctrl('s') || ctrl('p') {
                self.back(ui);
            } else {
                self.dialog_key(ui, key, event);
            }
            return;
        }
        if is(KeyCode::Escape) {
            if self.view.is_some() {
                self.back(ui);
            } else if self.session.agent.is_busy() {
                self.session.agent.send(AgentCommand::Interrupt);
            }
        } else if ctrl('c') {
            self.cancel(ui);
        } else if ctrl('d') {
            self.act(Act::Quit);
        } else if ctrl('p') {
            self.everything(ui);
        } else if ctrl('s') {
            let shown = self.view.as_ref().map(|view| view.agent.clone());
            self.dashboard(ui, shown);
        } else if ctrl('o') {
            let open = !self.main.is_open();
            self.main.set_open(ui, open);
            if let Some(view) = &mut self.view {
                view.transcript.set_open(ui, open);
            }
            if let Some(panel) = self.panel {
                ui.edit(panel, |panel| panel.set_open(open));
            }
        } else if ctrl('g') {
            self.edit_outside(ui);
        } else if is(KeyCode::PageUp) {
            ui.scroll_pages(self.current(), -1);
        } else if is(KeyCode::PageDown) {
            ui.scroll_pages(self.current(), 1);
        } else if key.is(Chord::with(KeyCode::End, kosmo_tui::Mods::CTRL)) {
            ui.scroll_to_end(self.current());
        } else if key.is(Chord::with(KeyCode::Home, kosmo_tui::Mods::CTRL)) {
            ui.scroll_by(self.current(), isize::MIN / 2);
        }
    }

    /// Clears the text, or stops what runs, or leaves.
    fn cancel(&mut self, ui: &mut Ui<Msg>) {
        let text = ui.get(self.composer).map(Composer::text).unwrap_or_default();
        if !text.is_empty() && self.panel.is_none() {
            ui.edit(self.composer, |composer| {
                composer.remember(&text);
                composer.set_text("");
            });
        } else if self.leaving {
            self.act(Act::Quit);
        } else if self.session.agent.is_busy() {
            self.session.agent.send(AgentCommand::Interrupt);
        } else if self.session.swarm.is_active() {
            self.stop_agents(ui);
        } else {
            self.hint(ui, "Ctrl+C again leaves");
            self.leaving = true;
        }
    }

    pub(super) fn edit_outside(&mut self, ui: &Ui<Msg>) {
        let text = ui.get(self.composer).map(Composer::text).unwrap_or_default();
        self.act(Act::Editor(text));
    }

    /// The scrolling part that the user looks at.
    fn current(&self) -> NodeId {
        self.view.as_ref().map_or(self.scroll, |view| view.scroll)
    }

    fn submit(&mut self, ui: &mut Ui<Msg>, text: &str) {
        let line = text.trim();
        if line.is_empty() {
            return;
        }
        let (first, words) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let words = words.trim();
        // A path starts with a slash as well.
        let command = first.strip_prefix('/').filter(|name| !name.contains(['/', '.']) && !name.is_empty());
        if let Some(name) = command {
            let Some(command) = super::commands::find(&name.to_lowercase()) else {
                return self.hint(ui, format!("There is no /{name}. /help shows what there is."));
            };
            self.clear_composer(ui, line);
            return self.run(ui, command.name, words);
        }
        let recipes = self.shared.recipes.clone();
        let prompt = match first.strip_prefix(':').and_then(|name| recipes.get(name)) {
            Some(recipe) => match recipe.prompt(words) {
                Ok(prompt) => prompt,
                Err(problem) => return self.hint(ui, problem),
            },
            None => line.to_owned(),
        };
        if let Some(agent) = self.view.as_ref().map(|view| view.agent.clone()) {
            if let Err(problem) = self.session.swarm.message(&agent, prompt, InputSource::Terminal) {
                return self.hint(ui, problem);
            }
            self.hint(ui, format!("{agent} reads it before its next step."));
            return self.clear_composer(ui, line);
        }
        if !self.session.workshop.choice().is_ready() {
            // The text stays where it is.
            return self.setup(ui);
        }
        self.clear_composer(ui, line);
        let block = ui.add(self.queue, Block::new("❯", line).limit(3));
        ui.set_classes(block, &["pending"]);
        self.queued.push_back(Queued { prompt: prompt.clone(), block });
        self.session.agent.submit(prompt, InputSource::Terminal);
        ui.scroll_to_end(self.scroll);
    }

    fn clear_composer(&self, ui: &mut Ui<Msg>, line: &str) {
        ui.edit(self.composer, |composer| {
            composer.remember(line);
            composer.set_text("");
        });
    }

    fn resolve(&mut self, answer: AgentCommand) {
        let Some(asking) = self.asking.pop_front() else { return };
        if let Some(agent) = self.session.swarm.handle(&asking.agent) {
            agent.send(answer);
        }
    }

    pub fn set_files(&mut self, ui: &mut Ui<Msg>, files: Vec<String>) {
        ui.edit(self.composer, |composer| composer.set_files(files));
        let place = place(&self.shared.folder);
        ui.edit(self.status, |status| status.place = place);
    }

    /// Goes on with what was written in another editor.
    pub fn set_text(&mut self, ui: &mut Ui<Msg>, text: &str) {
        ui.edit(self.composer, |composer| composer.set_text(text));
    }

    // What shows

    /// Closes what is on top: a dialog, or the conversation of another agent.
    fn back(&mut self, ui: &mut Ui<Msg>) {
        if let Some(theogony) = self.theogony.take() {
            ui.remove(theogony);
            ui.set_hidden(self.stage, false);
            ui.set_hidden(self.dock, false);
        } else if self.dialog.is_some() {
            self.leave_dialog(ui);
        } else {
            self.close_view(ui);
        }
        self.focus(ui);
    }

    pub(super) fn close_dialog(&mut self, ui: &mut Ui<Msg>) {
        if let Some(dialog) = self.dialog.take() {
            dialog.close(ui);
        }
        // Without full screen another agent shows in a dialog.
        if self.options.inline {
            self.view = None;
        }
        self.focus(ui);
    }

    pub(super) fn show_dialog(&mut self, ui: &mut Ui<Msg>, open: impl FnOnce(&mut Ui<Msg>) -> Dialog) {
        self.close_dialog(ui);
        self.dialog = Some(open(ui));
    }

    fn close_view(&mut self, ui: &mut Ui<Msg>) {
        let Some(view) = self.view.take() else { return };
        if self.options.inline {
            return self.close_dialog(ui);
        }
        ui.remove(view.node);
        ui.set_hidden(self.scroll, false);
    }

    pub(super) fn open_view(&mut self, ui: &mut Ui<Msg>, agent: &AgentId) {
        self.close_dialog(ui);
        self.close_view(ui);
        if self.shared.crew.borrow().get(agent).is_none() {
            return self.hint(ui, format!("There is no agent {agent}."));
        }
        let bar = ViewBar { crew: self.shared.crew.clone(), agent: agent.clone() };
        let (node, scroll) = if self.options.inline {
            let (dialog, scroll) = Dialog::view(ui, bar);
            let node = dialog.node();
            self.dialog = Some(dialog);
            (node, scroll)
        } else {
            let node = ui.add_container(self.stage);
            ui.set_fill(node, true);
            ui.add(node, bar);
            ui.set_hidden(self.scroll, true);
            (node, ui.add_scroll(node))
        };
        let mut transcript = Transcript::new(scroll, self.shared.clone(), self.main.is_open());
        if let Some(log) = self.logs.get(agent) {
            for envelope in log.kept.iter().chain(&log.live) {
                if envelope.agent == *agent {
                    transcript.show(ui, envelope);
                } else {
                    transcript.spawned(ui, &envelope.agent);
                }
            }
        }
        self.view = Some(View { agent: agent.clone(), node, scroll, transcript });
        self.focus(ui);
    }

    pub(super) fn show_theogony(&mut self, ui: &mut Ui<Msg>) {
        if self.options.inline {
            return self.hint(ui, "This needs the full screen, which is in the settings.");
        }
        ui.set_hidden(self.stage, true);
        ui.set_hidden(self.dock, true);
        let theogony = ui.add(ui.root(), Theogony::default());
        ui.set_fill(theogony, true);
        ui.focus(theogony);
        self.theogony = Some(theogony);
    }

    pub(super) fn last_answer(&self) -> &str {
        let transcript = self.view.as_ref().map_or(&self.main, |view| &view.transcript);
        &transcript.last_answer
    }

    pub fn say(&mut self, ui: &mut Ui<Msg>, text: &str) {
        self.hint(ui, text);
    }

    pub fn restart(&self, session: Option<String>) -> Exit {
        let workshop = &self.session.workshop;
        Exit::Restart { session, model: workshop.choice().id(), effort: workshop.effort().as_str().to_owned() }
    }

    /// Says something for a moment.
    pub(super) fn hint(&mut self, ui: &mut Ui<Msg>, text: impl AsRef<str>) {
        let text = text::one_line(text.as_ref(), 300);
        ui.edit(self.status, |status| status.hint = Some(text));
        self.hint_until = Some(Instant::now() + HINT);
    }

    /// Uses the colours and the motion from the settings.
    pub(super) fn look(&mut self, ui: &mut Ui<Msg>) {
        let config = self.session.workshop.config();
        let light = match config.text("ui.theme").as_deref() {
            Some("light") => true,
            Some("dark") => false,
            _ => self.light.unwrap_or(false),
        };
        ui.add_styles(theme::sheet(light));
        ui.edit(self.banner, |banner| banner.set_light(light));
        ui.set_motion(self.options.motion && config.switch("ui.motion") != Some(false));
    }

    /// Gives the keyboard to what the user has to deal with.
    fn focus(&self, ui: &mut Ui<Msg>) {
        if self.dialog.is_some() || self.theogony.is_some() {
            return;
        }
        match self.panel {
            Some(panel) => ui.focus(panel),
            None => ui.focus(self.composer),
        }
    }

    /// When something is due that no event brings.
    pub fn wake(&self) -> Option<Instant> {
        let panel = (self.panel.is_none() && !self.asking.is_empty()).then_some(self.typed).flatten();
        self.hint_until.into_iter().chain(panel.map(|typed| typed + HANDS_OFF)).min()
    }

    pub fn tick(&mut self, ui: &mut Ui<Msg>) {
        self.refresh(ui);
    }

    /// Brings everything beside the conversation up to date.
    pub(super) fn refresh(&mut self, ui: &mut Ui<Msg>) {
        self.show_panel(ui);
        let now = Instant::now();
        if self.hint_until.is_some_and(|until| until <= now) {
            self.hint_until = None;
            self.leaving = false;
            ui.edit(self.status, |status| status.hint = None);
        }
        let active = Crew::counts(self.shared.crew.borrow().iter()).active() > 0;
        ui.set_hidden(self.strip, !active);
        let no_tasks = ui.get(self.tasks).is_none_or(|tasks| tasks.0.is_empty());
        ui.set_hidden(self.tasks, no_tasks || self.view.is_some());
        ui.set_hidden(self.work, self.view.is_some());

        let workshop = &self.session.workshop;
        let (model, effort) = (workshop.choice().model.label().to_owned(), workshop.effort());
        let prometheus = workshop.guard.prometheus();
        let earlier = !self.options.inline && ui.scroll_position(self.current()) == ScrollPosition::Earlier;
        let same = ui.get(self.status).is_some_and(|status| {
            status.model == model
                && status.effort == effort
                && status.prometheus == prometheus
                && status.earlier == earlier
        });
        if !same {
            ui.edit(self.status, |status| {
                status.model = model;
                status.effort = effort;
                status.prometheus = prometheus;
                status.earlier = earlier;
            });
        }

        let folder = self.shared.folder.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
        let title = match (self.asking.is_empty(), self.working.is_some() || active) {
            (false, _) => format!("? {folder}"),
            (true, true) => format!("⚡ {folder}"),
            (true, false) => format!("{folder} · KosmoKrator"),
        };
        if title != self.title {
            self.title.clone_from(&title);
            self.act(Act::Title(title));
        }
    }

    /// Shows the first question that waits.
    fn show_panel(&mut self, ui: &mut Ui<Msg>) {
        let more = self.asking.len().saturating_sub(1);
        if let Some(panel) = self.panel {
            if ui.get(panel).is_some_and(|panel| Some(panel.asking()) == self.asking.front()) {
                if ui.get(panel).is_some_and(|panel| panel.more() != more) {
                    ui.edit(panel, |panel| panel.set_more(more));
                }
                return;
            }
            ui.remove(panel);
            self.panel = None;
            ui.set_hidden(self.composer, false);
            self.focus(ui);
        }
        let Some(asking) = self.asking.front() else { return };
        if self.typed.is_some_and(|typed| typed.elapsed() < HANDS_OFF) {
            return;
        }
        let mut panel = Panel::new(asking.clone(), more);
        panel.set_open(self.main.is_open());
        self.panel = Some(ui.insert(self.seat, 0, panel));
        ui.set_hidden(self.composer, true);
        self.focus(ui);
    }
}

/// Everything that can be completed after `/` and `:`.
fn words(shared: &Shared) -> Vec<Completion> {
    let commands = COMMANDS.iter().map(|command| Completion {
        text: format!("/{}", command.name),
        description: command.help.to_owned(),
        keywords: command.other_names.join(" "),
        sends: command.words.is_empty(),
    });
    let recipes = shared.recipes.iter().map(|recipe| Completion {
        text: format!(":{}", recipe.name),
        description: text::one_line(&recipe.description, 200),
        keywords: recipe.aliases.join(" "),
        sends: false,
    });
    commands.chain(recipes).collect()
}

/// What the user wrote before in this project, as they wrote it.
fn earlier_texts(session: &Session, shared: &Shared) -> Vec<String> {
    let workshop = &session.workshop;
    let texts = workshop.store.as_ref().and_then(|store| store.prompts(&workshop.folders.project, HISTORY).ok());
    let written = |text: String| match shared.recipes.recognize(&text) {
        Some((recipe, words)) => format!(":{} {words}", recipe.name).trim().to_owned(),
        None => text,
    };
    texts.unwrap_or_default().into_iter().map(written).collect()
}

/// The folder, with its branch when it has one.
fn place(folder: &Path) -> String {
    let path = match std::env::home_dir().is_some_and(|home| home == folder) {
        true => "~".to_owned(),
        false => text::path(folder, folder),
    };
    let output = Command::new("git").arg("-C").arg(folder).args(["branch", "--show-current"]).output();
    let branch = output.ok().filter(|output| output.status.success());
    let branch = branch.map(|output| text::visible(String::from_utf8_lossy(&output.stdout).trim()));
    match branch.filter(|branch| !branch.is_empty()) {
        Some(branch) => format!("{path} ({branch})"),
        None => path,
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use kosmo_agent::{Approvals, Recorder};
    use kosmo_llm::AssistantMessage;
    use kosmo_tui::{Size, StyleSheet};
    use serde_json::json;
    use tempfile::TempDir;

    use super::*;
    use crate::{
        args::Args,
        session::{self, Folders},
    };

    const SIZE: Size = Size { columns: 100, rows: 40 };

    fn folders(home: &TempDir) -> Folders {
        let home = home.path().to_path_buf();
        Folders { user: home.join(".kosmo"), current: home.join("p"), project: home.join("p"), home }
    }

    fn desk(home: &TempDir, arguments: &[&str]) -> (Ui<Msg>, Desk) {
        std::fs::create_dir_all(home.path().join("p")).unwrap();
        kosmo_login::Vault::new(&home.path().join(".kosmo")).set("keys", "z", Some("test")).unwrap();
        let args = Args::parse_from([&["kosmo", "--provider=z"], arguments].concat());
        let session = session::start_in(folders(home), &args, Approvals::Ask, session::Extras::default()).unwrap();
        let mut ui = Ui::new(StyleSheet::new());
        let desk = Desk::new(
            &mut ui,
            session,
            Options { inline: false, motion: false },
            tokio::sync::mpsc::unbounded_channel().0,
        );
        (ui, desk)
    }

    fn event(seq: u64, event: AgentEvent) -> Envelope {
        Envelope { seq, at_ms: seq, agent: AgentId::main(), event }
    }

    fn said(seq: u64) -> Envelope {
        let message = match seq % 2 {
            1 => Message::User { text: format!("Question {seq}") },
            _ => Message::Assistant(AssistantMessage {
                text: format!("Answer {seq}\n\n- **one**\n- `two`\n\n```rust\nfn main() {{}}\n```\n"),
                ..Default::default()
            }),
        };
        event(seq, AgentEvent::Appended { message, source: None })
    }

    fn shown(ui: &mut Ui<Msg>) -> String {
        ui.frame(SIZE, Instant::now()).lines.iter().map(|line| line.text().trim_end().to_owned() + "\n").collect()
    }

    fn press(ui: &mut Ui<Msg>, desk: &mut Desk, key: Key) {
        let event = Event::Key(key);
        let used = ui.handle(&event, Instant::now());
        for message in ui.take_messages() {
            desk.message(ui, message);
        }
        if !used {
            desk.event(ui, &event);
        }
    }

    /// The best of a few attempts, as other tests run at the same time.
    fn fastest(mut work: impl FnMut()) -> Duration {
        let time = |_| {
            let start = Instant::now();
            work();
            start.elapsed()
        };
        (0..20).map(time).min().unwrap()
    }

    #[tokio::test]
    async fn long_conversations_stay_fast() {
        let home = TempDir::new().unwrap();
        let id = {
            std::fs::create_dir_all(home.path().join("p")).unwrap();
            let store = folders(&home).store().unwrap();
            let session = store.start_session(&home.path().join("p"), "z/glm-5.2").unwrap();
            for seq in 1..=10_000 {
                session.record(&said(seq)).unwrap();
            }
            session.id().to_owned()
        };
        let start = Instant::now();
        let (mut ui, mut desk) = desk(&home, &["--session", &id]);
        assert!(shown(&mut ui).contains("Answer 10000"));
        println!("open: {:?}", start.elapsed());

        let mut letter = Key::new(KeyCode::Char('a'), Default::default());
        letter.text = Some('a');
        let typing = fastest(|| {
            press(&mut ui, &mut desk, letter);
            shown(&mut ui);
        });
        let paging = fastest(|| {
            press(&mut ui, &mut desk, Key::new(KeyCode::PageUp, Default::default()));
            shown(&mut ui);
        });
        let mut seq = 10_000;
        let streaming = fastest(|| {
            seq += 1;
            let delta = event(seq, AgentEvent::TextDelta { text: "word ".to_owned() });
            desk.take(&mut ui, &[Arc::new(delta)]);
            shown(&mut ui);
        });
        println!("typing: {typing:?}, paging: {paging:?}, streaming: {streaming:?}");
        assert!([typing, paging, streaming].iter().all(|time| *time < Duration::from_millis(16)));
    }

    #[tokio::test]
    async fn questions_wait_until_nobody_types() {
        let home = TempDir::new().unwrap();
        let (mut ui, mut desk) = desk(&home, &[]);
        let mut letter = Key::new(KeyCode::Char('y'), Default::default());
        letter.text = Some('y');
        press(&mut ui, &mut desk, letter);
        let question = serde_json::from_value(json!({"text": "Tabs?", "options": [], "multiple": false})).unwrap();
        desk.take(&mut ui, &[Arc::new(event(1, AgentEvent::QuestionAsked { id: "q".into(), question }))]);
        assert!(!shown(&mut ui).contains("Tabs?") && desk.wake().is_some());
        desk.typed = desk.typed.map(|typed| typed - HANDS_OFF);
        desk.tick(&mut ui);
        assert!(shown(&mut ui).contains("Tabs?"));
        assert!(desk.acts().contains(&Act::Title("? p".into())));
        // Another one takes its place, and the text is still there after the last.
        desk.take(&mut ui, &[Arc::new(event(2, AgentEvent::QuestionAnswered { id: "q".into(), answer: None }))]);
        assert!(!shown(&mut ui).contains("Tabs?"));
        assert_eq!(ui.get(desk.composer).unwrap().text(), "y");
        assert_eq!(ui.focused(), Some(desk.composer.into()));
    }

    #[tokio::test]
    async fn rings_when_nobody_looks() {
        let home = TempDir::new().unwrap();
        let (mut ui, mut desk) = desk(&home, &[]);
        let finished = || [Arc::new(event(1, AgentEvent::TurnFinished { outcome: TurnOutcome::Completed }))];
        desk.take(&mut ui, &finished());
        assert!(!desk.acts().contains(&Act::Bell));
        desk.event(&mut ui, &Event::Active(false));
        desk.take(&mut ui, &finished());
        assert!(desk.acts().contains(&Act::Bell));
    }

    #[tokio::test]
    async fn fits_any_window() {
        let home = TempDir::new().unwrap();
        let (mut ui, mut desk) = desk(&home, &[]);
        for seq in 1..6 {
            desk.take(&mut ui, &[Arc::new(said(seq))]);
        }
        let brief = json!({"parent": "main", "depth": 1, "role": "general", "task": "Look around"});
        let brief = serde_json::from_value(brief).unwrap();
        let spawned = Envelope { agent: AgentId::new("mira"), ..event(6, AgentEvent::Spawned { brief }) };
        desk.take(&mut ui, &[Arc::new(spawned)]);
        let mut messages: Vec<Msg> = COMMANDS.iter().map(|command| Msg::Submit(format!("/{}", command.name))).collect();
        messages.push(Msg::Open(AgentId::new("mira")));
        for message in messages {
            desk.message(&mut ui, message.clone());
            for (columns, rows) in [(1, 1), (9, 3), (30, 10), (200, 60)] {
                let frame = ui.frame(Size { columns, rows }, Instant::now());
                assert!(frame.lines.iter().all(|line| line.width() <= columns), "{message:?} at {columns}x{rows}");
            }
            desk.message(&mut ui, Msg::Back);
        }
    }
}
