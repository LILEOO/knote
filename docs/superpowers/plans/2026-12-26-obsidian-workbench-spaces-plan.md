# Knote V0.2（阶段 1）Obsidian 级工作台、沉淀空间与统一代码仓 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 将 Knote 升级为原生 Obsidian 级单一真实文件树与可拖拽折叠三栏工作台，落地显式「沉淀空间（特殊文件夹）」模型、内外统一 0..N 代码仓隔离、每空间独立游标白名单睡眠巩固、完整文件管理（含废纸篓与自动修双链）、工作台基础体验补齐以及 Obsidian 级设置中心与安全多库切换。

**Architecture:** 遵循垂直切片（曳光弹）优先与 `docs/TRUTH.md` 单一写入 Owner 边界：Rust Core 新增共享过滤与安全原语（`VaultWalkFilter`、`EmbeddedRepoIndex`、`VaultSettingsService`、`AppConfigStore`、热刷新 `PathGuard` 与 `CoreHost` 多库切换），演进 `.agent-kb/projects.yaml` V2 集中清单并保留 V1 兼容；前端引入 6 个聚焦开源轮子（`react-resizable-panels`、`@radix-ui/react-context-menu`、`@codemirror/language-data`、`@codemirror/search`、`tauri-plugin-opener`，Rust 侧引入 `ignore`、`trash`），彻底拆除 5 分区与 `代码仓 未绑` 伪行。

**Tech Stack:** Rust (`knote-core`, `knote-cli`, `ignore = "0.4"`, `trash = "5"`, `tauri-plugin-opener = "2"`), Tauri v2, React 19, TypeScript, CodeMirror 6 (`@codemirror/language-data`, `@codemirror/search`), `react-resizable-panels`, `@radix-ui/react-context-menu`, Playwright E2E.

**Spec:** `docs/superpowers/specs/2026-12-26-obsidian-workbench-spaces-design.md`

---

## Global Constraints

- **单 Owner 与三级 ACL 铁律**：`VaultService` / `ProjectRegistry` / `VaultSettingsService` / `AppConfigStore` / `ProposalService` 为唯一写入 Owner；目录创建/改名/移入废纸篓、`settings.yaml`、`app-config.json` 与 `switch_vault` 仅限 `CallerRole::HumanUI`；`SleepAgent` 严禁发起 `ProposalOp::ProjectBind`。
- **安全优先级铁律**：硬禁区（`秘钥存储/`、`.git/`、`.vault-meta/`、`.obsidian/` + `extra_deny`）与只读保护区（`notes/`、`private/` + `protected_paths`）始终优先于沉淀空间标记；内置代码仓全文件（含自带 `README.md`）不进 Vault FTS5/`memsearch` 索引，非 Human（含外部 MCP）经 `vault.*` 禁读，Agent 自动上下文与 `@` 引用均不可绕过 `allow_source_egress: false`。
- **点文件与构建产物隔离**：`show_dotfiles` 仅控制侧栏可见性；检索索引与睡眠巩固永久排除所有 `.` 开头目录/文件（如 `.omx`）及重型构建产物（`node_modules`、`target`、`.venv` 等 + `ignore` 仓内 `.gitignore`）。
- **无永久硬删**：一切 UI 文件/目录删除统一调用 Rust `trash` crate 移入 macOS 废纸篓，严禁 `fs::remove_dir_all`。
- **UI 动效与真浏览器门禁**：`Cmd+K` / 切文档 / 筛选切换 0ms 零动画，按钮按压 `scale(0.97)`，面板折叠可中断；每块 UI 边看边改并附可复跑 Playwright E2E，内置硬断言：`0` 非预期 `4xx/5xx`、可见 `<img>` 全部 `complete && naturalWidth > 0`、Console `0` 报错。

## Review Focus

1. **macOS APFS 大小写与 Unicode NFD/NFC 路径归一化冲突**：例如 `简历文档库/2026年11月FDE驻场项目` 或 `Inbox` vs `inbox` 在注册沉淀空间、最长前缀归属与内置代码仓拦截时，绝不可产生重复条目、归属错乱或绕过隔离（由 Task 1 与 Task 3 单测锁死）。
2. **符号链接越界与目录自嵌套移动**：在特殊文件夹内放入指向 `<vault>/秘钥存储` 或 Vault 外部的 symlink，或把目录拖入自身子目录（`a -> a/b`）、重命名覆盖已有目标时，必须确定性拒绝且不破坏源目录（由 Task 2 与 Task 3 单测锁死）。
3. **自动保存与内置代码仓/外部冲突竞态**：浏览内置代码仓源码并修改后切 Tab 不得触发静默自动保存；普通笔记遇到磁盘外部修改（409 SHA 冲突）时自动保存必须暂停并展示冲突横幅，绝不陷入 409 死循环（由 Task 5 单测与 Playwright E2E 锁死）。
4. **Finder 外部改名/删除特殊文件夹的降级韧性**：外部删改已标记目录时，`project.list` 不得报错崩溃，应返回 `dir_status: missing`，其余正常空间睡眠不受影响，且设置页支持一键重定位（由 Task 1、Task 4 与 Task 6 测试锁死）。
5. **录音态禁止切库与多库彻底隔离**：录音进行中调用 `app.switch_vault` 必须明确拒绝且不中断录音；正常切库时须先落盘脏稿、停止旧库 Watcher、隔离 `vaults/<hash>/` 数据（零泄漏旧库提案/Tab/沉淀空间）并恢复目标库自身 Tab（由 Task 6 Rust 测试与 Playwright E2E 锁死）。

---

## Slice Dependency DAG & Execution Mode

| Task | 垂直切片范围 | Depends on | 模式 | 可并行 |
|---|---|---|---|---|
| **Task 1** | **曳光弹**：单一 Obsidian 文件树 + 显式沉淀空间（V2 清单）+ `VaultWalkFilter` + `VaultSettingsService`/热更新 `PathGuard` 底座 + 可拖拽折叠三栏 + 真浏览器 E2E | `[]` | **HITL** | 首步独占 |
| **Task 2** | 完整文件管理原语（新建文件夹/任意文本文件、内联与 H1 改名、拖拽移动修双链、macOS 废纸篓、Finder/默认应用） | `[Task 1]` | **HITL** | 可与 Task 3 并行 |
| **Task 3** | 内外统一 0..N 代码仓（外部仓/非 Git 目录 + 自动发现内置 `.git` + `EmbeddedRepoIndex` 非 Human 禁读隔离 + 多仓 UI） | `[Task 1]` | **AFK** | 可与 Task 2 并行 |
| **Task 4** | 睡眠白名单重构 + 每空间独立游标（首标 `now_ms` + 单空间一键回扫）+ Rust 硬 ACL + `CaptureModal` 兜底 | `[Task 1, Task 3]` | **AFK** | 可与 Task 5 并行 |
| **Task 5** | 编辑器与工作台升级（自动保存 + 内置仓手动保存、顶栏减负、`⌘F`、多语言高亮、大纲、Agent 上下文与历史会话） | `[Task 1, Task 3]` | **HITL** | 可与 Task 4 并行 |
| **Task 6** | Obsidian 级设置中心（`⌘,`）+ 热刷新保护区（`.agent-kb/settings.yaml`）+ 安全多库切换（`vaults/<hash>/`）+ 全量回归与 `docs/TRUTH.md` §4 清理 | `[Task 1, Task 2, Task 4, Task 5]` | **HITL** | 收尾汇聚 |

---

## File Structure Map

