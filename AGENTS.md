# KosmoKrator

AI coding agent for the terminal. Mythology-themed CLI built with PHP 8.4, Symfony Console, and a dual renderer (TUI/ANSI).

## The Rust version (1.0)

KosmoKrator is being rewritten in Rust, in `crates/`, next to the PHP version it replaces. The PHP version only gets
fixes. The plan is the Linear project "KosmoKrator".

```bash
cargo run -p kosmo-cli              # chat; needs a provider key such as ZAI_API_KEY or ANTHROPIC_API_KEY
cargo run -p kosmo-cli -- "a task"  # one task without interaction
cargo test --workspace && cargo clippy --workspace --all-targets && cargo fmt --all
```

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

Rules that hold everywhere:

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

Releases of 1.x come from tags such as `v1.0.0-beta.1` (`.github/workflows/release-rust.yml`). The version in
`Cargo.toml` and a section in `CHANGELOG.md` have to match the tag. `scripts/smoke.sh PROGRAM VERSION` tries a finished
program. File names of releases never change, because older versions look for them when they update: `kosmo update` knows
its own from `KOSMO_RELEASE_ASSET`, which is set while building.

The rest of this file describes the PHP version.

## Quick Start

```bash
bin/kosmo              # Run with auto-detected renderer (TUI if available, ANSI fallback)
bin/kosmo --renderer=ansi   # Force ANSI mode
bin/kosmo --no-animation    # Skip the animated intro
```

## Architecture

```
bin/kosmo → Kernel → AgentCommand → AgentSessionBuilder → AgentLoop (REPL)
                                            ├── ToolExecutor → tools + PermissionEvaluator
                                            ├── ContextManager → compaction, pruning, system prompt
                                            ├── StuckDetector → headless loop convergence
                                            ├── LLM client (AsyncLlmClient + RetryableLlmClient)
                                            ├── UIManager → TuiRenderer | AnsiRenderer
                                            ├── ToolRegistry → coding, shell, task, memory, session, Lua, and subagent tools
                                            └── SubagentOrchestrator → parallel child agents
```

### Key directories

- `src/Agent/` — Agent core: AgentLoop (REPL orchestrator), ToolExecutor, ContextManager, StuckDetector, subagent system
- `src/LLM/` — Native LLM stack: AsyncLlmClient (Amp HTTP, streaming), RetryableLlmClient (decorator), provider registry, model catalog, Codex OAuth, prompt caching, and provider-specific request/response mappers.
- `src/UI/` — Rendering layer with split interface hierarchy
  - `UI/Tui/` — Symfony TUI renderer: TuiRenderer, TuiModalManager (dialogs), TuiAnimationManager (breathing/spinners), SubagentDisplayManager, widgets
  - `UI/Ansi/` — Pure ANSI fallback: AnsiRenderer, MarkdownToAnsi (with Handler/ for table/list extraction), AnsiTableRenderer
  - `UI/Diff/` — Unified diff rendering with word-level highlighting
  - `UI/Theme.php` — Shared color palette, tool icons, context bar
  - `UI/AgentDisplayFormatter.php` — Shared agent display utilities (used by both renderers)
  - `UI/AgentTreeBuilder.php` — Builds agent tree from orchestrator stats
- `src/Tool/` — Tool implementations in `Coding/`, permission system in `Permission/`
- `src/Command/` — AgentCommand (main REPL/headless), SetupCommand, ConfigCommand, AuthCommand, gateway/integration commands, slash commands in `Slash/`, power commands in `Power/`
- `src/Sdk/` — Stable embeddable PHP SDK over the headless runtime: AgentBuilder, Agent, events, renderers, and configuration helpers
- `src/Acp/` — Agent Client Protocol stdio server, JSON-RPC transport, ACP renderer, and session/MCP overlay bridge
- `src/Integration/` — OpenCompany integration catalog, runtime, docs, credential resolution, and Lua invocation helpers
- `src/Mcp/` — MCP config compatibility, stdio client, trust/permission checks, headless runtime, and Lua bridge
- `src/Lua/` — Lua sandbox, docs service, and native tool bridge
- `src/Session/` — SQLite persistence: sessions, messages, memories, settings
- `src/Task/` — Task tracking system with tool integrations

