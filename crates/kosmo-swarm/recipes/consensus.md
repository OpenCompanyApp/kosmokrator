---
description: A planner, an architect and a critic agree on a plan before anything is built
aliases: [council]
input: what to decide
emblem: "⚖"
title: The council convenes
---
Have a council work out a plan for this before anybody builds it:

$ARGUMENTS

If it is trivial, say so and give the plan directly. Otherwise start three agents in the role `plan` with one call, each depending on the ones before it:

- `planner`: what exactly has to happen, numbered criteria that can be checked, what is out of scope, assumptions and risks.
- `architect` (after the planner): whether that is feasible, the approach it recommends, at least two alternatives with their price, and the files that change.
- `critic` (after both): what they got wrong or left out, whether there is a simpler way, whether the criteria can really be checked. It has to prove its objections with the code.

Give each the task in full, and the files that matter. Then settle every objection yourself: accept it and change the plan, or say why it doesn't hold.

The result is the plan, not the work: the criteria, the approach and why, what was rejected, the risks, and ordered steps with files.
