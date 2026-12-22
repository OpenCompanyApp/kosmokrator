<?php

declare(strict_types=1);

namespace Kosmokrator\Mcp;

use Kosmokrator\Settings\ProjectTrust;
use Kosmokrator\Settings\SettingsManager;
use Kosmokrator\Tool\Permission\PermissionEvaluator;
use Kosmokrator\Tool\Permission\PermissionMode;

final class McpPermissionEvaluator
{
    public function __construct(
        private readonly SettingsManager $settings,
        private readonly ?PermissionEvaluator $toolPermissions = null,
        private readonly ProjectTrust $projectTrust = new ProjectTrust,
    ) {}

    public function assertTrusted(McpServerConfig $server, bool $force = false): void
    {
        $force = $this->normalizeForce($force);
        if ($this->isTrusted($server, $force)) {
            return;
        }

        throw new \RuntimeException("Project MCP server '{$server->name}' is not trusted. Run `kosmo mcp:trust {$server->name} --project --json` after reviewing .mcp.json, or pass --force for trusted automation.");
    }

    public function isTrusted(McpServerConfig $server, bool $force = false): bool
    {
        $force = $this->normalizeForce($force);
        if ($force || ! str_starts_with($server->source, 'project')) {
            return true;
        }

        $fingerprint = $this->fingerprint($server);
        $root = $this->settings->projectRoot();
        if (ProjectTrust::trustsEverything()
            || ($root !== null && $this->projectTrust->trustedMcpFingerprint($root, $server->name) === $fingerprint)) {
            return true;
        }

        // Project settings only count here once the project config itself is trusted.
        $trusted = $this->settings->getRaw("kosmo.mcp.trust.{$server->name}.fingerprint")
            ?? $this->settings->getRaw("mcp.trust.{$server->name}.fingerprint");

        return $trusted === $fingerprint;
    }

    public function assertAllowed(McpServerConfig $server, McpToolDefinition $tool, bool $force = false): void
    {
        $force = $this->normalizeForce($force);
        $this->assertTrusted($server, $force);
        $operation = $tool->operation();
        $permission = $this->permission($server->name, $operation);

        if ($permission === 'deny' && ! $force) {
            throw new \RuntimeException("MCP server '{$server->name}' {$operation} access denied.");
        }

        if ($permission === 'ask' && ! $force && $this->toolPermissions?->getPermissionMode() !== PermissionMode::Prometheus) {
            throw new \RuntimeException("MCP server '{$server->name}' {$operation} requires approval. In headless mode configure `kosmo.mcp.servers.{$server->name}.permissions.{$operation}` or pass --force for trusted automation.");
        }
    }

    public function assertReadAllowed(McpServerConfig $server, bool $force = false): void
    {
        $force = $this->normalizeForce($force);
        $this->assertTrusted($server, $force);
        $permission = $this->permission($server->name, 'read');

        if ($permission === 'deny' && ! $force) {
            throw new \RuntimeException("MCP server '{$server->name}' read access denied.");
        }

        if ($permission === 'ask' && ! $force && $this->toolPermissions?->getPermissionMode() !== PermissionMode::Prometheus) {
            throw new \RuntimeException("MCP server '{$server->name}' read requires approval. Configure `kosmo.mcp.servers.{$server->name}.permissions.read` or pass --force for trusted automation.");
        }
    }

    public function permission(string $server, string $operation): string
    {
        $value = $this->settings->getRaw("kosmo.mcp.servers.{$server}.permissions.{$operation}")
            ?? $this->settings->getRaw("mcp.servers.{$server}.permissions.{$operation}");
        if (in_array($value, ['allow', 'ask', 'deny'], true)) {
            return $value;
        }

        $default = $this->settings->getRaw('kosmo.mcp.permissions_default')
            ?? $this->settings->getRaw('mcp.permissions_default');

        return in_array($default, ['allow', 'ask', 'deny'], true) ? $default : 'ask';
    }

    /**
     * Trust a server definition. Project trust is kept in the user's own
     * ~/.kosmo directory, so a repository cannot declare itself trusted.
     */
    public function trust(McpServerConfig $server, string $scope = 'project'): string
    {
        $fingerprint = $this->fingerprint($server);
        $root = $this->settings->projectRoot();
        if ($scope === 'project' && $root !== null) {
            $this->projectTrust->trustMcpServer($root, $server->name, $fingerprint);

            return $fingerprint;
        }

        $this->settings->setRaw("kosmo.mcp.trust.{$server->name}.fingerprint", $fingerprint, $scope);

        return $fingerprint;
    }

    public function fingerprint(McpServerConfig $server): string
    {
        return hash('sha256', json_encode($server->toPortableArray(), JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE) ?: '');
    }

    private function normalizeForce(bool $force): bool
    {
        if (! $force) {
            return false;
        }

        $allowed = $this->settings->getRaw('kosmo.mcp.allow_force_bypass')
            ?? $this->settings->getRaw('mcp.allow_force_bypass')
            ?? getenv('KOSMO_MCP_ALLOW_FORCE');

        if (in_array($allowed, [true, 'true', '1', 1, 'yes', 'on'], true)) {
            return true;
        }

        throw new \RuntimeException('MCP --force bypass is disabled. Set kosmo.mcp.allow_force_bypass=true only for trusted automation.');
    }
}
