<?php

declare(strict_types=1);

namespace Kosmokrator\Tool\Permission\Shell;

/**
 * Decides whether a program invocation can only read.
 *
 * Works from a list of known programs. Anything unknown, and any option that
 * can write a file or start another program, counts as not read-only.
 */
final class ReadOnlyCommands
{
    /** Programs that never write or run anything, whatever their arguments. */
    private const ALWAYS = [
        '[', 'basename', 'cat', 'cksum', 'cmp', 'column', 'comm', 'cut', 'date', 'df', 'diff', 'dirname', 'du',
        'echo', 'egrep', 'expand', 'false', 'fgrep', 'file', 'fmt', 'fold', 'free', 'grep', 'head', 'hexdump',
        'id', 'join', 'jq', 'ls', 'md5', 'md5sum', 'nl', 'nproc', 'od', 'paste', 'printf', 'ps', 'pwd', 'readlink',
        'realpath', 'rev', 'seq', 'sha1sum', 'sha256sum', 'sha512sum', 'shasum', 'sleep', 'stat', 'strings', 'tac',
        'tail', 'test', 'tr', 'true', 'type', 'uname', 'unexpand', 'uptime', 'wc', 'whereis', 'which', 'whoami',
    ];

    /** Directories a program may be given with a full path from. */
    private const SYSTEM_BIN = ['/bin', '/usr/bin', '/usr/local/bin', '/opt/homebrew/bin'];

    private const GIT_READ = [
        'blame', 'cat-file', 'check-attr', 'check-ignore', 'count-objects', 'describe', 'diff', 'diff-files',
        'diff-index', 'diff-tree', 'for-each-ref', 'grep', 'log', 'ls-files', 'ls-tree', 'merge-base', 'name-rev',
        'rev-list', 'rev-parse', 'shortlog', 'show', 'show-branch', 'show-ref', 'status', 'version', 'whatchanged',
    ];

    /** @var array<string, list<string>> Package managers: subcommands that only show information */
    private const PACKAGE_MANAGERS = [
        'npm' => ['ls', 'list', 'll', 'view', 'show', 'info', 'outdated', 'why', 'explain', 'root', 'prefix', 'search'],
        'pnpm' => ['ls', 'list', 'll', 'why', 'outdated', 'root'],
        'yarn' => ['list', 'info', 'why', 'outdated'],
        'composer' => ['show', 'info', 'outdated', 'why', 'depends', 'why-not', 'prohibits', 'licenses', 'validate', 'check-platform-reqs', 'about'],
        'cargo' => ['tree', 'metadata', 'search', 'info', 'pkgid', 'locate-project'],
        'go' => ['version', 'env', 'list', 'doc'],
        'pip' => ['list', 'show', 'freeze'],
        'pip3' => ['list', 'show', 'freeze'],
        'gem' => ['list', 'info'],
        'brew' => ['list', 'info', 'deps', 'outdated'],
    ];

    /**
     * The name of a program, or null when a path points somewhere other than
     * the system's own programs, such as "./git".
     */
    public static function programName(string $word): ?string
    {
        if (! str_contains($word, '/')) {
            return $word;
        }

        return in_array(dirname($word), self::SYSTEM_BIN, true) ? basename($word) : null;
    }

    /** Whether we know this program well enough to judge its arguments. */
    public static function knows(string $program): bool
    {
        return in_array($program, self::ALWAYS, true)
            || in_array($program, ['git', 'find', 'sort', 'uniq', 'tree', 'rg', 'sed', 'awk'], true);
    }

    /** @param  list<string>  $words */
    public static function isReadOnly(array $words): bool
    {
        $program = self::programName($words[0] ?? '');
        if ($program === null || $program === '') {
            return false;
        }
        $words[0] = $program;

        $arguments = array_slice($words, 1);
        if (in_array($program, self::ALWAYS, true)) {
            // "date -s" sets the clock; file can write a compiled magic file.
            return match ($program) {
                'date' => ! self::hasOption($arguments, 's', '--set') && self::operands($arguments, startingWith: '+') === [],
                'file' => ! self::hasOption($arguments, 'C', '--compile'),
                default => true,
            };
        }

        return match ($program) {
            'git' => self::isReadOnlyGit($words),
            'find' => self::isReadOnlyFind($arguments),
            'sort' => ! self::hasOption($arguments, 'o', '--output') && ! self::hasOption($arguments, null, '--compress-program'),
            'uniq' => count(self::operands($arguments)) <= 1,
            'tree' => ! self::hasOption($arguments, 'o', '--output') && ! self::hasOption($arguments, 'R', null),
            'rg' => ! self::hasOption($arguments, null, '--pre') && ! self::hasOption($arguments, null, '--hostname-bin'),
            'sed' => self::isReadOnlySed($arguments),
            'awk' => self::isReadOnlyAwk($arguments),
            'env', 'printenv' => $arguments === [],
            'hostname' => $arguments === [],
            'command' => in_array($arguments[0] ?? '', ['-v', '-V'], true),
            'curl' => self::isReadOnlyCurl($arguments),
            'gh' => in_array($arguments[0] ?? '', ['pr', 'issue', 'run', 'release', 'repo', 'workflow'], true)
                && in_array($arguments[1] ?? '', ['view', 'list', 'status', 'diff', 'checks'], true)
                && ! self::hasOption($arguments, 'w', '--web'),
            default => self::isInformational($program, $arguments),
        };
    }

