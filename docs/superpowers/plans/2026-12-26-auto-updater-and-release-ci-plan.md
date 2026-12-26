# Knote Auto-Updater & GitHub Actions Release Pipeline Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add Tauri v2 native in-app auto-updating (`tauri-plugin-updater` + `tauri-plugin-process`) backed by Ed25519-signed GitHub Releases (`latest.json`) and an automated `.github/workflows/release.yml` macOS CI pipeline.

**Architecture:** The Rust Tauri host registers `tauri-plugin-updater` and `tauri-plugin-process`, exposes a recording-guarded `app_prepare_relaunch` command that cleanly shuts down the local UDS/HTTP runtime before restart, and adds a tray "检查更新…" trigger. The React frontend wraps updater calls in a unit-tested `apps/desktop/src/lib/updater.ts` adapter (supporting non-Tauri graceful fallback and a Playwright test hook), surfaces a non-intrusive startup banner and a Settings "软件更新" card, and flushes dirty notes before relaunch. `.github/workflows/release.yml` builds the Swift 6 audio helper, runs tests, and uses `tauri-apps/tauri-action@v0` to publish signed DMG + `.app.tar.gz` + `latest.json` on `v*` tags.

**Tech Stack:** Rust / Tauri v2 (`tauri-plugin-updater`, `tauri-plugin-process`), React 19, TypeScript 5.8, Node built-in test runner, Playwright E2E, GitHub Actions (`macos-15`, `tauri-apps/tauri-action@v0`).

**Spec:** `docs/superpowers/specs/2026-12-26-auto-updater-and-release-ci-design.md`

## Global Constraints

- NEVER commit `~/.tauri/knote.key` or print the private key to git history or logs; only the Ed25519 **public key** goes into `apps/desktop/src-tauri/tauri.conf.json`.
- Recording-active guard (`RecordingState != Idle`) MUST be enforced in BOTH UI and Rust `app_prepare_relaunch`.
- Unsaved active editor changes MUST be flushed via `handleSave()` before invoking `relaunch()`; if save fails, abort relaunch.
- Startup update checks MUST be silent on network/endpoint failure (never pop an error banner on offline startup); manual checks in Settings surface clear errors.
- Keep `"signingIdentity": "-"` in `tauri.conf.json` (overridden automatically in CI when `APPLE_SIGNING_IDENTITY` secret is later configured).
- Preserve all existing `data-testid` contracts and Playwright hard assertions (0 unexpected 4xx/5xx, Console 0 errors, media intact).

## Review Focus

1. **Recording-active double guard:** Attempting to install/relaunch while recording must be blocked in both Settings UI and Rust `app_prepare_relaunch` (returning 409 Conflict), never killing an active recording session.
2. **Dirty editor flush before relaunch:** Clicking "立即下载并重启" with unsaved edits must save first; if saving fails (e.g. 409 conflict), abort before calling `app_prepare_relaunch` / `relaunch`.
3. **Offline / 404 `latest.json` resilience:** Silent startup check failing (offline, GitHub unreachable, or before first `latest.json` exists) must fail quietly without flashing an error banner or console error; manual check in Settings must show a readable error state.
4. **Concurrent check / double-click install guard:** Rapidly clicking "检查更新" or "立即下载并重启" must not start duplicate downloads or race state transitions; dismissing a banner for version `X` must keep it hidden for the rest of the session while still allowing manual install from Settings.
5. **macOS CI Swift 6 sidecar & secret safety:** `.github/workflows/release.yml` must compile `sidecars/audio-capture` into `apps/desktop/src-tauri/binaries/knote-audio-capture-aarch64-apple-darwin` before `tauri-action` runs, and work cleanly both with and without optional Apple notarization secrets.

---

### Task 1: Tauri v2 Updater Host Wiring, Ed25519 Keypair, `app_prepare_relaunch` & Tray Menu

**Files:**
- Modify: `apps/desktop/src-tauri/Cargo.toml`
- Modify: `apps/desktop/package.json`
- Modify: `apps/desktop/src-tauri/capabilities/default.json`
- Modify: `apps/desktop/src-tauri/tauri.conf.json`
- Modify: `apps/desktop/src-tauri/src/lib.rs`
- Modify: `apps/desktop/src-tauri/src/tray.rs`

**Interfaces:**
- Produces Tauri IPC command `app_prepare_relaunch() -> Result<(), CoreErrorPayload>` (returns `409 conflict` when `RecordingState != Idle`; otherwise calls `shutdown_runtime(&app)`).
- Produces Tauri event `"knote://open-update-check"` emitted when clicking tray item `"检查更新…"`.
- Produces `plugins.updater` config in `tauri.conf.json` with real Ed25519 `pubkey` and endpoint `https://github.com/LILEOO/knote/releases/latest/download/latest.json`.

