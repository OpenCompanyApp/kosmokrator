# KosmoKrator

A coding agent for the terminal that hands work to other agents, written in Rust. One program, `kosmo`, for Linux and
macOS. Mythology gives it its look: planets for tools, a cosmic intro, "Scrying the heavens…" while it thinks.

```bash
cargo run -p kosmo-cli              # chat; needs a provider key such as ZAI_API_KEY or ANTHROPIC_API_KEY
cargo run -p kosmo-cli -- "a task"  # one task without interaction
cargo test --workspace && cargo clippy --workspace --all-targets && cargo fmt --all
```

The plan is the Linear project "KosmoKrator". Later KosmoKrator grows into a bot that keeps running, with more memory;
that is why the engine, the event log and the input sources are separate from the interface.

## Crates

| Crate | What it does |
| --- | --- |
| `kosmo-net` | HTTP, proxies and server-sent events |
| `kosmo-llm` | Provider catalogue, messages, wire formats, retries |
| `kosmo-agent` | The engine: takes `AgentCommand`s, runs turns, emits `AgentEvent`s |
| `kosmo-login` | Keys and logins in `~/.kosmo/auth.json`, OAuth, and the ChatGPT account |
| `kosmo-mcp` | Client for MCP servers over stdio and HTTP |
| `kosmo-guard` | Permissions, and the sandbox around shell commands |
| `kosmo-store` | Sessions and memories in SQLite |
| `kosmo-tools` | The tools: files, search, shell, web, memory, tasks, questions |
| `kosmo-swarm` | Agents that work for the main one: roles, recipes, copies of the project in git worktrees, checks, merging, continuing after a restart |
| `kosmo-tui` | The terminal interface toolkit: widgets, styles, layout, input, drawing. Knows nothing of agents. Try `cargo run -p kosmo-tui --example demo` |
| `kosmo-cli` | The `kosmo` binary: the interface (`src/ui/`), a plain chat for simple terminals, headless mode, and the ACP server (`src/acp/`) |

## Rules that hold everywhere

- **The engine knows no screens.** Every interface consumes the event stream and sends commands.
- **Conversations only grow.** The system prompt, the tools and earlier messages never change within a conversation,
  because providers cache them and Claude refuses reasoning whose context was edited. New facts arrive as a
  `Message::Notice`.
- **Tools declare their `Action`s** before they run. Permissions and parallel execution are both decided from them.
- **Dropping a future cancels it.** A tool cleans up on drop whatever it started.
- **No modes.** There is one agent; `--read-only` and `--yolo` only change what it may do.
- **The guard decides, the sandbox enforces.** Inside the project everything goes; what leaves it is asked about. A rule
  that reads a command's text only ever adds a question: what a command really does is limited by the sandbox.
- **A session is its events.** Everything durable goes through the `Recorder` before the agent goes on; state that can't
  be restored from the events doesn't exist after a restart.
- **A copy per writer.** An agent that writes works in its own git worktree under `~/.kosmo/worktrees/`. Its changes go
  back as changed files, never as commits or in the index, and work that could not be merged is kept under
  `refs/kosmo/`. An agent never gets more access than the one that started it.
- **Roles and recipes are files**: `crates/kosmo-swarm/roles/` and `recipes/`, with the user's and the project's own in
  `~/.kosmo/` and `.kosmo/`.
- **A project's files are not the user's word.** Config that arrives with a repository only counts after `kosmo trust`.
- `crates/kosmo-tools/tests/php/` has recordings of the PHP tools. A difference in behaviour is listed in
  `tests/php.rs` with its reason.
- **The interface is a view of the events.** `ui/desk.rs` takes events and what the user does, and changes widgets; the
  run loop in `ui/mod.rs` does what needs the terminal. A resumed session is drawn from its events, by the same code.
  A new command goes in `ui/commands.rs`, a new setting in `settings.rs`; the dialogs follow from those lists.
- **MCP tools stay outside the tool list.** The agent finds them with `mcp_find` and uses them with `mcp_call`, so a
  server that changes never changes a conversation. Servers of a project wait for `kosmo trust`.
- **`kosmo acp` writes only the protocol to standard output.** Its tests check every message against the official schema
  crate; what a client doesn't announce is never sent to it.
- The interface is tested in a real pseudo-terminal: `crates/kosmo-cli/tests/kosmo/ui.rs`.
- Text from models, tools and files goes through `text::visible` before it reaches a plain terminal.
- **Data of the PHP version is only read.** `kosmo-store/src/import.rs` takes over its database and `kosmo-cli/src/import.rs`
  its keys, at the first start or with `kosmo import`. The test database in `kosmo-store/tests/old/` was written by the
  PHP code itself.

## Changes

- Text for people is short and plain. An error says what went wrong and what to do about it.
- A change that users notice needs an entry under `## [Unreleased]` in `CHANGELOG.md` and, where it applies, in the docs
  under `website/src/content/docs/docs/`. Other pull requests get the label `no-changelog`.
- Set `KOSMO_REQUIRE_SANDBOX=1` when you run the tests on a machine that has a sandbox. Otherwise the tests that attack
  it are skipped without one.

The website is an Astro site. Its changelog page is made from `CHANGELOG.md`, and the terminals on the front page
(`website/src/captures/`) are copied from real runs.

```bash
cd website && npm ci && npm run build
```

## Releases

Releases come from tags such as `v1.0.0-beta.1` (`.github/workflows/release.yml`). The version in
`Cargo.toml` and a section in `CHANGELOG.md` have to match the tag. `scripts/smoke.sh PROGRAM VERSION` tries a finished
program. File names of releases never change, because older versions look for them when they update: `kosmo update` knows
its own from `KOSMO_RELEASE_ASSET`, which is set while building.

The version up to 0.8 was written in PHP. Its last state is the tag `v0.8.1`.
