# PithGrid

A small, UI-independent coding-agent core in Rust. The core owns the model loop and tools; the CLI is only a stdin/stdout adapter over Tokio MPSC channels.

## Layout

```text
crates/core/     pithgrid-core: agent loop, LLM providers, tools, event protocol
crates/cli/      pithgrid-cli: thin interactive client (binary: pithgrid-cli)
crates/tui/      pithgrid: the terminal app (package root, binaries: pithgrid, pith)
```

`pithgrid-core` has no CLI/TUI dependency. Its public boundary is:

- `UserCommand::{Prompt, Compact, Approve, Quit}` into the agent.
- `AgentEvent::{TokenStream, ToolCall, ToolResult, CostUpdate, ApprovalRequired, Compacted, Error, TurnDone}` out of the agent.

The four required event kinds are present; the extra lifecycle events make a minimal client usable without exposing internals.

## Tools

Only three tools are registered, with deliberately compressed schemas:

- `read(path, start, end)` reads a 1-based inclusive line range (default: 200 lines from `start`, max 400 per call). Every output line is prefixed with its true file line number and a header names the range and file length, so partial reads stay anchored; truncated output names the next range. Comment lines are hidden by default to save tokens — pass `include_comment: true` to see them. `read_lines` is still accepted as an alias for resumed sessions.
- `patch_file(path, search, replace)` replaces exactly one unique exact match.
- `exec(cmd)` runs in the workspace with capped output, a per-call `timeout` (1-120 s, default 30) and optional `persistent: true`: a long-lived shell whose working directory and exported variables survive between calls. Incremental output is streamed to the client while a command runs.

Paths are canonicalized and confined to the workspace. `patch_file` and `exec` emit `ApprovalRequired` unless auto-approval is enabled. `read_lines` is read-only and does not ask.

## Token engines

`RepoMap` builds a deterministic, dependency-free symbol index at session start and injects it into the system context (default budget: 1000 approximate tokens). It extracts public declarations and `impl` headers for Rust plus simple public symbols for Python, JS/TS and Go, with 1-based line numbers. Unreadable files, `target`, hidden directories and huge files are skipped. `PITHGRID_REPO_MAP_TOKENS=0` disables it.

`ContextPruner` tracks tool results by call id and turn. Old large outputs and older duplicate reads of the same path are replaced in place with breadcrumbs such as `[Pruned: read_lines src/main.rs:1-300]`. It never removes messages: the system prompt and first user message stay unchanged (prompt-cache friendly), and tool-call/result pairing stays valid. Defaults: outputs become eligible after 2 later turns and only if larger than 256 characters. Duplicate reads are compacted immediately, keeping the newest result.

## Providers

`LlmProvider` is object-safe and stream-based. Native adapters live in `crates/core/src/providers/`:

- `openai.rs` — OpenAI-compatible `/chat/completions` SSE. Supports `prompt_cache_key` via `OPENAI_PROMPT_CACHE_KEY` (or `PITHGRID_PROMPT_CACHE_KEY`).
- `anthropic.rs` — Anthropic Messages API SSE. Automatically adds `cache_control: {"type":"ephemeral"}` to the system block and the last tool definition, and reports `cache_read_input_tokens` / `cache_creation_input_tokens` for cost accounting.
- `gemini.rs` — Google Gemini `streamGenerateContent?alt=sse`, including function calls, function responses and cached-token usage.
`PITHGRID_PROVIDER=openai|anthropic|gemini` selects the adapter; the default is `openai`. Each adapter reads its own base URL, key, model and token-limit variables, so switching providers does not change the agent loop.

## Sessions and compaction

When a provider stream dies mid-reply (transient network or API failure), the partial reply is kept in the transcript — including any reasoning the model had already produced — and the model is asked to continue from the exact next unfinished action, so a plan formed before the drop is not rebuilt from scratch. If nothing was received, the same request is replayed.

Every session is appended line by line to `<data>/sessions/<workspace-hash>/<id>.jsonl` as JSON records, where `<data>` is `$PITHGRID_HOME`, `$XDG_DATA_HOME/pithgrid` or `~/.local/share/pithgrid`. Nothing is written until the first prompt is sent, so `/new` never leaves empty session files. After the first turn the model writes a short session title, stored as a `title` record and shown in `/sessions` and the TUI header. `pithgrid --resume` loads the newest transcript, filters the old system message, and rebuilds the system prompt plus repo map for the current workspace.

`/compact` (or `UserCommand::Compact`) asks the model for a concise technical summary of the whole transcript, replaces the conversation with that summary, and keeps the system message/repo map intact. A `compact` record is appended to the session, so replay applies the same reset. Token usage and cache costs for the summary request are reported through the normal `CostUpdate` event.

## Run

Install the terminal app (it lands in `~/.cargo/bin` as `pithgrid`, with `pith` as an alias):

