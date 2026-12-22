Write what another agent needs to go on with the work without having seen any of it. Answer in exactly this form:

<summary>
## Goal
What the user wants, with their constraints and preferences.

## Decisions
Choices that were made and why, including approaches that failed.

## Done
What is finished, with file paths and the names that matter.

## Now
What was going on at the very end, what is left, and the next step.

## Files
Files that were read or changed and still matter, each with a few words.
</summary>
<facts>
[{"kind": "project", "title": "short label", "content": "one or two sentences"}]
</facts>

Be specific: paths, commands, names, exact error messages. Leave out what the code itself shows.

`facts` is a JSON list of things worth knowing in other sessions: `project` for the code base, `user` for how the user likes to work, `decision` for a choice with its reason. Only durable facts that are not obvious from the code, never secrets. Usually the list is short or empty: `[]`.
