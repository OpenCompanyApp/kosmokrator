---
title: "MCP servers"
description: "Connect Model Context Protocol servers over stdio or HTTP, with OAuth, secrets and permissions."
sidebar:
  order: 2
---

A server for the [Model Context Protocol](https://modelcontextprotocol.io) gives the agent more tools: an issue tracker, a database, a browser.

## Add a server

```bash
kosmo mcp add docs https://mcp.example.com/mcp
kosmo mcp add files -- npx -y @modelcontextprotocol/server-filesystem ~/notes
kosmo mcp tools docs
```

What follows `--` is a command that KosmoKrator starts; an address is a server on the network. `-e NAME=VALUE` sets a variable for a command, and `-H "NAME: VALUE"` a header for an address. `--project` writes the server to the project's `.mcp.json` instead of to `~/.kosmo/mcp.json`.

| | |
| --- | --- |
| `kosmo mcp` | List the servers |
| `kosmo mcp add` | Add a server, or change it |
| `kosmo mcp remove NAME` | Remove it |
| `kosmo mcp tools [NAME]` | Connect, and list the tools |
| `kosmo mcp login NAME`, `logout NAME` | Log in to a server that wants it, in the browser |
| `kosmo mcp secret NAME` | Save a secret |

In the interface, `/mcp` shows the servers and their tools, and logs in.

## Files

```json
{
  "mcpServers": {
    "docs": { "type": "http", "url": "https://mcp.example.com/mcp" },
    "tracker": {
      "command": "tracker-mcp",
      "args": ["--project", "${workspaceFolder}"],
      "env": { "TRACKER_TOKEN": "${KOSMO_SECRET:tracker}" },
      "timeout": 60
    }
  }
}
```

KosmoKrator reads `~/.kosmo/mcp.json`, and of a project `.mcp.json`, `.cursor/mcp.json` and `.vscode/mcp.json`, so servers that were set up for another program work too. `"enabled": false` switches one off. `timeout` is in seconds, for one call.

`${NAME}` is a variable of your environment and `${NAME:-otherwise}` has a fallback. A command only gets a few common variables such as `PATH` from your environment; name the others in `env`.

### Secrets

```bash
kosmo mcp secret tracker
```

This asks for the secret and saves it in `~/.kosmo/auth.json`. In the file it is `${KOSMO_SECRET:tracker}`, so the file can be shared.

### Servers of a project

A server in a project's files starts a program or gets your data, so it is left out until you review it and run `kosmo trust`. If its definition changes, it waits again.

## Permissions

Every tool of a server is asked about the first time, unless you allow it:

```yaml
mcp:
  permissions_default: ask
  servers:
    docs:
      permissions: { read: allow }
    tracker:
      permissions: { read: allow, write: ask }
```

`read` is for tools of which the server says that they change nothing. Only allow that for servers whose word you take.

A server runs outside the [sandbox](/docs/permissions/), with the rights of the program that it is.

## How the agent uses them

The tools of servers are not in the agent's own list, so many servers don't fill the context. The agent finds a tool with `mcp_find` and uses it with `mcp_call`. If it overlooks a server, mention it by name.

Not supported: the older transport with separate server-sent events, and servers that want to ask you something or use your model.
