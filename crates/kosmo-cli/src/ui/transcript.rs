//! The conversation with one agent, built from its events. Earlier events and new ones go the same way.

use std::{cell::RefCell, collections::HashMap, path::Path, rc::Rc};

use kosmo_agent::{
    AgentEvent, AgentId, AgentState, Envelope, Goal, GoalStatus, InputSource, SegmentReason, TurnOutcome,
};
use kosmo_llm::Message;
use kosmo_swarm::Recipes;
use kosmo_tui::{Handle, NodeId, Ui, widgets::Markdown};

use super::{
    Msg,
    block::Block,
    cards::{CrewCard, Thought, ToolCard},
    crew::Crew,
};
use crate::text;

/// Lines of a message of the user that show before it is opened.
const SAID_LINES: usize = 24;
/// Turns longer than this end with how long they took.
const LONG_TURN_MS: u64 = 60_000;

/// What every transcript needs to know.
#[derive(Clone)]
pub struct Shared {
    pub crew: Rc<RefCell<Crew>>,
    pub recipes: Rc<Recipes>,
    pub folder: Rc<Path>,
}

enum Call {
    Card(Handle<ToolCard>),
    Crew {
        card: Handle<CrewCard>,
        missing: usize,
    },
    /// Shown elsewhere.
    Hidden,
}

enum Item {
    Card(Handle<ToolCard>),
    Thought(Handle<Thought>),
    Block(Handle<Block>),
}

pub struct Transcript {
    /// The container it is in.
    pub node: NodeId,
    shared: Shared,
    /// Whether everything shows in full.
    open: bool,
    /// The answer that is being written.
    thought: Option<Handle<Thought>>,
    answer: Option<Handle<Markdown>>,
    calls: HashMap<String, Call>,
    crews: Vec<Handle<CrewCard>>,
    /// Things that can be opened.
    items: Vec<Item>,
    /// The last thing was a card of one line, so the next can go right below it.
    tight: bool,
    /// The notice that repeats a new goal for the agent is not shown.
    goal_follows: bool,
    turn_started: u64,
    pub last_answer: String,
}

