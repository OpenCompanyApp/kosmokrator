---
title: "Troubleshooting"
description: "Solutions for problems with keys, the sandbox, permissions, the terminal, MCP servers and updates."
sidebar:
  order: 7
---

## Keys and models

**It says that a key is missing or refused.** `kosmo login` shows for every provider whether there is a key. A key that you entered goes before the one in the environment, so an old one can be in the way: `kosmo logout <provider>` removes it.

**It takes the wrong provider.** Some models are offered by several. Name the provider too: `kosmo -m anthropic/claude-opus-5-5`.

**404 with an own address for Anthropic.** `providers.anthropic.url` has to end with `/v1`.

**It keeps trying again.** When a provider is overloaded or the connection is gone, KosmoKrator tries until it works and says why. `Esc` stops it, and `agent.max_retries` sets a limit.

## Commands

**"No sandbox works on this system."** Commands then need approval unless they only read. On Linux, this happens when user namespaces are switched off and the kernel is older than 5.13 or has no Landlock. Containers often forbid namespaces; in one of those you can use `--yolo`, because the container is the limit already.

**A command fails with "Read-only file system" or can't reach the network.** That is the sandbox. The agent normally asks for more access by itself. To allow it for good, add the command to `permissions.allow` or a folder to `permissions.writable_paths`.

**A tool can't find its settings or login in the home folder.** Keys and private folders are hidden in the sandbox, as are variables that look like secrets. Let the agent run that command with full access.

## Settings

**A project's setting has no effect.** Look at the notice at the start: the file may not be trusted yet. `kosmo trust --status` shows it.

**Settings of 0.x are ignored.** Modes and permission modes are gone; see [coming from 0.x](/docs/upgrading/).

## The interface

**Colours are hard to read.** Set `ui.theme` to `dark` or `light`, in case the terminal doesn't tell which it is.

**`Shift+Enter` sends instead of starting a new line.** The terminal doesn't tell the two apart. Use `Alt+Enter` or `Ctrl+J`.

**The screen is garbled.** `Ctrl+L` draws it again. If it doesn't help, try `kosmo --inline` or `kosmo --plain`.

**I can't select text.** Hold `Shift`, or `Option` in some terminals on macOS.

## MCP servers

**A server is left out.** One from a project waits for `kosmo trust`. `kosmo mcp tools <name>` connects and shows what goes wrong.

**It works in the terminal but not here.** A server only gets a few variables of your environment. Name what it needs in `env`.

## Agents

**The work of an agent was not merged.** Its report names a reference such as `refs/kosmo/…`. `git show` and `git diff` with that name show the work, and `git checkout <name> -- <file>` takes a file from it.

## Updates

**It can't write to its folder.** If it belongs to root, use `sudo kosmo update`, or install it in a folder of your own.

**The PHAR doesn't get past 0.8.** Version 1.0 has none. Use the [install script](/docs/installation/).

## Report a problem

[Open an issue](https://github.com/OpenCompanyApp/kosmokrator/issues) with `kosmo --version`, your system and terminal, and what happened. Look through what you paste, so there are no keys or private code in it.
