---
title: "Coming from 0.x"
description: "What KosmoKrator 1.0 takes over from 0.x, and what is different."
sidebar:
  order: 4
---

KosmoKrator 1.0 is written anew in Rust. It is one small program that starts at once and doesn't need PHP.

`kosmo update` brings you from 0.8 to 1.0, unless you use the PHAR: then run the [install script](/docs/installation/).

## What moves over by itself

At its first start, 1.0 takes over from the old database:

- all sessions, so `kosmo -c` and `/resume` find them;
- memories;
- API keys, the ChatGPT login and the secrets of MCP servers;
- `~/.kosmo/config.yaml` and `mcp.json`, which are read as they are.

The old database is only read. If you use 0.8 again afterwards, `kosmo import` takes over what is new since then.

Not taken over: credentials of integrations and of the Telegram gateway.

## What is different

**No modes.** Edit, Plan and Ask are gone. Ask for a plan and you get one. `--read-only` makes sure that nothing changes; `--mode plan` and `--mode ask` still work and mean the same.

**Permissions.** Guardian and Argus are gone. KosmoKrator works freely inside the project, its commands run in a [sandbox](/docs/permissions/), and it asks before anything leaves it. Prometheus still turns the questions off. These settings have no effect any more: `agent.mode`, `tools.default_permission_mode` and `tools.guardian_safe_commands`.

**Force pushes, `git reset --hard` and `rm -rf`** were refused; now you are asked, and Prometheus allows them. To forbid them again, name them in `permissions.deny`.

**Agents have their own copy of the project.** Agents that write work in a git worktree, and their changes are merged when they are done. See [the swarm](/docs/agents/).

**Power commands are recipes.** `:review`, `:research` and the others are files now, and you can [write your own](/docs/recipes/). Skills are started with `:name` instead of `$name`.

**MCP tools are used directly**, without Lua. The commands are written with a space: `kosmo mcp list` instead of `kosmo mcp:list`. Servers and trust from before still count.

**JSON output** has the same main fields. The lines of `-o stream-json` are the agent's own events and look different; see [scripts and CI](/docs/headless/).

## What is gone

- Lua, and the OpenCompany integrations that were used through it. Many of those services have an MCP server.
- The PHP SDK. Programs can use [JSON output](/docs/headless/) or the [Agent Client Protocol](/docs/acp/).
- The Telegram gateway. It may come back in another form.
- The PHAR, completion sounds and the separate ANSI renderer. `--plain` gives a chat line by line.

Version 0.8 stays available on the [releases page](https://github.com/OpenCompanyApp/kosmokrator/releases).
