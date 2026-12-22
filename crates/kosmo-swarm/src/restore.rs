//! Goes on after a session ended, also when it was killed.

use std::sync::Arc;

use kosmo_agent::{
    AgentCommand, AgentEvent, AgentId, AgentState, Brief, Budget, Conversation, Envelope, InputSource, Report,
};
use kosmo_llm::Message;

use crate::{
    Access, Role, Swarm,
    git::Copy,
    report,
    swarm::{Member, Place},
};

/// What the record says about one agent.
struct Past {
    id: AgentId,
    brief: Brief,
    spawned: u64,
    state: AgentState,
    base: Option<String>,
    reports: Vec<Report>,
    conversation: Conversation,
}

impl Swarm {
    /// Brings back the agents of a session. Those that had not finished go on,
    /// and reports that didn't arrive are sent again. Needs `set_main` first.
    /// Returns the agents that go on.
    pub fn restore(&self, events: &[Envelope]) -> Vec<AgentId> {
        let past = read(events);
        let mut unfinished = Vec::new();
        for agent in &past {
            let member = self.bring_back(agent, &past);
            self.add(member.clone());
            if agent.state.is_final() {
                if agent.state == AgentState::Done {
                    Copy::discard(&self.copy_folder(&agent.id));
                }
                if needs_delivery(agent, events)
                    && let (Some(parent), Some(report)) = (self.handle(&agent.brief.parent), agent.reports.last())
                {
                    parent.send(AgentCommand::Notify { text: report::describe(&member, report) });
                }
            } else if agent.brief.checks.is_some() {
                // The agent whose work it checked asks again.
                self.give_up(&member);
            } else {
                unfinished.push(member);
            }
        }
        let ids: Vec<AgentId> = unfinished.iter().map(|member| member.id.clone()).collect();
        for member in &unfinished {
            let own = self.still_working(&member.id);
            let mut live = member.live();
            if live.conversation.is_some() {
                let text = own.map(|own| format!("{}\n\n{own}", report::RESTARTED));
                let text = text.unwrap_or_else(|| report::RESTARTED.to_owned());
                live.inbox.insert(0, (text, InputSource::Agent(member.brief.parent.clone())));
            }
        }
        if let (Some(main), Some(text)) = (self.handle(&AgentId::main()), self.still_working(&AgentId::main())) {
            main.send(AgentCommand::Mention { text });
        }
        for member in past.iter().filter_map(|agent| self.member(&agent.id)) {
            // Also those that have finished, because they can be asked again.
            tokio::spawn(self.clone().live(member));
        }
        ids
    }

    fn still_working(&self, parent: &AgentId) -> Option<String> {
        let children = self.active_children(parent);
        let ids: Vec<&str> = children.iter().map(|child| child.id.as_str()).collect();
        (!ids.is_empty()).then(|| report::still_working(&ids))
    }

    fn bring_back(&self, agent: &Past, all: &[Past]) -> Arc<Member> {
        let roles = &self.options().roles;
        let mut role = roles.get(&agent.brief.role).cloned().unwrap_or_else(|| Role {
            name: agent.brief.role.clone(),
            description: String::new(),
            access: Access::Read,
            model: None,
            effort: None,
            instructions: String::new(),
        });
        if agent.brief.checks.is_some() {
            role.access = Access::Scratch;
        }
        let (parent_reads, mut budgets) = match self.member(&agent.brief.parent) {
            Some(parent) => (parent.read_only && agent.brief.checks.is_none(), parent.live().budgets.clone()),
            None => (self.options().read_only, self.options().budgets.clone()),
        };
        budgets.extend(agent.brief.budget.map(|limit| Arc::new(Budget::with_spent(limit, spent(&agent.id, all)))));
        let read_only = parent_reads || role.access == Access::Read;
        let folder = self.place_of(&agent.brief.parent);
        let member = Member::new(agent.id.clone(), agent.brief.clone(), role, read_only, budgets);

        let place = self.copy_folder(&agent.id);
        let copy = agent.base.as_ref().filter(|_| agent.state != AgentState::Done);
        let copy = copy.and_then(|base| Copy::find(&folder.directory, &place, base));
        let mut live = member.live();
        live.place = match &copy {
            Some(copy) => Some(Place { directory: copy.directory.clone(), copy: Some(place) }),
            None => Some(folder),
        };
        live.copy = copy;
        let conversation = &agent.conversation;
        (live.usage, live.cost) = (conversation.usage, conversation.cost);
        live.latest = latest(&conversation.messages);
        live.report = agent.reports.last().cloned();
        live.conversation = (!conversation.messages.is_empty()).then(|| conversation.clone());
        drop(live);
        // What isn't finished waits for its turn again.
        let state = if agent.state.is_final() { agent.state } else { AgentState::Waiting };
        member.state.send_replace(state);
        member
    }

