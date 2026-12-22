use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::front_matter;

/// A way to work that the user can start with `:name`, or a skill that the
/// agent can also choose by itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Recipe {
    pub name: String,
    pub aliases: Vec<String>,
    pub description: String,
    /// What has to be given with it.
    pub input: Option<String>,
    /// What applies when nothing is given.
    pub default: Option<String>,
    /// How it is announced.
    pub emblem: Option<String>,
    pub title: Option<String>,
    text: String,
    /// The file of a skill.
    pub skill: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct Recipes(Vec<Recipe>);

macro_rules! bundled {
    ($($name:literal)*) => { [$(($name, include_str!(concat!("../recipes/", $name, ".md")))),*] };
}

const BUNDLED: [(&str, &str); 22] = bundled! {
    "autopilot" "babysit" "cancel" "consensus" "deepdive" "deepinit" "deslop" "docs" "doctor" "interview" "learner"
    "legion" "ralph" "release" "replay" "research" "review" "team" "trace" "ultraqa" "unleash" "wiki"
};

/// The rest of a recipe, or of a skill, is where the user's words go.
const PLACE: &str = "$ARGUMENTS";

impl Default for Recipes {
    fn default() -> Self {
        Self(BUNDLED.iter().filter_map(|(name, text)| parse(name, text).ok()).collect())
    }
}

impl Recipes {
    /// The bundled recipes, the files `<name>.md` in the first folders and the
    /// skills (`<name>/SKILL.md`) in the second ones. A later one replaces an
    /// earlier one of the same name. Also returns what is wrong with files that
    /// can't be used.
    pub fn load(recipes: &[PathBuf], skills: &[PathBuf]) -> (Self, Vec<String>) {
        let mut all = Self::default();
        let mut problems = Vec::new();
        for path in front_matter::files(recipes) {
            all.add(&path, None, &mut problems);
        }
        for folder in skills {
            let entries = fs::read_dir(folder).into_iter().flatten().flatten();
            let mut found: Vec<PathBuf> = entries.map(|entry| entry.path().join("SKILL.md")).collect();
            found.sort();
            for path in found.into_iter().filter(|path| path.is_file()) {
                all.add(&path, Some(&path), &mut problems);
            }
        }
        (all, problems)
    }

    fn add(&mut self, path: &Path, skill: Option<&Path>, problems: &mut Vec<String>) {
        let named = if skill.is_some() { path.parent() } else { Some(path) };
        let Some(name) = named.and_then(Path::file_stem).and_then(|name| name.to_str()) else { return };
        let recipe = fs::read_to_string(path).map_err(|error| error.to_string()).and_then(|text| parse(name, &text));
        match recipe {
            Ok(mut recipe) => {
                recipe.skill = skill.map(Path::to_owned);
                self.0.retain(|known| known.name != recipe.name);
                self.0.push(recipe);
            }
            Err(problem) => problems.push(format!("{} can't be used: {problem}", path.display())),
        }
    }

    /// Finds a recipe by its name or another name for it.
    pub fn get(&self, name: &str) -> Option<&Recipe> {
        let by_name = self.0.iter().find(|recipe| recipe.name == name);
        by_name.or_else(|| self.0.iter().find(|recipe| recipe.aliases.iter().any(|alias| alias == name)))
    }

    pub fn iter(&self) -> impl Iterator<Item = &Recipe> {
        self.0.iter()
    }

    /// Finds what the user started when this is what the agent was told, with their words.
    pub fn recognize<'a>(&'a self, prompt: &'a str) -> Option<(&'a Recipe, &'a str)> {
        self.0.iter().find_map(|recipe| Some((recipe, recipe.words(prompt)?)))
    }

    /// The part of the system prompt that tells the agent about the skills.
    /// Empty when there are none.
    pub fn skills(&self) -> String {
        let skills = self.0.iter().filter_map(|recipe| Some((recipe, recipe.skill.as_ref()?)));
        let list: String = skills
            .map(|(recipe, path)| format!("\n- {}: {} ({})", recipe.name, recipe.description, path.display()))
            .collect();
        if list.is_empty() {
            return list;
        }
        format!(
            "# Skills\n\nInstructions for certain kinds of work. When the work at hand is one of these, read the file \
             first and follow it. Paths in it start from its folder.\n{list}"
        )
    }
}

