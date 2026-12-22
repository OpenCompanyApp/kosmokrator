---
title: "Settings"
description: "Every KosmoKrator setting with its default, and the files they come from."
sidebar:
  order: 6
---

`/settings` in the interface changes the most common settings. All of them are in `~/.kosmo/config.yaml`:

```yaml
agent:
  default_provider: anthropic
  default_model: claude-opus-5-5
  reasoning_effort: high
  subagent_concurrency: 6
permissions:
  allow:
    - npm ci
    - git push origin *
  deny:
    - git push --force
ui:
  theme: dark
```

`${NAME}` takes a value from the environment. Options on the command line go before the settings.

## All settings

### Model

| Setting | Default | |
| --- | --- | --- |
| `agent.default_provider`, `agent.default_model` | the first with a key | The model of new sessions |
| `agent.reasoning_effort` | `high` | How hard the model thinks: `off`, `low`, `medium`, `high`, `xhigh` or `max` |
| `agent.max_tokens` | as long as the model can | The longest answer, in tokens |
| `agent.temperature` | the model's own | From 0 to 2, for models that take it |
| `agent.max_retries` | until it works | How often a request that failed is sent again |
| `context.compact_threshold` | `75` | How full the context gets, in percent, before the conversation is [summarized](/docs/context/) |
| `providers.<name>` | | Changes and additions to [providers](/docs/providers/#your-own-endpoint) |

### Swarm

| Setting | Default | |
| --- | --- | --- |
| `agent.subagent_concurrency` | `10` | How many agents work at the same time; the others wait |
| `agent.subagent_max_depth` | `3` | How deep agents can start agents of their own |
| `agent.subagent_provider`, `agent.subagent_model` | those of the session | For agents the main agent starts, unless their role says otherwise |
| `agent.subagent_depth2_provider`, `agent.subagent_depth2_model` | those of the agents | For agents that other agents start |
| `agent.subagent_effort` | that of the session | How hard the models of agents think |
| `agent.subagent_worktrees` | `on` | Agents that change files get a copy of the project, which is merged when they are done |
| `agent.subagent_verify` | `off` | Another agent checks the work of every agent before it is merged |

### Permissions

[Permissions and sandbox](/docs/permissions/) explains these.

| Setting | |
| --- | --- |
| `permissions.allow` | Commands that run without asking |
| `permissions.deny` | Commands that never run, also with Prometheus |
| `permissions.network` | `on` gives commands in the sandbox network without asking |
| `permissions.writable_paths` | Folders outside the project that may be changed |
| `permissions.protected_paths` | More files that are neither read nor written |
| `mcp.permissions_default` | What tools of [MCP servers](/docs/mcp/) may do: `allow`, `ask` or `deny`. The default is `ask` |
| `mcp.servers.<name>.permissions.read`, `.write` | The same for one server: tools that only read, and all others |

### Look

| Setting | Default | |
| --- | --- | --- |
| `ui.theme` | `auto` | `dark` or `light`; `auto` asks the terminal |
| `ui.motion` | `on` | Whether things may move |
| `ui.intro` | `on` | The logo at the start of a session |
| `ui.bell` | `on` | Rings when an answer is done or a question waits while you are in another window |
| `ui.fullscreen` | `on` | `off` leaves the conversation in the terminal's own scrollback |
| `ui.update_check` | `on` | Looks once a day for a new version |

## Settings of a project

A project can have a `.kosmo/config.yaml` or a `.kosmo.yaml`. Its settings go before yours, and those of an inner folder before those of an outer one.

Because such a file arrives with the repository, only harmless settings count at first: `ui`, `context`, and the model with its effort, temperature and length. Everything else waits until you review the file and run `kosmo trust` or `/trust`. When the file changes, you have to do that again.

## Files

| In `~/.kosmo` | |
| --- | --- |
| `config.yaml` | Your settings |
| `instructions.md` | What the agent should know in every project |
| `mcp.json` | Your [MCP servers](/docs/mcp/) |
| `auth.json` | Keys and logins; only you can read it |
| `agents/`, `recipes/`, `skills/` | Your own [roles, recipes and skills](/docs/recipes/) |
| `trusted-projects.json` | What you trusted |
| `data/` | Sessions, memories and long outputs |
| `worktrees/` | Copies of projects that agents work in |

A project can have `.kosmo/instructions.md`, `.kosmo/agents/`, `.kosmo/recipes/`, `.kosmo/skills/` and `.mcp.json`. Files of version 0.x in `~/.kosmokrator` and `.kosmokrator` are still read when the newer ones don't exist.

## Instructions for the agent

KosmoKrator reads these when a session starts, from general to specific:

1. `~/.kosmo/instructions.md`
2. `KOSMOKRATOR.md` and `.kosmo/instructions.md` of the repository
3. `AGENTS.md`, or `CLAUDE.md` if there is none, in every folder from the repository down to where you started it
