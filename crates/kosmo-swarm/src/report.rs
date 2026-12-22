//! What agents tell each other.

use std::fmt::Write as _;

use kosmo_agent::{AgentId, ChangeKind, Report};
use kosmo_llm::Message;

use crate::{Access, Role, swarm::Member};

/// Longer reports are cut, so that many agents don't fill the context of one.
const MAX_REPORT: usize = 16_000;
const MAX_FILES: usize = 40;

pub(crate) const NEW_COPY: &str = "\n\nYour folder is a new copy of the project as it is now. Read files again \
before you change them.";

/// The result of an agent, for the one it worked for.
pub(crate) fn describe(member: &Member, report: &Report) -> String {
    let mut text = format!("{} role=\"{}\" status=\"{}\"", opening(&member.id), member.role.name, report.state.name());
    if let Some(cost) = report.cost {
        let _ = write!(text, " cost=\"${cost:.2}\"");
    }
    let _ = writeln!(text, " time=\"{}\">", duration(report.duration_ms));
    let body = report.text.replace("</agent-report", "<\\/agent-report");
    let end = body.floor_char_boundary(MAX_REPORT);
    text.push_str(&body[..end]);
    if end < body.len() {
        text.push_str("\n[The rest was left out. Ask the agent for details with agent_control.]");
    }
    if !report.changes.is_empty() {
        text.push_str("\n\nChanged files, already merged into your folder:");
        for change in report.changes.iter().take(MAX_FILES) {
            let kind = match change.kind {
                ChangeKind::Created => "new",
                ChangeKind::Deleted => "deleted",
                _ => "changed",
            };
            let _ = write!(text, "\n- {} ({kind}, +{} -{})", change.path.display(), change.added, change.removed);
        }
        if report.changes.len() > MAX_FILES {
            let _ = write!(text, "\n- and {} more", report.changes.len() - MAX_FILES);
        }
    }
    if let Some(name) = &report.unmerged {
        let _ = write!(
            text,
            "\n\nIts changes were not merged. The agent still has them: send it a message with agent_control to let \
             it go on. Git keeps them as {name}; `git diff {name}~1 {name}` shows them."
        );
    }
    text.push_str("\n</agent-report>");
    text
}

fn opening(id: &AgentId) -> String {
    format!("<agent-report id=\"{id}\"")
}

/// How many reports of an agent are in these messages.
pub(crate) fn count<'a>(messages: impl IntoIterator<Item = &'a Message>, id: &AgentId) -> usize {
    let opening = opening(id);
    let texts = messages.into_iter().map(|message| match message {
        Message::Notice { text } => text.matches(&opening).count(),
        Message::ToolResults { results } => results.iter().map(|result| result.output.matches(&opening).count()).sum(),
        _ => 0,
    });
    texts.sum()
}

pub(crate) fn duration(milliseconds: u64) -> String {
    match milliseconds.div_ceil(1000) {
        seconds @ 0..60 => format!("{seconds} s"),
        seconds @ 60..3600 => format!("{} min", seconds.div_ceil(60)),
        seconds => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}

/// The part of the system prompt about being one agent of many.
pub(crate) fn instructions(role: &Role, copied: bool, can_delegate: bool) -> String {
    let mut text = "# Your place\n\nAnother agent started you to do one task and waits for the result. You don't talk \
                    to the user, and nobody answers questions: decide what is sensible yourself and mention it in \
                    your report.\n\n\
                    - When you are done, call `report` once, as your last action. Its text is all the other agent \
                    gets: give the result itself, with paths and facts, without a story of how you got there.\n\
                    - Report `success: false` when you could not do the task, and say why.\n"
        .to_owned();
    if copied {
        text.push_str(
            "- You work in your own copy of the project, a git worktree. The last commit is a snapshot that includes \
             changes the user has not committed; `git diff` shows only yours. ",
        );
        text.push_str(match role.access {
            Access::Scratch => "All your changes are thrown away in the end.\n",
            _ => {
                "Your changes are merged when you report, so leave the files the way they should be. Don't commit, \
                 stash or switch branches, and don't look for the original folder.\n"
            }
        });
    }
    if can_delegate {
        text.push_str(
            "- Do the task yourself. Start agents of your own only for parts that are large and independent.\n",
        );
    }
    let _ = write!(text, "\n# Your role: {}\n\n{}", role.name, role.instructions);
    text
}

pub(crate) fn check(task: &str, result: &str, changes: &str, base: &str) -> String {
    format!(
        "Check the work of another agent. Your folder is a copy of its folder.\n\n# What it was asked to do\n\n{task}\
         \n\n# What it says\n\n{result}\n\n# What it changed\n\n{changes}\n\n`git diff {base} HEAD` shows the \
         differences."
    )
}

pub(crate) fn repair(problems: &str) -> String {
    format!(
        "Another agent checked your work before it is merged. It is not right yet:\n\n{problems}\n\nSolve what is \
         justified, check it, and report again on the whole task. If a problem is none, say why."
    )
}

pub(crate) fn conflict(files: &[String]) -> String {
    format!(
        "While you worked, the project changed in the same places as you did. Your folder now has the project as it \
         is, with your changes. In these files both versions are between conflict markers, the project's above \
         `=======` and yours below; of binary files it is the project's version:\n\n- {}\n\nSolve every conflict so that both changes keep their purpose, check \
         the result, and report again on the whole task.",
        files.join("\n- ")
    )
}

/// Says which agents of the reader are still working after a restart.
pub(crate) fn still_working(ids: &[&str]) -> String {
    format!(
        "KosmoKrator was restarted. These agents of yours go on with their work, and you get their reports as \
         messages: {}.",
        ids.join(", ")
    )
}

/// For an agent whose work was cut short.
pub(crate) const RESTARTED: &str = "KosmoKrator was restarted while you worked. Go on where you stopped. Look at the \
state of the files before you change anything; commands in the background are gone.";
