---
description: A line of specialists, from the plan to the repairs
aliases: [squad]
input: a task
emblem: "⛭"
title: The team assembles
---
Have this done by a team in which each builds on the ones before:

$ARGUMENTS

Start the first four agents with one call. Each depends on all before it, so it gets their reports. Give each the whole task.

- `planner`, role `plan`: the goal, what is out of scope, numbered criteria that can be checked.
- `architect`, role `plan`: the approach, the alternatives it rejects, the files and interfaces, the risks.
- `executor`, role `general`: builds it as designed, with tests, and reports where it had to deviate and why.
- `verifier`, role `verify`: goes through the criteria one by one, runs the tests, tries to break it, and reports pass or fail with evidence.

When the work can be divided into parts that change different files, start one executor for each part.

If the verifier finds problems, send them to the executor with `agent_control`, and have the verifier check again. Stop after three rounds.

End with what was built, the criteria with their proof, and what is open.
