---
description: Prepares and publishes a release, step by step
aliases: [ship]
default: choose the version from the changes
emblem: "➤"
title: Sealed and shipped
---
Make a release of this project. Version: $ARGUMENTS

Find out first how this project releases: its documentation, workflows, scripts and earlier tags. Follow that way where it differs from this one.

1. Make sure the branch is the right one, up to date and clean, and that its checks are green.
2. Look at the changes since the last tag. Without a given version, decide it by the project's scheme: something breaks, something is new, or only repairs.
3. Change the version everywhere it is written, and complete the changelog in its style.
4. Run the tests and linters. Stop when anything fails.
5. Show me the version, the changelog and the exact commands that come next, and ask before you commit, tag, push or publish. Others will see it, and it can't be undone.
6. After my yes, do it, watch the release to its end, and check that it is really there.

Never skip a step that failed. Report the links at the end.
