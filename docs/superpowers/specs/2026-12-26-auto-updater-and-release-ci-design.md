# Knote 自动更新与 GitHub Actions 自动发版设计（方案 A）

- **日期**：2026-12-26
- **工作规模**：Medium Feature（Tauri v2 原生更新插件 + 设置中心/启动提示 UI + 录音/保存安全门禁 + GitHub Actions 自动发版流水线）
- **目标版本**：`v0.2.1`（作为首个内置自动更新能力并由 CI 验证 `latest.json` 产出的版本）

## 意图与目标
- **目标**：
  1. 为 Knote 桌面端接入 Tauri v2 官方 `tauri-plugin-updater` + `tauri-plugin-process`，实现基于 GitHub Releases（`latest.json` + Ed25519 签名校验）的应用内检查更新、展示更新日志与下载进度、原子替换并重启。
  2. 交互克制不打扰：启动约 3 秒后静默检查一次（可在设置页关闭），发现新版仅展示轻量可关闭提示条，由用户主动点击「立即更新」才下载并重启；严禁自动静默重启打断写作或录音。
  3. 增加 **Rust + UI 双重安全门禁**：录音进行中（`RecordingState != Idle`）硬禁止安装更新/重启；重启前自动刷盘未保存笔记并优雅释放本机 UDS/HTTP 运行时句柄。
  4. 建立 `.github/workflows/release.yml`，推送 `v*` tag 后在 `macos-15` Runner 自动编译 Swift 6 录音侧车、Rust Core、前端与 DMG/更新包，自动生成签名 `latest.json` 并发布到 GitHub Releases，同时预留 Apple Developer ID 签名公证环境变量槽位（未来购买证书零代码升级）。
- **非目标 / 反目标**：
  - 不自建更新服务器或 CDN，完全依托 `https://github.com/LILEOO/knote/releases/latest/download/latest.json`。
  - 不在 git 仓库中提交私钥（Ed25519 私钥仅存于本机 `~/.tauri/knote.key` 与 GitHub Repository Secret `TAURI_SIGNING_PRIVATE_KEY`）。
  - 不承诺在无 Apple Developer ID 证书阶段免除 macOS Keychain / 录音 TCC 在版本升级后的系统重授提示（在 UI 与文档中如实提示）。

## 方案对比与决策（Approaches）

| 方案 | 做法 | 权衡 | 结论 |
| --- | --- | --- | --- |
| **方案 A（已选）** | `tauri-plugin-updater` + `tauri-plugin-process` + Ed25519 签名 + GitHub Actions 自动产出 DMG / `.app.tar.gz` / `latest.json`（预留 Apple 公证变量） | 真正的一键应用内验签替换重启，发版全自动；无 Apple 证书阶段更新重启后可能需重授 Keychain/录音权限，但未来接入证书零改代码 | **采用** |
| **方案 B** | 仅前端查 GitHub Releases API 提示新版并跳转浏览器下载 DMG | 零密钥维护、无 CDHash 变动问题；但每次升级仍需手动下载覆盖 + `xattr -cr` | 放弃 |
| **方案 C** | 客户端接入 updater，但靠本机脚本手工编译并生成 `latest.json` 上传 | 不依赖 GitHub Actions；但每次发版占本机编译时间且易漏传清单 | 放弃 |

## 具体设计

### 1. Tauri Host 与签名密钥配置
- **依赖与权限**：
  - Rust：`apps/desktop/src-tauri/Cargo.toml` 添加 `tauri-plugin-updater = "2"`、`tauri-plugin-process = "2"`，并在 `apps/desktop/src-tauri/src/lib.rs` 中注册 `.plugin(tauri_plugin_updater::Builder::new().build())` 与 `.plugin(tauri_plugin_process::init())`。
  - 前端：`apps/desktop/package.json` 添加 `@tauri-apps/plugin-updater`、`@tauri-apps/plugin-process`。
  - Capabilities：`apps/desktop/src-tauri/capabilities/default.json` 追加 `"updater:default"` 与 `"process:default"`。
- **配置与密钥**：
  - 使用 `tauri signer generate --ci` 生成 Ed25519 密钥对：私钥安全保存在 `~/.tauri/knote.key` 并写入 GitHub Secret `TAURI_SIGNING_PRIVATE_KEY`（空密码或配 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`）；公钥写入 `apps/desktop/src-tauri/tauri.conf.json`：
    - `bundle.createUpdaterArtifacts: true`
    - `plugins.updater.pubkey: "<generated-ed25519-pubkey>"`
    - `plugins.updater.endpoints: ["https://github.com/LILEOO/knote/releases/latest/download/latest.json"]`
  - CSP 校验：`tauri-plugin-updater` 由 Rust 侧 `reqwest` 发起 HTTPS 请求，不经过 WebView CSP，无需放宽前端 `connect-src`。
- **Rust 安全重启钩子（`app_prepare_relaunch`）**：
  - 在 `apps/desktop/src-tauri/src/lib.rs` 新增 `#[tauri::command] fn app_prepare_relaunch(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), CoreErrorPayload>`：
    - 若当前 `recording_status().state != RecordingState::Idle`，返回 `409 Conflict`（`"录音进行中，请先停止录音后再重启更新"`）。
    - 否则调用 `shutdown_runtime(&app)` 提前释放 UDS socket 与后台任务句柄，避免重启瞬间新旧进程端口/Socket 竞争。
  - 在菜单栏 `tray.rs` 增加「检查更新…」菜单项，点击后唤起主窗口并派发事件 `knote://open-update-check` 打开设置中心「通用」页并触发检查。

