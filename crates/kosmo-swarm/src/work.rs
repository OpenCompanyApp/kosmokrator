//! How one agent of the swarm works, from waiting for its turn to its report.

use std::{sync::Arc, time::Instant};

use kosmo_agent::{
    Agent, AgentCommand, AgentEvent, AgentHandle, AgentId, AgentState, Brief, ChangeKind, Envelope, FileChange,
    InputSource, Report, TurnOutcome,
};
use kosmo_llm::Message;
use tokio::{
    sync::mpsc::UnboundedReceiver,
    time::{Duration, timeout},
};

use crate::{
    Access, Order, Role, Swarm,
    git::{self, Copy, Merge},
    report,
    swarm::{Member, Place},
};

/// How often an agent may repair what a check or a merge found.
const MAX_REPAIRS: u32 = 2;

type Events = UnboundedReceiver<Arc<Envelope>>;

/// What an agent worked out.
struct Work {
    text: String,
    changes: Vec<FileChange>,
}

impl Swarm {
    pub(crate) async fn live(self, member: Arc<Member>) {
        let mut events = self.options().bus.subscribe_to(&member.id);
        loop {
            while member.state().is_final() {
                member.wake.notified().await;
            }
            let started = Instant::now();
            let stop = member.live().stop.clone();
            let result = tokio::select! {
                biased;
                () = stop.cancelled() => None,
                result = self.work(&member, &mut events) => Some(result),
            };
            let (state, text, changes) = match result {
                Some(Ok(work)) => (AgentState::Done, work.text, work.changes),
                Some(Err(error)) => (AgentState::Failed, error, Vec::new()),
                None => (AgentState::Cancelled, "It was stopped.".to_owned(), Vec::new()),
            };
            if state != AgentState::Done {
                self.halt(&member, &mut events).await;
            }
            self.stop_children(&member.id);
            let unmerged = self.put_away(&member, state).await;
            let report = {
                let mut live = member.live();
                live.slot = None;
                live.paused = false;
                let report = Report {
                    state,
                    text,
                    changes,
                    unmerged,
                    usage: live.usage,
                    cost: live.cost,
                    duration_ms: started.elapsed().as_millis() as u64,
                };
                live.report = Some(report.clone());
                report
            };
            self.emit(&member.id, AgentEvent::Reported { report: report.clone() });
            let parent = &member.brief.parent;
            if !member.live().awaited
                && let Some(parent) = self.handle(parent)
            {
                parent.send(AgentCommand::Notify { text: report::describe(&member, &report) });
            }
            self.set_state(&member, state, "");
            if let Some(parent) = self.member(parent) {
                parent.wake.notify_one();
            }
            // Something was said to it after its last turn.
            if state != AgentState::Cancelled && !member.live().inbox.is_empty() {
                self.reopen(&member);
            }
        }
    }

    async fn work(&self, member: &Arc<Member>, events: &mut Events) -> Result<Work, String> {
        let first = {
            let live = member.live();
            live.handle.is_none() && live.conversation.is_none()
        };
        let mut task = String::new();
        if first {
            task.clone_from(&member.brief.task);
            self.wait_for_others(member, &mut task).await;
        }
        let parent = &member.brief.parent;
        let _group = match &member.brief.group {
            Some(group) => Some(self.wait_for_turn(member, parent, group, &format!("for its turn in {group}")).await),
            None => None,
        };
        let copies = member.role.access != Access::Read && !member.read_only;
        let copies = copies && self.can_copy(parent).await;
        // Without copies, agents that write would get in each other's way.
        let writes_in_place = !copies && !member.read_only;
        let _folder = if writes_in_place {
            Some(self.wait_for_turn(member, parent, "", "for the others that change files").await)
        } else {
            None
        };
        self.take_slot(member, false).await;
        if copies {
            self.make_copy(member, first, &mut task).await?;
        } else {
            member.live().place = Some(self.place_of(parent));
        }
        self.wake_up(member)?;

        let mut changed = Vec::new();
        let (mut checks, mut conflicts) = (0, 0);
        let mut checked = !member.brief.verify || member.role.access != Access::Write;
        let mut open = Vec::new();
        self.tell(member, task);
        loop {
            let text = self.turn(member, events, &mut changed).await?;
            if !copies || member.role.access != Access::Write {
                return Ok(Work { text, changes: if writes_in_place { changed } else { Vec::new() } });
            }
            self.set_state(member, AgentState::Checking, "");
            let mut copy = member.live().copy.clone().ok_or("Its copy of the project is gone.")?;
            let (copy_changes, unresolved) = {
                let (copy, open) = (copy.clone(), std::mem::take(&mut open));
                blocking(move || Ok((copy.changes()?, copy.unresolved(&open)))).await?
            };
            if !checked && !copy_changes.is_empty() {
                if let Some(problems) = self.check(member, &copy, &copy_changes, &text).await? {
                    checks += 1;
                    if checks > MAX_REPAIRS {
                        return Err(format!("{text}\n\nBut another agent that checked it still finds:\n\n{problems}"));
                    }
                    self.tell(member, report::repair(&problems));
                    continue;
                }
                checked = true;
            }
            let files = if unresolved.is_empty() {
                let git = self.0.git.clone().lock_owned().await;
                let (merged, result) = blocking(move || {
                    let _git = git;
                    let result = copy.merge();
                    Ok((copy, result))
                })
                .await?;
                match result {
                    Err(error) => return Err(format!("{text}\n\nBut its changes could not be merged: {error}")),
                    Ok(Merge::Done(changes)) => return Ok(Work { text, changes }),
                    Ok(Merge::Conflict(files)) => {
                        self.announce(member, &merged);
                        member.live().copy = Some(merged);
                        files
                    }
                }
            } else {
                unresolved
            };
            conflicts += 1;
            if conflicts > MAX_REPAIRS {
                return Err(format!(
                    "{text}\n\nBut its changes could not be merged, because the project changed in the same places: {}",
                    files.join(", ")
                ));
            }
            self.tell(member, report::conflict(&files));
            open = files;
        }
    }

