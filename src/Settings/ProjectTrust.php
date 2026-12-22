<?php

declare(strict_types=1);

namespace Kosmokrator\Settings;

use Kosmokrator\IO\AtomicFileWriter;

/**
 * Remembers which project config files the user has reviewed and trusted.
 *
 * A project config file arrives with the repository, so whoever wrote the
 * repository controls it. Until the user trusts it, only settings that cannot
 * widen permissions, redirect credentials or start programs are read from it.
 *
 * Trust is stored in the user's own ~/.kosmo directory and is bound to the
 * exact file content: a changed config file has to be trusted again.
 *
 * @phpstan-type TrustEntry array{config: list<string>, mcp: array<string, string>}
 */
final class ProjectTrust
{
    public const FILE_NAME = 'trusted-projects.json';

    /** Settings that are always safe to read from a project config file. */
    private const UNTRUSTED_ALLOWLIST = [
        'kosmo.ui',
        'kosmo.context',
        'kosmo.agent.mode',
        'kosmo.agent.model',
        'kosmo.agent.default_provider',
        'kosmo.agent.default_model',
        'kosmo.agent.temperature',
        'kosmo.agent.reasoning_effort',
        'kosmo.agent.max_tokens',
    ];

    /** Trusted file hashes kept per project; older ones are dropped. */
    private const MAX_HASHES = 8;

    /** Whether the KOSMO_TRUST_PROJECT environment variable trusts every project (for CI). */
    public static function trustsEverything(): bool
    {
        return in_array(strtolower((string) getenv('KOSMO_TRUST_PROJECT')), ['1', 'true', 'yes', 'on'], true);
    }

    /** Whether a setting may be read from a project config file nobody has reviewed. */
    public static function isAllowedWithoutTrust(string $path): bool
    {
        foreach (self::UNTRUSTED_ALLOWLIST as $allowed) {
            if ($path === $allowed || str_starts_with($path, $allowed.'.')) {
                return true;
            }
        }

        return false;
    }

    /** Whether the content of this project config file has been trusted. */
    public function isTrusted(string $projectRoot, string $configPath): bool
    {
        if (self::trustsEverything() || $this->isUserConfig($configPath)) {
            return true;
        }

        $hash = $this->hash($configPath);

        return $hash !== null && in_array($hash, $this->entry($projectRoot)['config'], true);
    }

    /**
     * Drop every setting an untrusted project config file is not allowed to change.
     *
     * @param  array<string, mixed>  $data  Parsed config, normalized to the kosmo namespace
     * @return array<string, mixed>
     */
    public function filter(string $projectRoot, string $configPath, array $data): array
    {
        return $this->isTrusted($projectRoot, $configPath) ? $data : self::allowedSubset($data);
    }

    /**
     * Settings in the config files of the current project and its parents that
     * are ignored because the user has not trusted them.
     *
     * @return array<string, list<string>> Config file path → ignored setting names
     */
    public function ignoredSettings(string $directory, YamlConfigStore $store = new YamlConfigStore): array
    {
        $ignored = [];
        foreach (self::directoriesUpwards($directory) as $dir) {
            foreach (SettingsPaths::projectCandidatesForRoot($dir) as $path) {
                if (! is_file($path) || $this->isTrusted($dir, $path)) {
                    continue;
                }

                $names = array_values(array_filter(
                    self::leafPaths($store->load($path)),
                    static fn (string $name): bool => ! self::isAllowedWithoutTrust($name),
                ));
                if ($names !== []) {
                    $ignored[$path] = $names;
                }

                // Lower-priority files next to this one are older copies of it.
                break;
            }
        }

        return $ignored;
    }

    /** One-line explanation of what was ignored, or null when nothing was. */
    public function notice(string $directory): ?string
    {
        $ignored = $this->ignoredSettings($directory);
        if ($ignored === []) {
            return null;
        }

        $names = array_unique(array_merge(...array_values($ignored)));
        $shown = implode(', ', array_slice($names, 0, 4)).(count($names) > 4 ? ', …' : '');

        return sprintf(
            'Ignored %d project setting%s (%s) because this folder is not trusted. Review %s, then run `kosmo trust`.',
            count($names),
            count($names) === 1 ? '' : 's',
            $shown,
            implode(' and ', array_keys($ignored)),
        );
    }

    /**
     * Trust the current content of all config files of one project directory.
     *
     * @return list<string> The config files that are now trusted
     */
    public function trustProject(string $projectRoot): array
    {
        $trusted = [];
        foreach (SettingsPaths::projectCandidatesForRoot($projectRoot) as $path) {
            if (is_file($path)) {
                $this->trustFile($projectRoot, $path);
                $trusted[] = $path;
            }
        }

        return $trusted;
    }

    /** Trust the current content of a single config file. */
    public function trustFile(string $projectRoot, string $configPath): void
    {
        $hash = $this->hash($configPath);
        if ($hash !== null) {
            $this->trustHash($projectRoot, $configPath, $hash);
        }
    }

    /** Trust content that is about to be written to a config file. */
    public function trustContent(string $projectRoot, string $configPath, string $content): void
    {
        $this->trustHash($projectRoot, $configPath, hash('sha256', $content));
    }

    private function trustHash(string $projectRoot, string $configPath, string $hash): void
    {
        if ($this->isUserConfig($configPath)) {
            return;
        }

        $this->update($projectRoot, static function (array $entry) use ($hash): array {
            $hashes = array_values(array_diff($entry['config'], [$hash]));
            $hashes[] = $hash;
            $entry['config'] = array_slice($hashes, -self::MAX_HASHES);

            return $entry;
        });
    }