impl Recipe {
    /// What to tell the agent when the user starts this with these words.
    pub fn prompt(&self, words: &str) -> Result<String, String> {
        let words = match (words.trim(), &self.default) {
            ("", Some(default)) => default,
            ("", None) if self.skill.is_none() => {
                let input = self.input.as_deref().unwrap_or("a task");
                return Err(format!(":{0} needs {input}: `:{0} …`", self.name));
            }
            (words, _) => words,
        };
        let mut text = self.whole();
        if text.contains(PLACE) {
            text = text.replace(PLACE, words);
        } else if !words.is_empty() {
            text = format!("{text}\n\n{words}");
        }
        Ok(text)
    }

    fn whole(&self) -> String {
        match &self.skill {
            Some(path) => format!("Follow these instructions from {}.\n\n{}", path.display(), self.text),
            None => self.text.clone(),
        }
    }

    /// The words in a prompt that was made from this recipe.
    fn words<'a>(&self, prompt: &'a str) -> Option<&'a str> {
        let whole = self.whole();
        let (before, after) = whole.split_once(PLACE).unwrap_or((&whole, ""));
        // Too little to tell that it is this one.
        if before.len() + after.len() < 12 {
            return None;
        }
        let rest = prompt.strip_prefix(before)?;
        // What comes after the words can contain them again.
        let after = after.split(PLACE).next().unwrap_or_default();
        let words = if after.is_empty() { rest } else { &rest[..rest.find(after)?] };
        Some(words.trim()).map(|words| if Some(words) == self.default.as_deref() { "" } else { words })
    }
}

fn parse(name: &str, text: &str) -> Result<Recipe, String> {
    #[derive(Deserialize)]
    struct Head {
        name: Option<String>,
        description: String,
        #[serde(default)]
        aliases: Vec<String>,
        input: Option<String>,
        default: Option<String>,
        emblem: Option<String>,
        title: Option<String>,
    }
    let (head, text): (Head, _) = front_matter::parse(text)?;
    let name = head.name.unwrap_or_else(|| name.to_owned());
    if name.is_empty() || name.contains(char::is_whitespace) {
        return Err(format!("{name:?} is no good name."));
    }
    Ok(Recipe {
        name,
        aliases: head.aliases,
        description: head.description.split_whitespace().collect::<Vec<_>>().join(" "),
        input: head.input,
        default: head.default,
        emblem: head.emblem,
        title: head.title,
        text: text.to_owned(),
        skill: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_recipes_are_complete() {
        let recipes = Recipes::default();
        assert_eq!(recipes.iter().count(), BUNDLED.len());
        for recipe in recipes.iter() {
            assert!(recipe.input.is_some() != recipe.default.is_some(), "{}", recipe.name);
            assert!(recipe.emblem.is_some() && recipe.title.is_some(), "{}", recipe.name);
            let prompt = recipe.prompt("the words").unwrap();
            assert_eq!(prompt.matches("the words").count(), 1, "{}", recipe.name);
            let (known, words) = recipes.recognize(&prompt).unwrap();
            assert_eq!((known.name.as_str(), words), (recipe.name.as_str(), "the words"));
        }
        assert_eq!(recipes.get("swarm").unwrap().name, "unleash");
        assert!(recipes.get("legion").unwrap().prompt(" ").unwrap_err().contains("needs a task"));
        assert!(recipes.get("review").unwrap().prompt("").unwrap().contains("not committed"));
        let usual = recipes.get("review").unwrap().prompt("").unwrap();
        assert_eq!(recipes.recognize(&usual).unwrap().1, "");
        assert_eq!(recipes.recognize("Review these changes"), None);
        assert_eq!(recipes.skills(), "");
    }

    #[test]
    fn own_recipes_and_skills_are_added() {
        let folder = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = folder.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write("recipes/legion.md", "---\ndescription: mine\n---\nTwo minds for: $ARGUMENTS");
        write("recipes/bad.md", "nothing");
        write("skills/deploy/SKILL.md", "---\nname: deploy\ndescription: >\n  How to\n  deploy\n---\nPush it.");
        write("skills/empty/other.md", "");
        let (recipes, problems) = Recipes::load(&[folder.path().join("recipes")], &[folder.path().join("skills")]);
        assert_eq!(recipes.get("legion").unwrap().prompt("x").unwrap(), "Two minds for: x");
        assert_eq!(problems.len(), 1);
        let deploy = recipes.get("deploy").unwrap();
        assert!(deploy.prompt("").unwrap().ends_with("Push it."));
        let prompt = deploy.prompt("to test").unwrap();
        assert!(prompt.ends_with("Push it.\n\nto test"));
        assert_eq!(recipes.recognize(&prompt).unwrap().1, "to test");
        assert!(recipes.skills().contains("- deploy: How to deploy ("));
    }
}
