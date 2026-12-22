---
description: Reviews changes from four sides and reports only what was confirmed
aliases: [cr]
default: all changes that are not committed; if there are none, this branch compared with the main branch
emblem: "⌕"
title: The changes are examined
---
Review these changes: $ARGUMENTS

Find out how to show them, for example with `git diff` or `gh pr diff`, and read them.

For more than a small change, start four agents in the role `explore` with one call. Tell each how to see the changes, what they are for, and which side is theirs:

- `review-correctness`: wrong logic, missing cases, wrong use of functions, broken callers, races.
- `review-security`: hostile input, rights, secrets, unsafe defaults.
- `review-quality`: what will be hard to understand or to change, what this project does differently, tests that are missing.
- `review-performance`: needless work, queries in loops, leaks, waiting in the wrong place.

Each reports problems with file, line, what goes wrong in which situation, and how to solve it.

Then check every serious finding yourself in the code. Drop what doesn't hold, what was there before these changes, what a linter finds, and matters of taste. Join what is the same.

Report the rest, the most serious first: `path:line`, what goes wrong and when, and the solution. If there is nothing, say so. Change nothing.
