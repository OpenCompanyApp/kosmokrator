<?php

declare(strict_types=1);

namespace Kosmokrator\Tool\Permission;

/**
 * Matches file paths against the blocked path patterns from the configuration.
 */
final class BlockedPaths
{
    /**
     * Find the first pattern that blocks a path, or null.
     *
     * The path is checked as written, without "." and ".." parts, with symlinks
     * followed, and from each of its directories on. That last form makes a
     * pattern such as ".git/*" apply to absolute paths and nested repositories.
     *
     * @param  string[]  $patterns
     */
    public static function match(string $path, array $patterns): ?string
    {
        $path = trim($path);
        if ($path === '' || $path === '.' || $patterns === []) {
            return null;
        }

        $candidates = [];
        foreach ([$path, self::normalize($path), PathResolver::resolve($path)] as $form) {
            if ($form === null || $form === '') {
                continue;
            }
            $candidates[$form] = true;
            $offset = 0;
            while (($slash = strpos($form, '/', $offset)) !== false) {
                $offset = $slash + 1;
                if ($offset < strlen($form)) {
                    $candidates[substr($form, $offset)] = true;
                }
            }
        }

        foreach ($patterns as $pattern) {
            foreach (array_keys($candidates) as $candidate) {
                if (self::matches((string) $candidate, $pattern)) {
                    return $pattern;
                }
            }
        }

        return null;
    }

    /** Resolve "." and ".." parts without looking at the filesystem. */
    public static function normalize(string $path): string
    {
        $parts = [];
        foreach (explode('/', $path) as $part) {
            if ($part === '' || $part === '.') {
                continue;
            }
            if ($part === '..' && $parts !== [] && end($parts) !== '..') {
                array_pop($parts);
            } elseif ($part !== '..' || ! str_starts_with($path, '/')) {
                $parts[] = $part;
            }
        }

        return (str_starts_with($path, '/') ? '/' : '').implode('/', $parts);
    }

    /** Unlike command patterns, "*" covers every character a file name can contain. */
    private static function matches(string $candidate, string $pattern): bool
    {
        $regex = '/^'.str_replace(['\*', '\?'], ['.*', '.'], preg_quote($pattern, '/')).'$/is';

        return preg_match($regex, $candidate) === 1;
    }
}
