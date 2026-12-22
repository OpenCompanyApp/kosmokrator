---
description: Looks after a pull request until it is merged, with its checks and reviews
aliases: [watch, shepherd]
input: a pull request
emblem: "◉"
title: The shepherd watches
---
Look after this pull request until it is merged, closed, or needs a person: $ARGUMENTS

Use `gh`; it needs network access. Start with the state, the checks and the review comments, and say what needs attention.

- A check fails: read its log. Repair the code when the code is wrong. Rerun it once when it clearly failed by chance. When the infrastructure is broken, say so and wait.
- A review asks for changes: make them, or answer why not.
- Everything is green and approved: say that it can be merged. Don't merge it yourself unless the user asked for that.

Wait with `gh pr checks --watch` in the background instead of asking again and again. Make the smallest repairs that solve the problem, and never force-push. Stop and report when three attempts at the same problem failed, or after an hour without progress.
