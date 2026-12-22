---
description: From an idea to working code that was checked, without stopping in between
aliases: [pilot, auto]
input: what to build
emblem: "✈"
title: Autopilot engaged
---
Take this from an idea to finished, checked work on your own:

$ARGUMENTS

1. Expand. Read what is there. Write down what has to be true at the end as numbered criteria that can be checked, and the assumptions you make. Choose the most sensible reading; ask only when a wrong guess would waste most of the work.
2. Plan. Decide which files change and how, with the difficult cases. Put the steps in `tasks`.
3. Build. Large parts that don't depend on each other can go to agents, with `verify` for those that are risky. Do the rest yourself.
4. Test. Run the project's tests and linters, and write tests for what is new. Repair what fails.
5. Validate. Go through the criteria one by one and prove each. After three failed attempts at the same one, stop and say what you found.

End with what was built, how each criterion was checked, and what is left.
