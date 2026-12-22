//! What commands do, and what comes of each dialog.

use kosmo_agent::{AgentCommand, AgentId, InputSource};
use kosmo_llm::Effort;
use kosmo_login::Vault;
use kosmo_tui::{Chord, Event, Key, KeyCode, Ui, widgets::Choice};

use super::{
    Msg,
    commands::{self, COMMANDS},
    crew::Crew,
    dashboard::{Dashboard, Deed},
    desk::{Act, Desk},
    dialogs::{Dialog, ModelId, Purpose},
    errands::Service,
};
use crate::{
    config,
    servers::Servers,
    settings::{self, Kind, SETTINGS},
    text,
};

const SESSIONS: usize = 100;
const LIST_HINT: &str = "Enter chooses · Esc closes";
/// The provider that is used with a ChatGPT account.
const CODEX: &str = "codex";
const PAGE_HINT: &str = "↑ ↓ scroll · Esc closes";

impl Desk {
    pub(super) fn run(&mut self, ui: &mut Ui<Msg>, name: &str, words: &str) {
        let done = match name {
            "help" => {
                self.show_dialog(ui, |ui| Dialog::page(ui, Purpose::Read, "Help", &commands::help(), PAGE_HINT));
                Ok(())
            }
            "new" => {
                self.act(Act::Restart(None));
                Ok(())
            }
            "resume" => self.sessions(ui),
            "model" if words.is_empty() => self.models(ui),
            "model" => self.use_model(ui, None, words),
            "effort" if words.is_empty() => {
                self.efforts(ui);
                Ok(())
            }
            "effort" => self.use_effort(ui, words),
            "agents" => {
                self.dashboard(ui, None);
                Ok(())
            }
            "stop" if words.is_empty() => {
                self.stop_agents(ui);
                Ok(())
            }
            "stop" => {
                self.control(ui, Deed::Stop, &AgentId::new(words));
                Ok(())
            }
            "goal" => {
                self.goal(ui, words);
                Ok(())
            }
            "compact" => {
                self.session.agent.send(AgentCommand::Compact);
                Ok(())
            }
            "memories" => self.memories(ui),
            "settings" => {
                self.settings(ui, 0);
                Ok(())
            }
            "setup" => {
                self.setup(ui);
                Ok(())
            }
            "mcp" => {
                self.servers(ui);
                Ok(())
            }
            "prometheus" => {
                self.prometheus(ui);
                Ok(())
            }
            "usage" => {
                self.usage(ui);
                Ok(())
            }
            "copy" => {
                let answer = self.last_answer().to_owned();
                if answer.is_empty() {
                    self.hint(ui, "There is no answer yet.");
                } else {
                    self.act(Act::Copy(answer));
                    self.hint(ui, "The last answer is in the clipboard, if your terminal allows it.");
                }
                Ok(())
            }
            "editor" => {
                self.edit_outside(ui);
                Ok(())
            }
            "trust" => self.trust(ui),
            "theogony" => {
                self.show_theogony(ui);
                Ok(())
            }
            "quit" => {
                self.act(Act::Quit);
                Ok(())
            }
            name => Err(format!("There is no /{name}.")),
        };
        if let Err(problem) = done {
            self.main.warn(ui, problem);
        }
    }

    /// Commands and recipes in one list.
    pub(super) fn everything(&mut self, ui: &mut Ui<Msg>) {
        let recipes = self.shared.recipes.clone();
        let commands = COMMANDS
            .iter()
            .map(|command| (format!("/{}", command.name), command.help.to_owned(), command.other_names.join(" ")));
        let recipes = recipes.iter().map(|recipe| {
            (format!(":{}", recipe.name), text::one_line(&recipe.description, 200), recipe.aliases.join(" "))
        });
        let (mut names, mut choices) = (Vec::new(), Vec::new());
        for (name, description, keywords) in commands.chain(recipes) {
            choices.push(Choice::new(&name).description(description).keywords(keywords));
            names.push(name);
        }
        let purpose = Purpose::Everything(names);
        self.show_dialog(ui, |ui| Dialog::list(ui, purpose, "What do you want to do?", choices, None, LIST_HINT));
    }

