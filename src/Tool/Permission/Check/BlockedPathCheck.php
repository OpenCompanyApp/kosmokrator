<?php

declare(strict_types=1);

namespace Kosmokrator\Tool\Permission\Check;

use Kosmokrator\Tool\Permission\BlockedPaths;
use Kosmokrator\Tool\Permission\PermissionAction;
use Kosmokrator\Tool\Permission\PermissionCheck;
use Kosmokrator\Tool\Permission\PermissionResult;

/**
 * Denies access when a tool call's path argument matches a blocked path glob.
 *
 * Checked first in the chain — blocked paths are absolute denials that override
 * session grants, mode overrides, and every other check.
 */
class BlockedPathCheck implements PermissionCheck
{
    /** @param string[] $blockedPaths Glob patterns for paths that should be denied */
    public function __construct(
        private readonly array $blockedPaths,
    ) {}

    public function evaluate(string $toolName, array $args): ?PermissionResult
    {
        if ($this->blockedPaths === [] || ! isset($args['path'])) {
            return null;
        }

        $matchedPattern = BlockedPaths::match((string) $args['path'], $this->blockedPaths);
        if ($matchedPattern === null) {
            return null;
        }

        $basename = basename($args['path']);

        return new PermissionResult(
            PermissionAction::Deny,
            "Cannot access '{$basename}' — matches blocked pattern '{$matchedPattern}'",
        );
    }
}