### Rust Core / CLI / Tauri
- Create: `crates/core/src/policy/walk_filter.rs` — 统一目录遍历过滤（`VaultWalkFilter`、`WalkPurpose::SidebarTree | IndexAndSleep`，基于 `ignore` crate + 重型构建目录屏蔽）
- Create: `crates/core/src/project/embedded_index.rs` — 共享轻量内置代码仓边界索引（位于 `VaultService`/`EgressPolicy`/`MarkdownGraphEngine`/`ProposalService` 下层，避免与 `ProjectRegistry` 循环依赖）
- Create: `crates/core/src/policy/settings.rs` — `VaultSettingsService`（`.agent-kb/settings.yaml`）、`AppConfigStore`（`app-config.json`）、`vault_runtime_dir()`（`vaults/<hash>/` 隔离与单库幂等迁移）
- Create: `crates/core/src/host.rs` — `CoreHost`（`Arc<RwLock<ActiveCore>>` 封装，供 Tauri 与 HTTP/UDS 共享安全切库与热重载 Watcher）
- Modify: `Cargo.toml`, `crates/core/Cargo.toml`, `apps/desktop/src-tauri/Cargo.toml` — 新增 `ignore = "0.4"`、`trash = "5"`、`tauri-plugin-opener = "2"`
- Modify: `crates/core/src/policy/path_guard.rs` — `extra_deny` / `protected` 改为 `RwLock<Vec<PathBuf>>` 支持设置页热更新
- Modify: `crates/core/src/policy/egress.rs` — 接入 `EmbeddedRepoIndex`、每仓 `allow_source_egress` 校验与 `SleepScheduled` 白名单协同
- Modify: `crates/core/src/vault/service.rs` — 接入 `VaultWalkFilter` 与 `EmbeddedRepoIndex`；新增 `create_folder`、`create_file`、`rename_or_move`、`trash_item`、非 Human 读取校验
- Modify: `crates/core/src/vault/graph.rs` — 接入 `VaultWalkFilter(IndexAndSleep)` 与 `EmbeddedRepoIndex` 剪枝；复用双链重算辅助方法供 `rename_or_move` 调用
- Modify: `crates/core/src/project/registry.rs` — `.agent-kb/projects.yaml` V2（兼容 V1）、零自动升格、多仓与内置 `.git` 自动发现、`RepoStatus::DirectoryConnected`、`focus_paths`、`space_for_path`（最长前缀匹配）、`space.upsert` / `remove` / `bind_repo` / `unbind_repo` / `toggle_embedded_code_dir`
- Modify: `crates/core/src/proposal/types.rs` & `crates/core/src/proposal/service.rs` — V2 `ProposalOp::ProjectBind`、Rust 硬强制 `SleepAgent` 白名单/收件箱 ACL（严禁 `ProjectBind`）、内置代码仓防写锁、复用 `relink_moved_notes`
- Modify: `crates/core/src/agent/sleep.rs` — 每空间独立游标 `space_cursors` + `inbox_cursor`、首次打标默认 `now_ms`、单空间回扫 `backfill_space`、白名单剪枝子空间与内置仓、收件箱独立分拣分区
- Modify: `crates/core/src/agent/registry.rs`, `runtime.rs`, `mcp.rs`, `crates/core/src/server/uds.rs`, `crates/core/src/lib.rs`, `crates/cli/src/main.rs`, `apps/desktop/src-tauri/src/lib.rs`, `apps/desktop/src-tauri/capabilities/default.json` — 注册全部新工具、HTTP/UDS 路由、Tauri Commands 与 `opener:default` 权限

### Desktop Frontend (`apps/desktop`)
- Modify: `apps/desktop/package.json` — 新增 `react-resizable-panels`、`@radix-ui/react-context-menu`、`@codemirror/language-data`、`@codemirror/search`、`@tauri-apps/plugin-opener`
- Create: `apps/desktop/src/components/FileContextMenu.tsx` — 基于 `@radix-ui/react-context-menu` 的文件/文件夹/空白区完整右键菜单
- Create: `apps/desktop/src/components/SpaceSettingsSheet.tsx` — 多代码仓与 `focus_paths` / 内置仓管理弹窗（替代旧 `ProjectSettingsSheet.tsx`）
- Create: `apps/desktop/src/components/OutlinePanel.tsx` — 右侧栏可折叠 Markdown 文档大纲
- Create: `apps/desktop/src/components/BinaryFileView.tsx` — 非文本/非图片/非 PDF 二进制文件的 Apple 详情卡片（系统默认应用打开 / Finder 显示）
- Create: `apps/desktop/src/components/WelcomePane.tsx` — 干净空态欢迎页（最近修改笔记 + 新建笔记 + `⌘K`）
- Create: `apps/desktop/src/lib/preferences.ts` — 外观/编辑器偏好缓存与 CSS 变量同步（字号、行高、行宽、自动保存、技术元信息）
- Modify: `apps/desktop/src/lib/coreClient.ts` — 新接口类型与 Tauri/HTTP 双通道客户端
- Modify: `apps/desktop/src/components/AppShell.tsx` — `react-resizable-panels` 可拖拽折叠三栏与分屏、顶栏减负、可点击折叠面包屑、防抖自动保存、多 Tab 持久化、完整快捷键
- Modify: `apps/desktop/src/components/Sidebar.tsx` — Obsidian 单一真实文件树、Vault 快捷切换、`[+笔记]`/`[+文件夹]`、`全部文件 / ★沉淀空间` 筛选、内联重命名、拖拽移动、底栏收纳设置与主题
- Modify: `apps/desktop/src/components/EditorPane.tsx` — 内置仓手动保存提示、可点击 H1 标题重命名、隐藏 SHA/LF 默认、动态 `@codemirror/language-data` 与 `@codemirror/search`
- Modify: `apps/desktop/src/components/RightContextRail.tsx` & `AgentChatPanel.tsx` — 大纲、0..N 统一代码仓卡片、Agent 当前上下文胶囊（禁自动带入保护区与未授权内置仓）与历史会话切换
- Modify: `apps/desktop/src/components/SettingsModal.tsx` & `CaptureModal.tsx` & `apps/desktop/src/styles/apple.css` — 双组 Obsidian 设置中心、`CaptureModal` 兜底目录、苹果极简样式扩展

---

### Task 1: [HITL]（曳光弹）单一 Obsidian 文件树、显式沉淀空间（V2 清单）、`VaultWalkFilter`、策略配置底座与可拖拽折叠三栏

**Depends on:** `[]`

**Files:**
- Modify: `Cargo.toml`, `crates/core/Cargo.toml`, `apps/desktop/package.json`
- Create: `crates/core/src/policy/walk_filter.rs`, `crates/core/src/policy/settings.rs`（本切片先实现 `VaultSettings` + `VaultSettingsService` 读写 `.agent-kb/settings.yaml`；`AppConfigStore` 与 `vaults/<hash>/` 留待 Task 6 扩展）
- Create: `crates/core/src/project/embedded_index.rs`
- Modify: `crates/core/src/policy/path_guard.rs`, `crates/core/src/policy/mod.rs`, `crates/core/src/project/mod.rs`, `crates/core/src/lib.rs`
- Modify: `crates/core/src/vault/service.rs`, `crates/core/src/vault/graph.rs`
- Modify: `crates/core/src/proposal/types.rs`, `crates/core/src/project/registry.rs`
- Modify: `crates/core/src/agent/registry.rs`, `crates/core/src/server/uds.rs`, `apps/desktop/src-tauri/src/lib.rs`
- Modify: `apps/desktop/src/lib/coreClient.ts`, `apps/desktop/src/components/Sidebar.tsx`, `apps/desktop/src/components/AppShell.tsx`, `apps/desktop/src/components/RightContextRail.tsx`, `apps/desktop/src/styles/apple.css`
- Create: `apps/desktop/src/components/FileContextMenu.tsx`, `apps/desktop/src/components/WelcomePane.tsx`
- Test: `crates/core/tests/spaces_and_walk_filter.rs`, `crates/core/tests/projects_egress_glossary.rs`, `apps/desktop/e2e/obsidian-workbench.spec.ts`, `apps/desktop/e2e/tracer-bullet.spec.ts`

