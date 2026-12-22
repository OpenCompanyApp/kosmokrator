---
title: "Tools"
description: "What the KosmoKrator agent can use to do its work."
sidebar:
  order: 3
---

The agent has these tools. You don't need to know them, but their names appear in the conversation and in JSON output.

| Tool | |
| --- | --- |
| `file_read` | Reads a text file, up to 2,000 lines at a time |
| `file_edit` | Replaces a text in a file |
| `file_write` | Creates or replaces a file |
| `apply_patch` | Changes several places or files in one step |
| `glob`, `grep` | Find files by name, and text in files. They leave out what `.gitignore` names, and files with secrets |
| `bash` | Runs a command in the [sandbox](/docs/permissions/) |
| `shell_output`, `shell_stop` | Look after commands in the background |
| `web_fetch`, `web_search` | Read a page, and [search the web](/docs/web/) |
| `tasks` | Keeps the plan that you see above the input |
| `ask_user` | Asks you a question |
| `memory_save`, `memory_search`, `history` | [Memories](/docs/sessions-memory/) and earlier conversations |
| `goal_update` | Ends the work towards a [goal](/docs/commands/#goals) |
| `agent`, `agent_control` | Start and steer [agents of the swarm](/docs/agents/) |
| `mcp_find`, `mcp_call` | Find and use tools of [MCP servers](/docs/mcp/), when there are any |

## Files

The agent has to read a file before it changes it. If the file changed since, by you or by a program, it has to read it again, so it doesn't overwrite your work. Line endings and file permissions stay as they are.

## Commands

A command runs with `bash`, without a terminal, and every call starts anew. After two minutes it is stopped, unless the agent asked for longer. What takes long, such as a server or a full test run, goes in the background: the agent does other things meanwhile and hears when it ends. Everything that is still running stops with KosmoKrator.

A long output is shortened for the agent, and the whole of it is kept in `~/.kosmo/data/outputs/`, where the agent can look something up.

Calls that don't get in each other's way run at the same time.
