//! Replacing the program with a newer one.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
};

use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{screen::Screen, support::*};

const ASSET: &str = "kosmokrator-linux-x86_64";

/// Stands in for GitHub, with a release of the 0.x line and a newer one that contains this script.
fn github(script: &'static str, version: &'static str, sum: Option<&'static str>) -> String {
    website(move |asked| {
        let host = asked.head.lines().find_map(|line| line.strip_prefix("host: ")).unwrap().trim().to_owned();
        let file = |name: &str| json!({"name": name, "browser_download_url": format!("http://{host}/files/{name}")});
        let release = |version: &str| {
            let assets = [file(ASSET), file("checksums.sha256")];
            json!({"tag_name": format!("v{version}"), "draft": false, "prerelease": false, "assets": assets})
        };
        let ours = Sha256::digest(script).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        let (kind, text) = match asked.what.as_str() {
            "GET /releases/latest" => ("application/json", release("0.8.1").to_string()),
            "GET /releases?per_page=30" => {
                ("application/json", json!([release("0.8.1"), release(version), release("nightly")]).to_string())
            }
            "GET /files/checksums.sha256" => ("text/plain", format!("{}  {ASSET}\n", sum.unwrap_or(&ours))),
            "GET /files/kosmokrator-linux-x86_64" => ("application/octet-stream", script.to_owned()),
            other => panic!("{other}"),
        };
        (200, kind, text)
    })
}

/// A copy of the program, which can be replaced.
fn installed(url: &str) -> Setup {
    let mut setup = Setup::new(vec![Reply::Say("Hello.")]);
    fs::create_dir(setup.path("bin")).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_kosmo"), setup.path("bin/kosmo")).unwrap();
    fs::set_permissions(setup.path("bin/kosmo"), fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("kosmo", setup.path("bin/kosmokrator")).unwrap();
    setup.variables.push(("KOSMO_UPDATE_URL", format!("{url}/releases")));
    setup.variables.push(("KOSMO_RELEASE_ASSET", ASSET.to_owned()));
    setup
}

fn run(setup: &Setup, arguments: &[&str]) -> Output {
    let mut command = Command::new(setup.path("bin/kosmokrator"));
    let environment = setup.command(&[]);
    command.args(arguments).envs(environment.get_envs().filter_map(|(name, value)| Some((name, value?))));
    command.output().unwrap()
}

#[test]
fn a_newer_release_takes_the_place_of_this_one() {
    let setup = installed(&github("#!/bin/sh\necho kosmo 9.0.0\n", "9.0.0", None));
    let check = run(&setup, &["update", "--check"]);
    assert!(stdout(&check).contains("KosmoKrator 9.0.0 is out"), "{}", stderr(&check));
    let update = run(&setup, &["update"]);
    assert!(stdout(&update).contains("to 9.0.0."), "{}", stderr(&update));
    assert_eq!(stdout(&run(&setup, &["anything"])), "kosmo 9.0.0\n");
    assert!(setup.path("bin/kosmokrator").is_symlink());
    assert_eq!(fs::metadata(setup.path("bin/kosmo")).unwrap().permissions().mode() & 0o777, 0o755);
    assert_eq!(fs::read_dir(setup.path("bin")).unwrap().count(), 2);
}

#[test]
fn a_bad_release_changes_nothing() {
    let cases = [
        (github("#!/bin/sh\necho kosmo 9.0.0\n", "9.0.0", Some("00")), "The download is damaged"),
        (github("#!/bin/sh\nexit 1\n", "9.0.0", None), "doesn't work here"),
        (github("", "0.9.0", None), ""),
    ];
    for (url, problem) in cases {
        let setup = installed(&url);
        let update = run(&setup, &["update"]);
        assert!(stderr(&update).contains(problem), "{}", stderr(&update));
        assert_eq!(update.status.success(), problem.is_empty());
        assert!(stdout(&run(&setup, &["--version"])).contains(env!("CARGO_PKG_VERSION")));
        assert_eq!(fs::read_dir(setup.path("bin")).unwrap().count(), 2);
    }
}

#[test]
fn builds_from_source_are_left_alone() {
    let mut setup = installed(&github("", "9.0.0", None));
    setup.variables.pop();
    let update = run(&setup, &["update"]);
    assert!(stderr(&update).contains("built from source"), "{}", stderr(&update));
}

#[test]
fn the_interface_tells_about_updates() {
    let setup = installed(&github("", "9.0.0", None));
    let screen = Screen::start(&setup, &[]);
    let file = setup.path(".kosmo/data/update.json");
    for _ in 0..200 {
        if file.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    drop(screen);
    let mut screen = Screen::start(&setup, &[]);
    screen.shows("KosmoKrator 9.0.0 is out.");
}