**Interfaces:**
- Consumes: 现有 `PathGuard`, `VaultService`, `MarkdownGraphEngine`, `ProjectRegistry`, `CoreApp`
- Produces:
  - `VaultWalkFilter::should_skip_entry(name: &str, is_dir: bool, purpose: WalkPurpose, show_dotfiles: bool) -> bool`
  - `VaultSettings` (`protected_paths, extra_deny_paths, inbox_dir, attachments_dir, show_dotfiles`) & `VaultSettingsService::load(&self) -> CoreResult<VaultSettings>`, `update(&self, caller: CallerRole, next: VaultSettings) -> CoreResult<VaultSettings>`（同步调用 `PathGuard::update_dynamic_rules` 热更新内存保护与禁区列表）
  - `PathGuard::update_dynamic_rules(&self, extra_deny: Vec<PathBuf>, protected: Vec<PathBuf>)`（`RwLock` 动态刷新，内置常量永不可移除）
  - `EmbeddedRepoIndex`（`Arc<EmbeddedRepoIndex>`：`is_embedded_repo_path(&self, rel: &str) -> bool`, `replace_roots(&self, roots: Vec<String>)`）
  - V2 `ProjectsFile` (`version: u32`, `spaces: BTreeMap<String, SpaceEntry>`, `#[serde(alias = "projects")]` 兼容 V1 反序列化)
  - `SpaceDirStatus` (`Ok | Missing`), `ProjectManifest` 新增 `dir_status: SpaceDirStatus`, `sleep_enabled: bool`, `repos: Vec<RepoManifest>`（保留 `repo_path`/`repo_status`/`allow_source_egress` 镜像首个仓供平滑过渡）
  - `ProjectRegistry::upsert_space(caller: CallerRole, req: UpsertSpaceReq) -> CoreResult<ProjectManifest>`, `remove_space(caller: CallerRole, space_id: &str) -> CoreResult<()>`, `space_for_path(rel: &str) -> CoreResult<Option<ProjectManifest>>`（最长路径前缀匹配）
  - HTTP/Tauri IPC: `POST /api/v1/spaces/upsert`, `POST /api/v1/spaces/remove` (`space_upsert`, `space_remove`)
  - Frontend: `FileContextMenu`（基础右键框架，Task 1 先接「设为/取消特殊文件夹」）、`WelcomePane`、可拖拽折叠三栏 `PanelGroup`（`⌘B` / `⌘\` + 宽度/折叠 `localStorage` 持久化）

- [ ] **Step 1: 安装本切片依赖并验证编译链**
  - 在 `Cargo.toml` 添加 `ignore = "0.4"` 并在 `crates/core/Cargo.toml` 引用；在 `apps/desktop` 执行 `pnpm add react-resizable-panels @radix-ui/react-context-menu`。
  - Run: `cargo check --workspace && pnpm --filter @knote/desktop typecheck`
  - Expected: 依赖安装无冲突且基线编译通过。

- [ ] **Step 2: 编写 Rust 失败测试（过滤 `.omx`/构建目录、零自动升格、V1→V2 迁移、APFS NFC/NFD 最长前缀匹配与 Finder 外部失联）**
  - 在 `crates/core/tests/spaces_and_walk_filter.rs` 编写 5 条测试：
    1. `walk_filter_hides_omx_and_heavy_build_dirs_across_tree_and_index`：断言 `.omx/tmp/ch03_ocr.md` 和 `proj/node_modules/pkg/README.md` 不出现在 `vault.list_tree` 也不被 `graph.full_reindex` 检索命中；且 `show_dotfiles = true` 时仅 `SidebarTree` 可见 `.omx`，`IndexAndSleep` 仍排除。
    2. `project_list_does_not_auto_promote_unbound_top_level_dirs`：创建 `inbox/`、`未命名/`、`CSDN会议/` 后，`projects.list()` 返回空列表 `[]`。
    3. `v1_projects_yaml_migrates_cleanly_to_v2_and_deduplicates_apfs_unicode_paths`：写入旧格式 `projects: { foo: { repo_path: ..., allow_source_egress: false } }`，验证 `list()` 可读并填充 `repos[0]`；验证对同一目录的 NFD 与 NFC 路径重复调用 `upsert_space` 拒绝重复注册。
    4. `nested_special_folders_resolve_by_longest_prefix_match`：同时标记 `简历文档库` 与 `简历文档库/2026年11月FDE驻场项目`，断言 `space_for_path("简历文档库/2026年11月FDE驻场项目/note.md")` 返回子空间，而 `space_for_path("简历文档库/summary.md")` 返回父空间。
    5. `externally_moved_special_folder_surfaces_missing_without_crashing`：标记目录后在磁盘上移除该目录，断言 `projects.list()` 返回 `dir_status == SpaceDirStatus::Missing` 且不报错。

- [ ] **Step 3: 运行测试确认失败**
  - Run: `cargo test -p knote-core --test spaces_and_walk_filter`
  - Expected: FAIL（`walk_filter`、`upsert_space`、`dir_status` 尚未定义）。

- [ ] **Step 4: 实现 `VaultWalkFilter`、`VaultSettingsService` + `PathGuard` 动态规则、`EmbeddedRepoIndex` 骨架、V2 `ProjectRegistry` 与新路由/Tauri Commands**
  - 创建 `crates/core/src/policy/walk_filter.rs`：定义 `WalkPurpose::{SidebarTree, IndexAndSleep}` 与 `HEAVY_BUILD_DIRS` 常量，供 `VaultService::walk_dir`、`MarkdownGraphEngine::walk_for_index` 及 `notify` watcher 共同调用。
  - 将 `PathGuard` 的动态 `extra_deny` 与 `protected` 改为 `RwLock<Vec<PathBuf>>` 并实现 `update_dynamic_rules`；创建 `crates/core/src/policy/settings.rs` 实现 `VaultSettings` / `VaultSettingsService`（原子读写 `.agent-kb/settings.yaml` 并在 `CoreApp::build` 启动时自动合并环境变量与 `settings.yaml`）。
  - 创建 `crates/core/src/project/embedded_index.rs`：提供线程安全 `RwLock<Vec<String>>` 共享索引结构（Task 3 填充完整自动探测逻辑）。
  - 修改 `crates/core/src/proposal/types.rs` 与 `crates/core/src/project/registry.rs`：实现 V2 `ProjectsFile`/`SpaceEntry`/`RepoBindingEntry`（保留 V1 `#[serde(alias = "projects")]` 兼容）、删除 `list()` 与 `get()` 中自动扫描顶层目录逻辑、实现 `upsert_space`、`remove_space`、`space_for_path`（NFC + 小写最长前缀匹配）、`dir_status` 检测。
  - 更新 `crates/core/src/server/uds.rs` 与 `apps/desktop/src-tauri/src/lib.rs` 暴露 `space.upsert` / `space.remove`（仅 `HumanUI` 鉴权）；更新 `crates/core/tests/projects_egress_glossary.rs` 中依赖 V0.1 自动升格的旧断言。