### 2. 前端更新适配器、设置中心与启动提示条
- **可测试更新适配器（`apps/desktop/src/lib/updater.ts`）**：
  - 统一抽象状态机：`idle | checking | up_to_date | available | downloading | installing | error | unsupported`。
  - 在 Tauri 运行时调用 `@tauri-apps/plugin-updater` `check()` 与 `update.downloadAndInstall(onEvent)`，下载安装完成后先刷新保存未落盘文档、调用 `invoke('app_prepare_relaunch')`，再调用 `@tauri-apps/plugin-process` `relaunch()`。
  - 在非 Tauri 浏览器环境（开发预览 / Playwright）优雅返回 `unsupported`（附带 GitHub Releases 链接），并支持可选 `window.__KNOTE_UPDATER_MOCK__` 注入钩子用于 Playwright 端到端回归测试。
- **偏好设置（`apps/desktop/src/lib/preferences.ts`）**：
  - `EditorPreferences` 新增 `autoCheckUpdates: boolean`（默认 `true`），纳入既有 `loadPreferences` / `normalizePreferences` 与单元测试。
- **UI 交互（遵循 Apple HIG / `emil-design-eng`）**：
  - **启动静默检查**：`AppShell.tsx` 启动 3 秒后若 `prefs.autoCheckUpdates === true` 且处于桌面端（或存在测试 mock），静默执行一次 `checkForUpdate()`；失败时不弹报错打扰用户，发现新版本且当前会话未忽略该版本时，在编辑器顶部显示克制的 Apple 风格提示条（`发现新版本 vX.Y.Z`、`查看详情`、`立即更新`、`稍后`）。
  - **设置中心「通用」页（`SettingsModal.tsx`）**：新增「软件更新」卡片（`data-testid="settings-updater-card"`），展示当前版本号、开启/关闭「启动时自动检查更新」开关、「检查更新」按钮、更新日志预览、真实字节下载进度条，以及录音中禁用「立即更新」并提示原因；底部注明无 Apple Developer ID 签名阶段重启后可能需重新确认 Keychain / 录音权限。

### 3. GitHub Actions 自动发版流水线（`.github/workflows/release.yml`）
- 触发条件：`push.tags: ['v*']` 或手动 `workflow_dispatch`。
- 运行环境：`macos-15`（Apple Silicon `arm64`，内置 Xcode 16 / Swift 6）。
- 核心步骤：
  1. 检出代码，安装 Node.js 22、`pnpm`、`rust-toolchain`（`aarch64-apple-darwin`）。
  2. 编译 Swift 6 双轨录音侧车 `sidecars/audio-capture` 并拷贝至 `apps/desktop/src-tauri/binaries/knote-audio-capture-aarch64-apple-darwin`。
  3. 运行 `cargo test --workspace` 与前端单元测试 + 类型检查，不通过绝不发版。
  4. 调用 `tauri-apps/tauri-action@v0`（`args: --bundles app,dmg`），透传 `GITHUB_TOKEN`、`TAURI_SIGNING_PRIVATE_KEY`（及可选 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`）和预留的 `APPLE_CERTIFICATE` / `APPLE_CERTIFICATE_PASSWORD` / `APPLE_SIGNING_IDENTITY` / `APPLE_ID` / `APPLE_PASSWORD` / `APPLE_TEAM_ID`，自动打包并上传 `Knote_<ver>_aarch64.dmg`、`Knote.app.tar.gz`、`Knote.app.tar.gz.sig` 与 `latest.json` 至对应 GitHub Release。

## 约束与验证门禁
- `cargo test --workspace`、`cargo check --manifest-path apps/desktop/src-tauri/Cargo.toml`、桌面端单元测试、`tsc --noEmit && vite build` 全部通过。
- 新增 Playwright E2E 回归测试覆盖：发现新版本提示条显示与忽略、设置页手动检查更新与进度条、录音中拦截更新按钮、以及非桌面端优雅降级（0 非预期 4xx/5xx、Console 0 报错）。
- 本机实测带 `TAURI_SIGNING_PRIVATE_KEY` 跑一次 `tauri build`，验证 `.app.tar.gz` 与 `.app.tar.gz.sig` 真实产出且签名与公钥匹配；并把 `TAURI_SIGNING_PRIVATE_KEY` 配置进 GitHub Secrets，推送 `v0.2.1` tag 验证 GitHub Actions 真实跑通并生成 `latest.json`！