### Rendering

`RendererInterface` is composed from 5 focused sub-interfaces:
- `CoreRendererInterface` — lifecycle, streaming, status, phase transitions
- `ToolRendererInterface` — tool call/result display, permission prompts
- `DialogRendererInterface` — settings, session picker, plan approval, user questions
- `ConversationRendererInterface` — history clear/replay
- `SubagentRendererInterface` — subagent status, spawn/batch display, dashboard

Four renderers implement the full interface:
- **TuiRenderer** — Interactive Symfony TUI with widgets, Revolt event loop, EditorWidget for multi-line input. Delegates to TuiModalManager (overlay dialogs), TuiAnimationManager (breathing/spinners/phase), and SubagentDisplayManager (subagent lifecycle).
- **AnsiRenderer** — Pure ANSI escape codes, readline input, MarkdownToAnsi for response formatting
- **HeadlessRenderer** — Non-interactive stdout/stderr renderer for `-p`, JSON, and stream-json runs
- **NullRenderer** — Silent renderer for subagents and tests

Both use `Theme` for colors and `KosmokratorTerminalTheme` for syntax highlighting via tempest/highlight.

### Agent internals

AgentLoop is a thin orchestrator that delegates to:
- **ToolExecutor** — permission checking, concurrent tool execution partitioning, subagent spawn/batch UI
- **ContextManager** — pre-flight context window checks, LLM-based compaction, system prompt refresh
- **StuckDetector** — rolling-window repetition detection for headless subagent loops (nudge → final notice → force return)

Session setup is handled by **AgentSessionBuilder**, which wires all dependencies (LLM client, permissions, tools, subagent infrastructure) and returns an **AgentSession** value object.

## Development

```bash
composer install
php vendor/bin/phpunit
php vendor/bin/pint             # Code style (Laravel Pint)
```

When adding or changing user-facing behavior, commands, configuration, providers, packaging, docs surfaces, or runtime features, update `CHANGELOG.md` under `## [Unreleased]` in the same change.

```bash
php bin/changelog check --base-ref=origin/main
php bin/changelog prepare 0.7.2
php bin/changelog extract v0.7.2
```

Website docs live in the Astro/Starlight app under `website/src/content/docs/docs/`. The website changelog is generated from root `CHANGELOG.md`.

```bash
cd website
npm run sync:changelog
npm run build
```

### Config

Config loaded from `config/kosmo.yaml`, overridable via `~/.kosmo/config.yaml`, `.kosmo/config.yaml`, or `.kosmo.yaml` in the working directory.

`README.md`, `docs/architecture/overview.md`, `docs/architecture/permission-modes.md`, and `AGENTS.md` are the main current-truth docs. Files in `docs/proposals/` are design notes. Actionable backlog is tracked in Plane, not in repo audit/todo docs.

When adding or changing user-facing features, update the website docs in `website/src/content/docs/docs/` and update `CHANGELOG.md`. SDK-facing changes must update `/docs/sdk`.

## MCP CLI

KosmoKrator has first-class MCP support for headless usage and Lua code mode.
MCP servers are not registered as native model tools; they are exposed through
`kosmo mcp:*`, dynamic `kosmo mcp:<server>` shortcuts, and Lua
namespaces under `app.mcp.*`.

- Portable project config: `.mcp.json` with top-level `mcpServers`
- Compatibility reads: `.vscode/mcp.json` and `.cursor/mcp.json` with top-level `servers`
- Global config: `~/.kosmo/mcp.json`
- Kosmo-only policy: `mcp.*` YAML settings for trust and read/write permissions
- Secrets: `mcp:secret:set/list/unset`, referenced with `${KOSMO_SECRET:mcp.server.key}`
- Project config: permissions, provider URLs, MCP and integration settings from a project file are ignored until `kosmo trust`; `KOSMO_TRUST_PROJECT=1` in CI
- Trust: project MCP servers require `mcp:trust <server> --project --json` before normal discovery/execution
- Force: `--force` bypasses MCP project trust and MCP read/write policy for one trusted headless call

