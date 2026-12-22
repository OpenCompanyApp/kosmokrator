```
██╗  ██╗ ██████╗ ███████╗███╗   ███╗ ██████╗ ██╗  ██╗██████╗  █████╗ ████████╗ ██████╗ ██████╗
██║ ██╔╝██╔═══██╗██╔════╝████╗ ████║██╔═══██╗██║ ██╔╝██╔══██╗██╔══██╗╚══██╔══╝██╔═══██╗██╔══██╗
█████╔╝ ██║   ██║███████╗██╔████╔██║██║   ██║█████╔╝ ██████╔╝███████║   ██║   ██║   ██║██████╔╝
██╔═██╗ ██║   ██║╚════██║██║╚██╔╝██║██║   ██║██╔═██╗ ██╔══██╗██╔══██║   ██║   ██║   ██║██╔══██╗
██║  ██╗╚██████╔╝███████║██║ ╚═╝ ██║╚██████╔╝██║  ██╗██║  ██║██║  ██║   ██║   ╚██████╔╝██║  ██║
╚═╝  ╚═╝ ╚═════╝ ╚══════╝╚═╝     ╚═╝ ╚═════╝ ╚═╝  ╚═╝╚═╝  ╚═╝╚═╝  ╚═╝   ╚═╝    ╚═════╝ ╚═╝  ╚═╝
```

**A coding agent for your terminal that doesn't work alone.** Say what you want; KosmoKrator reads, writes and tests the code, and when there is a lot to do it sends out other agents that work at the same time.

[Documentation](https://kosmokrator.dev/docs/) · [Changelog](CHANGELOG.md) · [Coming from 0.x](https://kosmokrator.dev/docs/upgrading/)

```
 ◉ Agents  2 of 3 done · 1 at work
   ✓ cart      general  (a) Mistake: `total()` returned raw floating-point sums, so…  1m 41s · $0.12
   ✓ coupon    general  (a) Mistake: with any coupon code not in the table (a typo…      25s · $0.03
   ◜ shipping  general  Bash grep -rn "shipping" . --exclude-dir=.git                 2m 23s · $0.08
```

- **A swarm.** Agents that write work in their own copy of the project, a git worktree. Their changes are merged back and checked. You can watch, message, pause and stop each of them.
- **A sandbox.** Commands can change your project and nothing else, and have no network unless you allow it. KosmoKrator works freely inside the project and asks before anything leaves it.
- **Your model.** Anthropic, OpenAI, Gemini, GLM, OpenRouter and more with an API key, ChatGPT with your login, or a model on your own machine.
- **Sessions and memory.** Continue any session, even after a crash and with its agents. What matters is remembered for the next one.
- **Recipes, roles and skills.** Ways to work, written down as Markdown files. Type `:review` or `:research`, or add your own.
- **Scripts, editors and tools.** One task without interaction with JSON output, the Agent Client Protocol for editors, and MCP servers.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/OpenCompanyApp/kosmokrator/main/install.sh | bash
```

This puts one program of about 20 MB in `/usr/local/bin`, for Linux or macOS on x86_64 or ARM, after checking its checksum. [Other ways to install it](https://kosmokrator.dev/docs/installation/).

## Use

```bash
cd your-project
kosmo                                  # chat
kosmo "why does the login test fail?"  # one task, then stop
kosmo -c                               # continue the last session here
```

The first start asks for a provider: an API key or your ChatGPT login. After that, just write. `Enter` sends, `Esc` interrupts, `/` lists the commands, `:` the recipes and `@` the files. `Ctrl+S` shows the swarm.

| To read more about | |
| --- | --- |
| The first minutes | [Getting started](https://kosmokrator.dev/docs/getting-started/) |
| Keys and dialogs | [The interface](https://kosmokrator.dev/docs/ui-guide/) |
| What it may do | [Permissions and sandbox](https://kosmokrator.dev/docs/permissions/) |
| Agents | [The swarm](https://kosmokrator.dev/docs/agents/) |
| Scripts and CI | [Without interaction](https://kosmokrator.dev/docs/headless/) |
| Settings | [Configuration](https://kosmokrator.dev/docs/configuration/) |

## Build it yourself

With [Rust](https://rustup.rs) and a C compiler:

```bash
cargo run -p kosmo-cli
cargo test --workspace
```

`kosmo-tui`, the toolkit under the interface, knows nothing about agents and can be used on its own: `cargo run -p kosmo-tui --example demo`. [How it is put together](https://kosmokrator.dev/docs/architecture/), and [AGENTS.md](AGENTS.md) for the rules when you change something.

## License

[MIT](LICENSE). `kosmo-tui` started as a port of Symfony TUI, also MIT; its notice is in [`crates/kosmo-tui`](crates/kosmo-tui).
