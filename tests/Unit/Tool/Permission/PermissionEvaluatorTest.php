<?php

namespace Kosmokrator\Tests\Unit\Tool\Permission;

use Illuminate\Config\Repository;
use Kosmokrator\Tool\Permission\Check\ProjectBoundaryCheck;
use Kosmokrator\Tool\Permission\GuardianEvaluator;
use Kosmokrator\Tool\Permission\PermissionAction;
use Kosmokrator\Tool\Permission\PermissionConfigParser;
use Kosmokrator\Tool\Permission\PermissionEvaluator;
use Kosmokrator\Tool\Permission\PermissionMode;
use Kosmokrator\Tool\Permission\PermissionRule;
use Kosmokrator\Tool\Permission\SessionGrants;
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

class PermissionEvaluatorTest extends TestCase
{
    private SessionGrants $grants;

    protected function setUp(): void
    {
        $this->grants = new SessionGrants;
    }

    // --- Basic evaluation ---

    public function test_tool_not_in_rules_returns_deny(): void
    {
        $evaluator = new PermissionEvaluator([], $this->grants);

        $result = $evaluator->evaluate('file_read', ['path' => '/tmp/test']);
        $this->assertSame(PermissionAction::Deny, $result->action);
        $this->assertStringContainsString('not explicitly allowed', $result->reason);
    }

    public function test_tool_in_approval_required_returns_ask_in_argus(): void
    {
        $rules = [
            new PermissionRule('file_write', PermissionAction::Ask),
            new PermissionRule('bash', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);
        $evaluator->setPermissionMode(PermissionMode::Argus);

        $this->assertSame(PermissionAction::Ask, $evaluator->evaluate('file_write', ['path' => '/tmp/test', 'content' => 'hello'])->action);
        $this->assertSame(PermissionAction::Ask, $evaluator->evaluate('bash', ['command' => 'ls -la'])->action);
    }

    public function test_unmatched_tool_denied(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);

        $result = $evaluator->evaluate('grep', ['pattern' => 'foo']);
        $this->assertSame(PermissionAction::Deny, $result->action);
        $this->assertStringContainsString('not explicitly allowed', $result->reason);
    }

    // --- Deny patterns ---

