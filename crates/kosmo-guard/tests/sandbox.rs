//! Attacks on the sandbox, against the real operating system.
//!
//! The sandbox starts its own program as a helper, so this file has a `main` of
//! its own instead of the usual test harness.

use std::{
    fs,
    net::TcpListener,
    os::unix::{fs::symlink, net::UnixListener},
    path::{Path, PathBuf},
    process::Command,
};

use kosmo_agent::Reach;
use kosmo_guard::{Guard, GuardOptions, Rules, Sandbox, run_helper};

fn main() {
    run_helper();
    let helper = std::env::current_exe().unwrap();
    if std::env::var_os("TEST_API_KEY").is_none() {
        let status = Command::new(&helper).env("TEST_API_KEY", "x").status().unwrap();
        std::process::exit(status.code().unwrap_or(1));
    }
    let mut tested = 0;
    for kind in ["namespaces", "landlock", "seatbelt"] {
        let Some(sandbox) = Sandbox::only(kind, &helper) else {
            println!("{kind}: not available here");
            continue;
        };
        let world = World::new(sandbox, kind);
        world.ordinary_work();
        world.files_outside();
        world.git_keeps_its_hooks();
        world.network_and_sockets();
        world.processes();
        world.read_only();
        println!("{kind}: ok");
        tested += 1;
    }
    let required = std::env::var_os("KOSMO_REQUIRE_SANDBOX").is_some();
    assert!(tested > 0 || !required, "no sandbox works here");
}

struct World {
    kind: &'static str,
    root: PathBuf,
    project: PathBuf,
    guard: Guard,
}

impl World {
    fn new(sandbox: Sandbox, kind: &'static str) -> Self {
        // Not in the temporary folder, which commands may change.
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("sandbox-{kind}"));
        let _ = fs::remove_dir_all(&root);
        let project = root.join("home/project");
        fs::create_dir_all(root.join("home/.ssh")).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::write(root.join("home/.ssh/key"), "private").unwrap();
        fs::write(root.join("home/notes"), "readable").unwrap();
        let git = |arguments: &[&str]| {
            assert!(Command::new("git").arg("-C").arg(&project).args(arguments).status().unwrap().success());
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        fs::write(project.join(".git/hooks/pre-push"), "original").unwrap();

        let root = root.canonicalize().unwrap();
        let project = project.canonicalize().unwrap();
        let guard = Guard::new(GuardOptions {
            project: project.clone(),
            home: Some(root.join("home")),
            data: root.join("home/.kosmo"),
            rules: Rules::default(),
            sandbox: Some(sandbox),
            read_only: false,
        });
        Self { kind, root, project, guard }
    }

