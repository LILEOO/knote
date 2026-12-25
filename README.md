# Knote

**Local-First, Agent-Native macOS Personal Knowledge & Memory Workbench.**

Knote replaces Obsidian inside a single Apple / iPhone-styled desktop window while reading and writing your plain Markdown Vault directly—no proprietary database lock-in. It unifies Markdown notes, dual-track meeting audio capture, read-only external Git repositories, a built-in AI Agent, external MCP integration, and human-approved multi-file consolidation proposals.

> Architectural source of truth: [docs/TRUTH.md](docs/TRUTH.md)

## Highlights

- **Plain Markdown First + Shadow Indexing**: Reads and writes standard `.md` files, YAML frontmatter, `[[wikilinks]]`, images, PDFs, and `.m4a` audio directly. All SQLite FTS5 / link graph / optional vector indices live under `~/Library/Application Support/Knote/` and can be deleted and rebuilt at any time.
- **Obsidian-Class Editor (CodeMirror 6)**: Live Preview for headings, tables, task lists, blockquotes, `[[wikilink]]` autocomplete and `Cmd+Click`, inline KaTeX, Mermaid diagrams, pasted image attachments, PDF.js split viewer, multi-tab & split pane, and `0ms` `Cmd+K` CJK full-text search.
- **Two-Axis Security & 3-Tier ACL**:
  - **PathGuard**: Blocks hard-deny zones (`秘钥存储/`, `.git/`, `.vault-meta/`, `.obsidian/`) and symlink/case-folding escapes; enforces read-only human-write protection on `notes/`, `private/`, and any extra paths in `KNOTE_PROTECTED_PATHS`.
  - **EgressPolicy**: Separates local read access from outbound cloud LLM context (`never` / `explicit_only` / `metadata_only` / `allowed`). External Git repos default to `metadata_only` (branch, commits, tree only); source diffs require explicit per-project opt-in.
  - **Atomic Proposals**: Cross-file moves (`move_and_relink`), `wiki/` updates, glossary merges, and Agent repo bindings go through a Red/Green Diff Approval Workbench before touching disk.
- **Project Spaces & Read-Only Code Context**: Groups Vault docs, audio recordings, optional external Git repository summary, backlinks, and linked `wiki/` pages per project, plus a project-scoped synonym/ASR glossary (`.agent-kb/glossary.yaml`).
- **Dual-Track Audio Capture & Doubao/Yuanbao Cleaner**:
  - Embedded Swift 6 Core Audio Process Tap helper captures microphone (`L = 我`) + system audio (`R = 对方`) into stereo audio, slices locally via VAD, and transcribes via BYOK ASR APIs (Gemini, OpenAI/Groq Whisper, Volcengine Flash) with resumable checkpoints and confirm-gated `.gitignore` protection for `*.m4a` / `*.wav`.
  - One-click cleaner for pasted Doubao/Yuanbao transcripts with deduplication, glossary correction, and interactive `[mm:ss]` audio-transcript seek/highlight sync.
- **Agent-Native Parity (Built-in + MCP + Sleep Consolidation)**:
  - Built-in BYOK Agent panel (OpenAI-compatible / Ollama / Gemini) and standard MCP JSON-RPC 2.0 server (`knote mcp --stdio`) share the exact same Rust `ToolRegistry`.
  - Optional incremental Sleep Consolidation scheduler (`enabled: false` by default) proposes glossary and `wiki/` updates for human approval and automatically catches up missed runs on wake/launch.
  - Optional [`memsearch`](https://github.com/zilliztech/memsearch) sidecar integration with strict `PathGuard` whitelisting and graceful FTS5 fallback.

## Workspace Layout

```text
knote/
├── crates/
│   ├── core/          # Rust Core: PathGuard, VaultService, FTS5/Graph, ACL, Proposals, Projects, Capture/ASR, Agent, MCP, Sleep
│   └── cli/           # `knote` CLI & MCP stdio UDS proxy (`knote vault`, `knote proposal`, `knote mcp --stdio`, `knote serve`)
├── apps/
│   └── desktop/       # Tauri v2 single-host menu-bar app + React 19 + CodeMirror 6 + Playwright E2E
├── sidecars/
│   ├── audio-capture/ # Swift 6 Core Audio Process Tap + AVAudioEngine stereo mixer helper
│   └── memsearch-bridge/ # Optional semantic search sidecar documentation & contract
└── docs/
    └── TRUTH.md       # Living Truth architecture & ownership boundaries
```

## Configuration (Environment Variables)

| Variable | Default | Purpose |
|---|---|---|
| `KNOTE_VAULT_ROOT` | `~/Documents/KnoteVault` | Path to your Markdown Vault directory |
| `KNOTE_RUNTIME_DIR` | `~/Library/Application Support/Knote` | Shadow SQLite index, proposals, UDS socket, and import cache |
| `KNOTE_PROTECTED_PATHS` | *(none; adds to `notes`, `private`)* | Colon-separated (`:`) Vault-relative paths protected as read-only for Agents |
| `KNOTE_EXTRA_DENY_PATHS` | *(none)* | Colon-separated (`:`) additional hard-deny paths blocked from all read/write/index |
| `KNOTE_HTTP_PORT` | `0` (ephemeral localhost port) | Optional fixed localhost HTTP port for dev/testing |
| `KNOTE_AUDIO_CAPTURE_BIN` | Bundled helper | Override path to `knote-audio-capture` Swift helper binary |

## Development & Verification

Prerequisites: macOS 14.2+ (for Core Audio Process Tap), Rust toolchain, Node.js + `pnpm`, Swift 6+ CLI tools.

```bash
# 1. Rust core & CLI tests
cargo test --workspace

# 2. Tauri desktop Rust host check
cargo check --manifest-path apps/desktop/src-tauri/Cargo.toml

# 3. Swift dual-track audio helper (release build)
cd sidecars/audio-capture && swift build -c release

# 4. Frontend dependencies, build & Playwright E2E suite
pnpm install --frozen-lockfile
cargo build -p knote-cli
pnpm --filter @knote/desktop build
pnpm --filter @knote/desktop test:e2e
```

## License

MIT
