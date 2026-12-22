---
description: Finds the cause of a problem with hypotheses and proof
aliases: [debug]
input: a problem
emblem: "⌖"
title: The hunt begins
---
Find the cause of this problem, with proof:

$ARGUMENTS

1. Reproduce it if you can, as small as possible.
2. Write down five or more possible causes, each concrete: which file, which data, which order of events. Use the message, the code, recent commits and how such systems usually fail. Order them by likelihood.
3. For the most likely ones, think of the test that tells them apart best: a search, a log line, a small script, `git bisect`. Do that first.
4. After each result, adjust the order and say what is ruled out. Don't fall in love with the first idea.
5. When one is left, prove it: make the problem appear and disappear.

Report the cause in one sentence, the evidence, how exactly it leads to the problem, and the repair with a way to check it. When several causes play together, name them all. Remove what you added for the search. Repair it only if I asked for that.