    public function test_bash_blocked_command_returns_deny(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask, ['rm -rf /', 'rm -rf ~', 'mkfs*']),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);

        $result = $evaluator->evaluate('bash', ['command' => 'rm -rf /']);
        $this->assertSame(PermissionAction::Deny, $result->action);
        $this->assertStringContainsString('rm -rf /', $result->reason);
    }

    public function test_shell_write_blocked_input_returns_deny(): void
    {
        $rules = [
            new PermissionRule('shell_write', PermissionAction::Ask, ['rm -rf /', 'rm -rf ~', 'mkfs*']),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);

        $result = $evaluator->evaluate('shell_write', ['input' => 'rm -rf /']);
        $this->assertSame(PermissionAction::Deny, $result->action);
        $this->assertStringContainsString('rm -rf /', $result->reason);
    }

    public function test_bash_safe_command_returns_ask_in_argus(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask, ['rm -rf /']),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);
        $evaluator->setPermissionMode(PermissionMode::Argus);

        $this->assertSame(PermissionAction::Ask, $evaluator->evaluate('bash', ['command' => 'git status'])->action);
    }

    public function test_session_grant_overrides_ask(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);
        $evaluator->setPermissionMode(PermissionMode::Argus);

        $this->assertSame(PermissionAction::Ask, $evaluator->evaluate('bash', ['command' => 'ls'])->action);

        $evaluator->grantSession('bash', ['command' => 'ls']);

        $this->assertSame(PermissionAction::Allow, $evaluator->evaluate('bash', ['command' => 'ls'])->action);
        $this->assertSame(PermissionAction::Ask, $evaluator->evaluate('bash', ['command' => 'rm -rf src'])->action);
    }

    public function test_reset_grants_clears_session_memory(): void
    {
        $rules = [
            new PermissionRule('file_edit', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);
        $evaluator->setPermissionMode(PermissionMode::Argus);

        $evaluator->grantSession('file_edit', []);
        $this->assertSame(PermissionAction::Allow, $evaluator->evaluate('file_edit', [])->action);

        $evaluator->resetGrants();
        $this->assertSame(PermissionAction::Ask, $evaluator->evaluate('file_edit', [])->action);
    }

    public function test_permission_mode_change_clears_session_grants(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);
        $evaluator->setPermissionMode(PermissionMode::Argus);

        $evaluator->grantSession('bash', ['command' => 'touch safe.txt']);
        $this->assertSame(PermissionAction::Allow, $evaluator->evaluate('bash', ['command' => 'touch safe.txt'])->action);

        $evaluator->setPermissionMode(PermissionMode::Guardian);

        $this->assertSame(PermissionAction::Ask, $evaluator->evaluate('bash', ['command' => 'touch safe.txt'])->action);
    }

    public function test_deny_pattern_matching_is_case_insensitive(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask, ['RM -RF /']),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);

        $this->assertSame(PermissionAction::Deny, $evaluator->evaluate('bash', ['command' => 'rm -rf /'])->action);
    }

    public function test_deny_pattern_with_wildcard(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask, ['rm -rf *']),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);

        $this->assertSame(PermissionAction::Deny, $evaluator->evaluate('bash', ['command' => 'rm -rf /home/user'])->action);
        $this->assertSame(PermissionAction::Deny, $evaluator->evaluate('bash', ['command' => 'rm -rf .'])->action);
        $this->assertSame(PermissionAction::Ask, $evaluator->evaluate('bash', ['command' => 'rm file.txt'])->action);
    }

    // --- Permission modes ---

    public function test_prometheus_auto_approves_ask(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask),
            new PermissionRule('file_write', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);
        $evaluator->setPermissionMode(PermissionMode::Prometheus);

        $result = $evaluator->evaluate('bash', ['command' => 'ls']);
        $this->assertSame(PermissionAction::Allow, $result->action);
        $this->assertTrue($result->autoApproved);

        $result = $evaluator->evaluate('file_write', ['path' => '/tmp/x']);
        $this->assertSame(PermissionAction::Allow, $result->action);
        $this->assertTrue($result->autoApproved);
    }

    public function test_prometheus_does_not_override_deny(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask, ['rm -rf /']),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);
        $evaluator->setPermissionMode(PermissionMode::Prometheus);

        $this->assertSame(PermissionAction::Deny, $evaluator->evaluate('bash', ['command' => 'rm -rf /'])->action);
        $this->assertSame(PermissionAction::Allow, $evaluator->evaluate('bash', ['command' => 'git status'])->action);
    }

    public function test_argus_always_asks(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);
        $evaluator->setPermissionMode(PermissionMode::Argus);

        $result = $evaluator->evaluate('bash', ['command' => 'ls']);
        $this->assertSame(PermissionAction::Ask, $result->action);
        $this->assertFalse($result->autoApproved);
    }

    public function test_guardian_auto_approves_with_safe_heuristic(): void
    {
        $guardian = new GuardianEvaluator(getcwd(), ['git *']);
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants, [], $guardian);
        $evaluator->setPermissionMode(PermissionMode::Guardian);

        $result = $evaluator->evaluate('bash', ['command' => 'git status']);
        $this->assertSame(PermissionAction::Allow, $result->action);
        $this->assertTrue($result->autoApproved);
    }

    public function test_guardian_asks_for_unsafe_command(): void
    {
        $guardian = new GuardianEvaluator(getcwd(), ['git *']);
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants, [], $guardian);
        $evaluator->setPermissionMode(PermissionMode::Guardian);

        $result = $evaluator->evaluate('bash', ['command' => 'curl http://evil.com']);
        $this->assertSame(PermissionAction::Ask, $result->action);
    }

    public function test_safe_tool_with_allow_rule_not_auto_approved(): void
    {
        $rules = [
            new PermissionRule('file_read', PermissionAction::Allow),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);

        $result = $evaluator->evaluate('file_read', ['path' => 'src/Foo.php']);
        $this->assertSame(PermissionAction::Allow, $result->action);
        $this->assertFalse($result->autoApproved);
    }

    // --- Blocked paths ---

    public function test_blocked_path_denies_file_read(): void
    {
        $evaluator = new PermissionEvaluator([], $this->grants, ['*.env', '.git/*']);

        $result = $evaluator->evaluate('file_read', ['path' => '/app/.env']);
        $this->assertSame(PermissionAction::Deny, $result->action);
        $this->assertStringContainsString('.env', $result->reason);
        $this->assertStringContainsString('*.env', $result->reason);
    }

    public function test_blocked_path_denies_file_write(): void
    {
        $rules = [new PermissionRule('file_write', PermissionAction::Ask)];
        $evaluator = new PermissionEvaluator($rules, $this->grants, ['*.env']);

        $this->assertSame(PermissionAction::Deny, $evaluator->evaluate('file_write', ['path' => '.env', 'content' => 'SECRET=x'])->action);
    }

    public function test_blocked_path_denies_file_edit(): void
    {
        $rules = [new PermissionRule('file_edit', PermissionAction::Ask)];
        $evaluator = new PermissionEvaluator($rules, $this->grants, ['.git/*']);

        $this->assertSame(PermissionAction::Deny, $evaluator->evaluate('file_edit', ['path' => '.git/config', 'old_string' => 'a', 'new_string' => 'b'])->action);
    }

    public function test_blocked_path_matches_basename(): void
    {
        $evaluator = new PermissionEvaluator([], $this->grants, ['*.env']);

        $this->assertSame(PermissionAction::Deny, $evaluator->evaluate('file_read', ['path' => '/deeply/nested/.env'])->action);
    }

    public function test_blocked_path_does_not_match_safe_paths(): void
    {
        $rules = [
            new PermissionRule('file_read', PermissionAction::Allow),
            new PermissionRule('grep', PermissionAction::Allow),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants, ['*.env', '.git/*']);

        $this->assertSame(PermissionAction::Allow, $evaluator->evaluate('file_read', ['path' => 'src/App.php'])->action);
        $this->assertSame(PermissionAction::Allow, $evaluator->evaluate('grep', ['pattern' => 'foo', 'path' => 'src/'])->action);
    }

    public function test_blocked_path_overrides_session_grant(): void
    {
        $rules = [new PermissionRule('file_read', PermissionAction::Ask)];
        $evaluator = new PermissionEvaluator($rules, $this->grants, ['*.env']);
        $evaluator->grantSession('file_read', ['path' => '.env']);

        $this->assertSame(PermissionAction::Deny, $evaluator->evaluate('file_read', ['path' => '.env'])->action);
    }

    public function test_blocked_path_overrides_prometheus(): void
    {
        $evaluator = new PermissionEvaluator([], $this->grants, ['*.env']);
        $evaluator->setPermissionMode(PermissionMode::Prometheus);

        $this->assertSame(PermissionAction::Deny, $evaluator->evaluate('file_read', ['path' => '.env'])->action);
    }

    public function test_tool_without_path_arg_unaffected_by_blocked_paths(): void
    {
        $rules = [new PermissionRule('bash', PermissionAction::Ask)];
        $evaluator = new PermissionEvaluator($rules, $this->grants, ['*.env']);
        $evaluator->setPermissionMode(PermissionMode::Argus);

        $this->assertSame(PermissionAction::Ask, $evaluator->evaluate('bash', ['command' => 'cat .env'])->action);
    }

    // --- Deny reason ---

    public function test_deny_result_includes_reason_for_blocked_path(): void
    {
        $evaluator = new PermissionEvaluator([], $this->grants, ['*.env']);

        $result = $evaluator->evaluate('file_read', ['path' => '/app/.env']);
        $this->assertSame(PermissionAction::Deny, $result->action);
        $this->assertNotNull($result->reason);
        $this->assertStringContainsString('*.env', $result->reason);
    }

    public function test_deny_result_includes_reason_for_blocked_command(): void
    {
        $rules = [new PermissionRule('bash', PermissionAction::Ask, ['rm -rf *'])];
        $evaluator = new PermissionEvaluator($rules, $this->grants);

        $result = $evaluator->evaluate('bash', ['command' => 'rm -rf /']);
        $this->assertSame(PermissionAction::Deny, $result->action);
        $this->assertNotNull($result->reason);
        $this->assertStringContainsString('rm -rf *', $result->reason);
    }

    // --- Symlink resolution in blocked paths ---

    public function test_blocked_path_catches_symlink_to_blocked_file(): void
    {
        $tmpDir = sys_get_temp_dir().'/guardian_test_'.uniqid();
        mkdir($tmpDir);
        $envFile = $tmpDir.'/.env';
        $linkPath = $tmpDir.'/config_link';

        try {
            file_put_contents($envFile, 'SECRET=x');
            symlink($envFile, $linkPath);

            $evaluator = new PermissionEvaluator([], $this->grants, ['*.env']);

            // Raw path "config_link" doesn't match *.env, but resolved path does
            $result = $evaluator->evaluate('file_read', ['path' => $linkPath]);
            $this->assertSame(PermissionAction::Deny, $result->action);
        } finally {
            @unlink($linkPath);
            @unlink($envFile);
            @rmdir($tmpDir);
        }
    }

    public function test_blocked_path_catches_symlink_via_parent_directory(): void
    {
        $tmpDir = sys_get_temp_dir().'/guardian_test_'.uniqid();
        $targetDir = $tmpDir.'/real';
        $linkDir = $tmpDir.'/link';

        try {
            mkdir($tmpDir);
            mkdir($targetDir);
            file_put_contents($targetDir.'/.env', 'SECRET=x');
            symlink($targetDir, $linkDir);

            $evaluator = new PermissionEvaluator([], $this->grants, ['*.env']);

            // Path through symlinked directory — basename is .env so it matches directly
            $result = $evaluator->evaluate('file_read', ['path' => $linkDir.'/.env']);
            $this->assertSame(PermissionAction::Deny, $result->action);
        } finally {
            @unlink($linkDir);
            @unlink($targetDir.'/.env');
            @rmdir($targetDir);
            @rmdir($tmpDir);
        }
    }

    public function test_blocked_path_still_works_for_nonexistent_paths(): void
    {
        $evaluator = new PermissionEvaluator([], $this->grants, ['*.env']);

        // Path doesn't exist — realpath returns false, but raw path matching still works
        $result = $evaluator->evaluate('file_read', ['path' => '/nonexistent/dir/.env']);
        $this->assertSame(PermissionAction::Deny, $result->action);
    }

    public function test_guardian_rejects_shell_injection_in_safe_command(): void
    {
        $guardian = new GuardianEvaluator(getcwd(), ['git *']);
        $rules = [new PermissionRule('bash', PermissionAction::Ask)];
        $evaluator = new PermissionEvaluator($rules, $this->grants, [], $guardian);
        $evaluator->setPermissionMode(PermissionMode::Guardian);

        // This previously matched 'git *' and auto-approved — now it should Ask
        $result = $evaluator->evaluate('bash', ['command' => 'git status && rm -rf /']);
        $this->assertSame(PermissionAction::Ask, $result->action);
        $this->assertFalse($result->autoApproved);
    }

    // --- H3: Deny patterns before session grants ---

    public function test_session_grant_does_not_override_deny_pattern(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask, ['rm -rf /']),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);
        $evaluator->grantSession('bash', ['command' => 'rm -rf /']);

        // Granted, but deny pattern should still block
        $result = $evaluator->evaluate('bash', ['command' => 'rm -rf /']);
        $this->assertSame(PermissionAction::Deny, $result->action);
        $this->assertStringContainsString('rm -rf /', $result->reason);
    }

    public function test_deny_pattern_blocks_even_in_prometheus_mode_with_grant(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask, ['rm -rf /']),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);
        $evaluator->setPermissionMode(PermissionMode::Prometheus);
        $evaluator->grantSession('bash', ['command' => 'rm -rf /']);

        // Prometheus + session grant, but deny pattern is absolute
        $result = $evaluator->evaluate('bash', ['command' => 'rm -rf /']);
        $this->assertSame(PermissionAction::Deny, $result->action);
    }

    public function test_session_grant_still_overrides_ask(): void
    {
        $rules = [
            new PermissionRule('bash', PermissionAction::Ask, ['rm -rf /']),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);
        $evaluator->setPermissionMode(PermissionMode::Argus);
        $evaluator->grantSession('bash', ['command' => 'git status']);

        // Same command: granted, should pass
        $result = $evaluator->evaluate('bash', ['command' => 'git status']);
        $this->assertSame(PermissionAction::Allow, $result->action);

        // Different command: no grant, should ask
        $different = $evaluator->evaluate('bash', ['command' => 'git log']);
        $this->assertSame(PermissionAction::Ask, $different->action);

        // Blocked command: deny pattern still applies
        $blocked = $evaluator->evaluate('bash', ['command' => 'rm -rf /']);
        $this->assertSame(PermissionAction::Deny, $blocked->action);
    }

    public function test_no_deny_patterns_grant_works_normally(): void
    {
        $rules = [
            new PermissionRule('file_write', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);
        $evaluator->setPermissionMode(PermissionMode::Argus);
        $evaluator->grantSession('file_write', ['path' => '/tmp/test']);

        // No deny patterns on file_write — grant should work
        $result = $evaluator->evaluate('file_write', ['path' => '/tmp/test']);
        $this->assertSame(PermissionAction::Allow, $result->action);
    }

    // --- Default deny ---

    public function test_unknown_tool_default_deny(): void
    {
        $evaluator = new PermissionEvaluator([], $this->grants);

        $result = $evaluator->evaluate('totally_unknown_tool', ['arg' => 'value']);
        $this->assertSame(PermissionAction::Deny, $result->action);
        $this->assertStringContainsString('not explicitly allowed', $result->reason);
    }

    public function test_known_tool_with_no_rules_denied(): void
    {
        // Rules exist for other tools but not for this one
        $rules = [
            new PermissionRule('file_read', PermissionAction::Allow),
            new PermissionRule('bash', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator($rules, $this->grants);

        $result = $evaluator->evaluate('file_write', ['path' => '/tmp/test']);
        $this->assertSame(PermissionAction::Deny, $result->action);
    }

    // --- Project boundary integration ---

    public function test_boundary_allows_prometheus_mode_to_auto_approve(): void
    {
        $projectRoot = realpath(getcwd());
        $rules = [
            new PermissionRule('file_write', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator(
            $rules,
            $this->grants,
            [],
            null,
            new ProjectBoundaryCheck($projectRoot, [], function () use (&$evaluator) {
                return $evaluator->getPermissionMode();
            }),
        );
        $evaluator->setPermissionMode(PermissionMode::Prometheus);

        // Outside project + Prometheus → boundary does not stop mode auto-approval.
        $result = $evaluator->evaluate('file_write', ['path' => '/tmp/outside-project-file', 'content' => 'x']);
        $this->assertSame(PermissionAction::Allow, $result->action);
        $this->assertTrue($result->autoApproved);
    }

    public function test_boundary_asks_in_guardian_mode(): void
    {
        $projectRoot = realpath(getcwd());
        $rules = [
            new PermissionRule('file_write', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator(
            $rules,
            $this->grants,
            [],
            null,
            new ProjectBoundaryCheck($projectRoot, [], function () use (&$evaluator) {
                return $evaluator->getPermissionMode();
            }),
        );
        $evaluator->setPermissionMode(PermissionMode::Guardian);

        // Outside project + Guardian → Ask (boundary check triggers)
        $result = $evaluator->evaluate('file_write', ['path' => '/tmp/outside-project-file', 'content' => 'x']);
        $this->assertSame(PermissionAction::Ask, $result->action);
        $this->assertStringContainsString('outside the project root', $result->reason);
    }

    public function test_session_grant_does_not_bypass_boundary(): void
    {
        $projectRoot = realpath(getcwd());
        $rules = [
            new PermissionRule('file_write', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator(
            $rules,
            $this->grants,
            [],
            null,
            new ProjectBoundaryCheck($projectRoot, [], function () use (&$evaluator) {
                return $evaluator->getPermissionMode();
            }),
        );
        $evaluator->setPermissionMode(PermissionMode::Guardian);
        $evaluator->grantSession('file_write', ['path' => '/tmp/outside-project-file', 'content' => 'x']);

        // Session grant is broad by tool name, so boundary must run before it.
        $result = $evaluator->evaluate('file_write', ['path' => '/tmp/outside-project-file', 'content' => 'x']);
        $this->assertSame(PermissionAction::Ask, $result->action);
        $this->assertStringContainsString('outside the project root', $result->reason);
    }

    public function test_boundary_allows_within_project(): void
    {
        $projectRoot = realpath(getcwd());
        $guardian = new GuardianEvaluator($projectRoot, []);
        $rules = [
            new PermissionRule('file_write', PermissionAction::Ask),
        ];
        $evaluator = new PermissionEvaluator(
            $rules,
            $this->grants,
            [],
            $guardian,
            new ProjectBoundaryCheck($projectRoot, [], function () use (&$evaluator) {
                return $evaluator->getPermissionMode();
            }),
        );
        $evaluator->setPermissionMode(PermissionMode::Guardian);

        // Inside project + Guardian → auto-approved by Guardian heuristic
        $result = $evaluator->evaluate('file_write', ['path' => $projectRoot.'/src/NewFile.php', 'content' => 'x']);
        $this->assertSame(PermissionAction::Allow, $result->action);
        $this->assertTrue($result->autoApproved);
    }

    #[DataProvider('hiddenBlockedCommandProvider')]
    public function test_blocked_commands_are_denied_however_they_are_written(string $command): void
    {
        $parsed = (new PermissionConfigParser)->parse(new Repository(['kosmo' => ['tools' => ['approval_required' => ['bash']]]]));
        $evaluator = new PermissionEvaluator($parsed['rules'], $this->grants);
        $evaluator->setPermissionMode(PermissionMode::Prometheus);

        $this->assertSame(PermissionAction::Deny, $evaluator->evaluate('bash', ['command' => $command])->action, $command);
    }

    public static function hiddenBlockedCommandProvider(): iterable
    {
        foreach ([
            'cd src && rm -rf ../data',
            'true; rm -rf $HOME/x',
            'rm   -rf   x',
            'rm -vfr x',
            'rm -f -r x',
            'rm --recursive --force x',
            '/bin/rm -rf x',
            '"rm" -rf x',
            'r\m -rf x',
            'sudo -u root rm -rf x',
            'FOO=1 rm -rf x',
            'env FOO=1 rm -rf x',
            'bash -c "rm -rf x"',
            "sh -lc 'cd /tmp && rm -rf x'",
            'eval rm -rf x',
            'echo "$(rm -rf x)"',
            'echo `rm -rf x`',
            '(rm -rf x)',
            'if true; then rm -rf x; fi',
            'find . -type d | xargs rm -rf',
            'find . -exec rm -rf {} +',
            "ls\nrm -rf x",
            'git -C . push --force',
            'git -c a.b=c push -f',
            'git push origin main --force',
            'git push origin main -f',
            'git push origin +main',
            'git -C . reset --hard',
            'git reset HEAD~1 --hard',
            'git clean -xfd',
        ] as $command) {
            yield $command => [$command];
        }
    }

    public function test_commands_that_only_mention_a_blocked_command_are_not_denied(): void
    {
        $parsed = (new PermissionConfigParser)->parse(new Repository(['kosmo' => ['tools' => ['approval_required' => ['bash']]]]));
        $evaluator = new PermissionEvaluator($parsed['rules'], $this->grants);

        foreach (['echo "rm -rf x"', "git commit -m 'never git push --force'", 'grep -rn "rm -rf " src', 'rm file.txt', 'git push origin main', 'rm -f a-r.txt'] as $command) {
            $this->assertSame(PermissionAction::Ask, $evaluator->evaluate('bash', ['command' => $command])->action, $command);
        }
    }

    public function test_blocked_path_pattern_with_directory_covers_absolute_and_nested_paths(): void
    {
        $evaluator = new PermissionEvaluator([], $this->grants, ['.git/*', '*.env']);

        foreach (['.git/config', './.git/config', getcwd().'/.git/hooks/pre-commit', 'sub/.git/config', 'src/../.git/config', "we'ird\$name.env"] as $path) {
            $this->assertSame(PermissionAction::Deny, $evaluator->evaluate('file_write', ['path' => $path])->action, $path);
        }
        $this->assertStringContainsString('not explicitly allowed', (string) $evaluator->evaluate('file_write', ['path' => '.gitignore'])->reason);
    }
}
