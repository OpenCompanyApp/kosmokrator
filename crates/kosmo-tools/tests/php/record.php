<?php

// Records what the PHP version does, for ../php.rs to compare with.
// Usage: php record.php <checkout of the PHP version with its vendor folder> > recorded.json

declare(strict_types=1);

use Illuminate\Config\Repository;
use Kosmokrator\Tool\Coding\ApplyPatchTool;
use Kosmokrator\Tool\Coding\FileEditTool;
use Kosmokrator\Tool\Coding\FileWriteTool;
use Kosmokrator\Tool\Coding\GlobTool;
use Kosmokrator\Tool\Coding\GrepTool;
use Kosmokrator\Tool\Coding\Patch\PatchApplier;
use Kosmokrator\Tool\Coding\Patch\PatchParser;
use Kosmokrator\Tool\Permission\PermissionAction;
use Kosmokrator\Tool\Permission\PermissionConfigParser;
use Kosmokrator\Tool\Permission\PermissionEvaluator;
use Kosmokrator\Tool\Permission\PermissionMode;
use Kosmokrator\Tool\Permission\SessionGrants;
use Symfony\Component\Yaml\Yaml;

$checkout = realpath($argv[1] ?? '') ?: exit("Give the checkout of the PHP version.\n");
require $checkout.'/vendor/autoload.php';
$cases = json_decode(file_get_contents(__DIR__.'/cases.json'), true, flags: JSON_THROW_ON_ERROR);

$tools = [
    'apply_patch' => new ApplyPatchTool(new PatchParser, new PatchApplier),
    'file_edit' => new FileEditTool,
    'file_write' => new FileWriteTool,
    'glob' => new GlobTool,
    'grep' => new GrepTool,
];

function files(string $folder): array
{
    $found = [];
    $all = new RecursiveIteratorIterator(new RecursiveDirectoryIterator($folder, FilesystemIterator::SKIP_DOTS));
    foreach ($all as $file) {
        $found[substr((string) $file, strlen($folder) + 1)] = file_get_contents((string) $file);
    }
    ksort($found);

    return $found;
}

$recorded = ['tools' => [], 'commands' => []];
foreach ($cases['tools'] as $case) {
    $folder = sys_get_temp_dir().'/kosmo-record-'.getmypid();
    mkdir($folder);
    chdir($folder);
    foreach ($case['files'] as $name => $content) {
        @mkdir(dirname($name), recursive: true);
        file_put_contents($name, $content);
    }
    try {
        $result = $tools[$case['tool']]->execute($case['arguments']);
        [$ok, $output] = [$result->success, $result->output];
    } catch (Throwable $error) {
        [$ok, $output] = [false, $error->getMessage()];
    }
    $record = ['name' => $case['name'], 'ok' => $ok];
    if (in_array($case['tool'], ['glob', 'grep'], true)) {
        $lines = $ok && ! str_starts_with($output, 'No ') ? explode("\n", trim($output)) : [];
        $record['found'] = array_map(fn ($line) => preg_replace('#^\./#', '', $line), $lines);
        sort($record['found']);
    } else {
        $record['files'] = (object) files($folder);
    }
    $recorded['tools'][] = $record;
    chdir('/');
    exec('rm -r '.escapeshellarg($folder));
}

$config = new Repository(['kosmo' => Yaml::parseFile($checkout.'/config/kosmo.yaml')]);
$parsed = (new PermissionConfigParser)->parse($config);
$evaluator = new PermissionEvaluator($parsed['rules'], new SessionGrants, $parsed['blocked_paths']);
$evaluator->setPermissionMode(PermissionMode::Prometheus);
foreach ($cases['commands'] as $command) {
    $result = $evaluator->evaluate('bash', ['command' => $command]);
    $recorded['commands'][] = ['command' => $command, 'denied' => $result->action === PermissionAction::Deny];
}

echo json_encode($recorded, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE), "\n";
