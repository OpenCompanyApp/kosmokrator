---
description: Removes needless code without changing what the program does
aliases: [clean]
default: the changes on this branch, or the whole project when there are none
emblem: "✂"
title: Purification
---
Remove needless code here, without changing behaviour: $ARGUMENTS

Look for abstractions with one use, options nobody sets, code nobody calls, comments that repeat the code, checks for things that can't happen, wrappers that only pass on, and tests that test nothing.

Run the tests first, so you know where you start. Then work in small steps: delete before you simplify, and simplify before you rewrite. Run the tests after each step and take back what breaks them. Check with a search that something is really unused, also in configuration and templates. Leave things alone when you are not sure, and leave deliberate design alone.

Don't add anything. End with what is gone, what became simpler, and what you left and why.
