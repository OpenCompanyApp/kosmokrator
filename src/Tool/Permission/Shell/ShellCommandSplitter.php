<?php

declare(strict_types=1);

namespace Kosmokrator\Tool\Permission\Shell;

/**
 * Splits a shell command line into its simple commands and their arguments.
 *
 * This is not a shell. It understands quotes, escapes and operators well
 * enough to see which programs a line starts, and says so when it cannot.
 */
final class ShellCommandSplitter
{
    /** Programs that run the command given in their arguments. */
    private const WRAPPERS = [
        'sudo', 'doas', 'env', 'nohup', 'time', 'timeout', 'nice', 'ionice', 'stdbuf', 'setsid', 'command', 'builtin',
        'exec', 'eval', 'xargs', 'find', 'fd', 'watch', 'strace', 'busybox', 'parallel',
        'if', 'then', 'else', 'elif', 'while', 'until', 'do', '!', '{',
    ];

    private const SHELLS = ['sh', 'bash', 'zsh', 'dash', 'ksh', 'fish', 'eval'];

    /**
     * The commands of a pipeline that has no other side effects than those of
     * the commands themselves: no redirection to files, substitution, chaining
     * or background jobs.
     *
     * @return list<list<string>>|null Null when the line contains anything else
     */
    public static function pipeline(string $line): ?array
    {
        $commands = [[]];
        foreach (self::lex($line) ?? [['op', '?']] as [$type, $text]) {
            if ($type === 'word') {
                $commands[count($commands) - 1][] = $text;
            } elseif ($type === 'op' && $text === '|') {
                $commands[] = [];
            } elseif ($type !== 'input') {
                return null;
            }
        }

        foreach ($commands as $command) {
            if ($command === []) {
                return null;
            }
        }

        return $commands;
    }

    /**
     * The words of a line that is exactly one command, with no shell syntax at all.
     *
     * @return list<string>|null
     */
    public static function simpleCommand(string $line): ?array
    {
        $words = [];
        foreach (self::lex($line) ?? [['op', '?']] as [$type, $text]) {
            if ($type !== 'word') {
                return null;
            }
            $words[] = $text;
        }

        return $words === [] ? null : $words;
    }

    /**
     * Every command a line could start, in a normal form that blocked-command
     * patterns can be matched against. Errs on the side of finding too many.
     *
     * @return list<string>
     */
    public static function startedCommands(string $line, int $depth = 0): array
    {
        if ($depth > 4) {
            return [];
        }

        $found = [];
        $words = [];
        $flush = static function () use (&$words, &$found, $depth): void {
            if ($words !== []) {
                array_push($found, ...self::normalForms($words, $depth));
            }
            $words = [];
        };

        foreach (self::lex($line, lenient: true) ?? [] as [$type, $text]) {
            if ($type === 'word') {
                $words[] = $text;
            } elseif ($type === 'nested') {
                array_push($found, ...self::startedCommands($text, $depth + 1));
            } elseif ($type === 'op' && $text !== '>') {
                $flush();
            }
        }
        $flush();

        return array_values(array_unique($found));
    }

    /**
     * Drop the options git accepts before its subcommand.
     *
     * @param  list<string>  $words  Command line starting with "git"
     * @return array{0: list<string>, 1: list<string>} [words without global options, the options removed]
     */
    public static function splitGitGlobalOptions(array $words): array
    {
        $index = 1;
        $count = count($words);
        while ($index < $count && str_starts_with($words[$index], '-')) {
            $takesValue = in_array($words[$index], ['-C', '-c', '--git-dir', '--work-tree', '--namespace', '--config-env', '--super-prefix', '--attr-source'], true);
            $index += $takesValue ? 2 : 1;
        }

        return [['git', ...array_slice($words, $index)], array_slice($words, 1, max(0, min($index, $count) - 1))];
    }

    /**
     * @param  list<string>  $words
     * @return list<string>
     */
    private static function normalForms(array $words, int $depth): array
    {
        while ($words !== [] && preg_match('/^[A-Za-z_]\w*\+?=/', $words[0])) {
            array_shift($words);
        }
        if ($words === []) {
            return [];
        }

        $program = strtolower(basename($words[0]));
        $words[0] = $program;
        if ($program === 'xargs') {
            // Stands for the arguments xargs reads from its input.
            $words[] = '{}';
        }
        $forms = [implode(' ', $words)];

        if ($program === 'git') {
            $forms[] = implode(' ', self::splitGitGlobalOptions($words)[0]);
        } elseif ($program === 'rm') {
            $forms[] = self::normalizeRm($words);
        }

        if (in_array($program, self::SHELLS, true)) {
            foreach (array_slice($words, 1) as $argument) {
                array_push($forms, ...self::startedCommands($argument, $depth + 1));
            }
            if ($program === 'eval') {
                array_push($forms, ...self::startedCommands(implode(' ', array_slice($words, 1)), $depth + 1));
            }
        }

        if (in_array($program, self::WRAPPERS, true)) {
            // Which argument starts the inner command depends on the wrapper, so try each.
            for ($i = 1, $count = count($words); $i < $count; $i++) {
                $inner = strtolower(basename($words[$i]));
                if ($inner !== '' && $inner[0] !== '-' && ! in_array($inner, self::WRAPPERS, true)) {
                    array_push($forms, ...self::normalForms(array_slice($words, $i), $depth));
                }
            }
        }

        return $forms;
    }

