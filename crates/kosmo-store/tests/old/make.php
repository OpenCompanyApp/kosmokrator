<?php

// Writes a database with the PHP version, for the tests of the import.
// Usage: php make.php <checkout of the PHP version with its vendor folder> > old.sql

declare(strict_types=1);

use Kosmokrator\Integration\CredentialCipher;
use Kosmokrator\LLM\Codex\SettingsCodexTokenStore;
use Kosmokrator\LLM\Codex\CodexToken;
use Kosmokrator\LLM\ValueObjects\ToolCall;
use Kosmokrator\LLM\ValueObjects\ToolResult;
use Kosmokrator\Mcp\McpSecretStore;
use Kosmokrator\Session\Database;
use Kosmokrator\Session\MemoryRepository;
use Kosmokrator\Session\MessageRepository;
use Kosmokrator\Session\SessionRepository;
use Kosmokrator\Session\SettingsRepository;

require realpath($argv[1] ?? '').'/vendor/autoload.php';
putenv('KOSMO_CREDENTIAL_KEY=only for tests');

$file = tempnam(sys_get_temp_dir(), 'kosmo');
$db = new Database($file);
$sessions = new SessionRepository($db);
$messages = new MessageRepository($db);
$memories = new MemoryRepository($db);
$settings = new SettingsRepository($db);

$id = $sessions->create('/project', 'GLM-5.1');
$messages->append($id, 'user', "Fix the parser\nplease");
$messages->append($id, 'assistant', 'Let me look.', [
    new ToolCall('call_1', 'file_read', ['path' => 'src/parser.php']),
    new ToolCall('call_2', 'task_list', []),
], tokensIn: 100, tokensOut: 20);
$messages->append($id, 'tool_result', null, null, [
    new ToolResult('call_1', 'file_read', ['path' => 'src/parser.php'], "<?php // Größe\n"),
    new ToolResult('call_2', 'task_list', [], ['open' => 2]),
]);
$messages->append($id, 'assistant', 'The parser is fixed.');
$messages->append($id, 'user', 'And the tests?');
$messages->append($id, 'assistant', '', [new ToolCall('call_3', 'bash', ['command' => 'make test'])]);
$sessions->updateTitle($id, 'Parser');

// One that was summarized: the summary comes after what was kept.
$id = $sessions->create('/project', 'anthropic/claude-sonnet-4');
foreach (['one', 'two'] as $text) {
    $messages->append($id, 'user', $text);
    $messages->append($id, 'assistant', "Did {$text}.");
}
$ids = array_column($messages->loadRaw($id), 'id');
$messages->compactWithSummary($id, array_slice($ids, 0, 2), 'The user asked for one.');
$messages->append($id, 'user', 'three');

$sessions->create('/project', 'never-used');

$memories->add('project', 'Build', 'Old way', '/project');
$memories->add('project', 'Build', 'Use make', '/project', $id);
$memories->add('decision', 'No ORM', 'Plain SQL', '/project', null, 'priority');
$memories->add('user', 'Tea', 'Likes tea', '/project', null, 'durable', true);
$memories->add('project', 'Everywhere', 'Applies to all projects');
$memories->add('project', 'Later', 'Still true', '/project', null, 'working', false, '2099-01-01T00:00:00+00:00');
$memories->add('project', 'Gone', 'Not true any more', '/project', null, 'working', false, '2020-01-01T00:00:00+00:00');
$memories->add('compaction', 'Summary', 'The user asked for one.', '/project', $id, 'working');
$db->connection()->exec("UPDATE memories SET created_at = '2026-01-02T03:04:05+01:00'");
$db->connection()->exec("UPDATE memories SET updated_at = '2026-01-02T03:04:05+01:00' WHERE content = 'Old way'");

$settings->set('global', 'agent.default_provider', 'openai');
$settings->set('global', 'agent.default_model', 'gpt-5');
$settings->set('global', 'provider.z.api_key', 'key-of-z');
$settings->set('global', 'provider.openai.api_key', '');
$settings->set(SettingsRepository::projectScope('/project'), 'provider.x.api_key', 'of a project');
(new McpSecretStore($settings, new CredentialCipher))->set('github', 'env.TOKEN', 'mcp-secret');
(new SettingsCodexTokenStore($settings))->save(CodexToken::fromArray([
    'access_token' => 'access',
    'refresh_token' => 'refresh',
    'expires_at' => new DateTimeImmutable('2026-03-04T05:06:07+00:00'),
    'account_id' => 'account',
    'email' => 'someone@example.com',
]));

$pdo = $db->connection();
foreach (['schema_version', 'settings', 'sessions', 'messages', 'memories'] as $table) {
    echo $pdo->query("SELECT sql FROM sqlite_master WHERE name = '{$table}'")->fetchColumn(), ";\n";
    foreach ($pdo->query("SELECT * FROM {$table}") as $row) {
        $values = array_map(fn (mixed $value) => $value === null ? 'NULL' : (is_int($value) ? $value : $pdo->quote($value)), $row);
        echo "INSERT INTO {$table} VALUES (", implode(', ', $values), ");\n";
    }
}
$db->close();
array_map(unlink(...), glob("{$file}*"));