impl Transcript {
    pub fn new(node: NodeId, shared: Shared, open: bool) -> Self {
        Self {
            node,
            shared,
            open,
            thought: None,
            answer: None,
            calls: HashMap::new(),
            crews: Vec::new(),
            items: Vec::new(),
            tight: false,
            goal_follows: false,
            turn_started: 0,
            last_answer: String::new(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Shows everything in full, or not any more.
    pub fn set_open(&mut self, ui: &mut Ui<Msg>, open: bool) {
        self.open = open;
        for item in &self.items {
            match item {
                Item::Card(card) => ui.edit(*card, |card| card.set_open(open)),
                Item::Thought(thought) => ui.edit(*thought, |thought| thought.set_open(open)),
                Item::Block(block) => ui.edit(*block, |block| block.set_open(open)),
            };
        }
    }

    pub fn block(&mut self, ui: &mut Ui<Msg>, class: &'static str, block: Block) {
        self.tight = false;
        let mut block = block;
        block.set_open(self.open);
        let handle = ui.add(self.node, block);
        ui.set_classes(handle, &[class]);
        self.items.push(Item::Block(handle));
    }

    pub fn note(&mut self, ui: &mut Ui<Msg>, text: impl AsRef<str>) {
        self.block(ui, "notice", Block::new("·", text));
    }

    pub fn warn(&mut self, ui: &mut Ui<Msg>, text: impl AsRef<str>) {
        self.block(ui, "warning", Block::new("✗", text));
    }

    /// An agent was started by the agent of this transcript.
    pub fn spawned(&mut self, ui: &mut Ui<Msg>, id: &AgentId) {
        // Several calls can run at once; each knows how many it asked for.
        let waiting = self.calls.values_mut().find_map(|call| match call {
            Call::Crew { card, missing } if *missing > 0 => Some((card, missing)),
            _ => None,
        });
        let Some((card, missing)) = waiting else { return };
        *missing -= 1;
        ui.edit(*card, |card| card.started.push(id.clone()));
    }

    /// Something changed about the agents that show here.
    pub fn crew_changed(&self, ui: &mut Ui<Msg>) {
        for card in &self.crews {
            ui.redraw(*card);
        }
    }

    /// Ends what was going on when the program stopped.
    pub fn settle(&mut self, ui: &mut Ui<Msg>) {
        self.end_thought(ui);
        (self.thought, self.answer) = (None, None);
        for (_, call) in self.calls.drain() {
            if let Call::Card(card) = call {
                ui.edit(card, ToolCard::abandon);
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui<Msg>, envelope: &Envelope) {
        match &envelope.event {
            AgentEvent::TurnStarted => self.turn_started = envelope.at_ms,
            AgentEvent::SegmentStarted { reason: SegmentReason::Compacted, .. } => {
                let text = "The conversation so far was summarized for the model.";
                self.block(ui, "divider", Block::new("⧫", text));
            }
            AgentEvent::Appended { message, source } => self.message(ui, message, source.as_ref()),
            AgentEvent::ReasoningDelta { text } => match self.thought {
                Some(thought) => drop(ui.edit(thought, |thought| thought.push(text))),
                None => self.think(ui, text),
            },
            AgentEvent::TextDelta { text } => {
                self.end_thought(ui);
                match self.answer {
                    Some(answer) => drop(ui.edit(answer, |answer| answer.push(text))),
                    None => self.answer(ui, text),
                }
            }
            AgentEvent::Retrying { .. } => self.discard(ui),
            AgentEvent::ToolStarted { call_id, name, arguments } => {
                self.end_thought(ui);
                let call = self.call(ui, name, arguments);
                self.calls.insert(call_id.clone(), call);
            }
            AgentEvent::ToolProgress { call_id, text } => {
                if let Some(Call::Card(card)) = self.calls.get(call_id) {
                    ui.edit(*card, |card| card.set_progress(text));
                }
            }
            AgentEvent::ToolFinished { call_id, name, output, is_error, duration_ms, changes } => {
                match self.calls.remove(call_id) {
                    Some(Call::Card(card)) => {
                        ui.edit(card, |card| card.finish(output, *is_error, *duration_ms, changes));
                    }
                    Some(Call::Crew { card, .. }) if ui.get(card).is_some_and(|card| card.started.is_empty()) => {
                        ui.remove(card);
                        if *is_error {
                            self.warn(ui, format!("No agents were started. {output}"));
                        }
                    }
                    Some(Call::Hidden) if *is_error => {
                        let what = super::theme::tool(name).1;
                        self.warn(ui, format!("{what}: {output}"));
                    }
                    _ => {}
                }
            }
            AgentEvent::Learned { facts } if !facts.is_empty() => {
                let titles: Vec<&str> = facts.iter().map(|fact| fact.title.as_str()).collect();
                self.block(ui, "notice", Block::new("♄", format!("Remembered: {}", titles.join(" · "))).limit(1));
            }
            AgentEvent::GoalChanged { goal } => self.goal(ui, goal.as_ref()),
            AgentEvent::Reported { report } if report.state != AgentState::Done => {
                self.warn(ui, format!("{}: {}", report.state.name(), report.text));
            }
            AgentEvent::Warning { text } => self.warn(ui, text),
            AgentEvent::TurnFinished { outcome } => self.end_turn(ui, outcome, envelope.at_ms),
            _ => {}
        }
    }

    fn message(&mut self, ui: &mut Ui<Msg>, message: &Message, source: Option<&InputSource>) {
        let goal_follows = std::mem::take(&mut self.goal_follows);
        match message {
            Message::User { text } => self.said(ui, text, source),
            Message::Notice { text } => {
                if !goal_follows && text != "The user interrupted your response." {
                    self.notice(ui, text);
                }
            }
            Message::Assistant(message) => {
                if self.thought.is_none() && self.answer.is_none() && !message.reasoning.trim().is_empty() {
                    self.think(ui, &message.reasoning);
                }
                self.end_thought(ui);
                match self.answer.take() {
                    _ if message.text.trim().is_empty() => {}
                    Some(answer) => {
                        if ui.get(answer).is_some_and(|answer| answer.text() != message.text) {
                            ui.edit(answer, |answer| answer.set(&message.text));
                        }
                    }
                    None => {
                        self.answer(ui, &message.text);
                        self.answer = None;
                    }
                }
                if !message.text.trim().is_empty() {
                    self.last_answer.clone_from(&message.text);
                }
                self.thought = None;
            }
            Message::ToolResults { .. } => {}
        }
    }

    fn said(&mut self, ui: &mut Ui<Msg>, text: &str, source: Option<&InputSource>) {
        if let Some(InputSource::Agent(id)) = source {
            self.block(ui, "you", Block::new("◉", format!("{id}: {text}")).limit(SAID_LINES));
            return;
        }
        let known = self.shared.recipes.clone();
        let Some((recipe, words)) = known.recognize(text) else {
            return self.block(ui, "you", Block::new("❯", text).limit(SAID_LINES));
        };
        let said = format!(":{} {words}", recipe.name);
        self.block(ui, "you", Block::new("❯", said.trim()).limit(SAID_LINES));
        if let (Some(emblem), Some(title)) = (&recipe.emblem, &recipe.title) {
            self.block(ui, "goal", Block::new("", format!("{emblem}  {title}")));
        }
    }

    fn notice(&mut self, ui: &mut Ui<Msg>, text: &str) {
        let attribute = |name: &str| {
            let (_, rest) = text.lines().next()?.split_once(&format!("{name}=\""))?;
            Some(rest.split_once('"')?.0.to_owned())
        };
        let line = match (text.starts_with("<agent-report"), attribute("id"), attribute("status")) {
            (true, Some(id), Some(status)) => {
                let body = text.lines().skip(1).take_while(|line| *line != "</agent-report>");
                format!("{id} is {status}. {}", body.collect::<Vec<_>>().join("\n"))
            }
            _ => text.to_owned(),
        };
        self.block(ui, "notice", Block::new("✉", line).limit(1));
    }

    fn think(&mut self, ui: &mut Ui<Msg>, text: &str) {
        self.tight = false;
        let thought = ui.add(self.node, Thought::new(text, self.open));
        self.items.push(Item::Thought(thought));
        self.thought = Some(thought);
    }

    /// The thought stays known until the answer is complete, so that it isn't shown twice.
    fn end_thought(&mut self, ui: &mut Ui<Msg>) {
        if let Some(thought) = self.thought {
            ui.edit(thought, Thought::end);
        }
    }

    fn answer(&mut self, ui: &mut Ui<Msg>, text: &str) {
        self.tight = false;
        let answer = ui.add(self.node, Markdown::new(text));
        ui.set_classes(answer, &["answer"]);
        self.answer = Some(answer);
    }

    /// Takes back an answer that starts over.
    fn discard(&mut self, ui: &mut Ui<Msg>) {
        if let Some(thought) = self.thought.take() {
            self.items.retain(|item| !matches!(item, Item::Thought(known) if known.id() == thought.id()));
            ui.remove(thought);
        }
        if let Some(answer) = self.answer.take() {
            ui.remove(answer);
        }
    }

    fn call(&mut self, ui: &mut Ui<Msg>, name: &str, arguments: &serde_json::Value) -> Call {
        // The list of tasks has a place of its own.
        if name == "tasks" {
            return Call::Hidden;
        }
        if name == "agent" {
            self.tight = false;
            let missing = arguments["agents"].as_array().map_or(1, Vec::len);
            let card = ui.add(self.node, CrewCard::new(self.shared.crew.clone()));
            self.crews.push(card);
            return Call::Crew { card, missing };
        }
        let card = ToolCard::new(name, arguments, self.shared.folder.to_path_buf(), self.open);
        let quiet = card.is_quiet();
        let card = ui.add(self.node, card);
        ui.set_class(card, "tight", quiet && self.tight);
        self.tight = quiet;
        self.items.push(Item::Card(card));
        Call::Card(card)
    }

    fn goal(&mut self, ui: &mut Ui<Msg>, goal: Option<&Goal>) {
        let text = match goal {
            None => "The goal is gone.".to_owned(),
            Some(goal) => match goal.status {
                GoalStatus::Active => {
                    self.goal_follows = true;
                    format!("Goal: {}", goal.objective)
                }
                GoalStatus::Paused => "The goal waits. Set it again with /goal to go on.".to_owned(),
                GoalStatus::Reached => "The goal is reached.".to_owned(),
                GoalStatus::Blocked => "The goal needs you.".to_owned(),
            },
        };
        self.block(ui, "goal", Block::new("◎", text));
    }

    fn end_turn(&mut self, ui: &mut Ui<Msg>, outcome: &TurnOutcome, at_ms: u64) {
        self.settle(ui);
        let took = at_ms.saturating_sub(self.turn_started);
        match outcome {
            TurnOutcome::Interrupted => self.warn(ui, "Interrupted."),
            TurnOutcome::Failed { error } => self.warn(ui, error),
            TurnOutcome::Completed if took >= LONG_TURN_MS && self.turn_started > 0 => {
                self.block(ui, "divider", Block::new("☉", format!("Worked for {}", text::elapsed(took))));
            }
            TurnOutcome::Completed => {}
        }
    }
}
