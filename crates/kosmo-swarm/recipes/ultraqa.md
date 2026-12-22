---
description: Tests, repairs and tests again until everything passes
aliases: [qa]
default: the whole project
emblem: "∞"
title: The cycle begins
---
Get all tests to pass: $ARGUMENTS

Run them all and note the number of failures. Then go around, at most five times:

1. Find the cause of each failure: a mistake in the code, in the test, in the setup, or chance. Failures with the same cause are one problem.
2. Repair, the code first. Change a test only when the test is wrong, and say why. Never skip or weaken one to make it pass.
3. Run them again. There have to be fewer failures than before; if there are more, take back this round and try another way.

Causes in different parts of the project can go to agents at the same time.

After three rounds, look for one deeper cause behind the rest. End with the numbers of each round, what was wrong, and what still fails and why.
