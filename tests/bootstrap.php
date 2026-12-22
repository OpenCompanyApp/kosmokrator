<?php

declare(strict_types=1);

require dirname(__DIR__).'/vendor/autoload.php';

// Tests must not read or change the real ~/.kosmo of whoever runs them.
$testHome = sys_get_temp_dir().'/kosmo-test-home-'.getmypid();
mkdir($testHome, 0700, true);
putenv("HOME={$testHome}");
$_ENV['HOME'] = $_SERVER['HOME'] = $testHome;

$testProcess = getmypid();
register_shutdown_function(static function () use ($testHome, $testProcess): void {
    if (getmypid() !== $testProcess || ! is_dir($testHome)) {
        return;
    }

    $items = new RecursiveIteratorIterator(
        new RecursiveDirectoryIterator($testHome, FilesystemIterator::SKIP_DOTS),
        RecursiveIteratorIterator::CHILD_FIRST,
    );
    foreach ($items as $item) {
        $item->isDir() && ! $item->isLink() ? @rmdir($item->getPathname()) : @unlink($item->getPathname());
    }
    @rmdir($testHome);
});