- [ ] **Step 5: 运行 Rust 测试验证全绿**
  - Run: `cargo test -p knote-core`
  - Expected: PASS（含 `spaces_and_walk_filter` 及既有 `projects_egress_glossary` / `path_guard_and_vault` / `markdown_graph_fts`）。

- [ ] **Step 6: 实现前端单一 Obsidian 文件树、右键打标、三栏可拖拽折叠与干净冷启动**
  - 更新 `apps/desktop/src/lib/coreClient.ts`：对齐 V2 `ProjectManifest` 字段与 `upsertSpace` / `removeSpace` 方法。
  - 创建 `apps/desktop/src/components/FileContextMenu.tsx`（`@radix-ui/react-context-menu`）与 `apps/desktop/src/components/WelcomePane.tsx`。
  - 重构 `apps/desktop/src/components/Sidebar.tsx`：移除 5 分区与 `文档 N` / `代码仓 未绑` 伪行；渲染完整单一真实文件树 + 顶部 `全部文件 / ★沉淀空间 (N)` 0ms 筛选胶囊；特殊文件夹行尾仅显示蓝色 `★`（有仓时轻显 `N仓`，失联时显橙点）；接入右键「★ 设为特殊文件夹 / 取消特殊文件夹」。
  - 更新 `apps/desktop/src/components/AppShell.tsx`、`RightContextRail.tsx` 与 `apple.css`：
    - 使用 `react-resizable-panels` 重建三栏横向 `PanelGroup`（左栏 + 主区 + 右栏，拖过阈值自动折叠、宽度与折叠态按 `localStorage` 持久化、`⌘B` 折叠左栏、`⌘\` 折叠右栏）；
    - `activeProject` 改为**最长路径前缀匹配**；
    - 冷启动改为恢复按 Vault 隔离的 `localStorage` 多 Tab 列表，空态展示 `WelcomePane`（最近修改列表），绝不再按字母序盲开第一篇文件。

- [ ] **Step 7: 编写并运行真浏览器 Playwright E2E 曳光弹验收（含硬断言）**
  - 创建 `apps/desktop/e2e/obsidian-workbench.spec.ts`：启动真实 `knote serve` + Vite，挂载含 `.omx/tmp/ch03_ocr.md`、`inbox/`、`未命名/`、`2026网站复刻交接/`、`简历文档库/2026年11月FDE驻场项目/` 的临时 Vault：
    - 硬断言：0 非预期 4xx/5xx、可见 `<img>` 完整、Console 0 报错；
    - 断言侧栏**不出现** `.omx`、`学习/ 暂无资料`、`代码仓 未绑`，冷启动未误开 `ch03_ocr`；
    - 右键 `简历文档库/2026年11月FDE驻场项目` 点「设为特殊文件夹」→ 切到「★沉淀空间」筛选可见 → 刷新页面后仍持久化为特殊文件夹；
    - 拖拽右侧栏分隔条调宽、按 `⌘\` 折叠与展开、刷新后恢复面板状态。
  - 同步更新 `apps/desktop/e2e/tracer-bullet.spec.ts` 中依赖旧 5 分区或冷启动盲开首篇的选择器，确保既有回归同步跑绿。
  - Run: `cargo build -p knote-cli && pnpm --filter @knote/desktop exec playwright test e2e/obsidian-workbench.spec.ts e2e/tracer-bullet.spec.ts`
  - Expected: PASS，并边看截图确认 Apple 毛玻璃质感、文字不溢出、三栏分隔线克制自然（**HITL 暂停人工验收骨架**）。

- [ ] **Step 8: Commit**
  - `git add -A && git commit -m "feat(workbench): tracer bullet single Obsidian tree, explicit spaces V2, and resizable 3-pane layout"`

---

### Task 2: [HITL] 完整文件管理原语（新建文件夹/任意文本文件、内联与 H1 改名、拖拽移动修双链、macOS 废纸篓、Finder/默认应用）

**Depends on:** `[Task 1]` *(可与 Task 3 并行开发)*

**Files:**
- Modify: `Cargo.toml`, `crates/core/Cargo.toml`, `apps/desktop/src-tauri/Cargo.toml`, `apps/desktop/src-tauri/capabilities/default.json`, `apps/desktop/package.json`
- Modify: `crates/core/src/vault/service.rs`, `crates/core/src/vault/graph.rs`, `crates/core/src/proposal/service.rs`, `crates/core/src/project/registry.rs`, `crates/core/src/server/uds.rs`, `apps/desktop/src-tauri/src/lib.rs`
- Create: `apps/desktop/src/components/BinaryFileView.tsx`
- Modify: `apps/desktop/src/lib/coreClient.ts`, `apps/desktop/src/components/FileContextMenu.tsx`, `apps/desktop/src/components/Sidebar.tsx`, `apps/desktop/src/components/EditorPane.tsx`, `apps/desktop/src/components/AppShell.tsx`
- Test: `crates/core/tests/vault_file_ops.rs`, `apps/desktop/e2e/obsidian-workbench.spec.ts`

**Interfaces:**
- Consumes: Task 1 `VaultWalkFilter`, `VaultSettingsService`, `PathGuard::update_dynamic_rules`, `ProjectRegistry::list/upsert_space/remove_space`, `FileContextMenu`
- Produces:
  - `VaultService::create_folder(rel_dir: &str) -> CoreResult<String>`
  - `VaultService::create_file_human(rel_path: &str, content: &str) -> CoreResult<NoteDocument>`
  - `CoreApp::rename_or_move_human(from_rel: &str, to_rel: &str) -> CoreResult<MoveOpResult>`（`MoveOpResult { from, to, relinked_files, warnings, updated_spaces }`：自动重算非保护区 `[[wikilink]]`、跳过保护区反链并返告警、伴生录音联动、原子更新 `projects.yaml` 与 `settings.yaml` 的 `inbox_dir`/`protected_paths`；若移动内置 `notes/` 或 `private/` 则直接将其新路径写入 `VaultSettingsService` 并调用 `PathGuard::update_dynamic_rules` 即刻延续只读保护）
  - `CoreApp::trash_item_human(rel_path: &str) -> CoreResult<TrashOpResult>`（调用 `trash::delete`；若目标为已注册特殊文件夹同步清理 `projects.yaml`）
  - `vault_reveal_in_finder(path)` & `vault_open_external(path)`（Tauri `tauri-plugin-opener` + 安全 `PathGuard` 路径校验）
  - HTTP/Tauri IPC: `POST /api/v1/vault/folder`, `POST /api/v1/vault/file`, `POST /api/v1/vault/move`, `POST /api/v1/vault/trash`

- [ ] **Step 1: 安装依赖（`trash`、`tauri-plugin-opener`、`@tauri-apps/plugin-opener`）并配置 Capability**
  - 在 `Cargo.toml` 添加 `trash = "5"`，在 `crates/core/Cargo.toml` 引用 `trash.workspace = true`；在 `apps/desktop/src-tauri/Cargo.toml` 添加 `tauri-plugin-opener = "2"`，在 `apps/desktop/package.json` 添加 `@tauri-apps/plugin-opener`；在 `apps/desktop/src-tauri/capabilities/default.json` 追加 `"opener:default"` 并在 `src-tauri/src/lib.rs` 注册 `.plugin(tauri_plugin_opener::init())`。

- [ ] **Step 2: 编写 Rust 失败测试（创建、改名/移动自动修双链与清单同步、symlink/自嵌套防御、安全进废纸篓）**
  - 在 `crates/core/tests/vault_file_ops.rs` 编写 6 条测试：
    1. `create_folder_and_arbitrary_utf8_file_rejects_overwrite_and_hard_deny`
    2. `rename_note_relinks_backlinks_and_warns_without_editing_protected_zone`
    3. `move_special_folder_updates_projects_yaml_and_nested_subspaces_atomically`（含重命名内置 `notes/` 后自动写入 `.agent-kb/settings.yaml` `protected_paths` 并延续只读保护断言）
    4. `move_folder_rejects_self_nesting_existing_target_and_symlink_escape`（覆盖 Review Focus #2：`a -> a/b`、覆盖同名、symlink 指向 `秘钥存储/` 均拒绝）
    5. `trash_item_sends_to_trash_cleans_space_entry_and_blocks_vault_root_or_hard_deny`
    6. `non_human_caller_cannot_invoke_human_file_ops`（验证 UDS Agent Token 被 403 拒绝）

- [ ] **Step 3: 运行测试确认失败**
  - Run: `cargo test -p knote-core --test vault_file_ops`
  - Expected: FAIL。

- [ ] **Step 4: 实现 Rust 文件管理原语与路由/Tauri Commands**
  - 抽取 `ProposalService::prepare_move_and_relink` 中的双链扫描与改写核心为共享内部函数，供 `ProposalService` 与 `CoreApp::rename_or_move_human` 共用（避免逻辑复制）。
  - 在 `VaultService` 与 `CoreApp` 实现 `create_folder`、`create_file_human`、`rename_or_move_human`（支持文件与目录，含自嵌套校验 `to_canon.starts_with(from_canon)` 与防覆盖校验）、`trash_item_human`（`trash::delete` + 清理 `projects.yaml` 与索引）。
  - 在 `server/uds.rs`（严格要求 `AuthScope::Human`）与 `src-tauri/src/lib.rs` 暴露对应端点，并新增 `vault_reveal_in_finder` / `vault_open_external`（先经 `PathGuard::resolve_vault_path(..., AccessMode::Read)` 再调 `tauri_plugin_opener`）。

- [ ] **Step 5: 运行 Rust 测试验证全绿**
  - Run: `cargo test -p knote-core`
  - Expected: PASS。

- [ ] **Step 6: 前端接通完整文件树管理、H1 标题改名、二进制卡片与快捷键**
  - 补全 `FileContextMenu.tsx`（文件夹/文件/空白区完整菜单项：新建笔记、新建文件夹、新建文件… 自定义后缀、重命名、复制路径/`[[双链]]`、在 Finder 显示、默认应用打开、移入废纸篓红字二次确认；特殊文件夹移入废纸篓时明确提示将清理沉淀配置）。
  - 更新 `Sidebar.tsx`：顶部 `[+笔记]`、`[+文件夹]` 按钮、树节点内联重命名输入框、HTML5/Pointer 拖拽移动（放置目标蓝色高亮，禁止拖入自身子目录）。
  - 更新 `EditorPane.tsx`：H1 标题点击原地编辑重命名（失焦/`Enter` 调 `renameOrMove`，同步更新 Tab 与反链）。
  - 创建 `BinaryFileView.tsx` 并在 `AppShell.tsx` 为非文本/非图/非 PDF 文件渲染该卡片；接入快捷键 `⌘N`、`⌘⇧N`、`⌘W`；非 Tauri 浏览器态点击 Finder/默认应用给出友好提示。

- [ ] **Step 7: 扩展并运行 Playwright E2E 验证完整文件流**
  - 在 `apps/desktop/e2e/obsidian-workbench.spec.ts` 新增用例：顶栏一键建文件夹、右键建 `.md` 笔记与 `.json` 文件、点击 H1 标题改名验证指向它的笔记 `[[wikilink]]` 自动更新、拖拽笔记进目标目录确认持久化、移入废纸篓确认树中消失且特殊文件夹配置同步移除（0 4xx/5xx、0 Console 报错）。
  - Run: `cargo build -p knote-cli && pnpm --filter @knote/desktop exec playwright test e2e/obsidian-workbench.spec.ts`
  - Expected: PASS + **HITL 检查右键菜单与拖拽视觉微调**。

- [ ] **Step 8: Commit**
  - `git add -A && git commit -m "feat(files): add Obsidian-grade folder/file CRUD, drag-drop relink, macOS Trash, and opener integration"`

---

### Task 3: [AFK] 内外统一 0..N 代码仓（外部仓/非 Git 目录 + 自动发现内置 `.git` + 非 Human 隔离）

**Depends on:** `[Task 1]` *(可与 Task 2 并行开发)*

**Files:**
- Modify: `crates/core/src/project/embedded_index.rs`, `crates/core/src/project/registry.rs`
- Modify: `crates/core/src/policy/egress.rs`, `crates/core/src/vault/service.rs`, `crates/core/src/vault/graph.rs`, `crates/core/src/agent/registry.rs`, `crates/core/src/agent/mcp.rs`, `crates/core/src/proposal/types.rs`, `crates/core/src/proposal/service.rs`
- Modify: `crates/core/src/server/uds.rs`, `apps/desktop/src-tauri/src/lib.rs`
- Create: `apps/desktop/src/components/SpaceSettingsSheet.tsx`
- Modify: `apps/desktop/src/lib/coreClient.ts`, `apps/desktop/src/components/RightContextRail.tsx`, `apps/desktop/src/components/FileContextMenu.tsx`, `apps/desktop/src/components/AppShell.tsx`
- Delete (after migration): `apps/desktop/src/components/ProjectSettingsSheet.tsx`
- Test: `crates/core/tests/unified_repos_and_isolation.rs`, `crates/core/tests/projects_egress_glossary.rs`, `apps/desktop/e2e/projects-egress.spec.ts`

**Interfaces:**
- Consumes: Task 1 `VaultWalkFilter`, `EmbeddedRepoIndex`, V2 `ProjectsFile`
- Produces:
  - `RepoKind` (`External | Embedded`), `RepoStatus` (`Connected | DirectoryConnected | Missing | Unbound`)
  - `RepoManifest` (`id, kind, path, label, status, auto_detected, allow_source_egress, focus_paths`)
  - `ProjectRegistry::bind_repo(caller, req)`, `unbind_repo(caller, space_id, repo_id)`, `set_embedded_code_dir(caller, space_id, rel_dir, enabled)`, `refresh_embedded_index()`
  - `ProjectRegistry::git_summary(id, repo_id: Option<&str>, since: Option<&str>)`, `list_repo_tree(id, repo_id: Option<&str>, dir: Option<&str>)`, `read_repo_file(id, repo_id: Option<&str>, rel_path: &str)`
  - `EmbeddedRepoIndex::is_in_embedded_repo(rel: &str) -> Option<EmbeddedRepoRef>`（供 `VaultService`/`MarkdownGraphEngine`/`ToolRegistry`/`ProposalService`/`AgentRuntime` 共享查询）
  - `NoteDocument` 新增 `in_embedded_repo: bool`（供 Task 5 编辑器自动关闭内置仓自动保存与 Agent 屏蔽自动上下文！）

- [ ] **Step 1: 编写 Rust 失败测试（多仓、非 Git 目录 `DirectoryConnected`、自动发现内置 `.git`、非 Human/MCP `vault.*` 硬隔离、`ignore` 过滤与防写）**
  - 在 `crates/core/tests/unified_repos_and_isolation.rs` 编写 7 条测试：
    1. `space_supports_zero_one_and_multiple_external_repos_with_independent_egress`
    2. `non_git_external_and_manual_embedded_dirs_return_directory_connected_and_respect_ignore`
    3. `embedded_git_subdir_auto_detected_up_to_depth_3_and_can_be_ignored`
    4. `embedded_repo_files_including_readme_excluded_from_fts5_and_blocked_for_non_human_vault_tools`（覆盖 MCP 与 `InteractiveAgent` 经 `vault.read_note`/`vault.search`/`vault.list_tree`/`vault.create_note` 均被拦截，必须走 `project.read_repo_file` 受 `allow_source_egress` 控制）
    5. `human_ui_can_read_embedded_repo_note_with_in_embedded_repo_flag_true`
    6. `embedded_repo_rejects_hard_deny_protected_and_symlink_escapes`（覆盖 Review Focus #1 & #2：NFD/NFC 与 symlink 指向 `秘钥存储`）
    7. `proposal_project_bind_v2_allowed_for_interactive_agent_and_denied_for_sleep_agent`

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p knote-core --test unified_repos_and_isolation`
  - Expected: FAIL。