    /// Adds the results of the agents this one depends on to its task.
    async fn wait_for_others(&self, member: &Member, task: &mut String) {
        let others: Vec<_> = member.brief.depends_on.iter().filter_map(|id| self.member(id)).collect();
        if others.is_empty() {
            return;
        }
        let waiting = others.iter().filter(|other| !other.state().is_final()).map(|other| other.id.as_str());
        let waiting = waiting.collect::<Vec<_>>().join(", ");
        if !waiting.is_empty() {
            self.set_state(member, AgentState::Waiting, &format!("for {waiting}"));
        }
        task.push_str("\n\n# Results this builds on");
        for other in others {
            let report = other.finished().await;
            task.push_str("\n\n");
            task.push_str(&report::describe(&other, &report));
        }
    }

    async fn wait_for_turn(
        &self,
        member: &Member,
        parent: &AgentId,
        group: &str,
        detail: &str,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let turn = self.turn_of(parent, group);
        if let Ok(guard) = turn.clone().try_lock_owned() {
            return guard;
        }
        self.set_state(member, AgentState::Waiting, detail);
        turn.lock_owned().await
    }

    /// Waits for a place among the agents that work at the same time.
    pub(crate) async fn take_slot(&self, member: &Member, returning: bool) {
        loop {
            {
                let live = member.live();
                if live.slot.is_some() && !live.paused {
                    break;
                }
            }
            if member.live().paused {
                member.wake.notified().await;
                continue;
            }
            self.set_state(member, AgentState::Queued, "");
            let slot = self.0.slots.take(returning).await;
            let mut live = member.live();
            // It may have been paused in the meantime.
            if !live.paused {
                live.slot = Some(slot);
            }
        }
        self.set_state(member, AgentState::Running, "");
    }

    async fn can_copy(&self, parent: &AgentId) -> bool {
        let folder = self.place_of(parent).directory;
        self.options().isolate && blocking(move || Ok(git::repository(&folder).is_some())).await.unwrap_or(false)
    }

    /// Gives the agent its own copy of its parent's folder.
    async fn make_copy(&self, member: &Member, first: bool, task: &mut String) -> Result<(), String> {
        let folder = self.place_of(&member.brief.parent).directory;
        let place = self.copy_folder(&member.id);
        let known = member.live().copy.clone();
        let there = known.filter(|_| place.exists());
        let copy = if let Some(copy) = there {
            copy
        } else {
            let git = self.0.git.clone().lock_owned().await;
            let copy = blocking(move || {
                let _git = git;
                Copy::create(&folder, &place)
            });
            let copy = copy.await.map_err(|error| format!("The project could not be copied: {error}"))?;
            self.announce(member, &copy);
            if !first {
                task.push_str(report::NEW_COPY);
            }
            copy
        };
        let mut live = member.live();
        live.place = Some(Place { directory: copy.directory.clone(), copy: Some(self.copy_folder(&member.id)) });
        live.copy = Some(copy);
        Ok(())
    }

    fn announce(&self, member: &Member, copy: &Copy) {
        let event = AgentEvent::WorkspaceReady { directory: copy.directory.clone(), base: copy.base.clone() };
        self.emit(&member.id, event);
    }

