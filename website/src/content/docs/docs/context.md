---
title: "Long conversations"
description: "How KosmoKrator keeps long sessions within the context of the model, and what they cost."
sidebar:
  order: 4
---

A model can only see so much at once: its context. The line at the bottom shows how full it is.

## Summaries

When the context is 75% full, KosmoKrator writes a summary and goes on with that: the goal, decisions, what is done, what is next and which files matter. Your own messages stay word for word. What is worth knowing in other sessions becomes a [memory](/docs/sessions-memory/).

`/compact` does it right away, for instance before you begin something new in the same session. `context.compact_threshold` changes the 75%. The full conversation stays in the session: you can still scroll through it, and the agent can look things up in it.

## Keeping it small

- Start a new session with `/new` for new work. It knows your instructions and memories.
- Hand out what needs a lot of reading. An [agent](/docs/agents/) has a context of its own and returns only its report.
- Keep `AGENTS.md` short; every request contains it.

## Cost

Providers charge much less for the part of a conversation that they have seen before. That is why KosmoKrator never changes earlier messages, its instructions or its list of tools during a conversation: they stay in the provider's cache. A summary, another model and a long pause mean that the cache starts anew.

`/usage` shows what the session used and cost. The numbers come from the provider and the known prices; with a subscription, they only tell what it would have cost.