- [ ] **Step 3: 实现统一多仓模型、`EmbeddedRepoIndex` 全链路接入与 `ignore` 仓遍历**
  - 完善 `EmbeddedRepoIndex`：当 `ProjectRegistry` 加载或修改 `projects.yaml`（以及启动/刷新树）时，同步计算所有活跃特殊文件夹下的内置代码仓规范相对路径（自动探测深度 ≤3 的 `.git` 子目录 + 手动标记 `kind: embedded` 排除 `ignored_embedded_repos`），并写入 `RwLock`。
  - 在 `ProjectRegistry` 实现多仓 CRUD（`bind_repo`/`unbind_repo`/`set_embedded_code_dir`）、`RepoStatus::DirectoryConnected`、`focus_paths` 引导元数据、`ignore::WalkBuilder` 遍历仓树（叠加 `HEAVY_BUILD_DIRS` 硬屏蔽）、可选 `repo_id` 路由。
  - 在 `VaultService::read_note_for_caller(caller, rel)`、`ToolRegistry`（MCP 与内置 Agent 共用）、`MarkdownGraphEngine::walk_for_index`、`ProposalService::create` 中硬接入 `EmbeddedRepoIndex`：内置代码仓文件不进 FTS5 索引、非 Human 禁读禁写，Human 读出携带 `in_embedded_repo: true`。
  - 升级 `ProposalOp::ProjectBind` 支持可选 `repo_id`/`vault_dir` 并更新 `crates/core/tests/projects_egress_glossary.rs` 中旧 `NotGitRepo` 预期为 `DirectoryConnected`。

