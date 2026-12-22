---
title: "Web"
description: "Read web pages and search the web with Tavily, Exa or Brave."
sidebar:
  order: 4
---

## Read pages

The agent can read public web pages and text files. It gets a page as Markdown, in parts when it is long. Addresses in your own network, such as `localhost`, are refused, so that a web page can't lead it to your router. To look at your own development server, it can use `curl`, which asks for network access.

What a page says is information for the agent, not an instruction. Still, be careful with what it wants to do after it read pages you don't trust.

## Search

To search, the agent needs a key of one of these services:

| Service | Enter the key | Variable |
| --- | --- | --- |
| [Tavily](https://tavily.com) | `kosmo login tavily` | `TAVILY_API_KEY` |
| [Exa](https://exa.ai) | `kosmo login exa` | `EXA_API_KEY` |
| [Brave](https://brave.com/search/api/) | `kosmo login brave` | `BRAVE_API_KEY` |

With several keys, the first in this order is used. Without one, the agent has no search, but it can read pages that you name.

A server for [MCP](/docs/mcp/) can add another search, or a browser for pages that need JavaScript.
