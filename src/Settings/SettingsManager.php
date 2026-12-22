<?php

declare(strict_types=1);

namespace Kosmokrator\Settings;

use Illuminate\Config\Repository;
use Kosmokrator\ConfigLoader;

/**
 * Central manager for reading and writing user-configurable settings.
 *
 * Resolves setting values through a layered priority chain
 * (project → global → built-in default) and persists changes via YAML config files.
 */
final class SettingsManager
{
    private ?string $projectRoot = null;

    public function __construct(
        private readonly Repository $config,
        private readonly SettingsSchema $schema,
        private readonly YamlConfigStore $store,
        private readonly string $baseConfigPath,
        private readonly ProjectTrust $trust = new ProjectTrust,
    ) {}

    /**
     * @param  string|null  $projectRoot  Absolute path to the project root, or null for global-only mode.
     */
    public function setProjectRoot(?string $projectRoot): void
    {
        $this->projectRoot = $projectRoot;
    }

    public function projectRoot(): ?string
    {
        return $this->projectRoot;
    }

    /**
     * @param  string  $id  Setting identifier defined in the schema.
     * @return string|null The resolved setting value as a string, or null when no value exists.
     */
    public function get(string $id): ?string
    {
        $effective = $this->resolve($id);
        if ($effective === null || $effective->value === null) {
            return null;
        }

        return $this->stringify($effective->value);
    }

    /**
     * Resolve the effective value for a setting, including its source layer.
     *
     * @param  string  $id  Setting identifier defined in the schema.
     * @return EffectiveSetting|null The resolved setting with source metadata, or null if the setting is unknown.
     */
    public function resolve(string $id): ?EffectiveSetting
    {
        $definition = $this->schema->definition($id);
        if ($definition === null) {
            return null;
        }

        $paths = new SettingsPaths($this->projectRoot);

        // Check project-level config first (highest priority).
        $projectValue = $this->store->get($this->loadProject($paths), $definition->path);
        if ($projectValue !== null) {
            return new EffectiveSetting($definition->id, $projectValue, 'project', 'project', $definition);
        }

        // Fall back to global user config.
        $globalValue = $this->store->get($this->store->load($paths->globalReadPath()), $definition->path);
        if ($globalValue !== null) {
            return new EffectiveSetting($definition->id, $globalValue, 'global', 'global', $definition);
        }

        // Fall back to built-in config, then the schema default.
        $configValue = $this->config->get($definition->path);
        if ($configValue !== null) {
            return new EffectiveSetting($definition->id, $configValue, 'default', 'default', $definition);
        }

        return new EffectiveSetting($definition->id, $definition->default, 'default', 'default', $definition);
    }

    /**
     * @param  string  $id  Setting identifier defined in the schema.
     * @param  mixed  $value  The raw value to persist.
     * @param  string  $scope  'project' or 'global' — which config layer to write to.
     *
     * @throws \InvalidArgumentException If the setting identifier is not defined in the schema.
     * @throws \RuntimeException If the setting would be ignored because the project config is not trusted.
     */
    public function set(string $id, mixed $value, string $scope = 'project'): void
    {
        $definition = $this->schema->definition($id);
        if ($definition === null) {
            throw new \InvalidArgumentException("Unknown setting [{$id}].");
        }

        $normalized = $this->normalizeValue($definition, $value);
        $this->write($definition->path, $scope, function (array $data) use ($definition, $normalized): array {
            $this->store->set($data, $definition->path, $normalized);

            return $data;
        });
    }

    /**
     * @param  string  $id  Setting identifier defined in the schema.
     * @param  string  $scope  'project' or 'global' — which config layer to remove the value from.
     */
    public function delete(string $id, string $scope = 'project'): void
    {
        $definition = $this->schema->definition($id);
        if ($definition === null) {
            return;
        }

        $this->write(null, $scope, function (array $data) use ($definition): array {
            $this->store->unset($data, $definition->path);

            return $data;
        });
    }

    /**
     * @param  string  $provider  Provider identifier (e.g. 'openai', 'anthropic').
     * @return string|null The last-used model identifier for the given provider, or null.
     */
    public function getProviderLastModel(string $provider): ?string
    {
        return $this->getRaw("kosmo.provider_state.{$provider}.last_model");
    }

    /**
     * @param  string  $provider  Provider identifier.
     * @param  string  $model  Model identifier to remember.
     * @param  string  $scope  'project' or 'global' — which config layer to persist in.
     */
    public function setProviderLastModel(string $provider, string $model, string $scope = 'global'): void
    {
        $this->setRaw("kosmo.provider_state.{$provider}.last_model", $model, $scope);
    }

    /**
     * @return array<string, mixed> Custom provider definitions keyed by provider ID.
     */
    public function customProviders(): array
    {
        return is_array($this->config->get('relay.providers', []))
            ? $this->config->get('relay.providers', [])
            : [];
    }