    // The swarm

    pub(super) fn dashboard(&mut self, ui: &mut Ui<Msg>, selected: Option<AgentId>) {
        let dashboard = Dashboard::new(self.shared.crew.clone(), selected);
        self.show_dialog(ui, |ui| Dialog::agents(ui, dashboard));
    }

    pub(super) fn control(&mut self, ui: &mut Ui<Msg>, deed: Deed, agent: &AgentId) {
        let crew = self.shared.crew.borrow();
        let Some((state, brief)) = crew.get(agent).map(|mate| (mate.state, text::one_line(&mate.brief.task, 100)))
        else {
            drop(crew);
            return self.hint(ui, format!("There is no agent {agent}."));
        };
        drop(crew);
        let swarm = &self.session.swarm;
        match deed {
            Deed::Message => {
                let (purpose, title) = (Purpose::Tell(agent.clone()), format!("Tell {agent}"));
                let hint = if state.is_final() { "It starts working again · Esc goes back" } else { &brief };
                self.show_dialog(ui, |ui| Dialog::entry(ui, purpose, &title, "", false, hint));
            }
            Deed::Pause if state.is_final() => self.hint(ui, format!("{agent} has finished.")),
            Deed::Pause if state == kosmo_agent::AgentState::Paused => swarm.resume(agent),
            Deed::Pause => swarm.pause(agent),
            Deed::Stop if state.is_final() => self.hint(ui, format!("{agent} has finished.")),
            Deed::Stop => {
                swarm.stop(agent);
                self.hint(ui, format!("{agent} stops. What it changed is kept in git."));
            }
        }
    }

    pub(super) fn stop_agents(&mut self, ui: &mut Ui<Msg>) {
        let active = Crew::counts(self.shared.crew.borrow().iter()).active();
        if active == 0 {
            return self.hint(ui, "No agents are at work.");
        }
        self.session.swarm.stop_all();
        self.main.note(ui, format!("Stopping {active} {}.", if active == 1 { "agent" } else { "agents" }));
    }

    // Simple ones

    fn goal(&mut self, ui: &mut Ui<Msg>, words: &str) {
        if words.is_empty() && !self.has_goal {
            return self.hint(ui, "Say what to reach: /goal all tests pass");
        }
        let goal = (!words.is_empty()).then(|| words.to_owned());
        self.session.agent.send(AgentCommand::SetGoal(goal));
    }

    fn prometheus(&mut self, ui: &mut Ui<Msg>) {
        let guard = &self.session.workshop.guard;
        if self.session.workshop.read_only {
            return self.hint(ui, "This session can only read.");
        }
        let on = !guard.prometheus();
        guard.set_prometheus(on);
        self.main.note(
            ui,
            if on {
                "⚡ Prometheus is unbound: nothing asks for permission in this session. What is forbidden stays so."
            } else {
                "Prometheus is bound again: work outside of the project's sandbox needs your permission."
            },
        );
    }

    fn usage(&mut self, ui: &mut Ui<Msg>) {
        let (total, cost) = self.spent.total();
        let mut lines = vec![format!("This session: {}", text::usage(&total, cost))];
        if total.cache_read > 0 {
            lines.push(format!("{} of what went in came from the cache.", text::count(total.cache_read)));
        }
        let crew = self.shared.crew.borrow();
        let used = crew.iter().filter(|mate| mate.usage.input + mate.usage.output > 0);
        lines.extend(used.map(|mate| format!("{}: {}", mate.id, text::usage(&mate.usage, mate.cost))));
        drop(crew);
        self.main.note(ui, lines.join("\n"));
    }

    // Models and keys

    fn models(&mut self, ui: &mut Ui<Msg>) -> Result<(), String> {
        let current = self.session.workshop.choice().id();
        let (ids, choices) = self.offers()?;
        let selected = ids.iter().position(|(id, _)| *id == current);
        let hint = "For this session; /settings has the one for new sessions · Esc closes";
        let purpose = Purpose::Model(ids);
        self.show_dialog(ui, |ui| Dialog::list(ui, purpose, "Which model?", choices, selected, hint));
        Ok(())
    }

