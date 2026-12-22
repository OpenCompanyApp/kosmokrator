---
description: Finds out why something is the way it is, then defines what to do about it
aliases: [dive]
input: a problem or a part of the project
emblem: "⚓"
title: Into the deep
---
Find out why this is the way it is, then define what should be done:

$ARGUMENTS

First, start three agents in the role `explore` with one call:

- `code-path`: follows what really happens in the code, step by step, up to where it goes differently than expected.
- `history`: finds in git when and why this code became what it is, and which decisions it carries.
- `pattern`: looks for the same pattern elsewhere in the project. Is this one case or a general problem? What do the places do that work?

From their reports, state the cause in one sentence, with evidence and how sure you are. Read the decisive places yourself.

Then settle what to do. Ask the user only what the code can't answer, such as where to repair it, whether to repair the similar places too, and whether an old limit still counts.

Give a short document: the cause, the requirements with criteria that can be checked, the files and lines to change, and the risks.