    /// Creates the agent, unless it has worked before.
    fn wake_up(&self, member: &Arc<Member>) -> Result<(), String> {
        let place = self.place_of(&member.id);
        let mut live = member.live();
        if live.handle.is_none() {
            let copied = live.copy.is_some();
            let mut tools = vec![Arc::new(crate::tools::Reporting::new(self.clone())) as _];
            if member.brief.checks.is_none() {
                tools.extend(self.tools(member.brief.depth, member.read_only));
            }
            let mut config = self.options().factory.build(Order {
                id: member.id.clone(),
                role: &member.role,
                depth: member.brief.depth,
                directory: place.directory,
                project: place.copy,
                read_only: member.read_only,
                model: member.brief.model.as_deref(),
                instructions: report::instructions(&member.role, copied, tools.len() > 1),
                tools,
            })?;
            config.budgets.clone_from(&live.budgets);
            config.stop_repetition = true;
            config.conversation = live.conversation.take();
            live.handle = Some(Agent::spawn(config, self.options().bus.clone()));
        }
        if std::mem::take(&mut live.held)
            && let Some(handle) = &live.handle
        {
            handle.send(AgentCommand::Continue);
        }
        Ok(())
    }

    /// Starts the next turn with everything there is to say.
    fn tell(&self, member: &Member, text: String) {
        let mut live = member.live();
        live.said = None;
        live.in_turn = true;
        let messages = std::mem::take(&mut live.inbox);
        let Some(handle) = &live.handle else { return };
        if !text.is_empty() {
            handle.submit(text, InputSource::Agent(member.brief.parent.clone()));
        }
        for (text, source) in messages {
            handle.submit(text, source);
        }
    }

    /// Waits until the agent and all that work for it are done, and returns the
    /// result.
    async fn turn(
        &self,
        member: &Arc<Member>,
        events: &mut Events,
        changed: &mut Vec<FileChange>,
    ) -> Result<String, String> {
        loop {
            self.set_state(member, AgentState::Running, "");
            let outcome = loop {
                let envelope = tokio::select! {
                    envelope = events.recv() => envelope.ok_or("The agent stopped unexpectedly.")?,
                    () = member.wake.notified() => {
                        self.go_on(member).await;
                        continue;
                    }
                };
                match &envelope.event {
                    AgentEvent::ToolFinished { changes, .. } => add_changes(changed, changes),
                    AgentEvent::TurnFinished { outcome } => break outcome.clone(),
                    event => follow(member, event),
                }
            };
            match outcome {
                TurnOutcome::Completed => {}
                TurnOutcome::Interrupted => return Err("The user interrupted it.".to_owned()),
                TurnOutcome::Failed { error } => {
                    let latest = member.live().latest.clone();
                    let said =
                        if latest.is_empty() { latest } else { format!("\n\nThe last thing it said:\n\n{latest}") };
                    return Err(format!("{error}{said}"));
                }
            }
            if self.wait_for_children(member).await {
                continue;
            }
            let mut live = member.live();
            // Under the lock, so that no message gets lost.
            live.in_turn = live.handle.as_ref().is_some_and(AgentHandle::is_busy);
            if !live.in_turn {
                break;
            }
        }
        let live = member.live();
        match live.said.clone() {
            Some((true, text)) => Ok(text),
            Some((false, text)) => Err(text),
            None if live.latest.is_empty() => Err("It ended without a result.".to_owned()),
            None => Ok(live.latest.clone()),
        }
    }

    /// Lets the agent go on when it was paused and isn't any more.
    async fn go_on(&self, member: &Member) {
        let ready = {
            let live = member.live();
            live.held && !live.paused
        };
        if !ready {
            return;
        }
        if !member.live().aside {
            self.take_slot(member, true).await;
        }
        let mut live = member.live();
        if !live.paused
            && let Some(handle) = &live.handle
        {
            handle.send(AgentCommand::Continue);
            live.held = false;
        }
    }

    /// Gives the place away while others still work for this agent. Returns
    /// whether the agent has something to do again.
    async fn wait_for_children(&self, member: &Member) -> bool {
        let Some(handle) = member.live().handle.clone() else { return false };
        // In this order: a child reports before it counts as finished.
        let waits = || !self.active_children(&member.id).is_empty();
        if !waits() {
            return handle.is_busy();
        }
        if handle.is_busy() {
            return true;
        }
        handle.send(AgentCommand::Pause);
        {
            let mut live = member.live();
            live.slot = None;
            live.held = true;
        }
        self.set_state(member, AgentState::Waiting, "for its agents");
        while waits() && !handle.is_busy() {
            member.wake.notified().await;
        }
        self.go_on_after_waiting(member).await;
        handle.is_busy()
    }

