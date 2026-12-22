<?php

declare(strict_types=1);

namespace Kosmokrator\Tool\Permission;

use Kosmokrator\Tool\Permission\Shell\ReadOnlyCommands;
use Kosmokrator\Tool\Permission\Shell\ShellCommandSplitter;

/**
 * Performs static heuristic analysis to decide if a tool call is safe enough
 * to auto-approve in Guardian mode — no LLM calls needed.
 *
 * Used by PermissionEvaluator when the active mode is Guardian. Also exposes
 * mutative-command detection used by Ask and Plan mode to enforce read-only bash.
 */
class GuardianEvaluator
{
    private const ALWAYS_SAFE = [
        'file_read',
        'glob',
        'grep',
        'task_create',
        'task_update',
        'task_list',
        'task_get',
        'shell_read',
        'shell_kill',
        'memory_save',
        'memory_search',
        'lua_list_docs',
        'lua_search_docs',
        'lua_read_doc',
    ];

    /**
     * @param  string[]  $safeCommandPatterns  Glob patterns for bash commands to auto-approve
     * @param  string[]  $blockedPaths  Glob patterns for files that may not be read or written
     */
    public function __construct(
        private readonly string $projectRoot,
        private readonly array $safeCommandPatterns = [],
        private readonly array $blockedPaths = [],
    ) {}

    /**
     * Determine if a tool call is safe to auto-approve in Guardian mode.
     * Pure static analysis — no LLM calls.
     */
    public function shouldAutoApprove(string $toolName, array $args): bool
    {
        if (in_array($toolName, self::ALWAYS_SAFE, true)) {
            return true;
        }

        if ($toolName === 'file_write' || $toolName === 'file_edit') {
            return $this->isInsideProject($args['path'] ?? '');
        }

        if ($toolName === 'bash') {
            return $this->isSafeCommand($args['command'] ?? '');
        }

        if ($toolName === 'shell_start') {
            $cwd = (string) ($args['cwd'] ?? '');

            return ($cwd === '' || $this->isPathReadable($cwd, null))
                && $this->isSafeCommand($args['command'] ?? '', $cwd === '' ? null : $cwd);
        }

        if ($toolName === 'shell_write') {
            return $this->isSafeCommand($args['input'] ?? '');
        }

        return false;
    }

    /**
     * Check whether the given path resolves inside the project root.
     */
    private function isInsideProject(string $path): bool
    {
        if ($path === '') {
            return false;
        }

        if (PathResolver::containsSymlinkComponent($path, $this->projectRoot)) {
            return false;
        }

        $resolved = PathResolver::resolve($path);
        if ($resolved === null) {
            return false;
        }

        return str_starts_with($resolved, $this->projectRoot.'/');
    }

    /**
     * Check whether the command matches a safe-command glob, only reads, and
     * stays inside the project.
     */
    private function isSafeCommand(string $command, ?string $cwd = null): bool
    {
        $tokens = ShellCommandSplitter::simpleCommand($command);
        if ($tokens === null || $this->changesState($tokens)) {
            return false;
        }

        foreach ($this->safeCommandPatterns as $pattern) {
            if ($this->tokensMatchSafePattern($tokens, $pattern)) {
                return $this->readsOnlyProjectFiles($tokens, $cwd);
            }
        }

        return false;
    }

    /**
     * Commands that modify files, packages, or system state, for programs whose
     * arguments ReadOnlyCommands does not know. They are never auto-approved,
     * even when a safe-command pattern such as "npm *" matches.
     */
    private const MUTATIVE_PATTERNS = [
        'rm ', 'rmdir ',
        'mv ', 'cp ',
        'chmod ', 'chown ', 'chgrp ',
        'mkdir ', 'mkfifo ',
        'touch ',
        'ln ',
        'npm install', 'npm ci', 'npm uninstall', 'npm update', 'npm publish',
        'npm i ', 'npm add ', 'npm rm ', 'npm remove ', 'npm un ', 'npm audit fix',
        'npm run ', 'npm test', 'npm exec ', 'npm x ', 'npm create ', 'npm init',
        'npm pack', 'npm link', 'npm version', 'npm rebuild', 'npm dedupe', 'npm prune',
        'pnpm install', 'pnpm add', 'pnpm remove', 'pnpm update', 'pnpm publish',
        'pnpm run ', 'pnpm test', 'pnpm exec ', 'pnpm dlx ', 'pnpm create ',
        'yarn install', 'yarn add', 'yarn remove', 'yarn upgrade', 'yarn publish',
        'yarn run ', 'yarn test', 'yarn dlx ', 'yarn create ',
        'npx ',
        'composer require', 'composer remove', 'composer update', 'composer install',
        'composer exec', 'composer run', 'composer create-project', 'composer global',
        'pip install', 'pip uninstall',
        'cargo install', 'cargo add', 'cargo remove',
        'apt ', 'apt-get ', 'brew ', 'yum ', 'dnf ', 'pacman ',
        'docker ', 'kubectl ',
        'kill ', 'killall ', 'pkill ',
        'dd ',
        'truncate ',
        'shred ',
        'tee ',
    ];

