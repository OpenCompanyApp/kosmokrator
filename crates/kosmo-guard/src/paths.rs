//! Paths that need protection, whatever the project settings say.

use std::path::{Component, Path, PathBuf};

/// Files with secrets: not read and not written.
const SECRET: [&str; 13] = [
    ".env",
    ".env.*",
    "*.env",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "*.keystore",
    "id_rsa*",
    "id_ed25519*",
    "id_ecdsa*",
    ".git-credentials",
    ".netrc",
];

/// Look like secrets but are meant to be shared.
const PUBLIC: [&str; 7] =
    [".env.example", ".env.sample", ".env.dist", ".env.template", ".env.*.example", "*.pub", "example.env"];

/// Files that make other programs run something: not written.
const PROTECTED: [&str; 3] = [".git", ".git/*", "trusted-projects.json"];

/// Places in the home folder with credentials, keys and private data.
pub(crate) const PRIVATE_HOME: [&str; 36] = [
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    ".password-store",
    ".vault-token",
    ".terraform.d",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".gem/credentials",
    ".composer/auth.json",
    ".config/composer/auth.json",
    ".config/gh",
    ".config/gcloud",
    ".config/op",
    ".config/git/credentials",
    ".config/anthropic",
    ".config/BraveSoftware",
    ".config/chromium",
    ".config/google-chrome",
    ".mozilla",
    ".zen",
    ".thunderbird",
    ".local/share/keyrings",
    ".claude",
    ".codex",
    ".bash_history",
    ".zsh_history",
    "Library/Keychains",
    "Library/Application Support/Google/Chrome",
];

#[derive(Debug, Clone, Default)]
pub struct Protection {
    /// Patterns from the user's settings, on top of the built-in ones.
    pub extra: Vec<String>,
    /// Places nothing should look into.
    pub private: Vec<PathBuf>,
}

impl Protection {
    pub fn new(home: Option<&Path>, extra: Vec<String>) -> Self {
        let private = home.map(|home| PRIVATE_HOME.iter().map(|name| home.join(name)).collect()).unwrap_or_default();
        Self { extra, private }
    }

    /// Whether the content of the file must stay out of the conversation.
    pub fn is_secret(&self, path: &Path) -> bool {
        self.forms(path).iter().any(|path| {
            self.private.iter().any(|place| path.starts_with(place))
                || self.extra.iter().any(|pattern| matches(pattern, path))
                || (SECRET.iter().any(|pattern| matches(pattern, path))
                    && !PUBLIC.iter().any(|pattern| matches(pattern, path)))
        })
    }

    pub fn is_protected(&self, path: &Path) -> bool {
        self.is_secret(path)
            || self.forms(path).iter().any(|path| PROTECTED.iter().any(|pattern| matches(pattern, path)))
    }

    /// The path as written and where it really leads.
    fn forms(&self, path: &Path) -> Vec<PathBuf> {
        let mut forms = vec![normalize(path)];
        if let Some(real) = real_path(path).filter(|real| *real != forms[0]) {
            forms.push(real);
        }
        forms
    }
}

/// Removes `.` and `..` without touching the file system.
pub(crate) fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            part => result.push(part),
        }
    }
    result
}

/// Where a path leads after following links, also when its end doesn't exist
/// yet. `None` when that can't be known, as for a link to nowhere.
pub fn real_path(path: &Path) -> Option<PathBuf> {
    let mut existing = path;
    let mut missing = Vec::new();
    loop {
        match existing.canonicalize() {
            Ok(mut real) => {
                real.extend(missing.iter().rev());
                return Some(real);
            }
            Err(_) if existing.is_symlink() => return None,
            Err(_) => {
                missing.push(existing.file_name()?);
                existing = existing.parent()?;
            }
        }
    }
}

/// Matches a pattern against the end of a path. `*` also matches `/`, so
/// `.git/*` covers everything in any `.git` folder.
fn matches(pattern: &str, path: &Path) -> bool {
    let pattern = pattern.strip_prefix("**/").unwrap_or(pattern);
    let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
    if pattern.starts_with('/') {
        return glob(pattern, &path.to_string_lossy());
    }
    (0..parts.len()).any(|start| glob(pattern, &parts[start..].join("/")))
}

/// Simple wildcards: `*` for anything, `?` for one character. Ignores case,
/// because some file systems do.
pub(crate) fn glob(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let text: Vec<char> = text.to_lowercase().chars().collect();
    let (mut p, mut t) = (0, 0);
    let mut retry: Option<(usize, usize)> = None;
    while t < text.len() {
        if pattern.get(p) == Some(&'*') {
            retry = Some((p, t));
            p += 1;
        } else if pattern.get(p).is_some_and(|c| *c == '?' || *c == text[t]) {
            p += 1;
            t += 1;
        } else if let Some((star, from)) = retry {
            p = star + 1;
            t = from + 1;
            retry = Some((star, t));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::symlink};

    use super::*;

    #[test]
    fn wildcards() {
        for (pattern, text, expected) in [
            ("*.env", "prod.env", true),
            ("*.env", ".environment", false),
            ("a*b*c", "a__b__b_c", true),
            ("a*b*c", "a__c__b", false),
            ("?.x", "é.x", true),
            ("ID_RSA*", "id_rsa.old", true),
            ("*", "", true),
        ] {
            assert_eq!(glob(pattern, text), expected, "{pattern} {text}");
        }
    }

    #[test]
    fn protects_secrets_and_git() {
        let protection = Protection::new(Some(Path::new("/home/me")), vec!["private/*".into()]);
        for path in [
            "/p/.env",
            "/p/sub/../.env",
            "/p/.env.local",
            "/p/.ENV",
            "/p/prod.env",
            "/p/server.pem",
            "/p/private/a/b",
            "/home/me/.ssh/config",
            "/home/me/.config/gh/hosts.yml",
        ] {
            assert!(protection.is_secret(Path::new(path)), "{path}");
            assert!(protection.is_protected(Path::new(path)), "{path}");
        }
        for path in ["/p/.env.example", "/p/id_ed25519.pub", "/p/environment.rs", "/p/monkey.rs", "/home/me/.sshx"] {
            assert!(!protection.is_protected(Path::new(path)), "{path}");
        }
        for path in ["/p/.git/hooks/pre-commit", "/p/.git", "/p/vendor/x/.git/config"] {
            assert!(!protection.is_secret(Path::new(path)) && protection.is_protected(Path::new(path)), "{path}");
        }
        assert!(!protection.is_protected(Path::new("/p/.github/workflows/ci.yml")));
    }

    #[test]
    fn follows_links() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::write(root.join(".env"), "").unwrap();
        symlink(root.join(".env"), root.join("harmless")).unwrap();
        symlink(root.join("nowhere"), root.join("dangling")).unwrap();
        symlink(&root, root.join("loop")).unwrap();

        assert!(Protection::default().is_secret(&root.join("harmless")));
        assert_eq!(real_path(&root.join("loop/loop/new/file")), Some(root.join("new/file")));
        assert_eq!(real_path(&root.join("dangling")), None);
        assert_eq!(real_path(&root.join("dangling/x")), None);
    }
}
