---
title: "Models and providers"
description: "Connect KosmoKrator to Anthropic, OpenAI, a ChatGPT subscription, Gemini, Z.AI, OpenRouter, Ollama or your own endpoint."
sidebar:
  order: 1
---

## Enter a key

```bash
kosmo login anthropic
```

Or use `/setup` in the interface. The key goes to `~/.kosmo/auth.json`, which only you can read. A key in the environment works too; one that you entered goes before it. `kosmo login` alone lists all providers and what there is a key for, and `kosmo logout anthropic` forgets one.

| Provider | Name | Variable |
| --- | --- | --- |
| Anthropic | `anthropic` | `ANTHROPIC_API_KEY` |
| OpenAI | `openai` | `OPENAI_API_KEY` |
| ChatGPT subscription | `codex` | none, see below |
| Google Gemini | `gemini` | `GEMINI_API_KEY` |
| Z.AI, coding plan and API | `z`, `z-api` | `ZAI_API_KEY` |
| Kimi, API and coding plan | `kimi`, `kimi-coding` | `KIMI_API_KEY` |
| MiniMax, and MiniMax China | `minimax`, `minimax-cn` | `MINIMAX_API_KEY`, `MINIMAX_CN_API_KEY` |
| DeepSeek | `deepseek` | `DEEPSEEK_API_KEY` |
| Mistral | `mistral` | `MISTRAL_API_KEY` |
| xAI | `xai` | `XAI_API_KEY` |
| Groq | `groq` | `GROQ_API_KEY` |
| OpenRouter | `openrouter` | `OPENROUTER_API_KEY` |
| Perplexity | `perplexity` | `PERPLEXITY_API_KEY` |
| MiMo, token plan and API | `mimo`, `mimo-api` | `MIMO_API_KEY`, `MIMO_PAYG_API_KEY` |
| StepFun, API and plan | `stepfun`, `stepfun-plan` | `STEPFUN_API_KEY` |
| Ollama | `ollama` | none |

## Sign in with ChatGPT

```bash
kosmo login codex
```

This opens the browser and uses your ChatGPT subscription. On a machine without a browser, `kosmo login codex --device` shows a code that you enter on another device.

## Choose a model

`/model` lists all known models, with their context and price. On the command line:

```bash
kosmo -m claude-sonnet-5-5
kosmo -m openrouter/z-ai/glm-5.2
```

A name before the first `/` that is a provider chooses that provider. Models that KosmoKrator doesn't know work too: it assumes a context of 128,000 tokens and doesn't know their price. The model of new sessions is `agent.default_provider` and `agent.default_model`.

Agents of the swarm can use another model, for example a cheaper one; see the [settings](/docs/configuration/#swarm).

## How hard it thinks

`/effort` or `--effort` takes `off`, `low`, `medium`, `high`, `xhigh` or `max`. KosmoKrator translates it to what the model understands and uses the nearest level the model has. Some models always think.

## When Claude declines

Some Claude models can decline a request for safety reasons. KosmoKrator asks Anthropic to let another Claude model answer in that case, so that work doesn't stop. This applies only to Anthropic's own API.

## Ollama

Start Ollama, pull a model that can use tools, and name it:

```bash
kosmo -m ollama/qwen3-coder
```

To make it the default, and to say how much context it has:

```yaml
agent:
  default_provider: ollama
  default_model: qwen3-coder
providers:
  ollama:
    models:
      - id: qwen3-coder
        context: 64000
```

Give Ollama itself the same context length, because its own default is small.

## Your own endpoint

Any server that speaks a known protocol can be a provider:

```yaml
providers:
  company:
    label: Company gateway
    api: openai
    url: https://llm.example.com/v1
    key_env: COMPANY_LLM_KEY
    models:
      - id: big-model
        name: Big Model
        context: 200000
        max_output: 32000
        price: { input: 2, output: 10, cache_read: 0.2 }
        reasoning: true
```

| Field | |
| --- | --- |
| `api` | `openai` for Chat Completions, `responses` for OpenAI's Responses API, `anthropic`, or `gemini`. The default is `openai` |
| `url` | Up to and including the version, such as `/v1` |
| `key_env` or `api_key` | The variable with the key, or the key itself. Without both, no key is sent |
| `reasoning` | How to ask for thinking: `effort`, `adaptive`, `budget`, `glm` or `none` |
| `temperature`, `stream_usage`, `cache_control`, `echo_reasoning`, `max_tokens_field` | For servers that differ from the usual |

The first model is the default one. The same fields change a known provider: `providers.anthropic.url` sends its requests somewhere else. Prices are in US dollars per million tokens.
