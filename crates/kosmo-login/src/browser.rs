use std::{
    env,
    process::{Command, Stdio},
};

/// Opens a page in the user's browser. Returns false when there clearly is none,
/// such as on a server; the address has to be shown in any case.
pub fn open(url: &str) -> bool {
    let program = if cfg!(target_os = "macos") {
        "open".to_owned()
    } else if let Some(browser) = env::var("BROWSER").ok().filter(|name| !name.is_empty() && !name.contains([':', ' ']))
    {
        browser
    } else if ["DISPLAY", "WAYLAND_DISPLAY"].iter().any(|name| env::var_os(name).is_some_and(|value| !value.is_empty()))
    {
        "xdg-open".to_owned()
    } else {
        return false;
    };
    let started =
        Command::new(program).arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    match started {
        Ok(mut child) => {
            // Somebody has to collect it when it ends.
            std::thread::spawn(move || child.wait());
            true
        }
        Err(_) => false,
    }
}