    /** Forget everything that was trusted for a project, MCP servers included. */
    public function revoke(string $projectRoot): bool
    {
        $existed = $this->entry($projectRoot) !== self::emptyEntry();
        $this->update($projectRoot, static fn (array $entry): array => self::emptyEntry());

        return $existed;
    }

    /** Remember the reviewed definition of a project MCP server. */
    public function trustMcpServer(string $projectRoot, string $server, string $fingerprint): void
    {
        $this->update($projectRoot, static function (array $entry) use ($server, $fingerprint): array {
            $entry['mcp'][$server] = $fingerprint;

            return $entry;
        });
    }

    public function trustedMcpFingerprint(string $projectRoot, string $server): ?string
    {
        return $this->entry($projectRoot)['mcp'][$server] ?? null;
    }

    public static function storePath(): string
    {
        return SettingsPaths::globalDirectory().'/'.self::FILE_NAME;
    }

    /**
     * @return list<string> The directory itself, then each parent up to the filesystem root
     */
    public static function directoriesUpwards(string $directory): array
    {
        $current = realpath($directory) ?: $directory;
        $dirs = [];
        while ($current !== '' && ! in_array($current, $dirs, true)) {
            $dirs[] = $current;
            $current = dirname($current);
        }

        return $dirs;
    }

    /**
     * @param  array<string, mixed>  $data
     * @return array<string, mixed>
     */
    private static function allowedSubset(array $data): array
    {
        $store = new YamlConfigStore;
        $result = [];
        foreach (self::UNTRUSTED_ALLOWLIST as $path) {
            $value = $store->get($data, $path);
            if ($value !== null) {
                $store->set($result, $path, $value);
            }
        }

        return $result;
    }

    /**
     * @param  array<array-key, mixed>  $data
     * @return list<string>
     */
    private static function leafPaths(array $data, string $prefix = ''): array
    {
        $paths = [];
        foreach ($data as $key => $value) {
            $path = $prefix.$key;
            if (is_array($value) && $value !== [] && ! array_is_list($value)) {
                array_push($paths, ...self::leafPaths($value, $path.'.'));
            } else {
                $paths[] = $path;
            }
        }

        return $paths;
    }

    /** The user's own config is found too when walking up from a folder inside their home. */
    private function isUserConfig(string $configPath): bool
    {
        $directory = realpath(dirname($configPath));
        if ($directory === false || basename($configPath) !== 'config.yaml') {
            return false;
        }

        foreach ([ConfigCompatibility::CANONICAL_ROOT, ConfigCompatibility::LEGACY_ROOT] as $root) {
            if ($directory === realpath(SettingsPaths::globalDirectory($root))) {
                return true;
            }
        }

        return false;
    }

    private function hash(string $configPath): ?string
    {
        $hash = is_file($configPath) ? @hash_file('sha256', $configPath) : false;

        return $hash === false ? null : $hash;
    }

    /** @return TrustEntry */
    private function entry(string $projectRoot): array
    {
        return self::normalizeEntry($this->read()[$this->key($projectRoot)] ?? null);
    }

    private function key(string $projectRoot): string
    {
        return realpath($projectRoot) ?: rtrim($projectRoot, '/');
    }

    /** @return array<string, mixed> */
    private function read(): array
    {
        $content = is_file(self::storePath()) ? @file_get_contents(self::storePath()) : false;
        $decoded = $content === false ? null : json_decode($content, true);

        return is_array($decoded) && is_array($decoded['projects'] ?? null) ? $decoded['projects'] : [];
    }

    /** @param  callable(TrustEntry): TrustEntry  $mutate */
    private function update(string $projectRoot, callable $mutate): void
    {
        $path = self::storePath();
        $directory = dirname($path);
        if (! is_dir($directory) && ! @mkdir($directory, 0700, true) && ! is_dir($directory)) {
            throw new \RuntimeException("Unable to create directory: {$directory}");
        }

        $lock = fopen($path.'.lock', 'c');
        if ($lock === false || ! flock($lock, LOCK_EX)) {
            throw new \RuntimeException("Unable to lock {$path}");
        }

        try {
            $projects = $this->read();
            $key = $this->key($projectRoot);
            $entry = $mutate(self::normalizeEntry($projects[$key] ?? null));
            if ($entry === self::emptyEntry()) {
                unset($projects[$key]);
            } else {
                $projects[$key] = $entry;
            }

            AtomicFileWriter::write($path, json_encode(
                ['version' => 1, 'projects' => (object) $projects],
                JSON_THROW_ON_ERROR | JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES,
            )."\n", 0700);
            @chmod($path, 0600);
        } finally {
            flock($lock, LOCK_UN);
            fclose($lock);
        }
    }

    /** @return TrustEntry */
    private static function emptyEntry(): array
    {
        return ['config' => [], 'mcp' => []];
    }

    /** @return TrustEntry */
    private static function normalizeEntry(mixed $entry): array
    {
        $config = is_array($entry) && is_array($entry['config'] ?? null) ? $entry['config'] : [];
        $mcp = is_array($entry) && is_array($entry['mcp'] ?? null) ? $entry['mcp'] : [];

        return [
            'config' => array_values(array_filter($config, 'is_string')),
            'mcp' => array_filter($mcp, 'is_string'),
        ];
    }
}