    fn offers(&self) -> Result<(Vec<ModelId>, Vec<Choice>), String> {
        let offers = self.session.workshop.offers()?.into_iter();
        Ok(offers
            .map(|offer| {
                let choice = Choice::new(offer.label).description(offer.details).keywords(offer.id.clone());
                ((offer.id, offer.ready), choice)
            })
            .unzip())
    }

    fn use_model(&mut self, ui: &mut Ui<Msg>, provider: Option<&str>, model: &str) -> Result<(), String> {
        let model = self.session.workshop.switch(provider, Some(model).filter(|model| !model.is_empty()))?;
        self.session.agent.set_model(model);
        let choice = self.session.workshop.choice();
        self.hint(ui, format!("From now on: {}.", choice.label()));
        if !choice.is_ready() {
            return self.open_up(ui, choice.provider.id);
        }
        Ok(())
    }

    fn efforts(&mut self, ui: &mut Ui<Msg>) {
        let choices = Effort::ALL.iter().map(|effort| Choice::new(effort.as_str())).collect();
        let current = self.session.workshop.effort();
        let selected = Effort::ALL.iter().position(|effort| *effort == current);
        let title = "How hard should the model think?";
        self.show_dialog(ui, |ui| Dialog::list(ui, Purpose::Effort, title, choices, selected, LIST_HINT));
    }

    fn use_effort(&mut self, ui: &mut Ui<Msg>, words: &str) -> Result<(), String> {
        let effort: Effort = words.parse().map_err(|_| {
            let known: Vec<&str> = Effort::ALL.iter().map(|effort| effort.as_str()).collect();
            format!("The effort can be {}.", known.join(", "))
        })?;
        self.session.workshop.set_effort(effort);
        self.session.agent.send(AgentCommand::SetEffort(effort));
        self.hint(ui, format!("From now on it thinks with {} effort.", effort.as_str()));
        Ok(())
    }

    pub(super) fn setup(&mut self, ui: &mut Ui<Msg>) {
        let providers = match self.session.workshop.providers() {
            Ok(providers) => providers,
            Err(problem) => return self.main.warn(ui, problem),
        };
        let current = self.session.workshop.choice().provider.id;
        let selected = providers.iter().position(|(provider, _)| provider.id == current);
        let choices = providers.iter().map(|(provider, ready)| {
            let state = match (*ready, provider.id == CODEX) {
                (false, _) => "",
                (_, true) => "signed in",
                _ => "has a key",
            };
            Choice::new(&provider.label).description(state).keywords(provider.id.clone()).checked(*ready)
        });
        let choices = choices.collect();
        let purpose = Purpose::Provider(providers.into_iter().map(|(provider, _)| provider.id).collect());
        let title = "Which provider do you have a key or an account for?";
        let hint = "Enter goes on to the key or the login · Esc closes";
        self.show_dialog(ui, |ui| Dialog::list(ui, purpose, title, choices, selected, hint));
    }

    /// Asks for the key of a provider, or starts its login.
    fn open_up(&mut self, ui: &mut Ui<Msg>, provider: String) -> Result<(), String> {
        if provider == CODEX {
            return self.log_in(ui, Service::ChatGpt);
        }
        self.ask_key(ui, provider);
        Ok(())
    }

    fn ask_key(&mut self, ui: &mut Ui<Msg>, provider: String) {
        let title = format!("The API key for {provider}");
        let hint = "It is kept in ~/.kosmo/auth.json, which only you can read. An empty line removes it.";
        self.show_dialog(ui, |ui| Dialog::entry(ui, Purpose::Key(provider), &title, "", true, hint));
    }