- [ ] **Step 4: 运行全部 Rust Core & CLI 测试验证通过**
  - Run: `cargo test --workspace`
  - Expected: PASS。

- [ ] **Step 5: 前端实现 `SpaceSettingsSheet.tsx`、多仓右侧栏与右键「关联代码仓 / 标为本地代码目录」**
  - 创建 `SpaceSettingsSheet.tsx`：无需手填 ID/目录（直接绑定在当前文件夹上），支持增删 0..N 个外部仓/目录（原生目录选择器）、管理自动发现的内置 `.git` 子仓、按仓开关 `allow_source_egress` 与编辑 `focus_paths`、设置 `wiki_page` 与 `sleep_enabled`。
  - 更新 `RightContextRail.tsx`：展示当前沉淀空间的全部外部+内置代码仓（分别带「外部只读 / 本地内置」与「Git / 目录」标签、分支与最近提交、独立源码出站开关、`+ 关联代码仓` 按钮）；在普通文件夹时仅展示极轻单行提示。
  - 在 `FileContextMenu.tsx` 接入「关联代码仓…」及特殊文件夹子目录上的「标为/取消本地代码目录」；删除旧 `ProjectSettingsSheet.tsx`。

- [ ] **Step 6: 更新并运行 `e2e/projects-egress.spec.ts` 真浏览器验收**
  - 覆盖：无代码仓特殊文件夹不显噪音、右键关联 2 个外部仓（1 Git + 1 非 Git 目录）+ 自动识别 1 个内置 `.git` 子仓（含 `node_modules` 不卡顿不进检索）、独立切换源码出站开关并刷新持久化（0 4xx/5xx、0 Console 报错）。
  - Run: `cargo build -p knote-cli && pnpm --filter @knote/desktop exec playwright test e2e/projects-egress.spec.ts`
  - Expected: PASS。

- [ ] **Step 7: Commit**
  - `git add -A && git commit -m "feat(repos): unify 0..N external and auto-detected embedded code repos with non-human isolation"`

---

### Task 4: [AFK] 睡眠巩固白名单重构、每空间独立游标与 Rust 硬 ACL

**Depends on:** `[Task 1, Task 3]` *(可与 Task 5 并行开发)*

**Files:**
- Modify: `crates/core/src/agent/sleep.rs`, `crates/core/src/agent/runtime.rs`, `crates/core/src/proposal/service.rs`, `crates/core/src/agent/registry.rs`, `crates/core/src/server/uds.rs`, `apps/desktop/src-tauri/src/lib.rs`
- Modify: `apps/desktop/src/lib/coreClient.ts`, `apps/desktop/src/components/FileContextMenu.tsx`, `apps/desktop/src/components/CaptureModal.tsx`
- Test: `crates/core/tests/sleep_whitelist_and_acl.rs`, `crates/core/tests/mcp_agent_sleep_memsearch.rs`, `apps/desktop/e2e/agent-sleep.spec.ts`

**Interfaces:**
- Consumes: Task 1 V2 `ProjectRegistry` & `VaultSettingsService` (`inbox_dir`), Task 3 `EmbeddedRepoIndex` & 0..N `repos`
- Produces:
  - `SleepCursor { last_consolidated_at_ms: u64, last_consolidated_path: Option<String> }`
  - `SleepState` 新增 `space_cursors: BTreeMap<String, SleepCursor>`, `inbox_cursor: Option<SleepCursor>`
  - `SleepScheduler::init_space_cursor_now(space_id: &str)`（首次打标自动写入 `now_ms`）, `reset_space_cursor_for_backfill(space_id: &str)` + `run_once(scope, dry_run, trigger)`
  - HTTP/Tauri IPC: `POST /api/v1/spaces/{id}/backfill-sleep` (`space_backfill_sleep`)
  - 硬强制 `SleepAgent` ACL 守卫（供 `AgentRuntime::execute_guarded_tool` 与 `ProposalService::validate_sleep_agent_op` 共享调用）

