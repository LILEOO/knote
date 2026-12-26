<div align="center">

<img src="apps/desktop/src-tauri/icons/128x128@2x.png" width="84" height="84" alt="Knote Logo" />

# Knote

**Local-First, Agent-Native macOS 个人知识与记忆工作台**

*用原生 Apple 质感单窗口，直接读写纯 Markdown Vault，融合沉淀空间、双轨会议录音、只读代码仓、内置 Agent 与 MCP。*

[![Release](https://img.shields.io/github/v/release/LILEOO/knote?display_name=tag&style=flat-square&color=007AFF)](https://github.com/LILEOO/knote/releases/latest)
[![Platform](https://img.shields.io/badge/platform-macOS%2014.2%2B%20(Apple%20Silicon)-111111?style=flat-square&logo=apple)](https://github.com/LILEOO/knote/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-Core%20%2B%20Tauri%20v2-DE5D43?style=flat-square&logo=rust)](Cargo.toml)
[![License: MIT](https://img.shields.io/badge/License-MIT-34C759?style=flat-square)](LICENSE)

[下载最新 macOS DMG](https://github.com/LILEOO/knote/releases/latest) · [核心特性](#核心特性) · [安全与架构](#安全与架构) · [安装与首次运行](#安装与首次运行) · [MCP 与 CLI](#mcp-与-cli-集成) · [从源码构建](#从源码构建)

</div>

<p align="center">
  <img src="docs/assets/knote-workbench.png" alt="Knote Workbench Screenshot" width="100%" />
</p>

---

## 为什么做 Knote？

传统笔记软件大多在「**纯文本可控**」与「**AI 原生协同**」之间二选一：要么把数据锁进私有数据库，要么让 AI 毫无边界地扫描和改写你的个人文档与闭源代码。

**Knote** 为 macOS 打造了一套 **Local-First、Agent-Native** 的单窗口知识工作台：

- **零数据库锁定**：直接读写标准纯 Markdown 文件树（`.md`、`[[wikilink]]`、YAML Frontmatter、图片、PDF、`.m4a` 录音），所有 SQLite FTS5 / 双向链接图 / 可选向量索引都只是存放于本机应用目录的**影子索引**，可随时删库重建。
- **人机边界清晰**：通过 Rust 内核硬强制的 **双轴安全策略（本地访问权 × 云端出站策略）** 与 **三级调用者 ACL**，确保私密笔记与闭源代码绝不无感知外发，所有跨文件整理与 `wiki/` 沉淀均须人类在红绿 Diff 提案台确认后原子落盘。
- **围绕真实项目工作流**：把文档树、双轨会议录音转写、外部与内置只读代码仓、术语纠偏表以及可选的增量睡眠巩固放进同一个轻量流畅的 Apple 风格工作台里。

> 架构与边界唯一真相源：[docs/TRUTH.md](docs/TRUTH.md)

---

## 核心特性

### 1. Obsidian 级纯 Markdown 工作台（CodeMirror 6）
- **实时预览编辑器**：标题、列表、任务清单、引用、表格、语法高亮代码块、行内 KaTeX 公式、Mermaid 图表、图片粘贴落盘与 PDF 分屏预览。
- **完整文件管理**：单一真实文件树（`全部文件 / ★沉淀空间` 0ms 切换）、快捷新建笔记/文件夹/任意纯文本文件（支持弹窗切换目标目录）、行内重命名自动更新双向链接、跨层级指针拖拽（含顶部 Vault 根目录落点与右键「移动到…」）、安全移入 macOS 废纸篓、在 Finder 或系统默认应用中打开。
- **流畅布局与检索**：可拖拽调宽与阈值折叠三栏布局、多标签页与双栏分屏、实时大纲（Outline）、反向/出站双向链接、正文 `⌘F` 搜索高亮、全局 `⌘K` 0ms CJK 全文检索、1.5s 防抖自动保存（内置代码仓自动切为手动 `⌘S` 防误改）。
- **多 Vault 管理与设置中心**：顶部下拉一键切换多个 Vault（每个 Vault 独立隔离影子索引、会话与提案），内置 `⌘,` 双分组设置中心（编辑器外观、Vault 与安全保护区、AI 模型与睡眠策略）。

### 2. 显式「沉淀空间」与 0..N 统一代码仓
- **按需标记沉淀空间**：右键文件树中任意层级的文件夹即可设为 `★ 沉淀空间`（配置集中存放在 `.agent-kb/projects.yaml`，保持普通文件夹洁净）。
- **外部与内置代码仓统一聚合**：每个沉淀空间可关联 0..N 个外部 Git 仓库/代码目录，并自动发现空间子树内的本地 `.git` 仓库；默认 `metadata_only`（仅出站提交记录与经 `.gitignore` / `ignore` 过滤的目录树，源码正文需按仓显式授权）。
- **检索与安全隔离**：内置代码仓自动排除 `node_modules`、`target`、`.venv` 等构建产物，不污染 Vault 检索索引，且对非人类 Agent 严格只读隔离。

### 3. 双轨物理分人录音与豆包/元宝纪要清洗
- **零模型双轨分人**：内嵌 Swift 6 `Core Audio Process Tap` 侧车，将本地麦克风录在左声道（`L = 我`）、系统会议音频录在右声道（`R = 对方`），免装 BlackHole 虚拟声卡。
- **纯 API Key 本地静音分片转写**：支持自带 Key（BYOK）接入 Gemini / OpenAI / Groq Whisper / 火山语音极速版，本地 VAD 分片断点续传，`.m4a` 自动写入 `.gitignore` 防止误推 Git 仓库。
- **豆包/元宝一键清洗与联动回放**：自动去重并套用项目术语纠偏表（`.agent-kb/glossary.yaml`），正文 `[mm:ss]` 时间戳与音频播放器双向定位高亮。

### 4. Agent-Native 协同与红绿 Diff 提案审批
- **内置 Agent + 标准 MCP 同源**：内置 BYOK Agent 面板（兼容 OpenAI 协议 / Ollama / Gemini）与外部 MCP Server（`knote mcp --stdio`，适配 Antigravity / Claude Code / Codex）共享同一套 Rust `ToolRegistry` 与安全守卫。
- **白名单增量睡眠巩固**：默认关闭，开启后仅扫描已勾选的沉淀空间子树（每个空间维护独立游标，首次打标默认从当前时间起算防误烧 Token，支持单空间一键历史回扫），所有 `wiki/` 更新、术语合并与可选 `inbox` 归类均生成待审提案，绝不擅自落盘。
- **可选语义检索**：支持串行接入 [`memsearch`](https://github.com/zilliztech/memsearch) 语义检索侧车，受 `PathGuard` 白名单严格约束，不可用时自动无感回退至本地 SQLite FTS5。

---

## 安装与首次运行

### 系统要求
- **macOS 14.2 (Sonoma) 或更高版本**（双轨系统音频录制依赖 macOS 14.2+ Core Audio Process Tap）
- **Apple Silicon（M1 / M2 / M3 / M4，`aarch64`）**

### 通过 DMG 安装（推荐）
1. 前往 [**GitHub Releases**](https://github.com/LILEOO/knote/releases/latest) 下载最新的 `Knote_<version>_aarch64.dmg`。
2. 双击打开 `.dmg`，将 **Knote.app** 拖入 `Applications`（应用程序）文件夹。
3. **首次打开解除 macOS 未公证拦截**：当前开源预览版尚未进行 Apple Developer ID 签名与公证，首次双击若提示「已损坏」或「无法验证开发者」，请在终端执行一次以下命令即可正常打开：

```bash
xattr -cr /Applications/Knote.app
open /Applications/Knote.app
```

> 首次启动默认使用 `~/Documents/KnoteVault`，你也可以随时点击左上角 Vault 下拉菜单打开任意已有的 Obsidian / Markdown 文件夹。

### 应用内自动更新
- 启动后会自动静默检查 GitHub Releases 的 `latest.json`（可在 **设置 → 通用 → 软件更新** 中关闭），发现新版本时在顶部显示轻量提示条，由你点击「立即更新」才下载并重启（录音进行中自动拦截）。
- 也可以随时从菜单栏托盘点击 **检查更新…** 或在设置页手动检查。
- 当前开源版采用 ad-hoc 签名（无 Apple Developer ID 公证），原地更新重启后 macOS 可能会重新提示确认 Keychain 或录音权限；所有更新包均经内置 Ed25519 公钥验签。

---

## 安全与架构

```mermaid
flowchart LR
  UI["Tauri v2 UI (React 19 + CodeMirror 6)"] <-->|IPC / WS Events| Core["Knote.app 单宿主 Rust Core"]
  CLI["knote CLI / mcp --stdio"] <-->|Local UDS + Bearer| Core
  Core -->|JSONL| Audio["Swift 6 Core Audio Helper"]
  Core -->|串行白名单| Mem["memsearch 语义侧车 (可选)"]
  Core -->|BYOK HTTPS| Cloud["外部 LLM / ASR API"]
  Core <-->|PathGuard + Trash| Vault["纯 Markdown Vault + .agent-kb/"]
  Core -->|只读 / 出站门控| Repo["0..N 外部与内置代码仓"]
  Core <--> Shadow["~/Library/Application Support/Knote/"]
```

- **PathGuard 硬禁区**：永久阻断 `秘钥存储/`、`.git/`、`.vault-meta/`、`.obsidian/` 与所有符号链接/大小写逃逸，禁止任何读、写、索引与出站。
- **只读保护区**：默认保护 `notes/`、`private/` 及设置页追加目录，仅允许人类在编辑器中保存，严禁任何 Agent 或跨文件提案改写。
- **单宿主菜单栏架构**：`Knote.app` 关闭主窗口后常驻菜单栏独占 Core、Keychain、音频权限与写锁；`knote` CLI 与 MCP 客户端通过本地 UDS 代理复用同一宿主。

---

## 常用快捷键

| 快捷键 | 功能 |
| --- | --- |
| `⌘K` | 全局 CJK 全文检索（0ms 响应） |
| `⌘F` | 当前文档内搜索与高亮 |
| `⌘N` / `⌘⇧N` | 在 Vault 根目录新建笔记 / 新建文件夹（弹窗内可切换目录） |
| `⌘S` | 手动保存当前文档（普通笔记默认 1.5s 自动保存） |
| `⌘B` / `⌘\` | 折叠/展开左侧文件树 / 右侧上下文栏 |
| `⌘W` | 关闭当前标签页（优先关闭术语纠偏表） |
| `⌘,` | 打开设置中心 |

---

## MCP 与 CLI 集成

如果你希望在 Claude Code、Codex、Antigravity 等外部 AI 工具中以同样的安全权限访问你的 Vault，编译安装 `knote` CLI 后配置 MCP stdio 命令即可：

```json
{
  "mcpServers": {
    "knote": {
      "command": "/path/to/knote",
      "args": ["mcp", "--stdio"]
    }
  }
}
```

常用 CLI 子命令：
- `knote serve --vault /path/to/vault` — 以无界面本地服务模式运行 Core
- `knote vault ...` — 查询与管理 Vault 文档
- `knote proposal ...` — 查看或审批待处理提案
- `knote mcp --stdio` — 启动标准 MCP JSON-RPC 2.0 代理

---

## 环境变量配置

| 环境变量 | 默认值 | 说明 |
| --- | --- | --- |
| `KNOTE_VAULT_ROOT` | `~/Documents/KnoteVault` | 启动时默认打开的 Markdown Vault 目录 |
| `KNOTE_RUNTIME_DIR` | `~/Library/Application Support/Knote` | 影子索引、提案队列、UDS Socket 与导入缓存目录 |
| `KNOTE_PROTECTED_PATHS` | *（空，额外叠加于 `notes`、`private`）* | 冒号（`:`）分隔的只读保护区相对路径 |
| `KNOTE_EXTRA_DENY_PATHS` | *（空）* | 冒号（`:`）分隔的额外硬禁区路径 |
| `KNOTE_HTTP_PORT` | `0`（随机本机端口） | 开发或测试时指定固定本机 HTTP 端口 |
| `KNOTE_AUDIO_CAPTURE_BIN` | 内嵌侧车二进制 | 覆盖 `knote-audio-capture` Swift 辅助程序路径 |

---

## 仓库目录结构

```text
knote/
├── crates/
│   ├── core/               # Rust 核心：PathGuard、VaultService、FTS5/双链图、ACL、提案引擎、沉淀空间、录音/ASR、Agent、MCP、睡眠调度
│   └── cli/                # `knote` CLI 与 MCP stdio UDS 代理
├── apps/
│   └── desktop/            # Tauri v2 单宿主菜单栏桌面端 + React 19 + CodeMirror 6 + Playwright E2E
├── sidecars/
│   ├── audio-capture/      # Swift 6 Core Audio Process Tap 双轨录音辅助程序
│   └── memsearch-bridge/   # 可选语义检索侧车集成契约
└── docs/
    └── TRUTH.md            # Living Truth 产品与架构真相文档
```

---

## 从源码构建

前置依赖：macOS 14.2+、Rust toolchain、Node.js 22+、`pnpm` 10+、Swift 6+ Command Line Tools。

```bash
# 1. 安装前端依赖
pnpm install --frozen-lockfile

# 2. 运行 Rust 核心测试与桌面端检查
cargo test --workspace
cargo check --manifest-path apps/desktop/src-tauri/Cargo.toml

# 3. （可选）重新编译 Swift 双轨录音侧车
cd sidecars/audio-capture && swift build -c release
cp .build/release/knote-audio-capture ../../apps/desktop/src-tauri/binaries/knote-audio-capture-aarch64-apple-darwin
cd ../..

# 4. 构建前端与 Playwright E2E 验证
cargo build -p knote-cli
pnpm --filter @knote/desktop build
pnpm --filter @knote/desktop test:e2e

# 5. 打包 macOS .app 与 .dmg 安装包
pnpm tauri:build
# 产物位于：target/release/bundle/dmg/Knote_<version>_aarch64.dmg
```

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