    fn save_key(&mut self, ui: &mut Ui<Msg>, provider: &str, key: &str) -> Result<(), String> {
        let key = Some(key).filter(|key| !key.is_empty());
        if key.is_some_and(|key| key.contains(char::is_whitespace)) {
            return Err("A key has no spaces in it.".to_owned());
        }
        let workshop = self.session.workshop.clone();
        let saved = Vault::new(&workshop.folders.user).set("keys", provider, key);
        saved.map_err(|error| format!("Can't save the key: {error}."))?;
        if key.is_none() {
            workshop.reload()?;
            self.close_dialog(ui);
            self.hint(ui, format!("The saved key for {provider} is gone."));
            return Ok(());
        }
        self.go_on_with(ui, provider)
    }

    /// There is a key or a login for this provider now, so what waited for it can go on.
    pub(super) fn go_on_with(&mut self, ui: &mut Ui<Msg>, provider: &str) -> Result<(), String> {
        let workshop = self.session.workshop.clone();
        workshop.reload()?;
        // Closing the dialog gives up what was wanted.
        let wanted = self.wanted.take();
        self.close_dialog(ui);
        let current = workshop.choice();
        if let Some(model) = &wanted {
            let (provider, model) = model.split_once('/').unwrap_or((provider, ""));
            return self.use_model(ui, Some(provider), model);
        }
        if current.provider.id == provider {
            // The same model, which works now.
            return self.use_model(ui, Some(provider), &current.model.id);
        }
        if current.is_ready() {
            self.hint(ui, "It is saved. /model shows what it opens.");
            return Ok(());
        }
        self.use_model(ui, Some(provider), "").or_else(|_| self.models(ui))
    }

    // Sessions and memories

    fn sessions(&mut self, ui: &mut Ui<Msg>) -> Result<(), String> {
        let workshop = &self.session.workshop;
        let store = workshop.store.as_ref().ok_or("Sessions are not available.")?;
        let sessions = store.sessions(Some(&workshop.folders.project), SESSIONS);
        let mut sessions = sessions.map_err(|error| format!("Can't read the sessions: {error}."))?;
        sessions.retain(|session| Some(&session.id) != self.session.id.as_ref());
        if sessions.is_empty() {
            self.hint(ui, "This project has no other sessions.");
            return Ok(());
        }
        let choices = sessions.iter().map(|session| {
            let title = Some(text::one_line(&session.title, 60)).filter(|title| !title.is_empty());
            let model = session.model.split_once('/').map_or(session.model.as_str(), |(_, model)| model);
            Choice::new(title.unwrap_or_else(|| "Without a title".to_owned()))
                .description(format!("{} · {model}", text::when(session.updated_ms)))
                .keywords(session.id.clone())
        });
        let choices = choices.collect();
        let purpose = Purpose::Session(sessions.into_iter().map(|session| session.id).collect());
        self.show_dialog(ui, |ui| Dialog::list(ui, purpose, "Which session?", choices, None, LIST_HINT));
        Ok(())
    }

    fn memories(&mut self, ui: &mut Ui<Msg>) -> Result<(), String> {
        let memories = self.session.workshop.memories.as_ref().ok_or("Memories are not available.")?;
        let memories = memories.all().map_err(|error| format!("Can't read the memories: {error}."))?;
        if memories.is_empty() {
            self.hint(ui, "Nothing is remembered yet.");
            return Ok(());
        }
        let choices = memories.iter().map(|memory| {
            let kind = kosmo_store::kind_name(memory.kind);
            Choice::new(text::one_line(&memory.title, 60))
                .description(format!("{kind} · {}", text::one_line(&memory.content, 100)))
        });
        let choices = choices.collect();
        let purpose = Purpose::Memories(memories.iter().map(|memory| memory.id).collect());
        let hint = "Enter shows it in full · Esc closes";
        self.show_dialog(ui, |ui| Dialog::list(ui, purpose, "What is remembered", choices, None, hint));
        Ok(())
    }