    async fn go_on_after_waiting(&self, member: &Member) {
        while member.live().held {
            if member.live().paused {
                member.wake.notified().await;
            }
            self.go_on(member).await;
        }
    }

    /// Has another agent look at the work. Returns the problems it found.
    async fn check(
        &self,
        member: &Arc<Member>,
        copy: &Copy,
        changes: &[FileChange],
        text: &str,
    ) -> Result<Option<String>, String> {
        let role = self.options().roles.get("verify").cloned().ok_or("There is no role called verify.")?;
        let role = Role { access: Access::Scratch, ..role };
        let id = (1..)
            .map(|number| AgentId::new(&format!("{}-check-{number}", member.id)))
            .find(|id| self.member(id).is_none())
            .ok_or("There is no free name for the check.")?;
        let list = changes.iter().map(|change| describe_change(copy, change)).collect::<Vec<_>>().join("\n");
        let brief = Brief {
            parent: member.id.clone(),
            depth: member.brief.depth + 1,
            role: role.name.clone(),
            task: report::check(&member.brief.task, text, &list, &copy.base),
            depends_on: Vec::new(),
            group: None,
            background: false,
            verify: false,
            checks: Some(member.id.clone()),
            model: None,
            budget: None,
        };
        let checker = Member::new(id, brief, role, false, member.live().budgets.clone());
        checker.live().awaited = true;
        self.set_state(member, AgentState::Checking, &format!("by {}", checker.id));
        self.add(checker.clone());
        self.launch(checker.clone());
        member.live().slot = None;
        let report = checker.finished().await;
        self.take_slot(member, true).await;
        let judged = checker.live().said.is_some();
        match (report.state, judged) {
            (AgentState::Done, _) => Ok(None),
            (_, true) => Ok(Some(report.text)),
            _ => Err(format!("{text}\n\nBut it could not be checked: {}", report.text)),
        }
    }

    /// Ends the turn of an agent that was stopped.
    async fn halt(&self, member: &Member, events: &mut Events) {
        member.live().in_turn = false;
        let Some(handle) = member.live().handle.clone() else { return };
        // What is left to say to it waits until somebody wants it to go on.
        handle.send(AgentCommand::Pause);
        member.live().held = true;
        if !handle.is_working() {
            return;
        }
        handle.send(AgentCommand::Interrupt);
        let ended = async {
            while let Some(envelope) = events.recv().await {
                follow(member, &envelope.event);
                if matches!(envelope.event, AgentEvent::TurnFinished { .. }) {
                    return;
                }
            }
        };
        let _ = timeout(Duration::from_secs(10), ended).await;
    }

    /// Removes the copy, or keeps the work in it when it wasn't merged. Returns
    /// where it is kept.
    async fn put_away(&self, member: &Member, state: AgentState) -> Option<String> {
        let copy = member.live().copy.clone()?;
        let done = state == AgentState::Done || member.role.access == Access::Scratch;
        if done {
            member.live().copy = None;
        }
        let git = self.0.git.clone().lock_owned().await;
        let name = self.kept_as(&member.id);
        let kept = blocking(move || {
            let _git = git;
            if done {
                copy.remove();
                return Ok(None);
            }
            Ok(copy.keep(&name))
        });
        kept.await.ok().flatten()
    }
}

/// Keeps track of what a screen or a report wants to know.
fn follow(member: &Member, event: &AgentEvent) {
    match event {
        AgentEvent::Appended { message: Message::Assistant(message), .. } if !message.text.trim().is_empty() => {
            message.text.trim().clone_into(&mut member.live().latest);
        }
        AgentEvent::UsageChanged { total, cost, .. } => {
            let mut live = member.live();
            (live.usage, live.cost) = (*total, *cost);
        }
        _ => {}
    }
}

/// Counts several changes of the same file as one.
fn add_changes(all: &mut Vec<FileChange>, new: &[FileChange]) {
    for change in new {
        match all.iter_mut().find(|known| known.path == change.path) {
            Some(known) => {
                known.added += change.added;
                known.removed += change.removed;
                known.diff = format!("{}\n{}", known.diff, change.diff);
            }
            None => all.push(change.clone()),
        }
    }
}

fn describe_change(copy: &Copy, change: &FileChange) -> String {
    let kind = match change.kind {
        ChangeKind::Created => "new",
        ChangeKind::Deleted => "deleted",
        _ => "changed",
    };
    format!("- {} ({kind}, +{} -{})", copy.name(&change.path), change.added, change.removed)
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|_| Err("KosmoKrator hit an internal error.".to_owned()))
}
