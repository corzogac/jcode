# Agentic Modes (`[modes.<name>]`)

`jcode` ships with built-in starter modes (`coding`, `research`, and `daily`) and lets you customize or add modes under `[modes.<name>]` in `config.toml`.

Each mode bundles its own base prompt (dropping coding-only rules for non-coding domains), swarm parallelization topology, tool policy, MCP exposure mode, reasoning effort, and approval-gated tools.

## Quick start

```bash
jcode --mode coding
jcode --mode research
jcode --mode daily
```

Switch or inspect modes mid-conversation inside the TUI without restarting:

```text
/mode
/mode research
/mode daily
/mode coding
```

## Efficiency logging

Every completed non-debug assistant turn appends a compact one-line JSON record to `~/.jcode/efficiency.jsonl` containing timestamp, session ID, active `mode`, provider, model, token/cache counts, latency, and tool fan-out (`tool_calls`, `parallel_tools`) so you can compare efficiency across modes over time.

## Built-in presets

| Mode | Purpose | Access & guardrails | Parallelization topology | Default effort |
|---|---|---|---|---|
| `coding` | Software engineering & implementation | Full tools, skills & memory; default coding harness | Isolated implementation workers (default `swarm_prompt.md`) | User default |
| `research` | Literature synthesis, empirical analysis, peer review, publishing, proposals & tenders | Full tools, skills & memory (`mcp_tools = "on-demand"`); approval guardrails on `send_email`, `git_push` | Fan-out/fan-in: parallel scouts, delegated coding workers for analysis scripts, independent verifiers | `high` |
| `daily` | Project planning, fast email/calendar/session search, status reports & persuasive communication | Full tools, skills & memory (`mcp_tools = "on-demand"`); draft-then-approve guardrails on `send_email`, `calendar_write`, `bash` (optional hard `tool_allowlist`/`read_only` in `config.toml`) | Fast, low-latency read-only batched lookups; external state stays read-only until approved | `medium` |

## Configuration (`config.toml`)

```toml
# Optional default mode when --mode is not passed
default_mode = "coding"

# Override fields on a built-in preset (unset fields are inherited)
[modes.research]
model = "gpt-6.2-astra"
max_tokens = 250000
require_approval_tools = ["send_email", "git_push"]

# Define a custom mode
[modes.editorial]
description = "Manuscript review and proposal editing"
read_only = true
mcp_tools = "on-demand"
reasoning_effort = "high"
system_prompt_append = "Check every factual claim against primary sources."
```

## Expert profiles

A mode becomes an *expert profile* when it sets any of `memory_projects`,
`skill_tags`, or `knowledge`. An expert is not a long-lived agent: every session
started with the mode is fresh, so the same expert can run in several sessions
at once. What persists is the memory and knowledge it points to.

```toml
[modes.coast]
description = "Coastal sediment modelling"
memory_projects = ["coast-model", "tides"]   # memory project ids
skill_tags = ["delft3d", "bathymetry"]       # skills to search first
knowledge = ["~/Projects/coast/docs/knowledge", "~/Projects/coast"]
freshness_hours = 72                         # default 168
```

When the mode is applied (at startup or with `/mode`), Jcode appends a short
`# Expert scope` section to the system prompt. It names the memory projects and
skill tags and lists each knowledge source with a freshness label:

- **fresh**: updated within `freshness_hours`.
- **STALE**: older than that, or (for a `graphify-out` code graph, or a repo
  containing one) built before the repo's last commit. The model is told to
  prefer the source files.
- **BROKEN**: a `graphify-out` folder without `graph.json`. The model is told
  not to use it.
- **source repo**: a git repository without a code graph. It is the ground
  truth and is read directly, so it is never marked stale; its last git activity
  is shown for context.
- **missing**: the path does not exist.

The check is shallow and cheap (file modification times and `.git/logs/HEAD`,
no git process). The section does not prefetch memory or prescribe a workflow:
the model pulls a memory packet or loads a skill when the task needs it, and is
told that files and data win over memory when they disagree.

## Precedence

1. Explicit CLI flags (`--model`, `--tools`, `--tool-profile`, `--mcp-tools`) and explicit project/global `.jcode/system-prompt.md` or `.jcode/swarm-prompt.md` files always take precedence.
2. Active mode (`--mode <name>` or `default_mode`).
3. Global defaults in `config.toml`.

## Harness API

`CreateSession` accepts an optional `mode` field (`Option<String>`) so desktop, mobile, and external harness clients can request a named mode when creating sessions.