    /**
     * @param  string  $providerId  Unique identifier for the custom provider.
     * @param  array<string, mixed>  $definition  Provider configuration (url, headers, etc.).
     * @param  string  $scope  'project' or 'global' — which config layer to persist in.
     */
    public function saveCustomProvider(string $providerId, array $definition, string $scope = 'project'): void
    {
        $this->setRaw("relay.providers.{$providerId}", $definition, $scope);

        // Mirror the URL into provider config so the HTTP client picks it up.
        if (isset($definition['url'])) {
            $this->setRaw("prism.providers.{$providerId}.url", (string) $definition['url'], $scope);
        }
    }

    /**
     * @param  string  $providerId  Custom provider identifier to remove.
     * @param  string  $scope  'project' or 'global' — which config layer to remove from.
     */
    public function deleteCustomProvider(string $providerId, string $scope = 'project'): void
    {
        $this->unsetRaw("relay.providers.{$providerId}", $scope);
        $this->unsetRaw("prism.providers.{$providerId}.url", $scope);
    }

    /**
     * Read a raw config value by dot-path, respecting the project → global → default priority chain.
     *
     * @param  string  $path  Dot-notation config path (e.g. 'kosmo.provider_state.openai.last_model').
     * @return mixed The raw value found, or null.
     */
    public function getRaw(string $path): mixed
    {
        return $this->resolveRaw($path)['value'] ?? null;
    }

    /**
     * Resolve a raw config value and the layer it came from.
     *
     * @return array{value: mixed, source: 'project'|'global'|'default'}|null
     */
    public function resolveRaw(string $path): ?array
    {
        $paths = new SettingsPaths($this->projectRoot);
        $projectValue = $this->store->get($this->loadProject($paths), $path);
        if ($projectValue !== null) {
            return ['value' => $projectValue, 'source' => 'project'];
        }

        $globalValue = $this->store->get($this->store->load($paths->globalReadPath()), $path);
        if ($globalValue !== null) {
            return ['value' => $globalValue, 'source' => 'global'];
        }

        $configValue = $this->config->get($path);
        if ($configValue !== null) {
            return ['value' => $configValue, 'source' => 'default'];
        }

        return null;
    }

    public function rawSource(string $path): ?string
    {
        return $this->resolveRaw($path)['source'] ?? null;
    }

    /**
     * Write a raw value to a config layer by dot-path.
     *
     * @param  string  $path  Dot-notation config path.
     * @param  mixed  $value  Value to persist.
     * @param  string  $scope  'project' or 'global'.
     */
    public function setRaw(string $path, mixed $value, string $scope = 'project'): void
    {
        $definition = $this->schema->definitionForPath($path);
        $normalized = $definition !== null ? $this->normalizeValue($definition, $value) : $value;

        $this->write($path, $scope, function (array $data) use ($path, $normalized): array {
            $this->store->set($data, $path, $normalized);

            return $data;
        });
    }

    /**
     * Remove a raw value from a config layer by dot-path.
     *
     * @param  string  $path  Dot-notation config path.
     * @param  string  $scope  'project' or 'global'.
     */
    public function unsetRaw(string $path, string $scope = 'project'): void
    {
        $this->write(null, $scope, function (array $data) use ($path): array {
            $this->store->unset($data, $path);

            return $data;
        });
    }

    /**
     * @return string Absolute path to the global YAML config file.
     */
    public function globalConfigPath(): string
    {
        return (new SettingsPaths($this->projectRoot))->globalWritePath();
    }

    /**
     * @return string|null Absolute path to the project-level YAML config file, or null if no project root is set.
     */
    public function projectConfigPath(): ?string
    {
        return (new SettingsPaths($this->projectRoot))->projectWritePath();
    }

