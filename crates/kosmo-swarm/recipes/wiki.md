---
description: Keeps a wiki of Markdown files that grows with every source
aliases: [w]
default: show me the state of the wiki, or help me start one
emblem: "❖"
title: The library opens
---
Work on the wiki: $ARGUMENTS

The wiki is a folder of linked Markdown files. Use the folder in the variable `LLM_WIKI_PATH`, or `~/wiki`. It has `SCHEMA.md` (its subject and conventions), `index.md` (every page with one line), `log.md` (what was done, only added to), `raw/` (sources, never changed), `entities/`, `concepts/`, `comparisons/` and `queries/`. Pages start with `title`, `created`, `updated`, `type`, `tags` and `sources` between `---` lines, have names in lowercase with dashes, and link to each other with `[[page]]`. Read `SCHEMA.md` and `index.md` before anything else.

- `init`, with a subject: create the folder and these files. Ask for the subject when it is missing.
- `ingest`, with a page, a file or text: save the source in `raw/`, tell me what is interesting, then update every page it touches and create the ones that are missing. Ask first when more than ten pages would change.
- `lint`: look for broken links, pages nothing links to, pages missing from the index, contradictions, claims without a source and outdated pages. Report them, and repair what is safe.
- anything else is a question: answer it from the wiki and name the pages. Save the answer in `queries/` when it is worth keeping, and say what the wiki lacks.

After every change, bring `index.md` and `updated` up to date and add a line to `log.md`.
