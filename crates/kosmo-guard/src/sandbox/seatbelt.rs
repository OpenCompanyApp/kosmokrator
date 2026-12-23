//! The profile for macOS' own sandbox.

use std::{fmt::Write, path::Path};

use super::Policy;

/// Later rules win over earlier ones.
pub(super) fn profile(policy: &Policy) -> String {
    let mut profile = String::from(
        "(version 1)\n(allow default)\n\
         (deny file-write*)\n\
         (allow file-write* (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/tty\") \
         (literal \"/dev/ptmx\") (regex #\"^/dev/ttys[0-9]+$\") (subpath \"/dev/fd\"))\n\
         ; These start programs outside the sandbox.\n\
         (deny appleevent-send)\n(deny lsopen)\n(deny job-creation)\n\
         ; Other programs can't be stopped, or taken over as a debugger does.\n\
         (deny signal)\n(allow signal (target same-sandbox))\n(deny mach-priv-task-port)\n",
    );
    for folder in &policy.writable {
        let _ = writeln!(profile, "(allow file-write* (subpath {}))", quote(folder));
    }
    for path in &policy.protected {
        let _ = writeln!(profile, "(deny file-write* (subpath {}))", quote(path));
        // Nor may their folder be moved away and replaced.
        if let Some(folder) = path.parent().filter(|folder| folder.ends_with(".git")) {
            let _ = writeln!(profile, "(deny file-write-unlink (literal {}))", quote(folder));
        }
    }
    for path in &policy.hidden {
        let _ = writeln!(profile, "(deny file-read* file-write* (subpath {}))", quote(path));
    }
    if !policy.network {
        // A connection that goes out has no local address yet, and then counts as local. So only what comes in may
        // be allowed by its local address.
        profile.push_str(
            "(deny network*)\n\
             (allow network-bind network-inbound (local ip \"localhost:*\"))\n\
             (allow network-outbound (remote ip \"localhost:*\"))\n",
        );
    }
    // Sockets lead to programs outside the sandbox, whatever the rules for files and the network say.
    profile.push_str("(deny network* (subpath \"/\"))\n");
    if policy.network {
        // Looks up names.
        profile.push_str("(allow network-outbound (literal \"/private/var/run/mDNSResponder\"))\n");
    }
    for folder in &policy.writable {
        let _ = writeln!(profile, "(allow network* (subpath {}))", quote(folder));
    }
    for path in &policy.hidden {
        let _ = writeln!(profile, "(deny network* (subpath {}))", quote(path));
    }
    profile
}

fn quote(path: &Path) -> String {
    format!("\"{}\"", path.display().to_string().replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denies_after_allowing() {
        let policy = Policy {
            writable: vec!["/p".into()],
            protected: vec!["/p/.git/hooks".into()],
            hidden: vec!["/home/a \"b\"/.ssh".into()],
            network: false,
            cache: None,
        };
        let profile = profile(&policy);
        let position = |text: &str| profile.find(text).unwrap_or_else(|| panic!("{text} is missing in {profile}"));
        assert!(position("(deny file-write*)") < position("(allow file-write* (subpath \"/p\"))"));
        assert!(position("(allow file-write* (subpath \"/p\"))") < position("(subpath \"/p/.git/hooks\")"));
        position("(deny file-write-unlink (literal \"/p/.git\"))");
        position("(subpath \"/home/a \\\"b\\\"/.ssh\")");
        assert!(position("(deny network*)") < position("(allow network-bind"));
        assert!(!profile.contains("(allow network* (local"), "that allows every connection");
        assert!(position("(allow network* (subpath \"/p\"))") < position("(deny network* (subpath \"/home/a"));
    }
}