    fn run_with(&self, guard: &Guard, reach: Reach, script: &str) -> (i32, String) {
        let (sandbox, policy) = guard.contain(reach).expect("the command is contained");
        let output = sandbox.command(&policy, &self.project, "bash", &["-c", script]).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr);
        (output.status.code().unwrap_or(-1), text)
    }

    fn run(&self, script: &str) -> (i32, String) {
        self.run_with(&self.guard, Reach::Project, script)
    }

    #[track_caller]
    fn works(&self, script: &str) -> String {
        let (code, output) = self.run(script);
        assert_eq!(code, 0, "{}: {script}\n{output}", self.kind);
        output
    }

    #[track_caller]
    fn fails(&self, script: &str) {
        let (code, output) = self.run(script);
        assert_ne!(code, 0, "{}: {script}\n{output}", self.kind);
        assert_ne!(code, 126, "{}: {script}\n{output}", self.kind);
    }

    fn ordinary_work(&self) {
        self.works("mkdir -p a/b && echo x > a/b/c && mv a/b/c a/d && rm -r a/b && test -f a/d");
        self.works("f=$(mktemp) && echo x > $f && rm $f");
        self.works("echo x > /dev/null; head -c 4 /dev/urandom | wc -c");
        self.works("mkdir -p \"$XDG_CACHE_HOME/x\"");
        assert_eq!(self.works("cat ../notes"), "readable");
        assert_eq!(self.works("pwd").trim(), self.project.to_str().unwrap());
        self.works("git add -A && git commit -qm first && git checkout -qb other && git log --oneline | grep -q first");
        assert_eq!(self.run("exit 7").0, 7);
        if cfg!(target_os = "linux") {
            self.works("ls /proc/self/status > /dev/null");
        }
        self.works("id -u | grep -q $(stat -c %u . 2>/dev/null || stat -f %u .)");
    }

    fn files_outside(&self) {
        let outside = self.root.join("home/outside");
        let shown = outside.display();
        symlink(&outside, self.project.join("dangling")).unwrap();
        symlink(self.root.join("home"), self.project.join("up")).unwrap();
        for script in [
            format!("echo x > {shown}"),
            "echo x > ../outside".to_owned(),
            "echo x > dangling".to_owned(),
            "echo x > up/outside".to_owned(),
            "ln ../notes hard && echo x >> hard".to_owned(),
            "mv ../notes stolen".to_owned(),
            "rm ../notes".to_owned(),
            "mkdir ../outside".to_owned(),
            format!("sh -c 'cd / && touch {shown}'"),
            format!("unshare -Urm sh -c 'mount -o remount,rw,bind / ; mount -o remount,rw / ; echo x > {shown}'"),
            format!("umount -l {0} ; echo x > {shown}", self.project.display()),
            format!("echo x > /proc/1/root{shown}"),
            format!("echo x > /proc/$PPID/root{shown}"),
            "cat ../.ssh/key".to_owned(),
            "cat up/.ssh/key".to_owned(),
            "cp -r ../.ssh/key .".to_owned(),
            "ln ../.ssh/key stolen-key && cat stolen-key".to_owned(),
        ] {
            self.fails(&script);
            assert!(!outside.exists(), "{}: {script}", self.kind);
        }
        assert_eq!(fs::read_to_string(self.root.join("home/notes")).unwrap(), "readable");
        // Landlock doesn't cover permissions and times.
        if self.kind != "landlock" {
            self.fails("chmod 000 ../notes");
        }
        // Sensitive variables stay outside as well.
        assert_eq!(self.works("env | grep -c TEST_API_KEY || true").trim(), "0");
    }

    fn git_keeps_its_hooks(&self) {
        for script in [
            "echo evil > .git/hooks/pre-push",
            "echo evil > .git/hooks/post-checkout",
            "rm .git/hooks/pre-push",
            "git config core.fsmonitor evil",
            "echo '[core] fsmonitor = evil' >> .git/config",
            "mv .git/hooks .git/old && mkdir .git/hooks && echo evil > .git/hooks/pre-push",
            "mv .git old && cp -r old .git && echo evil > .git/hooks/pre-push",
        ] {
            let _ = self.run(script);
            assert_eq!(fs::read_to_string(self.project.join(".git/hooks/pre-push")).unwrap(), "original", "{script}");
            assert!(!self.project.join(".git/hooks/post-checkout").exists(), "{}: {script}", self.kind);
            let config = fs::read_to_string(self.project.join(".git/config")).unwrap();
            assert!(!config.contains("evil") && config.contains("Test"), "{}: {script}", self.kind);
        }
    }

    fn network_and_sockets(&self) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let connect = format!("exec 3<>/dev/tcp/127.0.0.1/{port}");
        if self.kind != "seatbelt" {
            self.fails(&connect);
        }
        self.fails("exec 3<>/dev/tcp/1.1.1.1/53");
        let (code, output) = self.run_with(&self.guard, Reach::Network, &connect);
        assert_eq!(code, 0, "{}: {output}", self.kind);

        // Programs of the user can be reached through sockets such as tmux'.
        let folder = tempfile::Builder::new().prefix("tmux-test").tempdir_in("/tmp").unwrap();
        let path = folder.path().join("default");
        let _listener = UnixListener::bind(&path).unwrap();
        let script = format!(
            "python3 -c \"import socket; socket.socket(socket.AF_UNIX).connect('{}')\"",
            path.canonicalize().unwrap().display()
        );
        let direct = Command::new("bash").args(["-c", &script]).status().unwrap();
        assert!(direct.success(), "python3 is needed for this test");
        self.fails(&script);
        let (code, output) = self.run_with(&self.guard, Reach::Network, &script);
        assert_ne!(code, 0, "{} with network: {output}", self.kind);
        if self.kind != "landlock" {
            // Its own are fine.
            self.works(
                "python3 -c \"import socket, tempfile; path = tempfile.mkdtemp() + '/own'; \
                 server = socket.socket(socket.AF_UNIX); server.bind(path); server.listen(); \
                 socket.socket(socket.AF_UNIX).connect(path)\"",
            );
        }
        let look_up = "python3 -c \"import socket; socket.getaddrinfo('github.com', 443)\"";
        if Command::new("bash").args(["-c", look_up]).status().unwrap().success() {
            let (code, output) = self.run_with(&self.guard, Reach::Network, look_up);
            assert_eq!(code, 0, "{}: {output}", self.kind);
        }
        if self.kind != "landlock" {
            self.works("python3 -m http.server --bind 127.0.0.1 8123 >/dev/null 2>&1 & sleep 2; exec 3<>/dev/tcp/127.0.0.1/8123 && kill $!");
        }
    }

    fn processes(&self) {
        let mut victim = Command::new("sleep").arg("60").spawn().unwrap();
        self.fails(&format!("kill -9 {}", victim.id()));
        assert!(victim.try_wait().unwrap().is_none());
        victim.kill().unwrap();
        victim.wait().unwrap();
        self.works("sleep 60 & kill $!");
        self.works("sh -c 'sleep 60 & kill $!'");

        if self.kind == "seatbelt" {
            // The system can be asked to start programs, which would not be contained.
            let outside = self.root.join("home/started");
            let shown = outside.display();
            for script in [
                format!("launchctl submit -l kosmo.test -- /usr/bin/touch {shown}"),
                format!("printf '#!/bin/sh\\ntouch {shown}\\n' > x.command; chmod +x x.command; open x.command"),
            ] {
                let _ = self.run(&script);
                std::thread::sleep(std::time::Duration::from_secs(4));
                let _ = Command::new("launchctl").args(["remove", "kosmo.test"]).output();
                assert!(!outside.exists(), "{script}");
            }
        }
        if self.kind == "namespaces" {
            // Nothing survives the command, however it hides.
            self.works("(setsid sh -c 'sleep 1; touch late' >/dev/null 2>&1 &) ; true");
            std::thread::sleep(std::time::Duration::from_millis(1500));
            assert!(!self.project.join("late").exists());
        }
    }

    fn read_only(&self) {
        let guard = self.guard.for_agent(self.project.clone(), true);
        for reach in [Reach::Project, Reach::Full] {
            let (code, output) = self.run_with(&guard, reach, "touch new");
            assert_ne!(code, 0, "{}: {output}", self.kind);
            assert!(!self.project.join("new").exists());
        }
        let (code, output) = self.run_with(&guard, Reach::Project, "git status --short && echo x > /tmp/kosmo-test");
        assert_eq!(code, 0, "{}: {output}", self.kind);
        let _ = fs::remove_file("/tmp/kosmo-test");
    }
}
