//! Text files that start with a few settings between `---` lines.

use std::{fs, path::PathBuf};

use serde::de::DeserializeOwned;

pub(crate) fn parse<T: DeserializeOwned>(text: &str) -> Result<(T, &str), String> {
    let rest = text.trim_start().strip_prefix("---").ok_or("it doesn't start with settings between `---` lines.")?;
    let (head, body) = rest.split_once("\n---").ok_or("the settings at the start have no end.")?;
    let head = serde_saphyr::from_str(head).map_err(|error| format!("{error}"))?;
    // The rest of the line of dashes.
    let body = body.split_once('\n').map_or("", |(_, body)| body);
    Ok((head, body.trim()))
}

/// The Markdown files of these folders, folder by folder and by name.
pub(crate) fn files(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for folder in folders {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut found: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
        found.retain(|path| path.extension().is_some_and(|extension| extension == "md") && path.is_file());
        found.sort();
        all.extend(found);
    }
    all
}