Common usage:

```bash
kosmo mcp:list --json
kosmo mcp:add github --project --type=stdio --command=github-mcp-server --env GITHUB_TOKEN --json
kosmo mcp:trust github --project --json
kosmo mcp:tools github --json
kosmo mcp:schema github.search_repositories --json
kosmo mcp:call github.search_repositories --query="kosmokrator" --json
kosmo mcp:github search_repositories --query="kosmokrator" --json
kosmo mcp:lua workflow.lua --json
```

## ACP CLI

KosmoKrator can run as an Agent Client Protocol server over newline-delimited
JSON-RPC stdio:

```bash
kosmo acp
kosmo acp --cwd /path/to/project --mode edit --permission-mode guardian
kosmo acp --yolo
```

ACP mode reuses the normal agent runtime, sessions, permissions, provider
credentials, Lua, integrations, MCP, memory, tasks, and subagents. Client
`mcpServers` are runtime-only session overlays and should not be
written to project MCP config.

ACP also exposes KosmoKrator-native extension notifications and methods under
the `kosmo/*` JSON-RPC namespace. Rich UI wrappers should use these for
phase changes, tool lifecycle, permission lifecycle, subagent trees/dashboards,
direct integration/MCP calls, Lua execution, and runtime configuration while
keeping ordinary ACP compatibility.

### Building a PHAR

```bash
php vendor/bin/box compile      # Uses box.json config
```

## Conventions