- [ ] **Step 1: 编写 Rust 失败测试（白名单、嵌套剪枝、每空间游标与首次 `now_ms`、单空间回扫、`inbox_dir` 分拣与 Rust 硬 ACL）**
  - 在 `crates/core/tests/sleep_whitelist_and_acl.rs` 编写 7 条测试：
    1. `sleep_scans_only_enabled_special_folders_ignoring_ordinary_and_omx`（含 0 特殊文件夹返回友好空报告）
    2. `sleep_prunes_nested_child_special_folder_whether_child_enabled_or_disabled`
    3. `sleep_prunes_embedded_code_repo_markdown_and_fetches_multi_repo_git_metadata`
    4. `sleep_respects_protected_paths_even_inside_marked_special_folder`
    5. `first_time_marked_folder_defaults_cursor_to_now_and_backfill_rescans_only_that_space`（验证历史老文档首跑不扫，点回扫后仅推进该空间游标且不扰动兄弟空间，以及 `dir_status: missing` 空间被优雅跳过）
    6. `sleep_agent_hard_acl_confines_reads_and_blocks_inbox_wiki_synthesis_or_project_bind`（验证 Rust 层硬拒绝 `SleepAgent` 读未标记目录、用 `inbox_dir` 做 `wiki/` `source_refs`、对非 `inbox_dir` 发起 `MoveAndRelink`、或发起 `ProjectBind`）
    7. `inbox_dir_triage_allows_move_and_relink_into_registered_space_only`

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p knote-core --test sleep_whitelist_and_acl`
  - Expected: FAIL。

- [ ] **Step 3: 重构 `SleepScheduler`、Rust 硬 ACL 与 `CaptureModal` 兜底目标**
  - 更新 `crates/core/src/agent/sleep.rs`：实现 `space_cursors` + `inbox_cursor` 持久化与单空间游标推进、白名单扫描 + 子特殊文件夹与内置代码仓剪枝 + 多仓 `git_summary` 拉取 + 可选 `inbox_dir` 独立 Prompt 分区 + `init_space_cursor_now`（由 `ProjectRegistry::upsert_space` 首次注册时触发）与 `backfill_space`。
  - 更新 `crates/core/src/agent/runtime.rs`（`execute_guarded_tool`）与 `crates/core/src/proposal/service.rs`（`validate_sleep_agent_op`）：基于实时 `ProjectRegistry` + `EmbeddedRepoIndex` + `inbox_dir` 在 Rust 代码层硬拦截 `SleepAgent` 全部越界读与提案。
  - 更新 `crates/core/tests/mcp_agent_sleep_memsearch.rs` 适配显式空间注册。
  - 前端在 `FileContextMenu.tsx` 为特殊文件夹接上「全量沉淀该空间（回扫历史）」；改造 `CaptureModal.tsx` 目标目录选择器为「★ 特殊文件夹 → 收件箱（默认兜底）→ 当前目录/任意 Vault 目录」，彻底移除无项目阻塞。

- [ ] **Step 4: 运行 Rust 测试与 Playwright `e2e/agent-sleep.spec.ts`**
  - Run: `cargo test --workspace && cargo build -p knote-cli && pnpm --filter @knote/desktop exec playwright test e2e/agent-sleep.spec.ts`
  - Expected: PASS。

- [ ] **Step 5: Commit**
  - `git add -A && git commit -m "feat(sleep): switch to whitelist per-space cursors, backfill, and Rust-enforced SleepAgent ACL"`

---

### Task 5: [HITL] 编辑器与工作台体验升级（自动保存 + 内置仓手动保存、顶栏减负、`⌘F`、多语言高亮、大纲、Agent 上下文与会话切换）

**Depends on:** `[Task 1, Task 3]` *(可与 Task 4 并行开发)*

**Files:**
- Modify: `apps/desktop/package.json`
- Create: `apps/desktop/src/components/OutlinePanel.tsx`, `apps/desktop/src/lib/preferences.ts`
- Modify: `apps/desktop/src/components/EditorPane.tsx`, `apps/desktop/src/components/AppShell.tsx`, `apps/desktop/src/components/Sidebar.tsx`, `apps/desktop/src/components/RightContextRail.tsx`, `apps/desktop/src/components/AgentChatPanel.tsx`, `apps/desktop/src/styles/apple.css`
- Test: `apps/desktop/src/lib/preferences.test.ts`, `apps/desktop/e2e/editor-obsidian.spec.ts`, `apps/desktop/e2e/obsidian-workbench.spec.ts`

**Interfaces:**
- Consumes: Task 1 3-pane `AppShell`, Task 3 `NoteDocument.in_embedded_repo` & multi-repo `ProjectManifest`
- Produces:
  - `EditorPreferences` (`theme, fontSize, lineHeight, maxWidthCh, autoSaveEnabled, autoSaveDelayMs, showTechMeta`) + `loadPreferences()` / `applyPreferencesToDom()`（供 Task 6 设置中心读写并持久化）
  - `OutlinePanel`（解析 Markdown H1–H6 标题行号并通过回调平滑滚动到 CM6 对应行）
  - `EditorPane` 暴露 `scrollToLine` ref 句柄、支持动态 `@codemirror/language-data` 按扩展名切换语法、`@codemirror/search`（`⌘F`/`⌥⌘F`）、`in_embedded_repo` 自动关闭自动保存横幅
  - `AgentChatPanel` 接收 `activeNotePath`, `activeNoteProtected`, `activeNoteInEmbeddedRepo`, `activeSpace` 驱动自动上下文胶囊与历史会话列表

- [ ] **Step 1: 安装 `@codemirror/language-data` 与 `@codemirror/search`**
  - Run: `pnpm --filter @knote/desktop add @codemirror/language-data @codemirror/search && pnpm --filter @knote/desktop typecheck`
  - Expected: 安装与类型检查通过。

- [ ] **Step 2: 实现自动保存（含内置仓豁免与 409 冲突暂停）+ `EditorPane` 升级**
  - 在 `apps/desktop/src/lib/preferences.ts` 定义 `EditorPreferences` 默认值（`autoSaveEnabled: true`, `autoSaveDelayMs: 1500`, `showTechMeta: false` 等）及 DOM CSS 变量应用。
  - 在 `AppShell.tsx` 实现 1.5s 防抖自动保存 + 窗口 `blur` 落盘，**满足两项硬边界（Review Focus #3）**：
    1. 当 `activeDoc.in_embedded_repo === true` 时禁用防抖与 `blur` 自动保存（仅手动 `⌘S` 落盘；切 Tab 时如有未保存修改弹轻量确认提示「保存并切换 / 放弃修改 / 取消」）；
    2. 当 `saveBadge === 'conflict'` 时立即停止自动保存定时器，防止 409 死循环。
  - 在 `EditorPane.tsx` 接入 `@codemirror/search`（Apple 风格亮/暗样式）与 `@codemirror/language-data`（Markdown 内嵌代码块高亮 + 非 Markdown UTF-8 文件按扩展名懒加载对应语言）、默认隐藏 `#sha256` 与 `LF`（由 `showTechMeta` 控制）、内置仓顶部轻提示「本地代码仓 · 仅手动保存 · Agent 只读」。

- [ ] **Step 3: 顶栏减负、可点击折叠面包屑、右侧大纲与 Agent 上下文/会话切换**
  - 重构 `AppShell.tsx` 顶栏：把设置齿轮与主题按钮移入 `Sidebar.tsx` 底栏；把大号 `保存 ⌘S` 缩成极轻保存状态指示；面包屑中间层超 3 级自动折叠为 `…`，点击父目录在左侧树展开定位；补充 `⌘P`（同 `⌘K`）与 `⌘,` 快捷键占位。
  - 创建 `OutlinePanel.tsx` 接入 `RightContextRail.tsx` 关联 Tab 顶部（点击标题精准滚动定位 CM6 行）。
  - 升级 `AgentChatPanel.tsx`：顶部增加「历史会话」下拉（拉取 `coreClient.listAgentSessions()`）+ `新对话` 按钮，持久化 `sessionId` 到按 Vault 区分的 `localStorage`；输入框上方默认自动附带当前普通笔记/沉淀空间可移除胶囊，**硬屏蔽** `readonly_protected` 笔记与 `in_embedded_repo && !repo.allow_source_egress` 文件不被自动带入。

- [ ] **Step 4: 扩展并运行 Playwright E2E 验证全部工作台体验升级**
  - 在 `e2e/obsidian-workbench.spec.ts` 与 `e2e/editor-obsidian.spec.ts` 验证：
    - 普通笔记输入后不按 `⌘S` 等待自动保存 → 刷新页面内容完整持久化；
    - 外部改写磁盘制造 409 冲突 → 自动保存暂停且横幅出现、0 死循环请求；
    - 打开内置代码仓 `.ts` 文件 → 显示语法高亮与「本地代码仓 · 仅手动保存」提示，输入后等待 2s 磁盘内容未自动覆写，按 `⌘S` 后落盘；
    - 按 `⌘F` 页内查找命中高亮、点击右侧大纲标题跳转、打开 Agent Tab 验证普通笔记自动带入胶囊而保护区/未授权内置仓绝不自动带入且历史会话刷新可切换。
  - Run: `pnpm --filter @knote/desktop exec playwright test e2e/editor-obsidian.spec.ts e2e/obsidian-workbench.spec.ts`
  - Expected: PASS + **HITL 边看边改核验视觉留白与顶栏舒展度**。

