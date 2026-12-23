---
title: "How it is built"
description: "The crates of KosmoKrator, the event stream and the rules behind them."
sidebar:
  order: 6
---

KosmoKrator is written in Rust. [The code](https://github.com/OpenCompanyApp/kosmokrator) is open under the MIT license.

```text
 interface   plain chat   headless   ACP server
      │           │           │           │
      └───────────┴─────┬─────┴───────────┘
              commands ↓ ↑ events
                  agent engine ── session log
                 │      │      │
              models  tools  swarm
                        │
               permissions, sandbox
```

| Crate | |
| --- | --- |
| `kosmo-cli` | The program: the interface, the plain chat, headless mode and the ACP server |
| `kosmo-tui` | Our own toolkit for terminal interfaces. It began as a port of the Symfony TUI component |
| `kosmo-agent` | The engine that runs the conversation |
| `kosmo-swarm` | Agents, roles, recipes, copies of the project and merging |
| `kosmo-tools` | The tools |
| `kosmo-guard` | Permissions and the sandbox |
| `kosmo-llm` | Providers, their formats, and the list of models |
| `kosmo-mcp` | The client for MCP servers |
| `kosmo-store` | Sessions and memories in SQLite |
| `kosmo-login` | Keys and logins |
| `kosmo-net` | HTTP |

## The ideas behind it

**The engine knows no screens.** It takes commands and sends events. The interface, headless mode and editors are all built on the same events.

**A session is its events.** Each is saved before the agent goes on. Continuing a session means reading them again, for the conversation, for the screen and for agents that were not done.

**Conversations only grow.** Earlier messages, instructions and tools never change in a conversation, because the caches of providers depend on it.

**Text can't be trusted, limits can.** Reading what a command says can only lead to a question. What it can really do is limited by the operating system.

**Every writer has a copy.** Agents never write in the same folder at the same time; git merges what they did.

`AGENTS.md` in the repository says how to work on it.
