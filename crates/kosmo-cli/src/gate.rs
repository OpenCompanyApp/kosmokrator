//! A first, simple set of permission rules: the project folder is open and
//! everything else needs a yes. The full rules and the sandbox replace it.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use async_trait::async_trait;
use kosmo_agent::{Action, AllowAll, ApprovalRequest, Gate, Verdict};

use crate::args::Access;

pub fn choose(access: Access, project: &Path) -> Arc<dyn Gate> {
    match access {
        Access::Prometheus => Arc::new(AllowAll),
        Access::Project | Access::ReadOnly => Arc::new(ProjectGate {
            project: project.to_owned(),
            read_only: access == Access::ReadOnly,
            allowed: Mutex::default(),
        }),
    }
}

struct ProjectGate {
    project: PathBuf,
    read_only: bool,
    /// What the user allowed for the rest of the session.
    allowed: Mutex<HashSet<String>>,
}

impl ProjectGate {
    fn judge(&self, action: &Action) -> Verdict {
        let ask = |reason: &str| Verdict::Ask { reason: reason.to_owned() };
        match action {
            Action::Read { path } if self.contains(path) => Verdict::Allow,
            Action::Read { .. } => ask("It reads outside the project."),
            _ if self.read_only => Verdict::Deny { reason: "This session is read-only.".to_owned() },
            Action::Write { path } if self.contains(path) => Verdict::Allow,
            Action::Write { .. } => ask("It writes outside the project."),
            Action::Command { .. } => ask("Commands can do anything you can."),
            Action::Network { .. } => ask("It uses the network."),
            Action::External { .. } => ask("It uses an MCP server."),
        }
    }

    /// Whether the path really is in the project, also after following links.
    fn contains(&self, path: &Path) -> bool {
        let mut existing = path;
        loop {
            match existing.canonicalize() {
                Ok(real) => return real.starts_with(&self.project),
                // A link to something that doesn't exist yet can lead anywhere.
                Err(_) if existing.is_symlink() => return false,
                Err(_) => match existing.parent() {
                    Some(parent) => existing = parent,
                    None => return false,
                },
            }
        }
    }

    fn is_allowed(&self, action: &Action) -> bool {
        self.allowed.lock().unwrap_or_else(PoisonError::into_inner).contains(&key(action))
    }
}

fn key(action: &Action) -> String {
    format!("{action:?}")
}

#[async_trait]
impl Gate for ProjectGate {
    async fn check(&self, _: &str, actions: &[Action]) -> Verdict {
        let mut result = Verdict::Allow;
        for action in actions {
            match self.judge(action) {
                Verdict::Allow => {}
                Verdict::Ask { .. } if self.is_allowed(action) => {}
                Verdict::Ask { reason } => result = Verdict::Ask { reason },
                deny @ Verdict::Deny { .. } => return deny,
            }
        }
        result
    }

    fn remember(&self, request: &ApprovalRequest) {
        self.allowed.lock().unwrap_or_else(PoisonError::into_inner).extend(request.actions.iter().map(key));
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[tokio::test]
    async fn only_the_project_is_open() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let project = root.join("project");
        fs::create_dir(&project).unwrap();
        fs::write(root.join("secret"), "").unwrap();
        std::os::unix::fs::symlink(root.join("secret"), project.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("new"), project.join("dangling")).unwrap();

        let gate = choose(Access::Project, &project);
        let read = |path: &str| Action::Read { path: root.join(path) };
        let write = |path: &str| Action::Write { path: root.join(path) };
        assert_eq!(gate.check("", &[read("project/a"), write("project/b/c")]).await, Verdict::Allow);
        for outside in [read("secret"), read("project/link"), write("project/dangling"), write("projects")] {
            assert!(matches!(gate.check("", &[outside]).await, Verdict::Ask { .. }));
        }

        let command = Action::Command { command: "ls".into() };
        let request = ApprovalRequest {
            call_id: String::new(),
            tool: "bash".into(),
            actions: vec![command.clone()],
            reason: String::new(),
        };
        assert!(matches!(gate.check("", std::slice::from_ref(&command)).await, Verdict::Ask { .. }));
        gate.remember(&request);
        assert_eq!(gate.check("", std::slice::from_ref(&command)).await, Verdict::Allow);
        let other = Action::Command { command: "ls -a".into() };
        assert!(matches!(gate.check("", &[command.clone(), other]).await, Verdict::Ask { .. }));

        let gate = choose(Access::ReadOnly, &project);
        assert!(matches!(gate.check("", &[command]).await, Verdict::Deny { .. }));
        assert!(matches!(gate.check("", &[write("project/a")]).await, Verdict::Deny { .. }));
        assert_eq!(gate.check("", &[read("project/a")]).await, Verdict::Allow);
    }
}
