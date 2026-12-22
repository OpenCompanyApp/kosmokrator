<?php

namespace Kosmokrator\Tool\Permission;

use Kosmokrator\Tool\Permission\Shell\ShellCommandSplitter;

/**
 * A single permission rule that binds a tool name to an action (Ask / Deny),
 * optionally carrying deny-pattern globs that block specific command arguments.
 *
 * Evaluated by PermissionEvaluator during the rule-matching phase.
 */
class PermissionRule
{
    /**
     * @param  string[]  $denyPatterns  Glob patterns for args that always deny (e.g. blocked bash commands)
     */
    public function __construct(
        public readonly string $toolName,
        public readonly PermissionAction $action,
        public readonly array $denyPatterns = [],
        public readonly ?string $denyReason = null,
    ) {}

    /**
     * Evaluate this rule against a tool call.
     * Returns the resolved result if this rule matches, or null if it doesn't apply.
     */
    public function evaluate(string $toolName, array $args): ?PermissionResult
    {
        if ($this->toolName !== $toolName) {
            return null;
        }

        // Check deny patterns against command-like input (bash/shell tools)
        $command = trim((string) ($args['command'] ?? $args['input'] ?? ''));
        $pattern = $this->matchingDenyPattern($command);
        if ($pattern !== null) {
            return new PermissionResult(
                PermissionAction::Deny,
                "Command matches blocked pattern '{$pattern}'",
            );
        }

        $reason = $this->denyReason;
        if ($reason === null && $this->action === PermissionAction::Deny) {
            $reason = "Tool '{$toolName}' is denied by policy.";
        }

        return new PermissionResult($this->action, $reason);
    }

    /**
     * Find the deny pattern that a shell command runs into, or null.
     *
     * Looks at the command as written and at every command it would start, so
     * chaining, wrappers such as sudo or bash -c, and git's global options do
     * not hide a blocked command.
     */
    public function matchingDenyPattern(string $command): ?string
    {
        if ($this->denyPatterns === [] || $command === '') {
            return null;
        }

        foreach ($this->denyPatterns as $pattern) {
            if (self::matchesGlob($command, $pattern)) {
                return $pattern;
            }
        }

        foreach (ShellCommandSplitter::startedCommands($command) as $started) {
            foreach ($this->denyPatterns as $pattern) {
                $regex = '/^'.str_replace(['\*', '\?'], ['.*', '.'], preg_quote($pattern, '/')).'$/is';
                if (preg_match($regex, $started) === 1) {
                    return $pattern;
                }
            }
        }

        return null;
    }

    /**
     * Match a value against a glob-style pattern (case-insensitive).
     *
     * The wildcard `*` matches within a single token (non-whitespace only)
     * to prevent patterns like `git *` from matching `git log && rm -rf /`.
     */
    public static function matchesGlob(string $value, string $pattern): bool
    {
        $regex = '/^'.str_replace(
            ['\*', '\?'],
            ['[^;&|`$><\n]*', '.'],
            preg_quote($pattern, '/'),
        ).'$/i';

        return (bool) preg_match($regex, $value);
    }
}
