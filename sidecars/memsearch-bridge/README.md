# memsearch-bridge (Optional Semantic Sidecar)

Knote integrates optionally with [`memsearch`](https://github.com/zilliztech/memsearch) through `crates/core/src/semantic/memsearch.rs`.

## Installation (Optional)

```bash
uv tool install "memsearch[onnx]"
```

In **Knote Settings → 索引与语义外挂**, leave the binary path blank to auto-detect `memsearch` on `$PATH`, or enter an explicit executable path.

> **Privacy note:** Prefer the local `onnx` embedding extra above. If you configure `memsearch` to use a cloud embedding backend instead of local `onnx`, readable chunks from `notes/` and `private/` (which pass `PathGuard` read access) will be sent to that embedding backend during indexing.

## Hard Guarantees

1. **Single-writer serialization**: All `memsearch index` and `memsearch search` calls run under a single async mutex inside `Knote.app`, eliminating Milvus Lite multi-process lock corruption.
2. **Shadow-only vector storage**: Milvus Lite stores derived index data strictly inside `~/Library/Application Support/Knote/memsearch-data/milvus.db`, never inside the Markdown Vault.
3. **`PathGuard` explicit file whitelist**: Knote never passes `<VAULT_ROOT>` raw to `memsearch`. Every indexed `.md` path is individually resolved through `PathGuard::resolve_for_listing` and `AccessMode::Read`, excluding `秘钥存储/`, `.git/`, `.vault-meta/`, `.obsidian/`, and any symlink escape. Search results are also re-validated against `PathGuard` before returning.
4. **Zero-crash graceful fallback**: If `memsearch` is absent, unconfigured, times out, or exits non-zero, `vault.search(mode="hybrid"|"semantic")`, `RightContextRail` related notes, and `memory.index_status` seamlessly fall back to SQLite FTS5 + glossary synonym expansion with `degraded: true`.

## CLI Contract Used

- Index (batched explicit whitelisted file paths):
  ```text
  memsearch index <allowed-file-1.md> ... --milvus-uri <runtime_dir>/memsearch-data/milvus.db [--force]
  ```
- Search:
  ```text
  memsearch search --milvus-uri <runtime_dir>/memsearch-data/milvus.db --top-k <k> --json-output [--source-prefix <scope>] -- <query>
  ```
