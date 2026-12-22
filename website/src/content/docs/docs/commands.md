---
title: "Commands and keys"
description: "All slash commands and keys of the KosmoKrator interface."
sidebar:
  order: 2
---

## Commands

| Command | Also | |
| --- | --- | --- |
| `/help` | `/keys` | Commands and keys |
| `/new` | `/clear` | Start a new session |
| `/resume` | `/sessions` | Go on with an earlier session |
| `/model` | `/models` | Choose the model of this session |
| `/effort` | `/thinking` | Choose how hard the model thinks |
| `/agents` | `/swarm`, `/dashboard` | All agents, what they do, and control over them |
| `/stop [agent]` | | Stop one agent, or all of them |
| `/goal [what to reach]` | | Let the agent work until a goal is reached |
| `/compact` | `/summarize` | Summarize the conversation to make room |
| `/memories` | `/memory` | What is remembered about you and this project |
| `/settings` | `/config` | Change settings |
| `/setup` | `/login`, `/key` | Enter the key of a provider, or sign in with ChatGPT |
| `/mcp` | `/servers` | MCP servers, their tools and logins |
| `/prometheus` | `/yolo` | Work without asking for permission, or ask again |
| `/usage` | `/cost` | Tokens and cost of this session |
| `/copy` | | Copy the last answer |
| `/editor` | `/edit` | Write in your own editor |
| `/trust` | | Review and use this project's config files and MCP servers |
| `/theogony` | `/intro` | How the cosmos came to be |
| `/quit` | `/exit`, `/q` | Leave |

What starts with a `:` is a [recipe](/docs/recipes/), such as `:review`.

### Goals

`/goal all tests pass and the linter is quiet` keeps the agent working: when it ends an answer and the goal is still open, it goes on by itself. It stops when the goal is reached, when it finds that it can't be reached, or when you interrupt it. `/goal` alone takes the goal back. For an upper limit, start KosmoKrator with `--budget`.

## Keys

| Key | |
| --- | --- |
| `Enter` | Send. While the agent works, it reads this before its next step |
| `Shift+Enter`, `Alt+Enter`, `Ctrl+J` | New line |
| `Esc` | Close what is open, go back to the main agent, or interrupt |
| `Ctrl+C` | Clear the text, interrupt, and twice to leave |
| `↑` `↓` | Earlier texts |
| `Ctrl+P` | Everything there is |
| `Ctrl+S` | The swarm |
| `Ctrl+O` | Show everything in full, or not any more |
| `Ctrl+G` | Write in your own editor |
| `Page up`, `Page down`, mouse wheel | Scroll |
| `Ctrl+End` | Back to the end |
| `Ctrl+L` | Draw the screen again |
| `Ctrl+Z` | Stop until `fg` |
