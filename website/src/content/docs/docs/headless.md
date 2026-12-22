---
title: "Scripts and CI"
description: "Run one task without interaction, with text, JSON or streaming JSON output."
sidebar:
  order: 1
---

Give a task as an argument, and KosmoKrator does it and ends:

```bash
kosmo "add a test for the empty cart"
git diff | kosmo "review this change"
kosmo ":review the last three commits"
```

Text from a pipe is added to the task. The answer goes to standard output, everything else to standard error.

## Permissions

There is nobody to ask, so whatever would need approval is refused, and the agent is told why. It works in the project and in the sandbox. To allow more:

- name commands in `permissions.allow`, for example `npm ci`, or set `permissions.network` to give all commands network ([permissions](/docs/permissions/));
- or use `--yolo`, which refuses only what is always forbidden. Use it where nothing can break, such as in a container.

`--read-only` makes sure that nothing is changed, for reviews and questions.

A project's own config file only counts after `kosmo trust`. In CI, set `KOSMO_TRUST_PROJECT=1`, but not for pull requests of people you don't trust: their files could then widen permissions.

## Limits

```bash
kosmo --max-turns 40 --timeout 900 --budget 2.50 "fix the failing tests"
```

`--max-turns` counts answers of the model, `--timeout` is in seconds and `--budget` in US dollars, for all agents together. The budget only counts models whose price is known.

## Output

`-o json` prints one object at the end:

```json
{
  "type": "result",
  "text": "The test passes now. …",
  "session": "1a29fd2213c9239",
  "model": "Anthropic · Claude Opus 5.5",
  "duration_ms": 24669,
  "turns": 2,
  "usage": { "tokens_in": 9790, "tokens_out": 1762 },
  "cost": 0.0154,
  "errors": [],
  "tool_calls": [{ "name": "bash", "success": true, "duration_ms": 30 }],
  "agents": []
}
```

`cost` is `null` when the price is not known. `agents` has one entry for every agent that worked, with its `status` and `cost`, and a `reason` if it failed. When the task fails, `type` is `error`, and there are also `error` and `exit_code`.

`-o stream-json` prints one object per line for everything that happens. Each has a `seq`, the time `at_ms`, the `agent` and a `type`, such as `text_delta`, `tool_started`, `tool_finished`, `usage_changed` or `turn_finished`. The last line is the result as above. New types can be added, so ignore those you don't know.

## Exit codes

| Code | |
| --- | --- |
| 0 | Done |
| 1 | Failed, or a limit was reached |
| 130, 143 | Interrupted by Ctrl+C or a termination signal |

## Sessions

A task is saved like any session, so `kosmo -c "now also update the docs"` goes on where it stopped. `--no-session` saves nothing.

## In GitHub Actions

```yaml
- run: curl -fsSL https://raw.githubusercontent.com/OpenCompanyApp/kosmokrator/main/install.sh | bash
- run: kosmo --read-only --budget 1 -o json "review the changes of this branch against origin/main" > review.json
  env:
    ANTHROPIC_API_KEY: ${{ secrets.ANTHROPIC_API_KEY }}
```

On runners where user namespaces are switched off, the sandbox uses Landlock. Where neither works, commands that do more than read are refused; use `--yolo` there, because the runner itself is thrown away.