- [ ] **Step 1: Generate Ed25519 signing keypair outside repo**

Run: `mkdir -p ~/.tauri && pnpm --filter @knote/desktop exec tauri signer generate --ci -w ~/.tauri/knote.key` (skip if `~/.tauri/knote.key` already exists; read ONLY `~/.tauri/knote.key.pub` to obtain the public key string).
Expected: `~/.tauri/knote.key` (0600 private key) and `~/.tauri/knote.key.pub` exist outside the repository.

- [ ] **Step 2: Add Rust & JS updater/process dependencies and capabilities**

1. Add `tauri-plugin-updater = "2"` and `tauri-plugin-process = "2"` to `apps/desktop/src-tauri/Cargo.toml`.
2. Add `@tauri-apps/plugin-updater` and `@tauri-apps/plugin-process` via `pnpm --filter @knote/desktop add @tauri-apps/plugin-updater@^2.7.0 @tauri-apps/plugin-process@^2.2.0`.
3. Add `"updater:default"` and `"process:default"` to `apps/desktop/src-tauri/capabilities/default.json`.
4. Update `apps/desktop/src-tauri/tauri.conf.json`:
   - Set `"createUpdaterArtifacts": true` under `"bundle"`.
   - Add `"plugins": { "updater": { "pubkey": "<contents of ~/.tauri/knote.key.pub>", "endpoints": ["https://github.com/LILEOO/knote/releases/latest/download/latest.json"] } }`.

- [ ] **Step 3: Register plugins, add `app_prepare_relaunch` command, and add tray "检查更新…"**

1. In `apps/desktop/src-tauri/src/lib.rs`:
   - Register `.plugin(tauri_plugin_updater::Builder::new().build())` and `.plugin(tauri_plugin_process::init())` on the Tauri `Builder`.
   - Add `#[tauri::command] fn app_prepare_relaunch(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), CoreErrorPayload>` checking `state.host.active_app().capture().recording_status().state != RecordingState::Idle` (returning `CoreError::Conflict("录音进行中，请先停止录音后再重启更新".into()).to_payload()`), else calling `shutdown_runtime(&app)` and returning `Ok(())`.
   - Register `app_prepare_relaunch` in `tauri::generate_handler![...]`.
2. In `apps/desktop/src-tauri/src/tray.rs`:
   - Add `const MENU_CHECK_UPDATE: &str = "check_update";` menu item `"检查更新…"` between `"打开 Knote"` and `"退出 Knote"`.
   - On click: `show_main_window(app)` and `let _ = app.emit("knote://open-update-check", ());`.

- [ ] **Step 4: Verify Rust compilation and workspace tests**

Run: `cd /Users/leo/files/个人知识项目 && cargo check --manifest-path apps/desktop/src-tauri/Cargo.toml && cargo test --workspace`
Expected: `cargo check` exits 0 with 0 errors and all workspace tests PASS.

- [ ] **Step 5: Commit Task 1**

```bash
git add apps/desktop/src-tauri/Cargo.toml Cargo.lock apps/desktop/package.json pnpm-lock.yaml apps/desktop/src-tauri/capabilities/default.json apps/desktop/src-tauri/tauri.conf.json apps/desktop/src-tauri/src/lib.rs apps/desktop/src-tauri/src/tray.rs
git commit -m "feat(tauri): wire tauri-plugin-updater, app_prepare_relaunch guard, and tray check-update"
```

---

### Task 2: Frontend Updater Adapter, Preferences, Settings UI, Startup Banner & Playwright E2E

**Files:**
- Create: `apps/desktop/src/lib/updater.ts`
- Create: `apps/desktop/src/lib/updater.test.ts`
- Modify: `apps/desktop/src/lib/preferences.ts`
- Modify: `apps/desktop/src/lib/preferences.test.ts`
- Modify: `apps/desktop/src/components/SettingsModal.tsx`
- Modify: `apps/desktop/src/components/AppShell.tsx`
- Modify: `apps/desktop/src/styles/apple.css`
- Modify: `apps/desktop/e2e/obsidian-workbench.spec.ts`

**Interfaces:**
- Consumes: Tauri command `app_prepare_relaunch`, event `knote://open-update-check`, `@tauri-apps/plugin-updater`, `@tauri-apps/plugin-process`.
- Produces in `apps/desktop/src/lib/preferences.ts`:
  - `EditorPreferences.autoCheckUpdates: boolean` (default `true`)
