---
title: "Recipes, roles and skills"
description: "The built-in recipes of KosmoKrator, and how to write your own recipes, roles and skills."
sidebar:
  order: 2
---

## Recipes

A recipe is a way to work that is written down. Start one with a colon, and say what it is about:

```text
:review the changes since yesterday
:trace the upload hangs with files over 2 GB
```

| Recipe | Also | |
| --- | --- | --- |
| `:autopilot` | `:auto`, `:pilot` | From an idea to working code that was checked, without stopping in between |
| `:babysit` | `:shepherd`, `:watch` | Looks after a pull request until it is merged, with its checks and reviews |
| `:cancel` | | Ends all work that is still going on |
| `:consensus` | `:council` | A planner, an architect and a critic agree on a plan before anything is built |
| `:deepdive` | `:dive` | Finds out why something is the way it is, then defines what to do about it |
| `:deepinit` | `:init`, `:map` | Studies the whole project and writes `AGENTS.md` for people and agents |
| `:deslop` | `:clean` | Removes needless code without changing what the program does |
| `:docs` | `:doc` | Compares the documentation with the code and corrects it |
| `:doctor` | `:diag` | Checks whether everything needed to work on this project is there and works |
| `:interview` | `:socrates` | Asks the right questions until it is clear what is wanted |
| `:learner` | `:learn` | Takes a lesson from this conversation and remembers it |
| `:legion` | `:perspectives` | Five minds look at a task from five sides, and the Moirai weave their work together |
| `:ralph` | `:sisyphus`, `:persist` | Tries again until it really works |
| `:release` | `:ship` | Prepares and publishes a release, step by step |
| `:replay` | `:redo` | Does earlier work from this conversation again, with changes if you like |
| `:research` | `:sci` | Several agents study a question from different sides, and the answers are compared |
| `:review` | `:cr` | Reviews changes from four sides and reports only what was confirmed |
| `:team` | `:squad` | A line of specialists, from the plan to the repairs |
| `:trace` | `:debug` | Finds the cause of a problem with hypotheses and proof |
| `:ultraqa` | `:qa` | Tests, repairs and tests again until everything passes |
| `:unleash` | `:swarm`, `:nuke` | A large swarm of agents covers a task from every side |
| `:wiki` | `:w` | Keeps a wiki of Markdown files that grows with every source |

### Write your own

Put a file such as `changelog.md` in `~/.kosmo/recipes/`, or in `.kosmo/recipes/` of a project to share it:

```markdown
---
description: Writes the changelog entry for the current branch
aliases: [cl]
default: all commits since the main branch
---
Look at $ARGUMENTS and write an entry for CHANGELOG.md, in the style of the
entries that are there. Only what matters to users. Show it before you save it.
```

`:changelog` or `:cl` starts it. What you write after the name takes the place of `$ARGUMENTS`; without it, it is added at the end. `default` applies when you write nothing. If something is needed, use `input` instead, with what it is: `input: a version`. A file with the name of a built-in recipe replaces it, and a file of the project goes before yours.

## Roles

A role is a kind of [agent](/docs/agents/). Put a file such as `designer.md` in `~/.kosmo/agents/` or `.kosmo/agents/`:

```markdown
---
description: Improves the look of pages without touching what they do
access: write
model: claude-sonnet-5-5
effort: medium
---
You improve the look of web pages. Keep to the colours and sizes in
`theme.css`. Look at the result in both light and dark.
```

The main agent sees the `description` and chooses the role when it fits, or when you ask for it. `access` is

- `read`: changes nothing (the default);
- `write`: works in a copy of the project, and its changes are merged;
- `scratch`: works in a copy that is thrown away.

`model` and `effort` are optional.

## Skills

A skill is a folder with a `SKILL.md`, in the format that other agents use as well. KosmoKrator looks in `~/.kosmo/skills/`, and in a project in `.agents/skills/` and `.kosmo/skills/`:

```markdown
---
name: database-migrations
description: How to change the database schema in this project. Use for every change to tables or columns.
---
1. Never edit a migration that is on the main branch…
```

The agent knows the names and descriptions of all skills, and reads one when the work calls for it. You can also start it yourself with `:database-migrations`. Other files in the folder, such as scripts, can be mentioned in the text.
