---
description: A large swarm of agents covers a task from every side
aliases: [swarm, nuke]
input: a task
emblem: "☄"
title: The swarm is unleashed
---
Throw a large swarm at this task and leave nothing unseen:

$ARGUMENTS

Look around first, so you can divide it well. Then start everything with one call in the background, linked with `depends_on`:

1. Fifteen to twenty-five agents, one for each side of the task that can be worked on alone. Use the role `explore` to find things out and `general` to change things; those that change things get different files. Say precisely where each looks, what it looks for, and how it reports. Agents with a large part may start their own.
2. Three to five agents that each depend on a group of related ones, and join, compare and check their results.
3. One agent, `compiler`, that depends on those and makes the whole of it.

Then end your answer; you are called when there are reports. Check the important claims yourself, close gaps, and give me the result with its evidence, not the story of the swarm.
