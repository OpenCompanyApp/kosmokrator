//! The terminal interface.

mod actions;
mod ask;
mod banner;
mod block;
mod canvas;
mod cards;
mod commands;
mod composer;
mod crew;
mod dashboard;
mod desk;
mod dialogs;
mod diff;
mod dock;
mod errands;
mod theme;
mod theogony;
mod transcript;

use std::{
    env, fs, io, mem,
    path::{Path, PathBuf},
    process::{self, Command},
    sync::Arc,
    thread,
};

use kosmo_agent::{AgentCommand, AgentId, Envelope};
use kosmo_login::files;
use kosmo_tui::{App, Mode, Step};
use tokio::sync::mpsc::{self, UnboundedSender};

use crate::{session::Session, signals::Signals};
use dashboard::Deed;
use desk::{Act, Desk};

pub use crew::subject;
pub use desk::Options;
pub use theme::tool as tool_label;

/// What widgets tell the interface.
#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    /// The user sent what they wrote.
    Submit(String),
    /// The text to send changed.
    Typed,
    /// Show what this agent does.
    Open(AgentId),
    /// Back to the main agent.
    Back,
    Dashboard,
    Do(Deed, AgentId),
    StopAll,
    /// The answer to what an agent asked.
    Resolve(AgentCommand),
    /// The same in the user's own words.
    Words(String),
    /// In a dialog: what the list is filtered by, what was chosen, what was entered.
    Filter(String),
    Pick(usize),
    Entered(String),
}

/// How the interface ended.
pub enum Exit {
    Code(i32),
    /// Start again with this session, or with a new one that goes on with the same model.
    Restart {
        session: Option<String>,
        model: String,
        effort: String,
    },
}

/// Files that are offered after `@`. Nobody finds anything among more.
const MAX_FILES: usize = 20_000;
/// Events that are taken in before the screen gets its turn.
const BATCH: usize = 256;

/// Runs the interface until the user leaves.
pub async fn run(session: Session, options: Options) -> Result<Exit, String> {
    let failed = |error: io::Error| format!("Can't use the terminal: {error}.");
    let mut signals = Signals::listen().map_err(failed)?;
    let mode = if options.inline { Mode::Inline } else { Mode::Fullscreen };
    let mut app = App::open(mode, theme::sheet(false)).map_err(failed)?;
    let ended = converse(&mut app, session, options, &mut signals).await;
    let (exit, saved) = ended.map_err(failed)?;
    // The terminal may be gone by now.
    let _ = app.finish();
    if let (Exit::Code(_), Some(session)) = (&exit, saved) {
        println!("Go on with this session: kosmo --session {session}");
    }
    Ok(exit)
}

async fn converse(
    app: &mut App<Msg>,
    mut session: Session,
    options: Options,
    signals: &mut Signals,
) -> io::Result<(Exit, Option<String>)> {
    // The desk gets one that never says anything.
    let mut events = mem::replace(&mut session.events, mpsc::unbounded_channel().1);
    let folder = session.workshop.folders.current.clone();
    let user_folder = session.workshop.folders.user.clone();
    let (found, mut files) = mpsc::unbounded_channel();
    let (news, mut told) = mpsc::unbounded_channel();
    let mut desk = Desk::new(&mut app.ui, session, options, news);
    loop {
        for act in desk.acts() {
            match act {
                Act::Bell => app.terminal().bell()?,
                Act::Title(title) => app.terminal().set_title(&title)?,
                Act::Copy(text) => app.terminal().copy(&text)?,
                Act::Editor(text) => match app.outside(|| edit(&user_folder, &text))? {
                    Ok(text) => desk.set_text(&mut app.ui, &text),
                    Err(problem) => desk.say(&mut app.ui, &problem),
                },
                Act::Redraw => app.redraw(),
                Act::Stop => app.stop().await?,
                Act::Scan => scan(folder.clone(), found.clone()),
                Act::Quit => return Ok((Exit::Code(0), desk.saved_session().map(str::to_owned))),
                Act::Restart(session) => return Ok((desk.restart(session), None)),
            }
        }
        let wake = desk.wake();
        let sleep = async {
            match wake {
                Some(wake) => tokio::time::sleep_until(wake.into()).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            step = app.next() => match step? {
                Step::Message(message) => desk.message(&mut app.ui, message),
                Step::Event(event) => desk.event(&mut app.ui, &event),
                Step::Closed => return Ok((Exit::Code(1), None)),
            },
            Some(envelope) = events.recv() => {
                let mut batch: Vec<Arc<Envelope>> = vec![envelope];
                while batch.len() < BATCH && let Ok(envelope) = events.try_recv() {
                    batch.push(envelope);
                }
                desk.take(&mut app.ui, &batch);
            }
            Some(files) = files.recv() => desk.set_files(&mut app.ui, files),
            Some(news) = told.recv() => desk.told(&mut app.ui, news),
            code = signals.next() => return Ok((Exit::Code(code), desk.saved_session().map(str::to_owned))),
            () = sleep => desk.tick(&mut app.ui),
        }
    }
}

/// Lets the user write in their own editor.
fn edit(user_folder: &Path, text: &str) -> Result<String, String> {
    let editor = ["VISUAL", "EDITOR"].into_iter().find_map(|name| env::var(name).ok().filter(|name| !name.is_empty()));
    let editor = editor.unwrap_or_else(|| "vi".to_owned());
    let path = user_folder.join(format!("message-{}.md", process::id()));
    let failed = |error: io::Error| format!("Can't open {editor}: {error}.");
    files::replace(&path, text.as_bytes()).map_err(failed)?;
    // The setting can have arguments, such as `code --wait`.
    let status = Command::new("sh").arg("-c").arg(format!("{editor} \"$1\"")).arg("sh").arg(&path).status();
    let text = fs::read_to_string(&path);
    let _ = fs::remove_file(&path);
    match status.map_err(failed)? {
        status if status.success() => Ok(text.map_err(failed)?.trim_end().to_owned()),
        _ => Err(format!("{editor} failed, so the text stays as it was.")),
    }
}

/// Finds the files of the project on a thread of its own, leaving out what git ignores.
fn scan(folder: PathBuf, found: UnboundedSender<Vec<String>>) {
    thread::spawn(move || {
        let mut walk = ignore::WalkBuilder::new(&folder);
        walk.hidden(false).filter_entry(|entry| entry.file_name() != ".git").sort_by_file_name(Ord::cmp);
        let files = walk.build().filter_map(Result::ok).filter(|entry| entry.file_type().is_some_and(|t| t.is_file()));
        let files = files.filter_map(|entry| Some(entry.path().strip_prefix(&folder).ok()?.to_str()?.to_owned()));
        // Without spaces, as those end what is mentioned.
        let files = files.filter(|path| !path.contains(char::is_whitespace)).take(MAX_FILES).collect();
        let _ = found.send(files);
    });
}
