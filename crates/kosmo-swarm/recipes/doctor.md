---
description: Checks whether everything needed to work on this project is there and works
aliases: [diag]
default: the whole setup
emblem: "✚"
title: Diagnosis
---
Check whether everything needed to work on this project is in order: $ARGUMENTS

Find out from the project itself what it needs, then check:

- languages and tools, with the versions the project asks for
- installed packages, and whether they match the lock files
- configuration that has to exist; look at the names of settings, never at secret values
- services such as databases, when the project uses them
- whether it builds, and what the tests and linters say
- the state of git: unfinished merges, odd remains

Repair nothing. Give one line per check, starting with ✓, ⚠ or ✗, with the exact command that solves each problem, and the totals at the end.
