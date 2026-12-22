---
title: "Sessions and memory"
description: "Continue earlier sessions, and what KosmoKrator remembers between them."
sidebar:
  order: 5
---

## Sessions

Every conversation is saved while it happens. A crash or a lost connection loses nothing that you have seen.

```bash
kosmo -c                 # the latest session of this project
kosmo sessions           # list them
kosmo --session 1a29fd   # a certain one; the beginning of its id is enough
```

In the interface, `/resume` lists them. A session belongs to its project, and [agents](/docs/agents/) that were not done go on with it. `--no-session` saves nothing.

The agent can search your earlier conversations in a project, so you can say "do it like last week with the importer".

## Memories

A memory is a short fact that is there in every session:

| Kind | Where | |
| --- | --- | --- |
| `user` | all projects | How you like to work |
| `project` | this project | What its files don't show |
| `decision` | this project | A choice, with its reason |

The agent saves one when it learns something that will help later, when you ask for it ("remember that we never squash"), and when it summarizes a long conversation. It doesn't save secrets.

`/memories` lists them, shows where they came from and can forget them. To change one, tell the agent. It gets the pinned and the latest ones in full and the titles of others, and it can search them all; "always keep that in mind" pins one. Memories are treated as background that may be out of date, not as orders. What must always apply belongs in `AGENTS.md` or in `~/.kosmo/instructions.md`.

## Where it is

Sessions and memories are in an SQLite database in `~/.kosmo/data/`, on your machine only. What the agent reads and what you write goes to the provider of the model you use, and nowhere else.
