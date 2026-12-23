---
title: "Permissions and sandbox"
description: "What KosmoKrator may do without asking, how its sandbox works, Prometheus, read-only sessions and trusted projects."
sidebar:
  order: 3
---

Inside the project KosmoKrator works freely. It asks before anything leaves the project, and some things it never does.

| | |
| --- | --- |
| **Without asking** | Read files, change files in the project, run commands in the sandbox, read public web pages |
| **After asking** | Change files elsewhere, give a command network or full access, use tools of MCP servers, do what is hard to undo |
| **Never** | Read files with secrets, write into `.git`, delete a system folder or your home folder, overwrite a disk |

The project is the git repository you are in, or else the folder.

## The sandbox

Every shell command runs in a sandbox that the operating system enforces. The command and everything it starts

- can change only the project, temporary folders and a cache of its own;
- has no network;
- can't see keys and private data, such as `~/.ssh`, browser profiles and KosmoKrator's own keys, and doesn't get variables that look like secrets;
- can't change git's settings and hooks, which would run later outside the sandbox.

When a command needs more, the agent has to say so and why, and you decide. *Network* keeps the sandbox but adds the network and package caches, for example for `npm install`. *Full access* runs the command without a sandbox.

| System | |
| --- | --- |
| Linux | Namespaces. Where those are switched off, Landlock, which can't hide everything that namespaces can |
| macOS | Seatbelt. Commands can still reach servers on your own machine |

Where none of them works, commands need your approval unless they only read. KosmoKrator says so at the start.

## What it asks about, even inside the project

Some commands are hard to undo or reach others: pushing and force pushing, `git reset --hard`, deleting folders that a build doesn't create again, `sudo`, publishing a package, `terraform apply`, changing permissions of whole folders, and commands that name a file with secrets.

## Rules

```yaml
permissions:
  allow:
    - npm ci
    - npm run *
    - git push origin *
  deny:
    - git push --force
    - rm -r
  network: off
  writable_paths:
    - ~/code/shared
  protected_paths:
    - secrets/*
```

A rule is the beginning of a command. `*` stands for one word, or for everything that follows at the end. Options can stand anywhere: `git push --force` also covers `git push origin main --force`.

- `allow` commands run without asking, also with the network or full access that they ask for. A line with several commands needs a rule for each. What is always forbidden stays forbidden.
- `deny` commands never run, also with Prometheus.

A `deny` rule recognizes a command by its text, and there are always other ways to write something. Rely on the sandbox for what must not happen, and on the remote's own rules to protect a branch.

## Files with secrets

`.env` files, private keys, `.netrc` and similar are neither read nor written, and searches leave them out. Examples such as `.env.example` are open. `permissions.protected_paths` adds more. Commands in the sandbox can still read such files in the project, for instance when your tests load `.env`; a command that names one is asked about.

## Prometheus

`/prometheus`, `--yolo` or `--prometheus` turns all questions off for the session, and commands run without a sandbox. What is in "never" and in `deny` still counts. Use it where nothing can break, such as in a container or a virtual machine: it can also force push and delete the project.

## Only looking

`--read-only` changes nothing. Files can't be written, and commands run in a sandbox that can't change anything either.

## Files of a project

A repository can bring its own settings and MCP servers. These could widen permissions, send your key to another server or start a program. So until you say that you trust them, only harmless settings count. `/trust` shows the files before you decide; `kosmo trust` accepts them right away, so look at them first. A file that changes has to be trusted again.

`AGENTS.md`, roles, recipes and skills of a project are read without trust, because they are only text for the agent. They can't change permissions. Still, they can tell the agent to do something you don't want, so look twice at what it asks when you work in a repository of somebody else.

## In the swarm

An agent never gets more than the one that started it. What you allow for the session counts for all of them.

## Without interaction

Nobody can answer there, so whatever would be asked is refused. See [scripts and CI](/docs/headless/#permissions).