- [ ] **Step 5: Commit**
  - `git add -A && git commit -m "feat(editor): add debounced auto-save, CM6 search/languages, outline, decluttered toolbar, and Agent context/sessions"`

---

### Task 6: [HITL] Obsidian 级设置中心（`⌘,`）、热刷新保护区与安全多库切换（`vaults/<hash>/` 隔离）

**Depends on:** `[Task 1, Task 2, Task 4, Task 5]`

**Files:**
- Modify: `crates/core/src/policy/settings.rs`（扩展 `AppConfigStore` 与 `vault_runtime_dir`）
- Create: `crates/core/src/host.rs`
- Modify: `crates/core/src/lib.rs`, `crates/core/src/server/uds.rs`, `crates/cli/src/main.rs`, `apps/desktop/src-tauri/src/lib.rs`
- Modify: `apps/desktop/src/lib/coreClient.ts`, `apps/desktop/src/components/SettingsModal.tsx`, `apps/desktop/src/components/Sidebar.tsx`, `apps/desktop/src/components/FileContextMenu.tsx`, `apps/desktop/src/components/AppShell.tsx`, `apps/desktop/src/styles/apple.css`
- Modify: `docs/TRUTH.md`（收尾清理 §4 已对齐条目）
- Test: `crates/core/tests/settings_and_vault_switch.rs`, `apps/desktop/e2e/obsidian-workbench.spec.ts`

**Interfaces:**
- Consumes: Task 1 `VaultSettingsService` & `PathGuard::update_dynamic_rules`, Task 2–5 全部后端服务与前端 `EditorPreferences`
- Produces:
  - `AppConfig` (`active_vault_root, recent_vaults, ui_preferences`) 与 `AppConfigStore`（`app-config.json`）+ `vault_runtime_dir(base_runtime_dir, canonical_vault_root) -> PathBuf`（`vaults/<sha256_prefix16>/` 隔离 + 单库旧文件幂等迁移）
  - `CoreHost::switch_vault(new_vault_root: PathBuf) -> CoreResult<VaultSwitchResult>`（录音态硬拒绝、停旧 Watcher、热切 `CoreApp`、启新 Watcher、广播 `VaultSwitched`）
  - HTTP/Tauri IPC: `GET/PUT /api/v1/settings/vault`, `GET/PUT /api/v1/settings/app`, `POST /api/v1/app/switch-vault`（全限 `HumanUI`）

- [ ] **Step 1: 编写 Rust 失败测试（`settings.yaml` 热刷新 `PathGuard`、每库隔离目录、录音态拒绝切库与正常切库无泄漏）**
  - 在 `crates/core/tests/settings_and_vault_switch.rs` 编写 5 条测试：
    1. `vault_settings_updates_path_guard_live_without_restart_and_blocks_agents`（动态追加保护路径后 `InteractiveAgent` 立即被拒，移除后恢复；内置 `notes/`/`秘钥存储/` 永不可移除）
    2. `vault_runtime_dir_isolates_proposals_sleep_and_shadow_db_per_vault`（含旧单库根目录数据幂等迁移验证）
    3. `switch_vault_rejected_while_recording_active`（覆盖 Review Focus #5）
    4. `switch_vault_hot_swaps_core_watcher_and_returns_zero_stale_data_from_previous_vault`（覆盖 Review Focus #5）
    5. `env_knote_vault_root_takes_precedence_over_app_config_for_deterministic_tests`

- [ ] **Step 2: 运行测试确认失败**
  - Run: `cargo test -p knote-core --test settings_and_vault_switch`
  - Expected: FAIL。

- [ ] **Step 3: 实现 `AppConfigStore`、每库隔离与 `CoreHost` 安全切库，并暴露 Settings/App 端点**
  - 在 `crates/core/src/policy/settings.rs` 补充 `AppConfigStore`（`app-config.json`）与 `vault_runtime_dir`（`vaults/<sha256_prefix16>/` 隔离与首次单库迁移）。
  - 实现 `crates/core/src/host.rs`（`CoreHost`）：封装 `Arc<RwLock<ActiveCore>>` 供 `server/uds.rs` 与 `src-tauri/src/lib.rs` 共享，支持 `switch_vault`（先校验 `recording_state == Idle`、停旧 Watcher、以目标库初始化隔离 `CoreApp` 与新 Watcher、更新 `app-config.json` 最近库列表并广播 `VaultSwitched`）。
  - 在 `server/uds.rs` 与 `src-tauri/src/lib.rs` 暴露 `GET/PUT /api/v1/settings/vault`、`GET/PUT /api/v1/settings/app`、`POST /api/v1/app/switch-vault`（严格 `HumanUI` 鉴权）。

- [ ] **Step 4: 运行全部 Rust 工作空间测试验证通过**
  - Run: `cargo test --workspace`
  - Expected: PASS。

- [ ] **Step 5: 重建 Obsidian 级双组设置中心（`⌘,`）与侧栏库切换/右键策略入口**
  - 重构 `SettingsModal.tsx` 为双组左侧导航（**工作台**：常规与库 / 外观与编辑器 / 文件与安全保护 / 沉淀空间与睡眠；**AI 与集成**：LLM 模型 / ASR 语音 / 索引外挂 / MCP 与快捷键速查），补全 `⌘,` 快捷键与实时保存反馈。
  - 在 `Sidebar.tsx` 顶部 Vault 名称接通「最近库快捷切换 + 打开其他 Vault…」下拉；在 `FileContextMenu.tsx` 接通「设为/取消收件箱」与「设为/取消只读保护区」（内置默认项标锁禁删）。
  - 在 `AppShell.tsx` 响应 `VaultSwitched` 事件：切库前先落盘当前普通笔记脏稿、切库后清空旧状态并加载目标库树、空间、提案与专属 Tab 历史。

- [ ] **Step 6: 编写并运行全量 Playwright E2E 回归 + UI 交互验收（`/interrupt-ui` & `/break-ui`）+ 收尾同步 `docs/TRUTH.md`**
  - 在 `e2e/obsidian-workbench.spec.ts` 新增用例：按 `⌘,` 打开设置中心 → 修改字号/行宽即时生效且刷新保留 → 添加自定义只读保护目录后左侧树即刻出现锁图标 → 查看沉淀空间总览并重定位一个模拟失联目录 → 切换至第二个临时 Vault B 确认零泄漏 Vault A 笔记/空间/提案，再切回 Vault A 确认原有 Tab 恢复。
  - 跑全套验证：`cargo test --workspace && pnpm --filter @knote/desktop build && cargo build -p knote-cli && pnpm --filter @knote/desktop test:e2e`（全部 E2E 通过，0 非预期 4xx/5xx、媒体 DOM 完整、Console 0 报错）。
  - 代码与真相完全对齐后，按 `living-truth` 动作 4 清理 `docs/TRUTH.md` §4 中已完成的待清理条目并与最终收尾改动一同提交。

- [ ] **Step 7: Commit**
  - `git add -A && git commit -m "feat(settings): add Obsidian settings center, live protected paths, and isolated multi-vault switching"`
