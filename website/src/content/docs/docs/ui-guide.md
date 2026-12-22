---
title: "The interface"
description: "The conversation, input, approvals, swarm dashboard and dialogs of KosmoKrator."
sidebar:
  order: 1
---

Start `kosmo` in a project. The conversation fills the screen, with the input at the bottom and, when there is one, the agent's plan above it. The line at the bottom shows the model, how full the context is and what the session cost.

## Writing

- `Enter` sends. `Shift+Enter`, `Alt+Enter` or `Ctrl+J` starts a new line.
- `/` starts a [command](/docs/commands/), `:` a [recipe](/docs/recipes/), and `@` finds a file.
- `↑` and `↓` go through what you wrote before, also in other sessions.
- A large text that you paste is folded in the input and sent in full.
- `Ctrl+G` opens your own editor, from `$VISUAL` or `$EDITOR`.

You can write while the agent works. Your message waits below the conversation until the agent reads it, before its next step.

## Reading

Every tool call has a card: a command with its output, a changed file with its difference. Long ones are shortened, and the model's thoughts take one line. `Ctrl+O` shows everything in full.

Scroll with the mouse wheel or `Page up` and `Page down`; `Ctrl+End` goes back to the end. To select text with the mouse, hold `Shift`. `/copy` copies the last answer.

## Approvals and questions

When something needs your approval, a question appears above the input:

- **Yes** allows this once.
- **Yes, for this whole session** also allows what is alike; the question says what that covers.
- **No** refuses it. You can say what to do instead.

Questions of all agents wait in one queue, with the name of the agent that asks. One only appears after you have stopped typing for a moment, so a stray key doesn't approve anything.

## The swarm

Agents that work for the main one have a live card in the conversation. `Ctrl+S` or `/agents` opens the dashboard with all of them, their progress and their cost:

| Key | |
| --- | --- |
| `Enter` | Open the conversation of an agent; `Esc` goes back |
| `m` | Send it a message |
| `p` | Pause it, or let it go on |
| `s` | Stop it |
| `S` | Stop all |

## Dialogs

`Ctrl+P` lists everything there is. From there or with a command you can choose a model, how hard it thinks and an earlier session, look through memories, change [settings](/docs/configuration/), enter keys, and review the files of a project before you [trust](/docs/permissions/#files-of-a-project) them.

## Look

The colours follow your terminal, dark or light; `ui.theme` fixes one. `--no-animation` or `ui.motion: off` stops all movement, `ui.intro: off` leaves out the logo, and `ui.bell: off` the bell. `/theogony` tells how the cosmos came to be.

## Other terminals

| | |
| --- | --- |
| `kosmo --inline` | Keeps the conversation in the terminal's own scrollback. `ui.fullscreen: off` makes that the default |
| `kosmo --plain` | A chat line by line, for terminals that can't show the interface and for screen readers. It is chosen by itself when `TERM=dumb` |