    /** @param  list<string>  $words */
    public static function isReadOnlyGit(array $words): bool
    {
        [$command, $globalOptions] = ShellCommandSplitter::splitGitGlobalOptions($words);
        foreach ($globalOptions as $option) {
            // -c can set core.pager, aliases and more, all of which run programs.
            if (in_array($option, ['-c', '-p', '--paginate'], true) || str_starts_with($option, '--config-env') || str_starts_with($option, '--exec-path=')) {
                return false;
            }
        }

        $subcommand = $command[1] ?? '';
        $arguments = array_slice($command, 2);

        // These write a file or start a program with any subcommand that takes them.
        if (self::hasOption($arguments, null, '--output')
            || self::hasOption($arguments, null, '--ext-diff')
            || self::hasOption($arguments, null, '--open-files-in-pager')
            || ($subcommand === 'grep' && self::hasOption($arguments, 'O', null))) {
            return false;
        }

        if (in_array($subcommand, self::GIT_READ, true)) {
            return true;
        }

        $first = $arguments[0] ?? '';

        return match ($subcommand) {
            '' => $globalOptions !== [] && ! array_diff($globalOptions, ['--version', '--help', '-v', '-h']),
            'branch' => self::onlyLists($arguments, [
                '-a', '--all', '-r', '--remotes', '-v', '-vv', '--verbose', '--show-current', '--color', '--no-color',
                '--column', '--no-column', '-i', '--ignore-case', '--abbrev', '--no-abbrev',
            ]),
            'tag' => self::onlyLists($arguments, ['--column', '--no-column', '-i', '--ignore-case', '--color', '-n']),
            'remote' => in_array($first, ['', '-v', '--verbose'], true) && count($arguments) <= 1 || $first === 'get-url',
            'stash' => in_array($first, ['list', 'show'], true),
            'worktree' => $first === 'list',
            'submodule' => $first === 'status',
            'reflog' => $first === '' || $first === 'show' || $first[0] === '-',
            'config' => self::isReadOnlyGitConfig($arguments),
            default => false,
        };
    }

    /**
     * git branch and git tag list with some options and create or delete otherwise.
     *
     * @param  list<string>  $arguments
     * @param  list<string>  $displayOptions
     */
    private static function onlyLists(array $arguments, array $displayOptions): bool
    {
        $filters = ['-l', '--list', '--merged', '--no-merged', '--contains', '--no-contains', '--points-at'];
        $filtering = false;
        $names = false;
        for ($i = 0, $count = count($arguments); $i < $count; $i++) {
            $option = explode('=', $arguments[$i], 2)[0];
            if ($option === '' || $option[0] !== '-') {
                $names = true;
            } elseif (in_array($option, $filters, true)) {
                $filtering = true;
            } elseif ($option === '--sort' || $option === '--format') {
                $i += str_contains($arguments[$i], '=') ? 0 : 1;
            } elseif (! in_array($option, $displayOptions, true) && ! preg_match('/^-n\d+$/', $option)) {
                return false;
            }
        }

        return $filtering || ! $names;
    }

    /** @param  list<string>  $arguments */
    private static function isReadOnlyGitConfig(array $arguments): bool
    {
        foreach ($arguments as $argument) {
            if (in_array($argument, ['--global', '--local', '--system', '--worktree', '--show-origin', '--show-scope', '--name-only', '-z', '--null'], true)) {
                continue;
            }

            return in_array($argument, ['-l', '--list', '--get', '--get-all', '--get-regexp', '--get-urlmatch', 'list', 'get'], true)
                && array_intersect($arguments, ['--add', '--unset', '--unset-all', '--replace-all', '--edit', '-e', '--rename-section', '--remove-section']) === [];
        }

        return false;
    }

    /** @param  list<string>  $arguments */
    private static function isReadOnlyFind(array $arguments): bool
    {
        foreach ($arguments as $argument) {
            if (preg_match('/^-(?:delete|exec|execdir|ok|okdir|fprint|fprint0|fprintf|fls)$/', $argument)) {
                return false;
            }
        }

        return true;
    }