    /**
     * Write rm with its recursive and force flags first, whatever their spelling.
     *
     * @param  list<string>  $words
     */
    private static function normalizeRm(array $words): string
    {
        $flags = '';
        $rest = [];
        $endOfOptions = false;
        foreach (array_slice($words, 1) as $word) {
            if (! $endOfOptions && $word === '--') {
                $endOfOptions = true;
            } elseif (! $endOfOptions && strlen($word) > 2 && str_starts_with('--recursive', $word)) {
                $flags .= 'r';
            } elseif (! $endOfOptions && strlen($word) > 2 && str_starts_with('--force', $word)) {
                $flags .= 'f';
            } elseif (! $endOfOptions && preg_match('/^-[A-Za-z]+$/', $word)) {
                $flags .= strtolower($word);
            } else {
                $rest[] = $word;
            }
        }

        $normal = (str_contains($flags, 'r') ? 'r' : '').(str_contains($flags, 'f') ? 'f' : '');

        return implode(' ', ['rm', ...($normal === '' ? [] : ["-{$normal}"]), ...$rest]);
    }

    /**
     * Tokens are ['word', text], ['op', operator], ['input', '<'] for reading
     * from a file, and in lenient mode ['nested', command] for substitutions.
     *
     * @return list<array{0: string, 1: string}>|null Null for syntax we cannot follow
     */
    private static function lex(string $line, bool $lenient = false): ?array
    {
        // Discarding or merging stderr has no effect on files.
        $line = (string) preg_replace('/(?<![^\s|;&])(?:2|&)?>\s*\/dev\/null(?=[\s|;&]|$)|(?<![^\s])2>&(?:1|-)(?=[\s|;&]|$)/', ' ', $line);

        $tokens = [];
        $word = null;
        $length = strlen($line);
        $end = static function () use (&$tokens, &$word): void {
            if ($word !== null) {
                $tokens[] = ['word', $word];
            }
            $word = null;
        };

        for ($i = 0; $i < $length; $i++) {
            $char = $line[$i];

            if ($char === '\\') {
                if ($i + 1 >= $length) {
                    return $lenient ? [...$tokens, ['word', (string) $word]] : null;
                }
                $i++;
                if ($line[$i] === "\n" && $lenient) {
                    continue;
                }
                if ($line[$i] === "\n" || $line[$i] === "\r") {
                    return null;
                }
                $word .= $line[$i];

                continue;
            }

            if ($char === "'") {
                $close = strpos($line, "'", $i + 1);
                if ($close === false) {
                    if (! $lenient) {
                        return null;
                    }
                    $close = $length;
                }
                $word .= substr($line, $i + 1, $close - $i - 1);
                $i = $close;

                continue;
            }

            if ($char === '"') {
                $word ??= '';
                $content = '';
                $closed = false;
                for ($i++; $i < $length; $i++) {
                    if ($line[$i] === '\\' && $i + 1 < $length) {
                        $content .= str_contains("\"\\$`\n", $line[$i + 1]) ? $line[$i + 1] : '\\'.$line[$i + 1];
                        $i++;

                        continue;
                    }
                    if ($line[$i] === '"') {
                        $closed = true;

                        break;
                    }
                    if ($line[$i] === '`' || ($line[$i] === '$' && ($line[$i + 1] ?? '') === '(')) {
                        if (! $lenient) {
                            return null;
                        }
                        $tokens[] = ['nested', ltrim(substr($line, $i), '$`(')];
                    }
                    $content .= $line[$i];
                }
                if (! $closed && ! $lenient) {
                    return null;
                }
                $word .= $content;

                continue;
            }

            if ($char === ' ' || $char === "\t") {
                $end();

                continue;
            }

            if ($char === '<' && ! str_contains('<(>&', $line[$i + 1] ?? '&')) {
                $end();
                $tokens[] = ['input', '<'];

                continue;
            }

            if (str_contains(";&|<>()`\n\r", $char)) {
                $end();
                $tokens[] = ['op', $char];

                continue;
            }

            if ($char === '$') {
                if (! $lenient) {
                    return null;
                }
                if (($line[$i + 1] ?? '') === '(') {
                    $end();
                    $tokens[] = ['op', '('];
                    $i++;

                    continue;
                }
            }

            if ($char === '{' && ! $lenient && preg_match('/\G\{[^}\s]*(?:,|\.\.)/', $line, $_, 0, $i)) {
                // Brace expansion can produce words we do not see here.
                return null;
            }

            if ($char === '#' && $word === null) {
                // Comment: runs to the end of the line.
                $newline = strpos($line, "\n", $i);
                $i = ($newline === false ? $length : $newline) - 1;

                continue;
            }

            $word .= $char;
        }
        $end();

        return $tokens;
    }
}