    fn memory(&mut self, ui: &mut Ui<Msg>, id: i64) -> Result<(), String> {
        let memories = self.session.workshop.memories.as_ref().ok_or("Memories are not available.")?;
        let memories = memories.all().map_err(|error| format!("Can't read the memories: {error}."))?;
        let memory = memories.into_iter().find(|memory| memory.id == id).ok_or("This memory is gone.")?;
        let origin = memory.session.map_or_else(String::new, |(session, _)| format!(" · from session {session}"));
        let page = format!(
            "{}\n\n*{} · {}{origin}*",
            text::visible(&memory.content),
            kosmo_store::kind_name(memory.kind),
            text::when(memory.confirmed_ms)
        );
        let title = text::one_line(&memory.title, 80);
        let hint = "d forgets it · Esc goes back";
        self.show_dialog(ui, |ui| Dialog::page(ui, Purpose::Memory(id), &title, &page, hint));
        Ok(())
    }

    // Settings

    fn settings(&mut self, ui: &mut Ui<Msg>, selected: usize) {
        let config = self.session.workshop.config();
        let choices = SETTINGS.iter().map(|setting| {
            let value = setting.value(&config).unwrap_or_else(|| setting.default.to_owned());
            Choice::new(format!("{} · {}", setting.group, setting.label))
                .description(format!("{value}  {}", setting.help))
                .keywords(setting.name)
        });
        let choices = choices.collect();
        let hint = "Kept in ~/.kosmo/config.yaml · Enter changes · Esc closes";
        self.show_dialog(ui, |ui| Dialog::list(ui, Purpose::Settings, "Settings", choices, Some(selected), hint));
    }

    fn setting(&mut self, ui: &mut Ui<Msg>, index: usize) -> Result<(), String> {
        let setting = &SETTINGS[index];
        let current = setting.value(&self.session.workshop.config());
        let hint = if setting.now { "Applies right away" } else { "Applies to new sessions" };
        let hint = format!("{hint} · Esc goes back");
        let title = format!("{}: {}", setting.label, setting.help);
        if let Kind::Count(..) | Kind::Number(..) = setting.kind {
            let hint = format!("{hint} · nothing means {}", setting.default);
            let text = current.unwrap_or_default();
            self.show_dialog(ui, |ui| Dialog::entry(ui, Purpose::Value(index), &title, &text, false, &hint));
            return Ok(());
        }
        let mut choices = vec![Choice::new("Default").description(setting.default)];
        let mut values = vec![String::new()];
        if setting.kind == Kind::Model {
            let (ids, offers) = self.offers()?;
            values.extend(ids.into_iter().map(|(id, _)| id));
            choices.extend(offers);
        } else {
            values.extend(setting.options().into_iter().map(str::to_owned));
            choices.extend(setting.options().into_iter().map(Choice::new));
        }
        let selected = current.and_then(|current| values.iter().position(|value| *value == current)).unwrap_or(0);
        let purpose = Purpose::Option(index, values);
        self.show_dialog(ui, |ui| Dialog::list(ui, purpose, &title, choices, Some(selected), &hint));
        Ok(())
    }

    fn change(&mut self, ui: &mut Ui<Msg>, index: usize, value: &str) -> Result<(), String> {
        let setting = &SETTINGS[index];
        let workshop = self.session.workshop.clone();
        settings::save(&workshop.folders.user, &setting.changes(value)?)?;
        workshop.reload()?;
        self.look(ui);
        if setting.name == "agent.reasoning_effort" {
            self.use_effort(ui, workshop.config().effort().unwrap_or(Effort::High).as_str())?;
        }
        self.settings(ui, index);
        // The project can have its own opinion.
        let wanted = Some(value.trim()).filter(|value| !value.is_empty());
        if setting.value(&workshop.config()).as_deref() != wanted && !matches!(setting.kind, Kind::Number(..)) {
            self.hint(ui, "It is saved, but this project's config file says something else.");
        }
        Ok(())
    }