    /**
     * sed scripts can write files and run commands, so only plain printing,
     * deleting and substituting is accepted.
     *
     * @param  list<string>  $arguments
     */
    private static function isReadOnlySed(array $arguments): bool
    {
        $scripts = [];
        $operands = [];
        for ($i = 0, $count = count($arguments); $i < $count; $i++) {
            $argument = $arguments[$i];
            if ($argument === '-e' || $argument === '--expression') {
                $scripts[] = $arguments[++$i] ?? '';
            } elseif (str_starts_with($argument, '--expression=')) {
                $scripts[] = substr($argument, 13);
            } elseif (preg_match('/^-[nErsuz]+$/', $argument) || in_array($argument, ['--quiet', '--silent', '--regexp-extended'], true)) {
                continue;
            } elseif (str_starts_with($argument, '-') && $argument !== '-') {
                return false;
            } else {
                $operands[] = $argument;
            }
        }
        if ($scripts === []) {
            $scripts = array_slice($operands, 0, 1);
        }

        $address = '(?:\d+|\$|\/(?:[^\/\\\\\n]|\\\\[^\n])*\/)';
        foreach ($scripts as $script) {
            foreach (preg_split('/;(?=\s*(?:'.$address.'|[pdq=]|s\W|$))/', $script) ?: [] as $command) {
                $printing = "/^\\s*(?:{$address}(?:,(?:{$address}|\\+\\d+))?)?\\s*!?[pdq=]?\\s*$/";
                $substituting = "/^\\s*(?:{$address}(?:,{$address})?)?\\s*s([^\\w\\s\\\\])(?:(?!\\1)[^\\\\\\n]|\\\\[^\\n])*\\1(?:(?!\\1)[^\\\\\\n]|\\\\[^\\n])*\\1[gpiI0-9]*\\s*$/";
                if (! preg_match($printing, $command) && ! preg_match($substituting, $command)) {
                    return false;
                }
            }
        }

        return $scripts !== [];
    }

    /** @param  list<string>  $arguments */
    private static function isReadOnlyAwk(array $arguments): bool
    {
        for ($i = 0, $count = count($arguments); $i < $count; $i++) {
            if ($arguments[$i] === '-F' || $arguments[$i] === '-v') {
                $i++;
            } elseif (! preg_match('/^-[Fv]./', $arguments[$i])) {
                // The program: no output redirection, pipes, system() or includes.
                return $arguments[$i] !== '' && $arguments[$i][0] !== '-' && ! preg_match('/[>|@]|system|getline/', $arguments[$i]);
            }
        }

        return false;
    }

    /** @param  list<string>  $arguments */
    private static function isReadOnlyCurl(array $arguments): bool
    {
        for ($i = 0, $count = count($arguments); $i < $count; $i++) {
            $argument = $arguments[$i];
            if (in_array($argument, ['-m', '--max-time', '--connect-timeout'], true)) {
                $i++;
            } elseif (str_starts_with($argument, '-')
                && ! preg_match('/^-[sSLIifvk]+$/', $argument)
                && ! in_array($argument, ['--silent', '--show-error', '--location', '--head', '--include', '--fail', '--verbose', '--compressed'], true)) {
                return false;
            }
        }

        return true;
    }

    /**
     * Version and help output, and the listing subcommands of package managers.
     *
     * @param  list<string>  $arguments
     */
    private static function isInformational(string $program, array $arguments): bool
    {
        $interpreters = ['php', 'node', 'python', 'python3', 'ruby', 'perl', 'cargo', 'rustc', 'go', 'java', 'deno', 'bun'];
        $versionOptions = in_array($program, [...$interpreters, ...array_keys(self::PACKAGE_MANAGERS)], true)
            ? ['-v', '-V', '--version', '--help', '-h']
            : ['--version'];
        if (count($arguments) === 1 && in_array($arguments[0], $versionOptions, true)) {
            return true;
        }
        if ($program === 'php') {
            return $arguments === ['-m'] || $arguments === ['-i'] || (count($arguments) === 2 && $arguments[0] === '-l');
        }

        // "go env -w" writes; the others name a program or config to run with.
        foreach ($arguments as $argument) {
            if (preg_match('/^(?:-w|-u|--?(?:toolexec|exec|overlay|config|script-shell)(?:=.*)?)$/', $argument)) {
                return false;
            }
        }

        return in_array($arguments[0] ?? '', self::PACKAGE_MANAGERS[$program] ?? [], true);
    }

    /**
     * Whether an option is present, also abbreviated ("--outp=x") or inside a
     * group of short options ("-no").
     *
     * @param  list<string>  $arguments
     */
    private static function hasOption(array $arguments, ?string $short, ?string $long): bool
    {
        foreach ($arguments as $argument) {
            $name = explode('=', $argument, 2)[0];
            if ($long !== null && strlen($name) >= 3 && str_starts_with($long, $name)) {
                return true;
            }
            if ($short !== null && preg_match('/^-[^-]/', $argument) && str_contains($argument, $short)) {
                return true;
            }
        }

        return false;
    }

    /**
     * Arguments that are not options.
     *
     * @param  list<string>  $arguments
     * @return list<string>
     */
    private static function operands(array $arguments, string $startingWith = ''): array
    {
        return array_values(array_filter($arguments, static fn (string $argument): bool => $argument === '-'
            || (! str_starts_with($argument, '-') && ($startingWith === '' || ! str_starts_with($argument, $startingWith)))));
    }
}