- PSR-4 autoloading: `Kosmokrator\` → `src/`
- Strict types everywhere
- No tool round limits — agent runs until the LLM finishes
- Tool approval required for: file_write, file_edit, bash (configurable in `config/kosmo.yaml`)
- Mythology-themed UI: planetary symbols for tool icons, mythological thinking phrases, cosmic spinner animations
- ANSI renderer uses league/commonmark for markdown parsing + tempest/highlight for code blocks
- TUI renderer uses Symfony TUI's MarkdownWidget with custom stylesheet
- Extracted classes communicate via return values and closures, not back-references — no circular dependencies
- Static utility classes (AgentDisplayFormatter, AgentTreeBuilder, PathResolver, SessionFormatter) are stateless and side-effect-free
- Prefer concise PHPDoc where it materially clarifies intent, array shapes, or non-obvious behavior

## Agents

KosmoKrator includes a subagent system that spawns child agents for parallel work. This section covers the architecture, type hierarchy, and orchestration model.

### Agent Types

| Type | Capabilities | Can Spawn |
|------|-------------|-----------|
| **General** | Full delegated tool access: read, write, edit, patch, bash/shell, subagent, memory/session, Lua | General, Explore, Plan |
| **Explore** | Read-only plus bash/shell, subagent, memory/session search, Lua integration scripting | Explore only |
| **Plan** | Read-only plus bash/shell, subagent, memory/session search, Lua integration scripting | Explore only |

Types enforce permission narrowing — a General agent can spawn any type, but an Explore agent can only spawn more Explore agents. This prevents privilege escalation down the tree.

### Agent Modes

Modes control what the interactive user can do (orthogonal to agent types):

| Mode | Tools Available | Use Case |
|------|----------------|----------|
| **Edit** | All top-level tools + task/ask tools | Default — full coding access |
| **Plan** | Read-only + bash/shell + subagent + task/ask + memory/session + Lua | Research and plan without writes |
| **Ask** | Read-only + bash/shell + task/ask + memory/session + Lua docs | Answer questions using file context |

Switch modes with `/edit`, `/plan`, or `/ask`.

### Subagent System

#### Key Classes

```
SubagentOrchestrator        Manages concurrency, dependencies, retries, stats
SubagentFactory             Creates isolated AgentLoop instances for child agents
SubagentTool                LLM-callable tool that triggers agent spawning
AgentContext                Immutable context passed down the agent tree (depth, type, cancellation)
SubagentStats               Per-agent metrics (status, tokens, tool calls, elapsed time)
```

#### Spawning Flow

1. LLM calls the `subagent` tool with `type`, `task`, and optional `id`, `depends_on`, `group`
2. `SubagentTool` validates the request against `AgentContext` (depth limit, allowed child types)
3. `SubagentOrchestrator.spawnAgent()` handles the lifecycle:
   - Waits for dependencies (if `depends_on` specified)
   - Acquires concurrency semaphore (default: 10 concurrent agents)
   - Acquires group semaphore (if `group` specified — sequential within group)
   - Executes via `SubagentFactory.createAndRunAgent()` with retry logic
   - Stores result and updates stats

#### Dependency Resolution

Agents can declare dependencies on other agents via `depends_on: ["agent_id_1", "agent_id_2"]`. The orchestrator:
- Waits for all dependencies to complete before starting the agent
- Injects dependency results into the agent's task prompt
- Detects circular dependencies via DFS before spawning (throws on cycles)

#### Retry Policy

Failed agents are retried up to `max_retries` times (default: 2) with exponential backoff and jitter. Auth errors (401, 403) are never retried. The retry loop is integrated with stats tracking (`status: retrying`, retry counter).

#### Concurrency Control

- **Global semaphore**: Limits total concurrent agents (configurable via `agent.subagent_concurrency`)
- **Group semaphore**: Agents with the same `group` value run sequentially
- **Max depth**: Limits agent tree depth (default: 3, configurable via `agent.subagent_max_depth`)

#### Runtime Notes

- `await` subagents block the parent tool call until completion.
- `background` subagents return immediately and inject results back into the parent on the next LLM turn.
- Parent and child agents share the same orchestrator tree, but child tool access is narrowed by agent type.
- The interactive `/agents` command renders aggregated swarm status from orchestrator stats.

#### Stuck Detection

Headless (subagent) loops use `StuckDetector` to prevent infinite tool call loops:

1. Maintains a rolling window of 8 tool call signatures
2. If the latest signature appears 3+ times: **nudge** — injects a system message asking the agent to consolidate
3. After 2 more turns still stuck: **final notice** — stronger instruction to stop
4. After 2 more turns: **force return** — terminates the agent and returns the last response

The detector resets when the agent starts making diverse tool calls again.

### Display System

#### TUI Mode

Subagent display is managed by `SubagentDisplayManager`:
- `showSpawn()` — shows which agents were spawned (tree widget)
- `showRunning()` — starts elapsed timer with done count
- `refreshTree()` — updates live tree with per-agent status icons (running, done, failed, waiting)
- `showBatch()` — shows completed results with stats

All widgets are placed inside a wrapper `ContainerWidget` so they stay inline at the spawn position (not pushed to the bottom by subsequent conversation widgets).

The breathing animation timer (owned by `TuiAnimationManager`) delegates tree refresh to `SubagentDisplayManager.tickTreeRefresh()` every ~0.5s.

#### ANSI Mode

Uses `AgentDisplayFormatter` (shared static utilities) for consistent formatting:
- `formatAgentLabel()` — colored type + id + task preview
- `formatElapsed()` — human-readable duration ("42s", "1m 30s")
- `formatAgentStats()` — elapsed + tool count
- `renderChildTree()` — box-drawing tree with status icons

#### Swarm Dashboard

The `/agents` command shows a live dashboard (`SwarmDashboardWidget` in TUI, `formatDashboard()` in ANSI) with:
- Progress bar and completion percentage
- Active agents with per-agent progress bars
- Resource usage (tokens, cost, rate, ETA)
- Failure summary with retry stats
- Breakdown by agent type

### Configuration

In `config/kosmo.yaml`:

```yaml
agent:
  subagent_max_depth: 3
  subagent_concurrency: 10
  subagent_max_retries: 2
```