    /**
     * Change one config file and refresh the in-memory repository.
     *
     * A project file the user has not trusted stays untrusted when KosmoKrator
     * edits it. Writing a setting there that would then be ignored is an error,
     * so the caller finds out instead of believing it took effect.
     *
     * @param  string|null  $settingPath  Setting being added, or null when only removing
     * @param  callable(array<string, mixed>): array<string, mixed>  $mutate
     *
     * @throws \RuntimeException If the setting would be ignored because the project config is not trusted.
     */
    private function write(?string $settingPath, string $scope, callable $mutate): void
    {
        $paths = new SettingsPaths($this->projectRoot);
        $projectPath = $scope === 'project' ? $paths->projectWritePath() : null;

        if ($projectPath === null || $this->projectRoot === null) {
            // Fall back to global when project scope is unavailable.
            $this->store->update($paths->globalWritePath(), $mutate);
            $this->reloadRepository();

            return;
        }

        $root = $this->projectRoot;
        $isTrusted = fn (): bool => ! file_exists($projectPath) || $this->trust->isTrusted($root, $projectPath);

        // Both callbacks run while the file is locked and still has its old content,
        // so another process never sees content whose trust is still being recorded.
        $this->store->update(
            $projectPath,
            function (array $data) use ($settingPath, $mutate, $projectPath, $isTrusted): array {
                if ($settingPath !== null && ! ProjectTrust::isAllowedWithoutTrust($settingPath) && ! $isTrusted()) {
                    throw new \RuntimeException("Cannot save [{$settingPath}] for this project: {$projectPath} is not trusted. Review it, then run `kosmo trust`, or save the setting globally.");
                }

                return $mutate($data);
            },
            function (string $content) use ($root, $projectPath, $isTrusted): void {
                if ($isTrusted()) {
                    $this->trust->trustContent($root, $projectPath, $content);
                }
            },
        );
        $this->reloadRepository();
    }

    /** @return array<string, mixed> Project config, reduced to harmless settings when untrusted */
    private function loadProject(SettingsPaths $paths): array
    {
        $path = $paths->projectReadPath();
        if ($path === null || $this->projectRoot === null) {
            return [];
        }

        return $this->trust->filter($this->projectRoot, $path, $this->store->load($path));
    }

    /** Re-read all config files and refresh the in-memory repository after a write. */
    private function reloadRepository(): void
    {
        $reloaded = (new ConfigLoader($this->baseConfigPath))->load();

        foreach (['app', 'kosmo', 'prism', 'models', 'relay'] as $key) {
            $this->config->set($key, $reloaded->get($key, []));
        }

        // The loader only sees the current directory; apply the configured project root too.
        foreach ($this->loadProject(new SettingsPaths($this->projectRoot)) as $key => $value) {
            $current = $this->config->get($key);
            $this->config->set($key, is_array($value) && is_array($current)
                ? ConfigCompatibility::mergeDeep($current, $value)
                : $value);
        }
    }

    /** Coerce a raw input value to the type expected by the setting definition. */
    private function normalizeValue(SettingDefinition $definition, mixed $value): mixed
    {
        // Treat an empty string as a null-clear for numeric fields.
        if ($value === '' && $definition->type === 'number') {
            return null;
        }

        return match ($definition->type) {
            'number' => $this->normalizeNumber($definition, $value),
            'choice' => $this->normalizeChoice($definition, $value),
            'toggle' => $this->normalizeToggle($definition, $value),
            'string_list', 'json', 'yaml' => (new SettingValueParser)->parse($definition, $value),
            default => $value,
        };
    }

    private function normalizeNumber(SettingDefinition $definition, mixed $value): int|float|null
    {
        if ($value === null) {
            return null;
        }

        if (! is_int($value) && ! is_float($value) && ! (is_string($value) && is_numeric($value))) {
            throw new \InvalidArgumentException("Invalid value for [{$definition->id}]: expected a number.");
        }

        return str_contains((string) $value, '.') ? (float) $value : (int) $value;
    }

    private function normalizeChoice(SettingDefinition $definition, mixed $value): ?string
    {
        if (($value === null || $value === '') && $definition->default === null) {
            return null;
        }

        if (! is_scalar($value)) {
            throw new \InvalidArgumentException("Invalid value for [{$definition->id}]: expected one of {$this->formatOptions($definition)}.");
        }

        $normalized = (string) $value;
        if (! in_array($normalized, $definition->options, true)) {
            throw new \InvalidArgumentException("Invalid value for [{$definition->id}]: expected one of {$this->formatOptions($definition)}.");
        }

        return $normalized;
    }

    private function normalizeToggle(SettingDefinition $definition, mixed $value): string
    {
        if (is_bool($value)) {
            return $value ? 'on' : 'off';
        }

        $normalized = strtolower((string) $value);
        if (in_array($normalized, ['1', 'true', 'on', 'yes'], true)) {
            return 'on';
        }

        if (in_array($normalized, ['0', 'false', 'off', 'no'], true)) {
            return 'off';
        }

        throw new \InvalidArgumentException("Invalid value for [{$definition->id}]: expected one of {$this->formatOptions($definition)}.");
    }

    private function formatOptions(SettingDefinition $definition): string
    {
        return implode(', ', array_map(static fn (string $option): string => "'{$option}'", $definition->options));
    }

    /** Convert a mixed setting value to its string representation. */
    private function stringify(mixed $value): string
    {
        if (is_bool($value)) {
            return $value ? 'on' : 'off';
        }

        if (is_scalar($value) || $value === null) {
            return $value === null ? '' : (string) $value;
        }

        // Complex values (arrays, objects) are JSON-encoded.
        return json_encode($value, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE) ?: '';
    }
}
