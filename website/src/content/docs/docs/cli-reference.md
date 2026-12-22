---
title: "Command line"
description: "All commands and options of kosmo."
sidebar:
  order: 5
---

```text
kosmo [OPTIONS] [PROMPT]
kosmo <COMMAND>
```

Without a prompt it opens the [interface](/docs/ui-guide/), with one it [does the task and ends](/docs/headless/). `kosmo help <COMMAND>` explains a command.

## Options

| Option | |
| --- | --- |
| `-m`, `--model <MODEL>` | The model, optionally with its provider: `claude-opus-5-5` or `openrouter/z-ai/glm-5.2` |
| `--provider <PROVIDER>` | The provider |
| `--effort <EFFORT>` | How hard the model thinks: `off`, `low`, `medium`, `high`, `xhigh` or `max` |
| `-c`, `--continue` | Go on with the latest session of this project |
| `--session <ID>` | Go on with this session |
| `--no-session` | Don't save this session |
| `--read-only` | Only look, never change anything |
| `--yolo`, `--prometheus` | Work without asking for permission |
| `-p`, `--print` | Do one task without interaction; the default when a task is given |
| `-o`, `--output-format <FORMAT>` | `text`, `json` or `stream-json` |
| `-t`, `--max-turns <NUMBER>` | Stop a task after this many answers of the model |
| `--timeout <SECONDS>` | Stop a task after this many seconds |
| `--budget <DOLLARS>` | Stop when this much is spent, by all agents together |
| `--system-prompt <TEXT>` | Replace the system prompt |
| `--append-system-prompt <TEXT>` | Add to the system prompt |
| `--inline` | Keep the conversation in the terminal's own scrollback |
| `--plain` | Chat line by line |
| `--no-animation` | Nothing moves on its own |

## Commands

| Command | |
| --- | --- |
| `kosmo sessions [--all] [--limit <NUMBER>]` | List earlier sessions, of this project or of all |
| `kosmo login [PROVIDER] [--device]` | Enter the key of a provider, or sign in with ChatGPT: `kosmo login codex`. Without a provider, shows what there is a key for |
| `kosmo logout <PROVIDER>` | Forget the key or the login |
| `kosmo trust [--status] [--revoke]` | Use all settings and MCP servers of this project, after you reviewed them |
| `kosmo mcp …` | [MCP servers](/docs/mcp/) |
| `kosmo acp` | Work for an [editor](/docs/acp/) or another program |
| `kosmo update [--check] [--beta]` | Get the newest release |
| `kosmo import [FILE]` | Take over what [version 0.x](/docs/upgrading/) saved since the first start |

## Environment

| Variable | |
| --- | --- |
| `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, … | Keys of [providers](/docs/providers/) |
| `TAVILY_API_KEY`, `EXA_API_KEY`, `BRAVE_API_KEY` | Keys for [web search](/docs/web/) |
| `KOSMO_TRUST_PROJECT=1` | Trust the project's config files, for CI |
| `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY` | A proxy for all connections |
| `VISUAL`, `EDITOR` | The editor for `Ctrl+G` |
| `NO_COLOR` | No colours in the chat line by line |