- Produces in `apps/desktop/src/lib/updater.ts`:
  - `UpdaterState` union (`idle | checking | up_to_date | available | downloading | installing | error | unsupported`)
  - `UpdateMetadata` (`{ version: string; currentVersion: string; date?: string; body?: string }`)
  - `computeDownloadPercent(downloaded: number, total: number | null): number | null`
  - `formatBytes(bytes: number): string`
  - `isUpdaterSupported(): boolean`
  - `checkForAppUpdate(): Promise<UpdaterCheckResult>`
  - `installAppUpdate(handle, onProgress, beforeRelaunch): Promise<void>`

- [ ] **Step 1: Write failing unit tests in `updater.test.ts` and `preferences.test.ts`**

1. In `apps/desktop/src/lib/preferences.test.ts`: assert `DEFAULT_EDITOR_PREFERENCES.autoCheckUpdates === true` and `loadPreferences` preserves `false` and falls back to `true` on invalid types.
2. Create `apps/desktop/src/lib/updater.test.ts` testing `computeDownloadPercent` (null total, 0 total, partial, >100% clamp), `formatBytes` (B/KB/MB), and `checkForAppUpdate` returning `unsupported` when neither Tauri runtime nor mock is active.

- [ ] **Step 2: Run unit tests to verify they fail**

Run: `cd /Users/leo/files/个人知识项目 && node --test --experimental-strip-types apps/desktop/src/lib/updater.test.ts apps/desktop/src/lib/preferences.test.ts`
Expected: FAIL (`updater.ts` not found / `autoCheckUpdates` missing).

- [ ] **Step 3: Implement `autoCheckUpdates` in `preferences.ts` and `apps/desktop/src/lib/updater.ts`**

1. Add `autoCheckUpdates: boolean` (default `true`) to `EditorPreferences`, `DEFAULT_EDITOR_PREFERENCES`, and `normalizePreferences`.
2. Implement `apps/desktop/src/lib/updater.ts` with pure helpers (`computeDownloadPercent`, `formatBytes`), optional `window.__KNOTE_UPDATER_MOCK__` test hook, Tauri `@tauri-apps/plugin-updater` `check()` / `downloadAndInstall()`, `invoke('app_prepare_relaunch')`, and `@tauri-apps/plugin-process` `relaunch()`.

- [ ] **Step 4: Run unit tests to verify they pass**

Run: `cd /Users/leo/files/个人知识项目 && node --test --experimental-strip-types apps/desktop/src/lib/*.test.ts`
Expected: All desktop unit tests PASS.

- [ ] **Step 5: Wire `AppShell.tsx`, `SettingsModal.tsx`, and `apple.css`**

1. **`AppShell.tsx`:**
   - Hold centralized updater state (`updaterState`, `pendingUpdate`, `updateProgress`, `updateError`, `dismissedUpdateVersion`).
   - Run silent update check 3s after mount when `prefs.autoCheckUpdates && isUpdaterSupported()` (swallowing network errors quietly).
   - Listen to Tauri event `knote://open-update-check` -> open `SettingsModal` on `'general'` tab and trigger manual `handleCheckForUpdate()`.
   - Implement `handleInstallUpdate()`: block if `recordingState !== 'idle'`, flush dirty buffer via `handleSave()` (abort if save fails), run `installAppUpdate(...)` updating progress state, and surface errors cleanly.
   - Render dismissible non-intrusive top banner (`data-testid="update-available-banner"`) when `pendingUpdate` exists and `dismissedUpdateVersion !== pendingUpdate.version` with `"发现新版本 v..."`, `"查看详情"` (opens Settings), `"立即更新"` (disabled while recording/downloading), and `"稍后"`.
   - Pass updater state & handlers (`appVersion`, `updaterState`, `pendingUpdate`, `updateProgress`, `updateError`, `onCheckForUpdate`, `onInstallUpdate`) to `SettingsModal`.
2. **`SettingsModal.tsx`:**
   - Add `"软件更新"` card (`data-testid="settings-updater-card"`) in the `general` tab showing current version, `"启动时自动检查更新"` toggle (`data-testid="settings-auto-update-toggle"`), `"检查更新"` button (`data-testid="settings-check-update-btn"`), status text / release notes preview / progress bar (`data-testid="settings-update-progress"`), `"立即下载并重启"` button (`data-testid="settings-install-update-btn"`, disabled while recording), non-desktop Releases link fallback, and concise note about macOS ad-hoc Keychain/TCC re-prompting.
3. **`apple.css`:**
   - Add crisp Apple-native styles for `.knote-update-banner`, `.knote-update-progress-track`, `.knote-update-progress-fill`, and `.knote-update-notes`.

