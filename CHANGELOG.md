# Changelog

All notable user-facing changes to KosmoKrator are documented in this file.

This changelog follows the shape of [Keep a Changelog](https://keepachangelog.com/en/1.1.0/): changes are grouped by release and by impact. The root `CHANGELOG.md` is the source of truth for GitHub Releases and the website changelog.

## [Unreleased]

### Changed
- The website and its docs describe the new version.

### Removed
- The PHP version. Its last release is 0.8.1; `kosmo update` moves to this one and takes your data along.

## [1.0.0-beta.1] - Unreleased

KosmoKrator is rewritten in Rust: one program without dependencies, for Linux and macOS, on x86_64 and ARM. This beta does not replace 0.8, which `kosmo update` keeps updating.

### Added
- A new terminal interface, built on our own toolkit: smooth streaming, dialogs for sessions, models and settings, a live view of all agents, and light and dark themes.
- A sandbox for shell commands (namespaces or Landlock on Linux, Seatbelt on macOS). Commands can change the project and nothing else, and have no network unless you allow it.
- Agents that write work in their own copy of the project, a git worktree. Their changes are merged back and checked. A session that was interrupted continues its agents.
- Roles, recipes and skills are files. Add your own in `~/.kosmo/` or `.kosmo/`.
- MCP servers over HTTP, with OAuth login, next to those over stdio.
- `kosmo import` takes over sessions, memories and keys of 0.8. It also happens by itself at the first start, and leaves the old data as it is.
- `kosmo update --beta` moves to the newest beta.

### Changed
- There are no modes any more. Edit, Plan and Ask are gone: ask for a plan and you get one. `--read-only` makes sure that nothing changes.
- Guardian and Argus are gone. KosmoKrator works freely inside the project and asks before anything leaves it. Prometheus still turns the questions off for a session.
- The power commands, such as `:review` and `:research`, are recipes now.
- The agent uses the tools of MCP servers directly, without Lua.

### Removed
- Lua, the PHP SDK, the PHAR, the OpenCompany integrations, the Telegram gateway, completion sounds and the separate ANSI renderer.

## [0.8.1] - 2026-12-22

### Security
- Project config files can no longer change permissions, provider URLs, MCP servers, integrations or the system prompt until you trust them. Before, opening a cloned repository was enough for its `.kosmo/config.yaml` to switch off approval prompts or send your API key to another server. Review the file and run `kosmo trust`. Trust is tied to the content of the file, so a changed file has to be reviewed again.
- A repository can no longer mark its own MCP servers as trusted. Project trust from `kosmo mcp:trust` is now stored in `~/.kosmo/trusted-projects.json`. Trust stored in a project config file only counts once you trust that file.
- Guardian no longer runs interpreters, build tools or test runners without asking (`python`, `node`, `composer`, `cargo`, `go`, `make`, `phpunit`, `pint`). For `git`, `find`, `cat` and other reading commands it now also asks when an option can write or run something, when a file is outside the project, and when a file is on the blocked list, such as `.env`.
- Ask and Plan mode now only run shell commands known to be read-only. Before, `python -c`, `git -C . commit`, `sed -i` and commands hidden in double quotes got through.
- Blocked commands such as `rm -rf` and `git push --force` are now also recognised inside chained commands, behind `sudo`, `env`, `xargs` or `bash -c`, after git's global options, and with their flags in another order.
- The `.git/*` blocked path now also covers absolute paths and nested repositories.
- The install script verifies the SHA-256 checksum before installing.
- Updated Guzzle, Symfony, Twig, Carbon, phpdotenv, league/commonmark and league/html-to-markdown to releases without known security advisories. This includes fixes made since 0.8.0 for the website's Astro and Vite packages.

### Added
- `kosmo trust`, with `--status`, `--revoke` and `--json`. Set `KOSMO_TRUST_PROJECT=1` to trust the project in CI.

### Changed
- If a project already has a `.kosmo/config.yaml` or `.kosmo.yaml` from an earlier version, run `kosmo trust` once in that project. Until then KosmoKrator shows which settings it ignores.
- To let Guardian run your tests without asking, add the command to `tools.guardian_safe_commands` in `~/.kosmo/config.yaml`, for example `php vendor/bin/phpunit*`.

### Fixed
- Release binaries report their own version. Inside a git repository they showed the version of that repository, which could also make `kosmo update` say there was nothing to update. If that happens on 0.8.0, run `kosmo update` from a folder outside any git repository.
- `kosmo integrations:lua` and `kosmo mcp:lua` explain that Lua is missing instead of crashing in builds without the Lua extension, such as the release binaries.
- The install script and docs no longer offer binaries for Intel Macs and ARM Linux, which were never published. They point to the PHAR instead.
- Changing a setting no longer drops the bundled defaults of the same section until the next start.
- `web_fetch` returns the right part of a page when you ask for one section and the page has accents, curly quotes or other non-ASCII text.

## [0.8.0] - 2026-06-16

### Added
- Refreshed bundled model catalog entries across providers, including OpenAI GPT-5.5/GPT-5.4 mini and nano, Anthropic Claude Fable 5/Opus 4.8, Gemini 3.1 Pro Preview, DeepSeek V4, Kimi K2.7 Code, MiniMax M3, xAI Grok 4.3, and GLM-5.2.
- Footer contact link to the RuttyBuilds X profile for public site inquiries.
- Session-scoped `/goal` support with persisted goal state, model goal tools, usage accounting, and active-goal continuation.
- Background bash execution for long tests, builds, installs, dev servers, and watchers, with completion results injected into the next agent turn and progress events for stream-json clients.
- `/context` slash command for live context-budget, largest-output, cache, and suggestion diagnostics.
- Context telemetry for prompt-cache drops, file-read cache usage, web transient cache usage, and subagent context pressure.

### Changed
- Added native GLM thinking-mode support: `agent.reasoning_effort=max` is now the default and maps to GLM `max`, lower enabled efforts map to GLM `high`, and `off` sends GLM `thinking.disabled`; `glm-5.2` is treated as the 1M-context Z.AI model without rewriting the chat-completions request model id.
- Replaced Prism, prism-relay, and prism-codex runtime dependencies with KosmoKrator-owned LLM value objects, provider registry, Codex OAuth handling, and native Amp HTTP provider transports.
- Switched the TUI dependency from the pinned development fork to the official Symfony TUI package.
- Updated Composer and website npm dependencies to current compatible releases, including PHPUnit 13, Symfony 8.1, Astro 6.4, Starlight 0.40, and Wrangler 4.100.
- Pruned generated website integration SEO pages to canonical overview, CLI, MCP, and Lua pages, folding framework/client and automation variants into anchored sections with cleaner layouts and redirects.
- Context pruning now clears high-bloat stale tool output first while preserving recent and referenced results.
- Compaction summaries are wrapped as historical reference only and paired with bounded working-state restoration.

### Fixed
- Improved TUI markdown hierarchy so headings, inline code, quotes, links, lists, and rules use Kosmo-specific styles instead of blending into body text.
- Restored Ctrl+C handling in TUI mode by binding the raw Ctrl+C byte to the prompt cancel path again.
- Fixed the official Symfony TUI status bar integration so ANSI color codes are not exposed as visible text or allowed to overflow narrow terminals.
- Fixed official Symfony TUI loader integration so thinking and compacting messages no longer expose sanitized ANSI fragments.
- Closed stdin for one-shot BashTool commands so test runners and other stdin-aware commands do not hang waiting for input.
- Prevented large base64-like payloads and data URLs from being sent raw into compaction prompts.
- Raised the CLI startup memory floor so static PHAR binaries can load the bundled integration catalog under micro SFX.

## [0.7.2] - 2026-05-04

### Added
- Canonical changelog workflow with release extraction, PR enforcement, and website publishing.
- KosmoKrator MCP gateway for exposing selected integrations and upstream MCP servers to Claude Code and other MCP clients.
- Live provider model discovery commands, cached model inventories, provider model diagnostics, and unlisted-model overrides for newly launched models.
- Website SEO matrices for integration CLI, MCP client/framework setup, category hubs, use cases, comparison pages, structured data, and robots/sitemap discovery.
- Website megafooter and complete site map so docs, use cases, MCP pages, comparisons, categories, CLI shortcuts, and generated integration matrix pages stay reachable within two clicks.
- Homepage PHP elephant runtime badge.
- Balanced website megafooter navigation with compact category and shortcut sections.
- Updated bundled OpenCompany integrations catalog for the website and local integration metadata.

### Fixed
- Fixed release docs deployment checkout so generated integration catalog pages build during tag releases.

## [0.7.1] - 2026-04-29

### Added
- Headless ACP stdio server for editor, IDE, and desktop app clients.
- Headless Agent SDK for embedding KosmoKrator in PHP applications.
- Headless MCP configuration, runtime, discovery, Lua, and command surfaces.
- ACP headless integration extensions for runtime-only MCP servers and client-driven sessions.
- Optional external web providers for search, fetch, and crawl workflows, including Brave, Exa, Firecrawl, Jina, OpenAI native search, Anthropic native search, Parallel, Perplexity, SearxNG, and Tavily.
- Startup smoke command for validating source, PHAR, and binary installs.

### Changed
- Improved swarm and subagent UX with better status trees, stats, persisted output, and dashboard data.
- Expanded configuration, settings, providers, secrets, integrations, MCP, and web commands for headless automation.
- Improved docs, homepage highlighting, and SDK documentation coverage.
- Stabilized Lua execution through a compatibility runner on PHP 8.4.
- Improved integration runtime, catalog, documentation, and cache handling.

### Fixed
- Fixed PHAR release packaging for OpenCompany integration classes.
- Fixed release workflow PHAR smoke tests to run under PHP 8.4.
- Fixed Lua chunk execution and Lua test behavior in environments without the extension.
- Fixed environment-context test stability in CI.
- Fixed homepage hero tabs and terminal positioning.

## [0.7.0] - 2026-04-21

### Added
- Hermes-style Telegram gateway with configuration and status commands.
- Gateway UX, model switcher, and update command improvements.
- `web_search` and `web_fetch` tools backed by a provider system.
- Dual-mode session search and `session_read` tool.
- Lua documentation for the expanded runtime.

### Changed
- Unified setup flow with the settings workspace.
- Improved setup command behavior in PHAR prompt fallback paths.
- Updated tests for web tool integration.

### Fixed
- Made Lua integration checks optional when the real extension is unavailable in CI.

## [0.6.3] - 2026-04-11

### Fixed
- Autoloaded the Lua polyfill for static analysis.

## [0.6.2] - 2026-04-11

### Fixed
- Made Lua checks optional in environments without the Lua extension.

## [0.6.1] - 2026-04-11

### Fixed
- Made the integrations dependency source safe for CI installs.

## [0.6.0] - 2026-04-11

### Added
- Headless CLI mode for CI/CD, scripts, and non-interactive automation.
- SwiftUI-style reactive primitive layer for the TUI renderer.
- Subagent batch-mode documentation and Lua workflow documentation.
- Session search tool with enhanced memory and context support.
- Expanded integration and Lua documentation workflow.

### Changed
- Overhauled TUI state management with reactive builders, signal batching, and consolidated animation timers.
- Moved signal primitives through the Athanor namespace as part of production hardening.
- Migrated history/status UI to reactive widgets and removed older renderer effect plumbing.
- Improved logging, security layers, and runtime cleanup paths.
- Removed file-read caching, including the Lua cache bypass path, to reduce stale reads.

### Fixed
- Improved LLM retry logging and cleared stale discovery batch state.
- Fixed reactive bridge restart and shutdown edge cases.

## [0.5.2] - 2026-04-07

### Added
- Chain-based permission evaluator with project-boundary checks.
- Streaming support and major session-management refactors.
- Lua integration support and expanded permission coverage.
- `:wiki` power command.
- Subagent tool access from Lua.
- Scrollable session picker and expanded session list behavior.

### Changed
- Hid reasoning output by default.
- Overhauled settings handling and TUI internals.
- Hardened security checks around malformed JSON and patch application.

### Fixed
- Fixed stuck-detector recovery behavior.
- Removed stale settings reload throttling.
- Fixed CI failures across the updated runtime.

## [0.5.1] - 2026-04-05

### Fixed
- Updated `prism-relay` so reasoning strategy classes are available.
- Removed the commit pin from the `prism-relay` dependency.

## [0.5.0] - 2026-04-05

### Added
- Free-text model provider support.
- Guardian pipe analysis.
- Improved subagent error handling.

### Fixed
- Aligned prune tests with terminal-state semantics.
- Added `iconv` and session extensions to static binary builds.
- Fixed code style issues.

## [0.4.2] - 2026-04-05

### Fixed
- Hardened the self-update system against silent failures.
- Fixed self-updater test style.

## [0.4.1] - 2026-04-05

### Added
- Install script with OS and architecture auto-detection.
- Fail-safe curl behavior for installation.

## [0.4.0] - 2026-04-05

### Added
- Website with `/docs` section and Railway deployment.
- Install tabs and mobile-responsive docs tables.
- HTML/CSS visualizations replacing ASCII diagrams in architecture docs.
- New website docs pages for architecture, getting started, patterns, and the UI guide.
- User skill system with `$` completion support.
- Static binary builds for macOS and Linux alongside the PHAR.

### Changed
- Updated architecture overview docs with improved diagrams.
- Added Bootstrap 5 for website styling.
- Improved release binary builds with `static-php-cli`.
- Consolidated configuration paths.

### Fixed
- Disabled the JavaScript minifier after it broke syntax.
- Fixed white flash during navigation.
- Removed stale SRI hashes from Bootstrap CDN links.
- Fixed docs sidebar and mobile responsiveness.
- Stripped C0 control characters in bash command widgets to prevent render exceptions.
- Fixed install commands requiring `sudo` for `/usr/local/bin`.
- Removed dead bash streaming code.
- Fixed subagent background filtering in the TUI.

## [0.3.1] - 2026-04-04

### Fixed
- Fixed CI grep portability and PHPStan vendor-class suppressions.
- Excluded website output from Pint.
- Fixed release workflow YAML parsing.
- Removed unavailable macOS runners from the release workflow.
- Simplified the release workflow to PHAR-only while static binary builds were being repaired.

## [0.3.0] - 2026-04-04

### Added
- SkillLoader multi-directory support for `.kosmokrator/skills/`, `.agents/skills/`, and `~/.kosmokrator/skills/`.
- `SubagentOrchestrator::ignorePendingFutures()` for clean async shutdown.
- `SkillLoader::getDiscoveryDirs()` for listing all skill search paths.
- Skill completions in the TUI renderer with the `$` prefix.
- ANSI renderer support for skill completion calls.

### Fixed
- Resolved PHPStan issues across the codebase.
- Limited CI unit-test runs to avoid hanging feature tests.
- Fixed PHAR and static binary verification steps.
- Consolidated config paths under `~/.kosmokrator/`.
- Removed unused task-store injection from `ProtectedContextBuilder`.
- Fixed `TaskStore` handling for failed tasks.
- Wrapped async-sensitive tests correctly.

### Changed
- Simplified `SkillDispatcher` return types.
- Removed unused `AsyncLlmClient::mapMessages()` and `TaskStore::hasActiveChildren()`.

## [0.2.0] - 2026-04-04

### Added
- PowerCommand system with babysit, consensus, deep-dive, docs, release, research, and review modes.
- ANSI renderer enhancements for power command displays.
- Reasoning/thinking support with effort setting and UI display.
- `/unleash` command with cosmic swarm animation.

### Changed
- Improved AgentLoop and SubagentOrchestrator behavior.
- Updated TUI core renderer internals.
- Added documentation inspired by command audits.

### Fixed
- Background agents now start concurrently.
- `/unleash` and missing commands now appear in slash autocomplete.
- Fixed subagent deadlock paths.

## [0.1.1] - 2026-04-04

### Fixed
- Cast tool parameters to objects for correct JSON schema serialization.

## [0.1.0] - 2026-04-03

### Added
- Initial KosmoKrator terminal agent release.
- Mythology-themed CLI built with PHP 8.4, Symfony Console, Symfony TUI, and ANSI fallback rendering.
- Provider setup, settings persistence, file and shell tools, sessions, permission prompts, and subagent orchestration.

### Fixed
- README badges, settings save-on-quit behavior, and gitignore cleanup before the first tagged release.