```sh
cargo install --path .
pithgrid
```

Without a connected provider `pithgrid` starts idle; `/model` connects Claude, ChatGPT, Gemini or a local OpenAI-compatible endpoint from inside the TUI. A connected provider, model, base URL, thinking effort and API key are saved to the global data directory (`$PITHGRID_HOME`, `$XDG_DATA_HOME/pithgrid` or `~/.local/share/pithgrid`) as `provider.json` and restored on the next launch, shared across workspaces. On Linux/macOS that file is created with mode `0600`. A legacy per-workspace `.pithgrid/provider.json` is migrated automatically; old `.pithgrid/sessions` transcripts stay resumable.

Assistant replies render markdown (fenced code, headings, lists, quotes and inline code/emphasis). In ask mode the approval prompt is not a modal: it appears directly above the composer and is driven by the arrow keys, with Approve, Approve for this session, Deny and Deny for a reason (the reason is returned to the model).

The status row colors the active permission mode — Ask blue, Accept Edits green, Auto amber and YOLO light red — and shows `model • effort` beside the context bar. Change effort with `/effort`, `/thinking`, or the `e` key in the `/models` picker (the overview shows the current effort). A collapsed thinking block shows only a smooth animated gradient `Thinking` label; click it (or press `Ctrl+E` on the focused block) to expand the reasoning text. `/models` always opens the provider picker, even while a provider is connected, so another OpenAI-compatible endpoint can be added at any time; when the detected model list is empty, Enter re-runs detection and lists every model the provider returns.

Linux and Tmux are supported. The TUI uses the full terminal in place, starts at the top, and does not open an external terminal or alternate screen; resize events are handled, PageUp/PageDown scroll by one visible transcript page, and Tmux shows a short compatibility hint below the composer. In Tmux copy mode, use the Tmux prefix followed by PageUp/PageDown; outside copy mode the keys go directly to PithGrid.

## Updates

PithGrid checks crates.io in the background after launch and shows an animated status below the composer while an update is downloaded and built. Run `/update` to check manually, or `pithgrid --upgrade` to update from the command line without opening the TUI. Updates are staged through `cargo install` and replace both `pithgrid` and `pith` after the running process exits.

The stdin/stdout client:

```sh
cargo run -p pithgrid-cli -- --resume
```

Against an OpenAI-compatible endpoint:

```sh
PITHGRID_PROVIDER=openai OPENAI_API_KEY=... OPENAI_BASE_URL=https://api.openai.com/v1 \
  OPENAI_MODEL=gpt-4o-mini cargo run -p pithgrid-cli
```

Against Anthropic or Gemini:

```sh
PITHGRID_PROVIDER=anthropic ANTHROPIC_API_KEY=... ANTHROPIC_MODEL=claude-sonnet-4-20250514 \
  cargo run -p pithgrid-cli

PITHGRID_PROVIDER=gemini GEMINI_API_KEY=... GEMINI_MODEL=gemini-2.5-flash \
  cargo run -p pithgrid-cli
```

On PowerShell, set the same names with `$env:NAME='value'`. `OPENAI_API_KEY` is optional for local endpoints; `OPENAI_BASE_URL` defaults to OpenAI. `--yes`/`-y` auto-approves write and exec tools. `--resume` continues the newest session; `--no-session` disables transcript recording.

Other environment variables:

- `OPENAI_MAX_TOKENS`, `ANTHROPIC_MAX_TOKENS`, `GEMINI_MAX_TOKENS` set request output limits.
- `PITHGRID_INCLUDE_USAGE=0` disables OpenAI's `stream_options.include_usage` for compatible servers that reject it.
- `PITHGRID_MAX_STEPS` caps model/tool iterations per user turn (default 100).
- `PITHGRID_LLM_RETRIES` retries transient provider failures (connection drops, malformed streams, rate limits, `invalid.response`-style errors) before giving up (default 3). Partial replies are kept and the model is asked to continue instead of ending the turn.
- `PITHGRID_INPUT_PRICE`, `PITHGRID_OUTPUT_PRICE`, `PITHGRID_CACHE_READ_PRICE` and `PITHGRID_CACHE_WRITE_PRICE` are USD per 1M tokens, used for cost events (default 0; cache prices default to 0.1x/1.25x input when unset).
- `PITHGRID_PRUNE_AFTER_TURNS` (default 6), `PITHGRID_PRUNE_MIN_CHARS` (default 1024). Raising these keeps more tool output in context at the cost of tokens.
- `PITHGRID_REPO_MAP_TOKENS` is the approximate repo-map budget; `0` disables the map (default 1000).

CLI commands: `/help`, `/compact`, `/quit`; approval answers: `y`/`yes` or `n`/`no` (`e`/`evet`, `h`/`hayır` also work).

Tests: `cargo test --workspace`.