    /**
     * Check if a command could modify files, packages, or system state.
     * Used to enforce read-only shell access in Ask and Plan mode, so anything
     * not known to be read-only counts as mutative.
     */
    public function isMutativeCommand(string $command): bool
    {
        if (trim($command) === '') {
            return false;
        }

        $pipeline = ShellCommandSplitter::pipeline($command);
        if ($pipeline === null) {
            return true;
        }

        // A bare interactive shell does nothing by itself; what is typed into it is checked too.
        if (count($pipeline) === 1 && in_array($pipeline[0], [['bash'], ['sh'], ['zsh']], true)) {
            return false;
        }

        foreach ($pipeline as $words) {
            if (! ReadOnlyCommands::isReadOnly($words)) {
                return true;
            }
        }

        return false;
    }

    /** @param  list<string>  $tokens */
    private function changesState(array $tokens): bool
    {
        $program = strtolower(basename($tokens[0]));
        if (ReadOnlyCommands::knows($program)) {
            return ! ReadOnlyCommands::isReadOnly([$program, ...array_slice($tokens, 1)]);
        }

        $command = strtolower(implode(' ', [$program, ...array_slice($tokens, 1)]));
        foreach (self::MUTATIVE_PATTERNS as $pattern) {
            if (str_starts_with($command, $pattern) || $command === rtrim($pattern)) {
                return true;
            }
        }

        return false;
    }

    /**
     * Whether a command that prints file contents or names sticks to files of
     * the project that are not blocked. Other programs, which are only
     * approved when the user listed them, are not judged.
     *
     * @param  list<string>  $tokens
     */
    private function readsOnlyProjectFiles(array $tokens, ?string $cwd): bool
    {
        $program = strtolower(basename($tokens[0]));
        if (! ReadOnlyCommands::knows($program) || in_array($program, ['echo', 'printf', 'pwd', 'which', 'type'], true)) {
            return true;
        }

        $arguments = array_slice($tokens, 1);
        if ($program === 'git' && $arguments !== [] && str_starts_with($arguments[0], '-') && $arguments[0] !== '--no-pager') {
            return $arguments === ['--version'];
        }
        if ($program === 'git') {
            // Leave out the subcommand, which is not a path.
            $arguments = array_slice(array_values(array_diff($arguments, ['--no-pager'])), 1);
        }
        if ($program === 'diff' && preg_grep('/^(?:-[^-]*r|--rec)/', $arguments) !== []) {
            return false;
        }

        foreach ($arguments as $argument) {
            if ($program === 'find' && $argument !== '-L' && $argument !== '-H' && preg_match('/^[-(!]/', $argument)) {
                // The rest is a filter expression, which does not name files to read.
                break;
            }

            $parts = [str_starts_with($argument, '-') ? '' : $argument];
            if (($equals = strpos($argument, '=')) !== false) {
                $parts[] = substr($argument, $equals + 1);
            }
            if ($program === 'git' && ($colon = strpos($argument, ':')) !== false) {
                $parts[] = substr($argument, $colon + 1);
            }
            if (preg_match('/^-[^-].*?(\/.*)$/', $argument, $match)) {
                $parts[] = $match[1];
            }

            foreach ($parts as $path) {
                // The shell expands these after we looked, git and ls only list what matches.
                $expands = $path !== '' && ($path[0] === '~' || (preg_match('/[*?\[]/', $path) && $program !== 'git'
                    && ($program !== 'ls' || $path[0] === '/' || str_contains($path, '..'))));
                if ($expands || ($path !== '' && ! $this->isPathReadable($path, $cwd))) {
                    return false;
                }
            }
        }

        return true;
    }

    private function isPathReadable(string $path, ?string $cwd): bool
    {
        $base = $cwd ?? (getcwd() ?: $this->projectRoot);
        if (! str_starts_with($base, '/')) {
            $base = (getcwd() ?: $this->projectRoot).'/'.$base;
        }
        $absolute = str_starts_with($path, '/') ? $path : $base.'/'.$path;
        $resolved = PathResolver::resolve($absolute) ?? BlockedPaths::normalize($absolute);
        $root = realpath($this->projectRoot) ?: $this->projectRoot;

        return ($resolved === $root || str_starts_with($resolved, $root.'/'))
            && BlockedPaths::match($path, $this->blockedPaths) === null
            && BlockedPaths::match(substr($resolved, strlen($root) + 1), $this->blockedPaths) === null;
    }

    /**
     * Match parsed argv tokens against a configured safe command pattern.
     * A wildcard in the final pattern token may cover the rest of argv, keeping
     * patterns like "git *" and "php vendor/bin/phpunit*" ergonomic.
     *
     * @param  list<string>  $tokens
     */
    private function tokensMatchSafePattern(array $tokens, string $pattern): bool
    {
        $patternTokens = ShellCommandSplitter::simpleCommand($pattern);
        if ($patternTokens === null) {
            return false;
        }

        $lastIndex = count($patternTokens) - 1;
        foreach ($patternTokens as $index => $patternToken) {
            $isLast = $index === $lastIndex;
            $hasWildcard = str_contains($patternToken, '*');

            if (! isset($tokens[$index])) {
                return $isLast && $patternToken === '*';
            }
            if (! PermissionRule::matchesGlob($tokens[$index], $patternToken)) {
                return false;
            }
            if ($isLast && $hasWildcard) {
                return true;
            }
        }

        return count($tokens) === count($patternTokens);
    }
}