    fn trust(&mut self, ui: &mut Ui<Msg>) -> Result<(), String> {
        let folders = &self.session.workshop.folders;
        let trust = folders.trust();
        let mut files = config::reviews(&folders.places())?;
        files.retain(|file| !file.settings.is_empty() && !trust.is_trusted(&file.folder, &file.content));
        let servers = Servers::find(folders);
        let waiting: Vec<_> = servers.waiting().collect();
        if files.is_empty() && waiting.is_empty() {
            self.hint(ui, "There is nothing to trust here: no config file of this project waits for it.");
            return Ok(());
        }
        let mut page = "Only trust files whose author you trust. They can change what needs your permission, where \
                        your keys are sent and which programs start.\n"
            .to_owned();
        for file in files {
            let settings: Vec<String> = file.settings.iter().map(|name| format!("`{}`", text::visible(name))).collect();
            // Longer than any fence in the file itself.
            let content = text::visible(&String::from_utf8_lossy(&file.content));
            let fence = "`".repeat(content.split(|c| c != '`').map(str::len).max().unwrap_or(0).max(2) + 1);
            let path = text::path(&file.path, &folders.project);
            page += &format!("\n## {path}\n\nWaits: {}\n\n{fence}yaml\n{content}\n{fence}\n", settings.join(", "));
        }
        for server in waiting {
            let path = text::path(&server.path, &folders.project);
            let content = serde_json::to_string_pretty(&server.definition.to_json()).unwrap_or_default();
            let content: String = text::visible(&content).lines().map(|line| format!("    {line}\n")).collect();
            let name = text::one_line(&server.definition.name, 100).replace('`', "'");
            page += &format!("\n## {path}\n\nThe MCP server `{name}`:\n\n{content}");
        }
        let hint = "t trusts all of this and starts the session again · Esc closes";
        self.show_dialog(ui, |ui| Dialog::page(ui, Purpose::Trust, "Trust this project?", &page, hint));
        Ok(())
    }

    fn give_trust(&mut self) -> Result<(), String> {
        let folders = &self.session.workshop.folders;
        let trust = folders.trust();
        let failed = |error| format!("Can't save this: {error}.");
        for file in config::reviews(&folders.places())? {
            trust.trust(&file.folder, &file.content).map_err(failed)?;
        }
        for server in Servers::find(folders).waiting() {
            let definition = &server.definition;
            trust.trust_server(&folders.project, &definition.name, definition.fingerprint()).map_err(failed)?;
        }
        let session = self.saved_session().map(str::to_owned);
        self.act(Act::Restart(session));
        Ok(())
    }

    // Dialogs

    /// Closes a dialog, or goes back to the one it came from.
    pub(super) fn leave_dialog(&mut self, ui: &mut Ui<Msg>) {
        let purpose = self.dialog.as_ref().map(|dialog| dialog.purpose.clone());
        self.close_dialog(ui);
        match purpose {
            Some(Purpose::Option(index, _) | Purpose::Value(index)) => self.settings(ui, index),
            Some(Purpose::Memory(_)) => drop(self.memories(ui)),
            Some(Purpose::Tell(agent)) => self.dashboard(ui, Some(agent)),
            Some(Purpose::Key(_) | Purpose::Provider(_)) => self.wanted = None,
            Some(Purpose::Server(_)) => self.servers(ui),
            Some(Purpose::Visit(service)) => {
                self.wanted = None;
                self.errands.give_up();
                if let Service::Server(_) = service {
                    self.servers(ui);
                }
            }
            _ => {}
        }
    }

    /// A key that nothing in the dialog used.
    pub(super) fn dialog_key(&mut self, ui: &mut Ui<Msg>, key: &Key, event: &Event) {
        let Some(dialog) = &self.dialog else { return };
        if let Some(select) = dialog.select() {
            ui.offer(select, event);
            for message in ui.take_messages() {
                self.message(ui, message);
            }
            return;
        }
        let Some(scroll) = dialog.scroll() else { return };
        let is = |code| key.is(Chord::key(code));
        match key.text {
            Some('d') if matches!(dialog.purpose, Purpose::Memory(_)) => return self.forget(ui),
            Some('t') if dialog.purpose == Purpose::Trust => {
                self.close_dialog(ui);
                if let Err(problem) = self.give_trust() {
                    self.main.warn(ui, problem);
                }
                return;
            }
            Some(letter) => {
                if let Purpose::Server(name) = dialog.purpose.clone()
                    && self.server_key(ui, &name, letter)
                {
                    return;
                }
            }
            _ => {}
        }
        if is(KeyCode::Up) || key.text == Some('k') {
            ui.scroll_by(scroll, -1);
        } else if is(KeyCode::Down) || key.text == Some('j') {
            ui.scroll_by(scroll, 1);
        } else if is(KeyCode::PageUp) {
            ui.scroll_pages(scroll, -1);
        } else if is(KeyCode::PageDown) || key.text == Some(' ') {
            ui.scroll_pages(scroll, 1);
        } else if is(KeyCode::Home) {
            ui.scroll_by(scroll, isize::MIN / 2);
        } else if is(KeyCode::End) {
            ui.scroll_to_end(scroll);
        } else if is(KeyCode::Enter) {
            self.leave_dialog(ui);
        }
    }

