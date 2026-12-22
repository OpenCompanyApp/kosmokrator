<?php

declare(strict_types=1);

namespace Kosmokrator;

use Dotenv\Dotenv;
use Illuminate\Container\Container;
use Illuminate\Support\Facades\Facade;
use Kosmokrator\Provider\AgentServiceProvider;
use Kosmokrator\Provider\ConfigServiceProvider;
use Kosmokrator\Provider\CoreServiceProvider;
use Kosmokrator\Provider\DatabaseServiceProvider;
use Kosmokrator\Provider\EventServiceProvider;
use Kosmokrator\Provider\IntegrationServiceProvider;
use Kosmokrator\Provider\LlmServiceProvider;
use Kosmokrator\Provider\LoggingServiceProvider;
use Kosmokrator\Provider\McpServiceProvider;
use Kosmokrator\Provider\ServiceProvider;
use Kosmokrator\Provider\SessionServiceProvider;
use Kosmokrator\Provider\ToolServiceProvider;
use Kosmokrator\Provider\WebServiceProvider;
use Kosmokrator\Session\Database as SessionDatabase;
use Kosmokrator\Tool\Coding\ShellSessionManager;
use Revolt\EventLoop;
use Symfony\Component\Console\Application;

/**
 * Application kernel — wires the Laravel DI container and orchestrates the full
 * boot sequence: env, config, database, native LLM stack, tool registry, and console.
 * This is the single entry point invoked by the bin/kosmo script.
 */
class Kernel
{
    private Container $container;

    private Application $console;

    /** @param string $basePath Root directory of the KosmoKrator installation (contains config/, vendor/) */
    public function __construct(
        private readonly string $basePath,
    ) {}

    /**
     * Run the full boot sequence. Must be called once before using getConsole() or getContainer().
     */
    public function boot(): void
    {
        $this->container = new Container;
        $this->container->instance('app', $this->container);
        Container::setInstance($this->container);

        try {
            $this->loadEnv();

            $providers = $this->serviceProviders($this->container);

            // Register phase: all bindings
            foreach ($providers as $provider) {
                $provider->register();
            }

            // Boot phase: post-registration hooks (e.g. SQLite settings injection)
            foreach ($providers as $provider) {
                $provider->boot();
            }

            $this->registerFacades();
            $this->buildConsole();
            $this->registerRevoltErrorHandler();
        } catch (\Throwable $e) {
            $this->cleanupFailedBoot();

            throw $e;
        }
    }

    /**
     * Build the service provider list in boot order.
     *
     * @return ServiceProvider[]
     */
    protected function serviceProviders(Container $container): array
    {
        // Order matters: config first, then logging, database, core infra, LLM, tools, session
        return [
            new ConfigServiceProvider($container, $this->basePath),
            new LoggingServiceProvider($container),
            new DatabaseServiceProvider($container),
            new CoreServiceProvider($container, $this->basePath),
            new LlmServiceProvider($container),
            new IntegrationServiceProvider($container, $this->basePath),
            new WebServiceProvider($container),
            new ToolServiceProvider($container),
            new SessionServiceProvider($container),
            new McpServiceProvider($container),
            new EventServiceProvider($container),
            new AgentServiceProvider($container),
        ];
    }

    /** @return Application The Symfony console application ready to run */
    public function getConsole(): Application
    {
        return $this->console;
    }

    /** @return Container The initialized Laravel IoC container */
    public function getContainer(): Container
    {
        return $this->container;
    }

    /**
     * Tear down resources resolved during normal execution.
     */
    public function shutdown(): void
    {
        if (! isset($this->container)) {
            return;
        }

        $this->cleanupResolved(SessionDatabase::class, 'close');
        $this->cleanupResolved(ShellSessionManager::class, 'killAll');
    }

    /** Load .env file from the base path if it exists. */
    private function loadEnv(): void
    {
        if (file_exists($this->basePath.'/.env')) {
            Dotenv::createImmutable($this->basePath)->safeLoad();
        }
    }

    /** Wire Laravel facades to the container so Http, Config etc. resolve correctly. */
    private function registerFacades(): void
    {
        /** @var Container $app */
        $app = $this->container;
        Facade::setFacadeApplication($app);
    }

    /** Instantiate the Symfony console application with the configured name and version. */
    private function buildConsole(): void
    {
        $appName = $this->container->make('config')->get('app.name', 'KosmoKrator');
        $version = $this->resolveVersion();

        $this->console = new Application($appName, $version);
    }

    /**
     * Resolve the app version: the one stamped into release builds, or the git
     * tag of a source checkout. Never the version of the project KosmoKrator is
     * started in.
     */
    private function resolveVersion(): string
    {
        $versionConfig = (string) $this->container->make('config')->get('app.version', 'dev');
        if ($versionConfig !== 'git') {
            return $versionConfig;
        }

        // Box replaces this placeholder when it builds the PHAR.
        $stamped = '@release_version@';
        if (! str_starts_with($stamped, '@')) {
            return $stamped;
        }

        if (! file_exists($this->basePath.'/.git')) {
            return 'dev';
        }

        $version = trim((string) shell_exec('git -C '.escapeshellarg($this->basePath).' describe --tags --always 2>/dev/null'));

        return $version !== '' ? $version : 'dev';
    }

    /**
     * Register a Revolt error handler to gracefully handle exceptions thrown
     * inside event loop callbacks (e.g. stream read assertions during shutdown).
     *
     * Without this, Amp\ByteStream\ReadableResourceStream assertions about
     * fclose'd resources become UncaughtThrowable fatalities that crash the
     * process with a stack trace — even though the process was already exiting.
     */
    private function registerRevoltErrorHandler(): void
    {
        EventLoop::setErrorHandler(function (\Throwable $e): void {
            // Silently ignore shutdown-time stream errors from Amp processes
            if ($e instanceof \AssertionError && str_contains($e->getMessage(), 'fclose')) {
                return;
            }

            throw $e;
        });
    }

    /**
     * Tear down resources and global container/facade state after a failed boot.
     *
     * This keeps a provider failure from leaving a half-registered container in
     * the process, which matters for tests, SDK callers, workers, and retries.
     */
    private function cleanupFailedBoot(): void
    {
        if (! isset($this->container)) {
            return;
        }

        $this->shutdown();

        $this->container->flush();
        Container::setInstance(null);
        Facade::clearResolvedInstances();
        Facade::setFacadeApplication(null);

        unset($this->container, $this->console);
    }

    /**
     * Run a best-effort cleanup method only when the service already resolved.
     */
    private function cleanupResolved(string $abstract, string $method): void
    {
        try {
            if (! $this->container->bound($abstract) || ! $this->container->resolved($abstract)) {
                return;
            }

            $instance = $this->container->make($abstract);
            if (is_object($instance) && method_exists($instance, $method)) {
                $instance->{$method}();
            }
        } catch (\Throwable) {
            // Preserve the original boot failure.
        }
    }
}