    fn give_up(&self, member: &Member) {
        let report = Report {
            state: AgentState::Cancelled,
            text: "KosmoKrator was stopped.".to_owned(),
            changes: Vec::new(),
            unmerged: None,
            usage: member.live().usage,
            cost: member.live().cost,
            duration_ms: 0,
        };
        Copy::discard(&self.copy_folder(&member.id));
        member.live().report = Some(report.clone());
        self.emit(&member.id, AgentEvent::Reported { report });
        self.set_state(member, AgentState::Cancelled, "");
    }
}

fn read(events: &[Envelope]) -> Vec<Past> {
    let mut past: Vec<Past> = Vec::new();
    for envelope in events {
        if let AgentEvent::Spawned { brief } = &envelope.event {
            past.push(Past {
                id: envelope.agent.clone(),
                brief: brief.clone(),
                spawned: envelope.seq,
                state: AgentState::Waiting,
                base: None,
                reports: Vec::new(),
                conversation: Conversation::replay(events, &envelope.agent),
            });
            continue;
        }
        let Some(agent) = past.iter_mut().find(|agent| agent.id == envelope.agent) else { continue };
        match &envelope.event {
            AgentEvent::StateChanged { state, .. } => agent.state = *state,
            AgentEvent::WorkspaceReady { base, .. } => agent.base = Some(base.clone()),
            AgentEvent::Reported { report } => {
                agent.state = report.state;
                agent.reports.push(report.clone());
            }
            _ => {}
        }
    }
    past
}

/// Whether the parent never saw the last report.
fn needs_delivery(agent: &Past, events: &[Envelope]) -> bool {
    if agent.brief.checks.is_some() || agent.state == AgentState::Cancelled {
        return false;
    }
    let mut seen = 0;
    let mut answered = false;
    for envelope in events.iter().filter(|envelope| envelope.agent == agent.brief.parent) {
        let AgentEvent::Appended { message, .. } = &envelope.event else { continue };
        seen += report::count([message], &agent.id);
        answered |= envelope.seq > agent.spawned && matches!(message, Message::ToolResults { .. });
    }
    // A call that waited for the agent and has a result was given up by the user.
    let given_up = !agent.brief.background && agent.reports.len() == 1 && answered;
    seen < agent.reports.len() && !given_up
}

/// What an agent and all below it have spent.
fn spent(id: &AgentId, all: &[Past]) -> f64 {
    let own = all.iter().find(|agent| agent.id == *id).and_then(|agent| agent.conversation.cost).unwrap_or(0.0);
    own + all.iter().filter(|agent| agent.brief.parent == *id).map(|agent| spent(&agent.id, all)).sum::<f64>()
}

fn latest(messages: &[Message]) -> String {
    let texts = messages.iter().rev().filter_map(|message| match message {
        Message::Assistant(message) => Some(message.text.trim()),
        _ => None,
    });
    texts.into_iter().find(|text| !text.is_empty()).unwrap_or_default().to_owned()
}
