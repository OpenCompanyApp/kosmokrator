<?php

declare(strict_types=1);

namespace Kosmokrator\Command;

use Kosmokrator\Agent\InstructionLoader;
use Kosmokrator\Command\Concerns\InteractsWithMachineIO;
use Kosmokrator\Settings\ProjectTrust;
use Kosmokrator\Settings\SettingsPaths;
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Input\InputOption;
use Symfony\Component\Console\Output\OutputInterface;

/**
 * Lets the user accept the config files that came with a project.
 */
#[AsCommand(name: 'trust', description: 'Trust the KosmoKrator config of the current project after reviewing it')]
final class TrustCommand extends Command
{
    use InteractsWithMachineIO;

    protected function configure(): void
    {
        $this
            ->addOption('status', null, InputOption::VALUE_NONE, 'Show which settings are ignored, without trusting anything')
            ->addOption('revoke', null, InputOption::VALUE_NONE, 'Forget the trust given to this project, MCP servers included')
            ->addOption('json', null, InputOption::VALUE_NONE, 'Emit machine-readable JSON');
    }

    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $trust = new ProjectTrust;
        $cwd = getcwd() ?: '.';
        $directories = $this->projectDirectories($cwd);
        $json = (bool) $input->getOption('json');

        if ($input->getOption('revoke')) {
            $revoked = array_values(array_filter($directories, $trust->revoke(...)));
            if ($json) {
                $this->writeJson($output, ['success' => true, 'revoked' => $revoked]);
            } else {
                $output->writeln($revoked === []
                    ? 'This project was not trusted.'
                    : '<info>No longer trusted:</info> '.implode(', ', $revoked));
            }

            return Command::SUCCESS;
        }

        $ignored = $trust->ignoredSettings($cwd);

        if ($input->getOption('status')) {
            if ($json) {
                $this->writeJson($output, ['success' => true, 'trusted' => $ignored === [], 'ignored_settings' => (object) $ignored]);
            } elseif ($ignored === []) {
                $output->writeln('No project settings are being ignored.');
            } else {
                $this->describe($output, 'Ignored until you run `kosmo trust`:', $ignored);
            }

            return Command::SUCCESS;
        }

        $files = [];
        foreach ($directories as $directory) {
            array_push($files, ...$trust->trustProject($directory));
        }
        $accepted = array_intersect_key($ignored, array_flip($files));
        $remaining = array_diff_key($ignored, $accepted);

        if ($json) {
            $this->writeJson($output, [
                'success' => true,
                'trusted_files' => $files,
                'accepted_settings' => (object) $accepted,
                'still_ignored' => (object) $remaining,
            ]);

            return Command::SUCCESS;
        }

        if ($files === []) {
            $output->writeln('This project has no KosmoKrator config file. Nothing to trust.');
        } else {
            $output->writeln('<info>Trusted:</info> '.implode(', ', $files));
            if ($accepted !== []) {
                $this->describe($output, 'These settings now apply:', $accepted);
            }
            $output->writeln('If one of these files changes, KosmoKrator asks you to review it again.');
        }
        if ($remaining !== []) {
            $this->describe($output, 'Still ignored, because these files are outside this project (run `kosmo trust` in their folder):', $remaining);
        }

        return Command::SUCCESS;
    }

    /**
     * The current directory and its parents, up to the repository root.
     *
     * @return list<string>
     */
    private function projectDirectories(string $cwd): array
    {
        $root = realpath(InstructionLoader::gitRoot() ?? $cwd) ?: $cwd;
        $directories = [];
        foreach (ProjectTrust::directoriesUpwards($cwd) as $directory) {
            if ($directory === (realpath(SettingsPaths::homeDirectory()) ?: null) && $directory !== $root) {
                break;
            }
            $directories[] = $directory;
            if ($directory === $root) {
                break;
            }
        }

        return $directories;
    }

    /** @param  array<string, list<string>>  $settings */
    private function describe(OutputInterface $output, string $title, array $settings): void
    {
        $output->writeln($title);
        foreach ($settings as $file => $names) {
            $output->writeln("  {$file}");
            foreach ($names as $name) {
                $output->writeln("    {$name}");
            }
        }
    }
}
