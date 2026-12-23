---
title: "The swarm"
description: "Agents that work at the same time, each in its own copy of the project, with checks, merging and a live dashboard."
sidebar:
  order: 1
---

When work has parts that are independent, the main agent can hand them out to other agents. It decides that by itself, or you ask for it:

```text
use an agent for each of the five packages to replace the old logger, and check their work
```

## How it goes

1. The main agent starts agents, each with a task, a role and a name.
2. Up to ten work at the same time; the others wait for a place.
3. Agents that write each get their own copy of the project as it is at that moment, uncommitted changes included. The copy is a git worktree in `~/.kosmo/worktrees/`.
4. When one is done, its changes are merged into your folder as changed files. Your commits and your index stay as they are.
5. It reports to the agent that started it.

If the project changed in the same place meanwhile, the agent gets the conflict and solves it. When that fails twice, nothing of it is merged. The work is not lost: it is kept in git under `refs/kosmo/`, and the report gives the name.

Without a git repository there are no copies, and agents that write work one after another.

## What an agent can be given

| | |
| --- | --- |
| Role | What kind of agent it is, see below |
| Dependencies | Agents that have to finish first; it gets their reports |
| Group | Agents of the same group work one after another |
| Check | Another agent tries to find mistakes before the changes are merged. If it finds some, the agent repairs them, at most twice |
| Model | Another model than usual |
| Budget | The most it may cost |

Say it in your own words, such as "have the database part checked" or "spend at most two dollars on this".

Agents can start agents of their own, up to three levels deep. None ever gets more rights than the one that started it.

## Roles

| Role | |
| --- | --- |
| `general` | Does a piece of work, in its own copy of the project |
| `explore` | Finds things out, and changes nothing |
| `plan` | Works out how to do something, and changes nothing |
| `verify` | Checks finished work and tries to break it. Its own changes are thrown away |

You can [add roles](/docs/recipes/#roles) or replace these.

## Watch and steer

`Ctrl+S` opens the dashboard, where you can read along with every agent, send it a message, pause it and stop it. In the conversation, `/stop api-tests` stops one, and `Esc` interrupts the main agent. A message to an agent that is done makes it go on, with everything it knows.

An agent that keeps doing the same thing without result is warned, and then stopped.

## When it is interrupted

Everything is written down as it happens. If KosmoKrator or the machine stops, `kosmo -c` continues the session, and agents that were not done go on where they were. Reports that nobody had read yet are delivered. Copies that nobody used for a month are removed.

## Cost

Ten agents spend about ten times as fast as one. `/usage` and the dashboard show what it costs. `--budget` sets a limit for all agents of a session together, and `agent.subagent_model` lets agents use a cheaper model. All [settings of the swarm](/docs/configuration/#swarm).
