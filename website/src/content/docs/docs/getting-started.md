---
title: "Getting started"
description: "Install KosmoKrator, connect a model and make your first change."
sidebar:
  order: 2
---

## 1. Install

```bash
curl -fsSL https://raw.githubusercontent.com/OpenCompanyApp/kosmokrator/main/install.sh | bash
```

This puts `kosmo` in `/usr/local/bin`, for Linux or macOS. [Installation](/docs/installation/) has the other ways.

## 2. Connect a model

Go to a project and start it:

```bash
cd ~/code/my-project
kosmo
```

The first time it asks for a provider. Paste an API key, or sign in with a ChatGPT subscription. An API key in the environment, such as `ANTHROPIC_API_KEY`, is found by itself. [Models and providers](/docs/providers/) lists all of them.

## 3. Ask for something

```text
the login test fails since yesterday, find out why and fix it
```

You see what it reads and changes while it works. Some things that help:

- `@` finds a file to mention.
- Keep typing while it works; it reads your message before its next step.
- `Esc` interrupts it.
- `/help` shows all commands and keys.

There are no modes. Ask for a plan and you get a plan; ask for a change and you get a change. To be sure that nothing is changed, start it with `kosmo --read-only`.

## 4. Know what it may do

KosmoKrator changes files in the project without asking. Its shell commands run in a sandbox: they can't write outside the project and have no network. For anything beyond that it asks you first. Work in a git repository, so that you can see and undo what it did.

[Permissions and sandbox](/docs/permissions/) has the details.

## 5. Go on later

```bash
kosmo -c
```

This continues the latest session of the project, also when it was cut off, including agents that were still at work.

## What next

- Write an `AGENTS.md` with what an agent should know about your project, or let `:deepinit` write it.
- Try a recipe: `:review` looks at your uncommitted changes from four sides.
- For large work, ask for several agents, and watch them with `Ctrl+S`. See [the swarm](/docs/agents/).
