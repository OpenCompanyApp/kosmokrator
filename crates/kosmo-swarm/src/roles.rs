use std::{collections::BTreeMap, fs, path::PathBuf};

use kosmo_llm::Effort;
use serde::Deserialize;

use crate::front_matter;

/// A kind of agent: what it is for, what it may do and how it should work.
#[derive(Debug, Clone, PartialEq)]
pub struct Role {
    pub name: String,
    /// Tells the model that starts agents when to use it.
    pub description: String,
    pub access: Access,
    /// Overrides the usual model for agents.
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub instructions: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// Changes nothing.
    #[default]
    Read,
    /// Works in a copy of the project, and its changes are merged.
    Write,
    /// Works in a copy of the project that is thrown away.
    Scratch,
}

/// The roles that can be used, by name.
#[derive(Debug, Clone)]
pub struct Roles(BTreeMap<String, Role>);

const BUNDLED: [(&str, &str); 4] = [
    ("general", include_str!("../roles/general.md")),
    ("explore", include_str!("../roles/explore.md")),
    ("plan", include_str!("../roles/plan.md")),
    ("verify", include_str!("../roles/verify.md")),
];

impl Default for Roles {
    fn default() -> Self {
        let roles = BUNDLED.iter().filter_map(|(name, text)| Some(((*name).to_owned(), parse(name, text).ok()?)));
        Self(roles.collect())
    }
}

impl Roles {
    /// The bundled roles and the files `<name>.md` in these folders. A later
    /// one replaces an earlier one of the same name. Also returns what is wrong
    /// with files that can't be used.
    pub fn load(folders: &[PathBuf]) -> (Self, Vec<String>) {
        let mut roles = Self::default();
        let mut problems = Vec::new();
        for path in front_matter::files(folders) {
            let Some(name) = path.file_stem().and_then(|name| name.to_str()) else { continue };
            let role = fs::read_to_string(&path).map_err(|error| error.to_string()).and_then(|text| parse(name, &text));
            match role {
                Ok(role) => {
                    roles.0.insert(role.name.clone(), role);
                }
                Err(problem) => problems.push(format!("The role in {} can't be used: {problem}", path.display())),
            }
        }
        (roles, problems)
    }

    pub fn get(&self, name: &str) -> Option<&Role> {
        self.0.get(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Role> {
        self.0.values()
    }
}

fn parse(name: &str, text: &str) -> Result<Role, String> {
    #[derive(Deserialize)]
    struct Head {
        description: String,
        #[serde(default)]
        access: Access,
        model: Option<String>,
        effort: Option<String>,
    }
    let (head, instructions): (Head, _) = front_matter::parse(text)?;
    let effort = head.effort.map(|effort| effort.parse().map_err(|_| format!("there is no effort {effort:?}.")));
    Ok(Role {
        name: name.to_owned(),
        description: head.description.split_whitespace().collect::<Vec<_>>().join(" "),
        access: head.access,
        model: head.model.filter(|model| model != "inherit"),
        effort: effort.transpose()?,
        instructions: instructions.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_roles_add_to_the_bundled_ones() {
        assert_eq!(Roles::default().iter().count(), BUNDLED.len());
        let folder = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| fs::write(folder.path().join(name), text).unwrap();
        write("explore.md", "---\ndescription: mine\neffort: low\n---\nLook.\n");
        write("artist.md", "---\ndescription: |\n  Draws\n  things\naccess: write\nmodel: inherit\n---\nDraw.");
        write("broken.md", "no head");
        write("other.txt", "");
        let (roles, problems) = Roles::load(&[folder.path().to_owned(), "/does/not/exist".into()]);
        let explore = roles.get("explore").unwrap();
        assert_eq!((explore.instructions.as_str(), explore.effort), ("Look.", Some(Effort::Low)));
        let artist = roles.get("artist").unwrap();
        assert_eq!((artist.description.as_str(), artist.access, &artist.model), ("Draws things", Access::Write, &None));
        assert!(problems.len() == 1 && problems[0].contains("broken.md"));
    }
}