    fn forget(&mut self, ui: &mut Ui<Msg>) {
        let Some(Purpose::Memory(id)) = self.dialog.as_ref().map(|dialog| dialog.purpose.clone()) else { return };
        let forgotten = self.session.workshop.memories.as_ref().map(|memories| memories.forget(id));
        self.leave_dialog(ui);
        match forgotten {
            Some(Err(error)) => self.hint(ui, format!("Can't forget it: {error}.")),
            _ => self.hint(ui, "It is forgotten."),
        }
    }

    /// The user chose something from a list.
    pub(super) fn pick(&mut self, ui: &mut Ui<Msg>, index: usize) {
        let Some(purpose) = self.dialog.as_ref().map(|dialog| dialog.purpose.clone()) else { return };
        let done = match purpose {
            Purpose::Everything(names) => {
                let Some(name) = names.get(index) else { return };
                self.close_dialog(ui);
                match name.strip_prefix('/').and_then(commands::find) {
                    Some(command) if command.words.is_empty() => self.run(ui, command.name, ""),
                    _ => self.set_text(ui, &format!("{name} ")),
                }
                Ok(())
            }
            Purpose::Model(models) => {
                let Some((id, ready)) = models.get(index).cloned() else { return };
                self.close_dialog(ui);
                let (provider, model) = id.split_once('/').unwrap_or_default();
                if ready {
                    self.use_model(ui, Some(provider), model)
                } else {
                    self.wanted = Some(id.clone());
                    self.open_up(ui, provider.to_owned())
                }
            }
            Purpose::Effort => {
                self.close_dialog(ui);
                self.use_effort(ui, Effort::ALL.get(index).map_or("", |effort| effort.as_str()))
            }
            Purpose::Session(ids) => {
                self.act(Act::Restart(ids.get(index).cloned()));
                Ok(())
            }
            Purpose::Settings => self.setting(ui, index),
            Purpose::Option(setting, values) => self.change(ui, setting, values.get(index).map_or("", String::as_str)),
            Purpose::Memories(ids) => ids.get(index).map_or(Ok(()), |id| self.memory(ui, *id)),
            Purpose::Provider(ids) => ids.get(index).map_or(Ok(()), |id| self.open_up(ui, id.clone())),
            Purpose::Servers(names) => names.get(index).map_or(Ok(()), |name| self.server(ui, name)),
            _ => Ok(()),
        };
        if let Err(problem) = done {
            self.close_dialog(ui);
            self.main.warn(ui, problem);
        }
    }

    /// The user entered something in a dialog.
    pub(super) fn entered(&mut self, ui: &mut Ui<Msg>, entry: &str) {
        let entry = entry.trim();
        let done = match self.dialog.as_ref().map(|dialog| dialog.purpose.clone()) {
            Some(Purpose::Value(index)) => self.change(ui, index, entry),
            Some(Purpose::Key(provider)) => self.save_key(ui, &provider, entry),
            Some(Purpose::Visit(_)) => self.paste(ui, entry),
            Some(Purpose::Tell(agent)) => {
                if !entry.is_empty()
                    && let Err(problem) = self.session.swarm.message(&agent, entry, InputSource::Terminal)
                {
                    self.hint(ui, problem);
                }
                self.dashboard(ui, Some(agent));
                Ok(())
            }
            _ => Ok(()),
        };
        if let (Err(problem), Some(dialog)) = (done, &self.dialog) {
            dialog.complain(ui, &problem);
        }
    }
}