- [ ] **Step 6: Add Playwright E2E regression test in `apps/desktop/e2e/obsidian-workbench.spec.ts` and verify RED->GREEN + live build**

Add E2E test using `page.addInitScript` to inject `window.__KNOTE_UPDATER_MOCK__` verifying:
- Startup silent check surfaces `update-available-banner` with `v0.2.9`, dismissing hides banner for session;
- Opening Settings (`⌘,`) shows `settings-updater-card`, release notes, `settings-auto-update-toggle` persists `false` across reload;
- Clicking `settings-install-update-btn` streams progress and triggers relaunch hook;
- Error case shows readable error message in Settings without console errors;
- Hard assertions: 0 unexpected 4xx/5xx, Console 0 errors, media intact.

Run:
```bash
cd /Users/leo/files/个人知识项目 && node --test --experimental-strip-types apps/desktop/src/lib/*.test.ts && pnpm --filter @knote/desktop build
cd /Users/leo/files/个人知识项目/apps/desktop && pnpm exec playwright test e2e/obsidian-workbench.spec.ts -g "auto-updater"
```
Expected: All unit tests, build, and Playwright E2E PASS.

- [ ] **Step 7: Commit Task 2**

```bash
git add apps/desktop/src/lib/updater.ts apps/desktop/src/lib/updater.test.ts apps/desktop/src/lib/preferences.ts apps/desktop/src/lib/preferences.test.ts apps/desktop/src/components/SettingsModal.tsx apps/desktop/src/components/AppShell.tsx apps/desktop/src/styles/apple.css apps/desktop/e2e/obsidian-workbench.spec.ts
git commit -m "feat(desktop): add in-app updater UI, silent startup check, and E2E regression"
```

---

### Task 3: GitHub Actions Release Workflow, Secret Setup, Local Signed Artifact Check & README Update

**Files:**
- Create: `.github/workflows/release.yml`
- Modify: `README.md`

**Interfaces:**
- Produces `.github/workflows/release.yml` triggered on `push.tags: ['v*']` and `workflow_dispatch`, publishing `Knote_<ver>_aarch64.dmg`, `Knote.app.tar.gz`, `Knote.app.tar.gz.sig`, and `latest.json` via `tauri-apps/tauri-action@v0`.

- [ ] **Step 1: Create `.github/workflows/release.yml` and update `README.md`**

1. Create `.github/workflows/release.yml` running on `macos-15`:
   - `permissions: { contents: write }`
   - Checkout, setup Node 22 + `pnpm` + Rust (`aarch64-apple-darwin`) + Rust cache.
   - Build Swift 6 sidecar (`cd sidecars/audio-capture && swift build -c release && cp .build/release/knote-audio-capture ../../apps/desktop/src-tauri/binaries/knote-audio-capture-aarch64-apple-darwin`).
   - Run `pnpm install --frozen-lockfile`, `cargo test --workspace`, `node --test --experimental-strip-types apps/desktop/src/lib/*.test.ts`, `pnpm --filter @knote/desktop typecheck`.
   - Run `tauri-apps/tauri-action@v0` with `projectPath: apps/desktop`, `args: --bundles app,dmg`, `tagName: v__VERSION__`, `releaseName: Knote v__VERSION__`, `releaseDraft: false`, `prerelease: false`, passing `GITHUB_TOKEN`, `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, and optional Apple signing/notarization secrets (`APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`).
2. Update `README.md` to document in-app auto-update (`设置 → 通用 → 软件更新` & 托盘「检查更新…」) and CI release flow.

- [ ] **Step 2: Upload `TAURI_SIGNING_PRIVATE_KEY` to GitHub Secrets and verify local signed updater bundle**

1. Run: `gh secret set TAURI_SIGNING_PRIVATE_KEY -R LILEOO/knote < ~/.tauri/knote.key` (never print secret).
2. Run local signed build check:
   `cd /Users/leo/files/个人知识项目 && TAURI_SIGNING_PRIVATE_KEY="$(cat ~/.tauri/knote.key)" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" pnpm --filter @knote/desktop tauri build --bundles app,dmg`
3. Verify `target/release/bundle/macos/Knote.app.tar.gz` and `target/release/bundle/macos/Knote.app.tar.gz.sig` exist and are non-empty, and `codesign --verify --deep --strict target/release/bundle/macos/Knote.app` passes.

- [ ] **Step 3: Run full Playwright `obsidian-workbench.spec.ts` suite and commit Task 3**

```bash
cd /Users/leo/files/个人知识项目/apps/desktop && pnpm exec playwright test e2e/obsidian-workbench.spec.ts
git add .github/workflows/release.yml README.md
git commit -m "ci(release): add macOS auto-updater GitHub Actions workflow and docs"
```
