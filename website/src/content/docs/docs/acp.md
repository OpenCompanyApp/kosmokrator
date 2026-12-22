---
title: "Editors"
description: "Use KosmoKrator in an editor or in your own program over the Agent Client Protocol."
sidebar:
  order: 3
---

`kosmo acp` speaks the [Agent Client Protocol](https://agentclientprotocol.com), version 1. Editors and other programs that know the protocol can use the agent with their own interface.

## Set it up

Tell the editor to start `kosmo acp`. In Zed, for example, in `settings.json`:

```json
{
  "agent_servers": {
    "KosmoKrator": { "type": "custom", "command": "kosmo", "args": ["acp"] }
  }
}
```

An editor that was started from a menu may not have the variables of your shell. Enter your key with `kosmo login` so that it is found.

| Option | |
| --- | --- |
| `-m`, `--model`, `--provider`, `--effort` | The model of new sessions, and how hard it thinks |
| `--read-only` | Only look, never change anything |
| `--yolo` | Work without asking for permission |
| `--login` | Only ask for a key or a login, then end |

## What works

- Sessions can be started, loaded, resumed, listed, closed and deleted. They are the same as in the terminal, so `kosmo -c` goes on with what you began in the editor.
- The editor shows answers, thoughts, tool calls with their changes, the plan and the cost, and asks for approval.
- Model, effort and Prometheus can be changed for each session.
- [Recipes and skills](/docs/recipes/) are offered as slash commands.
- MCP servers that the editor gives are used together with your own.
- An editor that supports subagents can follow every agent of the swarm. Others show the main agent.

Prompts can contain text and files, but no images.

## For your own program

Start `kosmo acp`, write one JSON-RPC message per line to its standard input, and read its answers from standard output. Problems are written to standard error. The usual order is `initialize`, `session/new` with the folder in `cwd`, then `session/prompt`; the agent sends `session/update` while it works and `session/request_permission` when it needs an answer.

There are [libraries](https://agentclientprotocol.com) for several languages. For a single task without interaction, [JSON output](/docs/headless/) is simpler.
