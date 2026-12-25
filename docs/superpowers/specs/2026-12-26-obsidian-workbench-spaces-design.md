# Knote V0.2（阶段 1）设计文档：Obsidian 级工作台、特殊文件夹模型与统一代码仓

- **日期**：2026-12-26
- **状态**：已批准（Approved — 进入 `writing-plans` 实施规划）
- **关联真相源**：`docs/TRUTH.md`（批准后同步更新 `docs/TRUTH.md` 并单独提交 `docs(truth):`）
- **前置/后续分期**：
  - **阶段 1（本文档）**：Obsidian 级文件树与文件管理、特殊文件夹（沉淀空间）模型、内外统一多代码仓、睡眠巩固白名单重构、左右可拖拽折叠分栏、编辑器与工作台体验债清零、Obsidian 级设置中心。
  - **阶段 2（下一份独立设计稿）**：录音/导豆包元数据渐进校准（`occurred_at` 实际发生时间、导入时与事后批量改说话人、路人/噪音忽略过滤、`说话人 1` 禁入全局术语表）。

---

## 1. 意图与背景（Why）

将真实已有知识库（如 `LEO_NOTE`）挂载进 Knote V0.1 后，暴露出四类根源性体验摩擦：

1. **强行模板化破坏了真实目录心智**：`ProjectRegistry::list()` 自动将所有非保留顶层目录升格为“项目”，`Sidebar.tsx` 写死 5 个固定板块，导致 `inbox`、`未命名`、`CSDN会议` 全挂着刺眼的 `文档 0` 与 `代码仓 未绑`，空 `学习/` 板块白占位置，而深层项目目录（如 `简历文档库/2026年11月FDE驻场项目`）反而无法被识别。
2. **睡眠巩固信噪比失控与点目录泄漏**：`SleepScheduler` 采用全库黑名单扫描，且 `VaultService::walk_dir` 未屏蔽 `.omx` 等隐藏点目录，导致临时 OCR 脏稿（`.omx/tmp/.../ch03_ocr.md`）不仅在冷启动被自动打开，还会被卷入睡眠任务浪费 Token 与配额。
3. **代码仓绑定僵硬且排斥内置代码**：现行绑定弹窗要求手填 `项目 ID / Vault 目录 / 外部路径` 且强制 1 对 1 外部路径，既不支持 0 代码仓的纯文档项目与多仓项目，也一刀切拒绝直接放在项目文件夹内部的本地代码仓。
4. **日常工作台基础能力欠账**：缺少 Obsidian 级文件管理（新建文件夹/笔记/文本文件、右键菜单、拖拽移动并修双链、移入废纸篓、Finder 显示/默认应用打开）、左右栏固定像素不可拖拽调宽、缺少自动保存与 `⌘F` 页内查找、顶栏过挤、换库与保护区设置还停留在环境变量层。

**核心目标**：让 Knote 在日常使用中拥有**原生 Obsidian + Apple 级低摩擦文件管理与可定制布局**，同时把「人类自然整理的树状文件夹」直接变成 AI 睡眠沉淀与多代码仓关联的清晰边界——**尽量降低人的操心成本，最大化沉淀信噪比与安全确定性**。

---

## 2. 目标、非目标与反目标

### 目标（Goals）
1. **Obsidian 级单一真实文件树**：所有目录默认都是干净的普通文件夹；默认隐藏 `.omx` 等点目录与重型构建产物；支持一键新建笔记/文件夹、右键完整文件操作、树内拖拽移动并自动维护全库 `[[wikilink]]`、安全移入 macOS 废纸篓。
2. **显式「特殊文件夹（沉淀空间）」模型**：任意层级的文件夹均可通过右键设为/取消特殊文件夹；嵌套时按**最近祖先归属**，绝不重复扫描；侧栏通过顶部轻量筛选（`全部文件 / ★沉淀空间`）快速聚焦，绝不把目录从主树抠走或渲染 `代码仓 未绑` 占位行。
3. **内外统一 0..N 代码仓**：特殊文件夹可关联 0 个、1 个或多个外部代码仓/目录；同时自动识别位于该特殊文件夹内部的 `.git` 本地代码子仓（或右键手动标记代码目录），统一套用只读保护、`ignore` 构建目录过滤与按仓独立的 `metadata_only` 默认出站门禁。
4. **睡眠巩固切换为白名单模式**：深度 Wiki 沉淀、术语提炼与代码对照**仅扫描启用了睡眠的特殊文件夹**；可选配置单个收件箱目录（如 `inbox/`）仅做轻量归类分拣（`move_and_relink` 提案）；硬禁区与只读保护区安全优先级始终高于特殊文件夹标记。
5. **可拖拽折叠三栏 + 工作台基础体验闭环**：引入 6 个聚焦开源轮子，实现左右栏与分屏平滑拖拽调宽及阈值折叠持久化、1.5s 防抖自动保存、顶栏减负、可点击标题内联重命名、`⌘F` 文内查找替换、右侧大纲、非 Markdown 纯文本语法高亮、冷启动多 Tab 恢复、Agent 当前上下文胶囊与历史会话切换、补齐 macOS/Obsidian 快捷键。
6. **Obsidian 级设置中心（`⌘,`）**：可视化切换 Vault（含最近库）、配置外观与编辑器参数、可视化增删只读保护区与硬禁区、统一管理所有特殊文件夹与睡眠策略，并保留整合现有 LLM / ASR / 索引 / MCP 设置。

### 非目标（Non-Goals）
- 不实现阶段 2 的录音/导豆包 `occurred_at` 与说话人批量改名/噪音过滤（留待阶段 2 独立设计与实现）。
- 不在 Knote 内置 `.docx` / `.xlsx` / `.pptx` / `.canvas` 等复杂二进制或白板编辑器（二进制文件提供预览卡片 + 一键用系统默认应用打开 / Finder 显示）。
- 不引入 2D/3D 关系图谱、Obsidian JS 插件加载器或自定义 CSS 主题市场（延续 `docs/TRUTH.md` §3 约束）。
- 不支持将散落在硬盘各处的无上下文零散单文件直接作为独立代码仓挂载（仍以代码仓/代码目录为绑定单元，通过可选 `focus_paths` 聚焦仓内重点子目录或文件）。

### 反目标（Anti-Goals — 技术上跑通也算失败的情况）
- **侧栏再次出现伪节点噪音**：未绑代码仓的文件夹仍占行显示 `代码仓 未绑`，或空目录模板硬占侧栏。
- **内置代码仓拖垮工作台**：把带 `node_modules/`、`target/`、`.venv/` 的前端或 Rust 仓放进特殊文件夹后，侧栏卡顿、文件监听器爆事件、或第三方依赖 `README.md` 混入全文检索与睡眠沉淀。
- **安全边界倒退**：任何特殊文件夹标记、内置代码仓识别、或 UI 保护区编辑允许 `InteractiveAgent` / `SleepAgent` 绕过 `PathGuard`、修改 `.agent-kb/*.yaml`、修改内置代码仓源码、或将带锁保护区/未授权源码静默发往云端 LLM。
- **误删不可逆**：文件树删除操作绕过 macOS 废纸篓执行永久硬删除。

---

## 3. 架构方案对比与选型（Approaches）

### 3.1 特殊文件夹配置存储与侧栏架构

淘汰方案：在现有“5 分区侧栏 + 强制填表弹窗”上打补丁——数据结构与交互心智双重拧巴，越改债务越重，直接放弃。

| 维度 | 方案 A（已选）：集中清单 `.agent-kb/projects.yaml`（V2） + 单一真树（顶部筛选） | 方案 B（否决）：每个文件夹内落盘 `.knote-space.yaml` + 双段式侧栏 |
|---|---|---|
| 配置存放 | 升级 `.agent-kb/projects.yaml` 为单文件真相源（兼容 V1 字段），HumanUI 独占写入 | 在每个特殊文件夹内写局部隐藏文件 |
| Vault 洁净度 | 业务目录 0 隐藏文件污染 | 业务文件夹里四处散落 `.knote-space.yaml` |
| 安全 ACL 边界 | 天然延续 `docs/TRUTH.md` 单 Owner 门禁，Agent 绝无权写 `.agent-kb/` | `InteractiveAgent` 有权在普通目录建文件，需全链路特判拦截防止提示词注入改出站开关 |
| 外部改名韧性 | Knote 内改名/移动原子联动更新；仅在 Finder 外部改名时标为失联并支持 1 键重定位 | Finder 外部改名天然跟随，但启动需扫描全库才能找齐所有特殊文件夹 |
| 侧栏视觉 | 单一真实目录树 + 顶部 `全部文件 / ★沉淀空间` 一键筛选，零重复 | 同一文件夹在顶部快捷区和主树重复出现两次 |

**拍板结论**：采纳 **方案 A**。纯 Markdown 目录洁净度、单 Owner 安全边界与极简单一文件树收益远大于“仅在 Finder 外部改名需一键重定位”的小代价。

### 3.2 开源轮子选型（不重造轮子，也不整包魔改仿品）

不 Fork 完整开源 Obsidian 仿品（如 `Tolaria`/`KbWrite`/`Mdit`/`Flint`），因其块编辑器与非 Agent-Native 底座会破坏 Knote 现有的 CM6 Live Preview、音频时间轴、Rust 单宿主、双轴安全与红绿 Diff 提案闭环。按需引入 **6 个聚焦成熟库**：

| 能力 | 选用库 | 选择理由 | 淘汰替代品及原因 |
|---|---|---|---|
| 三栏/分屏拖拽调宽与折叠 | `react-resizable-panels` | React 19 原生兼容、支持拖过阈值自动折叠、ref 控制与宽度持久化、零侵入 Apple 样式 | 淘汰 `Allotment`（强绑定 VS Code CSS）；淘汰手写 `pointermove`（边界与恢复逻辑脆弱） |
| 文件树右键菜单 | `@radix-ui/react-context-menu` | 视口防裁切、嵌套子菜单、键盘无障碍、支持图标/红字危险项，且浏览器开发态与 Playwright E2E 可完整自动化测试 | 淘汰 Tauri 原生 `NSMenu`（无自定义图标/样式且脱离 DOM 难以 E2E 回归）；淘汰 `@base-ui/react`（ContextMenu 原语成熟度不足） |
| 安全移入废纸篓 | Rust `trash` (v5) | 直接调用 macOS 原生 Trash API，支持目录递归安全移入 `~/.Trash` | 绝不使用 `fs::remove_dir_all` 永久硬删 |
| 工业级目录与 `.gitignore` 过滤 | Rust `ignore` (v0.4) | `ripgrep` 底层库，原生解析嵌套 `.gitignore` 与隐藏目录过滤，防止内置代码仓构建产物卡死工作台 | 淘汰手写遍历黑名单（跨生态构建目录维护不全） |
| 多文本语法高亮与页内查找 | `@codemirror/language-data` + `@codemirror/search` | CM6 官方按需懒加载语言包 + 标准 `⌘F` / `⌥⌘F` 查找替换，不撑大首包 | 淘汰 Monaco（包体巨大且破坏现有 CM6 插件生态） |
| Finder 显示与默认应用打开 | `tauri-plugin-opener` + `@tauri-apps/plugin-opener` | Tauri v2 官方插件，提供 `revealItemInDir` 与 `openPath`，受 Capabilities 管控 | 淘汰裸拼 `Command::new("open")`（命令注入与沙盒风险） |

文件树本体不引入 `react-arborist`（在 React 19 下外层容器封装较死，与 Radix ContextMenu、Apple 毛玻璃样式及自定义角标耦合度高；自控递归树代码量小且 100% 贴合交互需求，未来如遇上万文件库再按需接入 `@tanstack/react-virtual`）。

---

## 4. 核心数据模型、Owner 边界与约束（对照 `docs/TRUTH.md`）

### 4.1 持久化位置与唯一写入 Owner

| 配置 / 数据 | 物理位置 | 唯一写入 Owner | 允许调用方 / 禁止路径 |
|---|---|---|---|
| **全局应用配置**（当前 Vault、最近 Vault 列表、外观与编辑器偏好） | `~/Library/Application Support/Knote/app-config.json` | `crates/core`（`AppConfigStore`） | 仅 `HumanUI` 可写；禁止 `InteractiveAgent` / `SleepAgent` 修改；环境变量 `KNOTE_VAULT_ROOT` 若显式传入则优先于 `active_vault_root`（保证 CLI/测试隔离） |
| **每库派生运行时隔离目录**（`shadow.sqlite`、`proposals/`、`sleep-state.json`、`agent-sessions/`、`capture-jobs/`、`import-cache/`） | `~/Library/Application Support/Knote/vaults/<sha256_prefix16(canonical_vault_root)>/` | `crates/core` 各服务 | 切换 Vault 时彻底隔离索引、提案与睡眠游标，绝不跨库串数据；单库首次升级时自动平滑迁移旧根目录下的已有 `proposals/`、`sleep-state.json`、`agent-sessions/` |
| **每库策略与路径配置**（用户自定义只读保护区、额外硬禁区、收件箱路径、默认附件目录、点文件显示开关） | `<vault>/.agent-kb/settings.yaml` | `crates/core`（`VaultSettingsService`） | 仅 `HumanUI` 可写；禁止 `InteractiveAgent` / `SleepAgent` 修改或通过 `vault.create_note` 覆写 |
| **每库特殊文件夹与统一代码仓清单** | `<vault>/.agent-kb/projects.yaml` | `crates/core`（`ProjectRegistry` + `ProposalService`） | `HumanUI` 可直写；`InteractiveAgent` 仅可通过 `proposal.create(ProjectBind)` 提议并须人类批准落盘；`SleepAgent` **严禁**提议 `ProjectBind`（延续 `docs/TRUTH.md` 与现行安全测试） |
| **Vault 文件与目录操作**（新建文件夹/文件、重命名/移动、移入废纸篓） | `<vault>/...` | `crates/core`（`VaultService` + `MarkdownGraphEngine`） | `create_folder` / `rename_or_move` / `trash_item` 仅 `HumanUI` 可直调；Agent 仍严格遵守 `docs/TRUTH.md` 三级 ACL（仅允许安全新增非禁区/非保护区/非 `wiki/`/非内置代码仓笔记，其余走 `proposal.create`） |

### 4.2 `.agent-kb/projects.yaml`（V2 演进结构与向后兼容）

```yaml
version: 2
spaces:
  2026-web-handover:
    vault_dir: "2026网站复刻交接"                 # 相对 Vault 路径，允许任意嵌套深度
    display_name: "2026网站复刻交接"              # 可选，默认取目录名
    sleep_enabled: true                           # 默认 true；可在设置或右键暂停
    wiki_page: "wiki/projects/2026网站复刻交接.md" # 可选
    repos:                                        # 0..N 个显式关联或出站覆写的仓
      - id: "frontend"
        kind: external                            # external | embedded
        path: "/Users/leo/code/site-frontend"     # external 为绝对路径；embedded 为相对 Vault 路径（必须位于 vault_dir 内）
        label: "前端仓"                           # 可选，默认取目录 basename
        allow_source_egress: false                # 默认 false（metadata_only）
        focus_paths: ["src/pages", "README.md"]   # 可选，仓内重点关注子路径
    ignored_embedded_repos: []                    # 若用户对自动发现的内置 .git 子仓选择“取消识别为代码仓”，记录其相对路径
```

**兼容与不变量约束**：
1. **向后兼容 V1**：反序列化时若存在旧顶层 `projects:` 字段（或单 `repo_path` / `allow_source_egress`），自动映射为 V2 内存模型（单 `repo_path` 转为 `repos[0]`，`sleep_enabled: true`）；下次写盘统一按 V2 原子写出（同时保持单测和现有 MCP 参数兼容）。
2. **零自动升格**：`ProjectRegistry::list()` **彻底删除**“自动把未配置顶层目录当作项目返回”的逻辑；仅返回 `spaces` 中显式注册的特殊文件夹。
3. **非法状态约束**：
   - `vault_dir` 不可为空，不可指向硬禁区（`秘钥存储/`、`.git/`、`.vault-meta/`、`.obsidian/`、`.agent-kb/`）；若 `vault_dir` 磁盘目录暂时不存在（例如用户在 Finder 中移走或改名），清单保留该条目但返回 `dir_status: missing`，UI 提示“原目录已移动，点击重新定位”。
   - 同一个规范化 `vault_dir`（NFC + 小写对比，适配 macOS APFS）不可被两个 `space_id` 重复注册。
   - `kind: external` 路径必须为绝对路径，且**严格禁止**等于 `vault_root`、位于 `vault_root` 内部、或作为 `vault_root` 的上级祖先目录。
   - `kind: embedded` 路径必须位于该空间的 `vault_dir` 内部，且必须通过 `PathGuard` 校验（不可进入硬禁区或只读保护区）。
   - **非 Git 代码目录支持（设计拍板）**：除 Git 仓库（`RepoStatus::Connected`）外，显式绑定的外部非 Git 目录与右键手动标记的内置代码目录统一归为 `RepoStatus::DirectoryConnected`：`project.git_summary` 优雅返回空提交列表与 `branch: None`，`project.list_repo_tree`（经 `ignore` 与重型构建目录过滤）和 `project.read_repo_file`（受 `allow_source_egress == true` 门控）正常工作。
   - **`focus_paths` 语义（设计拍板）**：`focus_paths` 为**引导性优先关注元数据**（供 UI 展示与 Agent/睡眠优先阅读），而非硬路径拦截墙；真正的安全与出站硬门禁仍由 `PathGuard`/仓根封闭与按仓 `allow_source_egress` 承担。
   - **内置 `.git` 自动发现**：构建清单时在 `vault_dir` 内向下最多探测 3 层，发现包含 `.git` 的子目录（排除 `ignored_embedded_repos` 与硬禁区/构建产物目录）自动作为 `kind: embedded, auto_detected: true, allow_source_egress: false` 合并进 `repos`（若已在 `repos` 中有同路径配置则复用其 `allow_source_egress` 与 `label`）。
   - **内置代码仓边界隔离与共享索引（安全硬不变量）**：
     - 在 `VaultService` / `EgressPolicy` / `MarkdownGraphEngine` / `ProposalService` 下层抽出一层轻量的**共享内置代码仓边界索引**（随 `projects.yaml` 与自动探测刷新），避免与 `ProjectRegistry` 循环依赖。
     - **全文件检索与非人类工具拦截**：内置代码仓内的**所有文件**（含其自身的 `README.md` / `docs/*.md`）一律**不进入 Vault FTS5/`memsearch` 索引**；所有非 `HumanUI` 调用方（内置 `AgentRuntime`、外部 MCP、`SleepAgent`）调用 `vault.read_note` / `vault.search` / `vault.get_links` / `vault.list_tree`（进入仓内） / `vault.create_note` / `ProposalOp` 编辑内置代码仓内路径时一律拒绝，必须统一走 `project.git_summary` / `project.list_repo_tree` / `project.read_repo_file` 受 `allow_source_egress` 门控。
     - **内置 Agent 聊天不可越权**：当内置代码仓 `allow_source_egress == false` 时，其内部文件**绝不**自动带入 §6.4 的当前上下文胶囊，手动 `@` 引用亦被出站门禁硬拦截并提示需先为该仓开启源码出站。
     - **人类编辑规则（用户拍板）**：人类在 Knote 编辑器内点开内置代码仓的文本/源码文件时**允许查看与编辑，但自动关闭该仓的 1.5s 自动保存（仅手动 `⌘S` 落盘）**，并在正文顶部显示轻提示「本地代码仓 · 仅手动保存 · Agent 只读」，防止浏览源码时误触改脏 Git 工作区。

### 4.3 `.agent-kb/settings.yaml`（每库策略配置）

```yaml
protected_paths: []          # 追加到内置 notes/、private/ 与 KNOTE_PROTECTED_PATHS 之上
extra_deny_paths: []         # 追加到内置 秘钥存储/、.git/、.vault-meta/、.obsidian/ 与 KNOTE_EXTRA_DENY_PATHS 之上
inbox_dir: null              # 可选，例如 "inbox"；设置后睡眠对其执行轻量归类提案
attachments_dir: "Attachments"
show_dotfiles: false         # 默认隐藏 .omx 等点目录（硬禁区无论开关如何始终不可见不可读）
```

**动态生效约束**：`PathGuard` 内部将动态 `extra_deny` 与 `protected` 改为 `RwLock<Vec<PathBuf>>`（内置硬禁区常量永远不可移除）；用户在设置页或右键修改保护区/禁区后，Core 原子写入 `.agent-kb/settings.yaml`、当场刷新 `PathGuard` 内存规则、触发 `CoreEvent::VaultChanged` 与必要索引同步，**无需重启应用**。

### 4.4 统一目录过滤与遍历规则（`VaultWalkFilter`）

文件树（`VaultService::walk_dir`）、影子索引（`MarkdownGraphEngine::walk_for_index`）、文件监听（`notify` watcher）与睡眠扫描共用 `VaultWalkFilter`，按用途分为 `WalkPurpose::SidebarTree` 与 `WalkPurpose::IndexAndSleep` 两档（设计拍板）：
1. **永久硬屏蔽（两档通用）**：硬禁区（`秘钥存储`、`.git`、`.vault-meta`、`.obsidian` + `extra_deny`）、`.agent-kb`（不进日常树与检索）与系统临时文件（`.DS_Store`、`.knote.tmp.*`）。
2. **点目录/点文件隔离（两档分离）**：
   - `WalkPurpose::SidebarTree`：受 `settings.yaml` 的 `show_dotfiles` 控制（默认 `false` 隐藏 `.omx`、`.vscode`、`.claude` 等点目录；开启后仅在侧栏可见可查）。
   - `WalkPurpose::IndexAndSleep`：**无论 `show_dotfiles` 开关如何，始终跳过所有 `.` 开头目录与文件**（确保打开侧栏查看隐藏文件绝不会触发全量重建索引，也不会将 `.omx`/`.claude` 灌入检索或发往云端 LLM）。
3. **重型构建/依赖目录与 `.gitignore` 过滤**：
   - 全局跳过常见重型构建产物目录：`node_modules`、`target`、`.venv`、`venv`、`__pycache__`、`.next`、`.nuxt`、`.turbo`、`.svelte-kit`、`.gradle`、`Pods`、`DerivedData`；
   - 进入任一内置代码仓（含 `.git` 子目录）时，通过 Rust `ignore` crate 解析该仓库自身的 `.gitignore` 规则，跳过所有被忽略的产物与缓存文件（如 `dist/`、`build/`、`coverage/`），避免卡顿、Watcher 风暴与依赖文档污染检索；同时 `WalkPurpose::IndexAndSleep` 在命中任一内置代码仓根目录时直接剪枝跳过（不索引仓内 Markdown，代码增量改由代码仓元数据通道拉取）。

### 4.5 树状嵌套归属、每空间独立睡眠游标与 Rust 硬 ACL

1. **最近祖先归属（Longest Prefix Match）**：
   - 给定任意 Vault 相对路径 `rel`，在所有 `dir_status == ok` 的特殊文件夹中匹配最长的 `vault_dir` 前缀。
   - 例如 `简历文档库` 与 `简历文档库/2026年11月FDE驻场项目` 同时被标记为特殊文件夹时，后者的文件归属后者，右侧栏、搜索作用域与睡眠统计均不串位。
2. **每空间独立睡眠游标与首次打标语义（用户拍板）**：
   - `sleep-state.json` 升级为维护**每空间独立游标** `space_cursors: BTreeMap<String, SleepCursor>`（`SleepCursor { last_consolidated_at_ms, last_consolidated_path }`）与独立的 `inbox_cursor: Option<SleepCursor>`，保留全局 `last_run_at_ms` 供冷却判定。
   - **首次把已有历史笔记的文件夹标为特殊文件夹**：默认将其初始游标设为**打标时刻 `now_ms`**（仅沉淀之后的新增/改动，避免把存量几十篇旧文档意外一口气喂给云端 LLM 烧 Token）。
   - **一键历史回扫**：右键特殊文件夹及「设置 → 沉淀空间与睡眠」提供「全量沉淀该空间（回扫历史）」入口——仅将该空间游标重置为 `0` 并触发单空间 `memory.sleep_run(scope: space_id)`，按 24 篇/批分页推进；单空间试跑仅推进该空间自身游标，绝不影响其他空间。
3. **睡眠巩固严格白名单与 Rust 硬 ACL（严禁仅靠 Prompt 约束）**：
   - 仅遍历 `sleep_enabled == true` 且 `dir_status == ok` 的特殊文件夹子树；遍历父特殊文件夹时，遇到**任一子特殊文件夹**（无论子空间 `sleep_enabled` 为 `true` 还是 `false`）立即剪枝跳过；遇到内置代码仓子目录立即剪枝跳过 Markdown 扫描，改为对该仓拉取 `git log --since` 增量摘要（`metadata_only`）。
   - **安全优先级铁律**：即使处于已标记的特殊文件夹内，每个文件仍须过 `EgressPolicy::check_vault_path(..., SleepScheduled)`——硬禁区绝对拒绝，带锁只读保护区（`notes/`、`private/` 及用户自定义 `protected_paths`）与 `归档/` 仍严格跳过。
   - **可选收件箱轻量分拣**：当 `settings.yaml` 配置了 `inbox_dir` 且目录存在时，收集其增量 Markdown 放入单独的 Prompt 分区，指示 `SleepAgent` 对该分区仅产出 `move_and_relink` 归类建议。
   - **Rust 代码层硬拦截（`AgentRuntime::execute_guarded_tool` + `ProposalService::validate_sleep_agent_op`）**：
     - `SleepAgent` 调用 `vault.read_note` / `vault.search` / `vault.list_tree` / `vault.get_links` 时，硬限定在「`sleep_enabled == true` 特殊文件夹（排除子空间与内置代码仓） + 已配置 `inbox_dir` + `wiki/`（参考读写） + `.agent-kb/glossary.yaml`」，越界直接返回 `AccessDenied`；
     - `SleepAgent` 发起 `MoveAndRelink` 时，Rust 硬校验 `from` 必须位于已配置的 `inbox_dir` 内（未配 `inbox_dir` 时直接拒绝）且 `to` 必须落入已注册特殊文件夹内；
     - `SleepAgent` 发起 `wiki/` 变更提案（`EditFile` / `CreateFile`）时，Rust 硬校验其 `source_refs` 必须全部指向 `sleep_enabled == true` 的特殊文件夹（拒绝 `inbox_dir`、普通未标记目录、`sleep_enabled: false` 子空间或未授权内置代码仓）；
     - `SleepAgent` 发起 `ProposalOp::ProjectBind` 继续硬拒绝（仅 `InteractiveAgent` 可发起绑定提案并由人类审批）。
   - **零特殊文件夹且未配收件箱**：`dry_run` 与手动触发直接返回友好引导文案（不调用外部 LLM，不推进游标）。

---

## 5. 后端与 IPC / MCP 契约变更

### 5.1 新增与演进的核心原语

| 原语 / 命令 | 权限 | 核心行为 |
|---|---|---|
| `vault.create_folder(path)` | `HumanUI` | 校验 `PathGuard(WriteHuman)`，创建目录，广播 `VaultChanged` |
| `vault.create_file(path, content)` | `HumanUI` | 创建 `.md` 或任意 UTF-8 文本文件（拒绝覆盖已存在文件），若是 `.md` 同步索引 |
| `vault.rename_or_move(from, to)` | `HumanUI` | 支持**单文件与文件夹**原子重命名/移动：复用 `move_and_relink` 自动更新全库非保护区 `[[wikilink]]`（保护区反链跳过并返回告警列表）、联动伴生录音、并原子重写 `.agent-kb/projects.yaml`（特殊文件夹及子空间路径）与 `.agent-kb/settings.yaml`（`inbox_dir` / `protected_paths`）。若人类重命名/移动内置保护根目录 `notes/` 或 `private/`（设计拍板），允许操作并**自动将新路径迁入 `.agent-kb/settings.yaml` 的 `protected_paths`**，防止只读保护静默丢失 |
| `vault.trash_item(path)` | `HumanUI` | 经 `PathGuard(WriteHuman)` 校验，拒绝 Vault 根、硬禁区与系统配置目录，调用 `trash::delete` 移入 macOS 废纸篓并刷新影子索引。若目标为已注册特殊文件夹（设计拍板），前端二次确认弹窗明确告知将同步清理其沉淀空间配置与外部仓绑定记录，确认后从 `.agent-kb/projects.yaml` 移除该条目（仅外部 Finder 移走/删除时保留为 `dir_status: missing` 供一键重定位） |
| `vault.reveal_in_finder(path)` / `vault.open_external(path)` | `HumanUI` | 经 `PathGuard(Read)` 解析安全绝对路径后调用 `tauri-plugin-opener`；非 Tauri 浏览器态明确返回友好不可用提示 |
| `space.upsert(req)` / `space.remove(id)` / `space.bind_repo(...)` / `space.unbind_repo(...)` / `space.backfill_sleep(id)` | `HumanUI` | 对 `.agent-kb/projects.yaml` 进行声明式特殊文件夹打标（首次默认游标为 `now_ms`）、取消打标、睡眠开关、历史回扫（重置单空间游标触发睡眠）、重定位目录、增删改多代码仓（含外部非 Git 目录、内置仓出站开关与 `focus_paths`）；保留 `project.upsert_binding` 与 `ProposalOp::ProjectBind`（升级支持可选 `repo_id` / `vault_dir`，仅限 `InteractiveAgent` 提议）兼容旧调用 |
| `project.git_summary(id, repo_id?, since?)` / `project.list_repo_tree(id, repo_id?, dir?)` / `project.read_repo_file(id, repo_id?, path)` | 全角色（受出站门禁约束） | 新增可选 `repo_id` 参数；缺省时自动命中该空间首个可用仓，保证已有 MCP 客户端与测试 100% 兼容 |
| `settings.vault_get()` / `settings.vault_update(req)` | `HumanUI` | 读写 `.agent-kb/settings.yaml` 并实时刷新 `PathGuard` 内存态 |
| `settings.app_get()` / `settings.app_update(req)` / `app.switch_vault(path)` | `HumanUI` | 读写 `app-config.json`；`app.switch_vault` 先检查 `recording_state == Idle`（录音中拒绝切换并提示），然后以 `Arc<RwLock<CoreApp>>`（或宿主热重建状态）原子切换活跃库、重启 Watcher 与重绑定 UDS 路由，前端重载全部状态 |

> **关键不变量（切换 Vault 时）**：若当前正在录音（`recording_state != idle`），`app.switch_vault` 必须返回明确的业务错误（禁止中断录音或损坏音频文件）。

---

## 6. 前端工作台与交互设计（用户已拍板项）

### 6.1 三栏可拖拽与折叠布局（`react-resizable-panels`）
- **外壳结构**：外层横向 `PanelGroup` 包含 `左栏 (Sidebar)` | `中区 (Main Workspace)` | `右栏 (RightContextRail)`；当开启分屏对比时，中区内部嵌套横向 `PanelGroup` 同样支持拖拽调节主/辅分屏比例。
- **折叠交互**：
  - 左栏：`⌘B` 或顶栏/侧栏按钮一键折叠；拖窄过最小阈值自动收起；宽度与折叠态持久化。
  - 右栏：`⌘\` 或顶栏按钮一键折叠；**拖窄过阈值自动吸附折叠**；宽度与折叠态持久化；折叠后中区编辑器自然居中延展。
- **拖拽分隔条样式**：4px 透明命中区 + 1px 极细 hairline，悬停/拖动时轻柔亮起单强调色 `#007AFF`，绝不引入粗硬边框或视觉噪音。
- **动效纪律（遵守 `AGENTS.md`）**：切文档、开合面板、筛选切换与快捷键触发保持 0ms 零延迟或极短可中断过渡，按钮按压 `scale(0.97)`。

### 6.2 Obsidian 级左侧文件树（`Sidebar.tsx`）
- **顶部栏**：Vault 名称下拉按钮（一键切换最近 Vault 或“打开其他 Vault…”） + 右侧 `[+笔记]`（`⌘N`） + `[+文件夹]`（`⌘⇧N`） + `[刷新]` + `[收起]`。
- **轻量筛选胶囊**：`全部文件` | `★ 沉淀空间 (N)` —— 切换“沉淀空间”时直接高亮/聚焦展示已标记特殊文件夹及其内容，切换“全部文件”展示完整真实文件树。
- **纯净节点展示**：
  - 彻底移除硬编码 5 分区与 `文档 N` / `代码仓 未绑` 伪行。
  - 普通文件夹就是普通文件夹；特殊文件夹行尾带克制的蓝色星标 `★`（若已关联 ≥1 个外部或内置代码仓，轻显示角标如 `2仓`；仅当代码仓失效或目录失联时显示橙色提醒点）；只读保护区显示锁图标 `🔒`；指定收件箱显示收件箱小图标。
  - 支持**文件/文件夹树内拖拽移动**（带清晰放置目标高亮，释放即调用 `vault.rename_or_move` 并自动更新双链；有保护区反链跳过时弹非阻塞提示）。
  - 支持**内联重命名**（右键重命名或选中按 `Enter` 直接原地编辑文件名）。
- **右键上下文菜单（`@radix-ui/react-context-menu`）**：
  - **文件夹**：新建笔记 (`.md`)、新建文件夹、新建文件…（弹轻量输入，支持 `.txt`/`.json`/`.yaml`/`.py`/`.ts` 等任意后缀）、分隔线、`★ 设为特殊文件夹 / 取消特殊文件夹`、`关联代码仓…`（普通文件夹点击时可顺带将其设为特殊文件夹并打开绑定面板）、`全量沉淀该空间（回扫历史）`（仅特殊文件夹显示）、`标为/取消本地代码目录`（位于特殊文件夹内部的子目录显示，用于手动标记非 Git 代码目录或忽略自动发现的内置 `.git`）、`设为/取消收件箱`、`设为/取消只读保护区`（内置 `notes/`/`private/` 标注“系统默认不可取消”）、分隔线、重命名、在 Finder 中显示、移入废纸篓（红字 + 轻量二次确认；若为特殊文件夹额外提示将同步清除沉淀配置）。
  - **文件**：打开、在分屏中打开、用系统默认应用打开、在 Finder 中显示、分隔线、重命名、复制路径 / 复制 `[[双链]]`、移入废纸篓。
  - **空白处右键**：在 Vault 根目录新建笔记、新建文件夹、新建文件…、在 Finder 中打开 Vault。
- **侧栏底栏**：`术语纠偏表` + 连接状态点 + 主题切换按钮（浅/深）+ `⚙ 设置 (⌘,)`。

### 6.3 顶栏减负、多 Tab 恢复与编辑器升级
- **顶栏重构**：移走设置齿轮、主题按钮与笨重的 `保存 ⌘S` 大按钮（替换为极轻状态指示：未保存圆点 / 已保存对勾，仍保留 `⌘S` 快捷键）；顶栏左侧保留展开左栏按钮 + 可点击面包屑（中间长路径自动折叠，点击父级目录在左侧树展开定位）；右侧保留 `搜索 ⌘K`、`录音/导豆包`、`🌙 提案`、附件回形针、分屏开关、`右栏开关 ⌘\`。
- **自动保存**：1.5s 防抖静默保存 + 窗口 `blur` / 切 Tab / 关闭前自动落盘（受设置开关与时长控制）；**位于内置本地代码仓内的文件例外——强制关闭自动保存，仅允许人类手动 `⌘S` 保存**并在顶部展示轻提示「本地代码仓 · 仅手动保存 · Agent 只读」；发生 SHA-256 外部冲突时暂停自动覆盖并弹出现有冲突解决横幅。
- **正文头部净化 + 点击标题重命名**：默认隐藏 `#sha256` 和 `LF` 徽章（可在「外观与编辑器」设置中按需开启），仅保留克制的字符数与保护区徽标；点击顶部 H1 标题即可原地改文件名并触发双链同步更新。
- **多类型文件打开矩阵**：
  - `.md` / `.markdown`：CodeMirror 6 Markdown Live Preview + 双链 + Frontmatter 卡 + 音频时间轴 + `@codemirror/search`（`⌘F` / `⌥⌘F`）。
  - 常见纯文本/代码（`.txt` / `.json` / `.yaml` / `.yml` / `.toml` / `.csv` / `.html` / `.css` / `.js` / `.ts` / `.tsx` / `.py` / `.rs` / `.go` / `.sh` / `.sql` / `.xml` / `.ini` / `.log` 等 UTF-8 文件）：CodeMirror 6 + `@codemirror/language-data` 按后缀动态加载语法高亮 + `@codemirror/search` + 自动保存。
  - 图片 / PDF：沿用现有 `ImageViewer` / `PdfViewer`（右键也可调用系统默认应用打开）。
  - 其他二进制文件（`.docx` / `.xlsx` / `.pptx` / `.zip` 等）：展示干净的 Apple 文件详情卡片（文件名、大小、修改时间、路径）+「用系统默认应用打开」和「在 Finder 中显示」按钮。
- **冷启动恢复**：按 Vault 路径持久化上次打开的 Tab 列表与当前激活 Tab；若首次打开空/新库或上次文件已删，优先展示干净的欢迎工作台（含「最近修改的笔记」列表、`+ 新建笔记` 与 `⌘K 搜索` 入口），绝不再按字母序乱打开隐藏目录或无关文件。

### 6.4 右侧关联栏与内置 Agent 升级
- **关联 Tab（从上到下）**：
  1. **文档大纲（Outline）**（打开 Markdown 且存在标题时展示，可折叠，点击标题平滑滚动定位到编辑器对应行）。
  2. **沉淀空间与代码仓（0..N）**：仅当当前笔记属于某个特殊文件夹时展示该空间信息与**多代码仓列表**（同时展示外部链接仓与自动识别的内置 `.git` 子仓，标明「外部只读 / 本地内置」标签、分支名、最近提交、独立 `源码出站` 开关、移除/管理入口以及 `+ 关联代码仓` 按钮）；若当前在普通文件夹，仅在最轻的状态提示“当前在普通文件夹，右键文件夹可设为沉淀空间”。
  3. **同空间原件 / Wiki 沉淀 / 相关推荐 / 双向链接**（保留现有能力）。
- **Agent Tab**：
  - 顶部新增轻量**历史会话切换下拉**（调用已有 `agent_list_sessions`）+ `新对话` 按钮；持久化上次会话 ID 至 `localStorage`（按 Vault 区分），关窗不再丢失对话历史。
  - 输入框上方自动附带「当前上下文」可移除胶囊（普通目录笔记或所属特殊文件夹自动带入，点 `×` 移除；**带锁只读保护区笔记绝不自动带入**，需用户手动点 `@` 显式勾选以严守 `explicit_only` 边界）。

### 6.5 Obsidian 级设置中心（`SettingsModal.tsx`，快捷键 `⌘,`）
左侧双组导航，右侧分组表单：
- **工作台**
  1. **常规与库**：当前 Vault 路径与名称、「打开/切换其他 Vault…」原生目录选择器、最近打开的 Vault 列表、默认附件目录（`Attachments`）、收件箱目录选择器（可设为“不启用”）、`显示隐藏点文件（如 .omx）` 开关（默认关）。
  2. **外观与编辑器**：主题（浅色 / 深色 / 跟随系统）、正文字号（13–20px）、行高、正文最大行宽（60ch–100ch / 铺满）、自动保存开关与防抖时长、是否显示技术元信息（SHA-256 / LF）。
  3. **文件与安全保护**：可视化只读保护区列表（内置 `notes/`、`private/` 带锁标识不可删，支持一键选目录/文件追加与移除）与硬禁区列表（内置 `秘钥存储/` 等不可删，支持用户追加与移除）。
  4. **沉淀空间与睡眠**：所有已标记特殊文件夹总览列表（支持独立开关睡眠、查看关联仓数、一键「全量沉淀（回扫历史）」、一键重定位失联目录、取消特殊标记）+ 原有睡眠计划时间/冷却间隔/试跑预览/立即运行 + 收件箱轻量分拣状态展示。
- **AI 与集成**
  5. **LLM 模型**（保留现有）
  6. **ASR 语音**（保留现有）
  7. **索引外挂**（保留现有）
  8. **MCP 接入**（保留现有 + 补充快捷键速查表）

### 6.6 `CaptureModal` 兼容调整（阶段 1 最小必要适配）
取消“必须存在项目才允许录音/导入”的硬阻塞：目标目录下拉按「★ 特殊文件夹列表 → 收件箱（默认兜底） → 当前目录 / 手动选择其他 Vault 目录」排列，确保未标记任何特殊文件夹的新库也能一键录音或导豆包。

### 6.7 全局快捷键清单
- `⌘N`：在当前目录（或根）新建笔记
- `⌘⇧N`：在当前目录（或根）新建文件夹
- `⌘W`：关闭当前 Tab
- `⌘S`：立即手动保存
- `⌘F` / `⌥⌘F`：文内查找 / 查找替换
- `⌘K`（兼容 `⌘P`）：快速搜索与命令跳转
- `⌘B`：折叠/展开左侧文件树
- `⌘\`：折叠/展开右侧关联/Agent 栏
- `⌘,`：打开设置中心

---

## 7. 留给实施者的自主空间（Left to the Builder）

以下内部实现细节由实施者按项目最佳实践与 `AGENTS.md` 护栏自主决定，无需再次向用户确认：
- Rust 模块内部结构体拆分（如 `AppConfigStore`、`VaultSettingsService`、`VaultWalkFilter` 的具体文件组织）。
- 前端状态存储细节（Context / hooks 拆分、CSS Token 变量命名、`react-resizable-panels` 的精确默认百分比与像素下限微调）。
- 多仓代码绑定弹窗的组件形态（复用改造 `ProjectSettingsSheet.tsx` 为 `SpaceSettingsSheet.tsx`，支持在单弹窗内增删多个仓及配置 `focus_paths`）。
- 现有单测、集成测与 Playwright E2E 的迁移与新增用例组织（须严格满足 `AGENTS.md` 真浏览器 E2E 门禁：0 非预期 4xx/5xx、媒体 DOM 完整、Console 0 报错）。
- 阶段 1 实现完成后，将旧运行目录下单库遗留数据平滑迁移到 `vaults/<hash>/` 的幂等迁移逻辑。

---

## 8. 验收与验证边界

1. **后端 Rust 测试**：覆盖 V1→V2 `projects.yaml` 迁移、零自动升格、嵌套特殊文件夹最近祖先归属与不重复睡眠扫描、每空间独立睡眠游标（首次打标默认 `now_ms` + 单空间回扫不影响他空间）、内置 `.git` 自动发现与非 Git 代码目录（`DirectoryConnected`）、`node_modules`/`.gitignore` 屏蔽、内置仓从 Vault FTS5/`memsearch` 隔离且非 Human（含 MCP）经 `vault.*` 禁读与防 Agent 写改、`SleepAgent` Rust 代码层硬白名单/收件箱 ACL 与禁止 `ProjectBind`、`show_dotfiles: true` 绝不污染检索与睡眠、`rename_or_move` 双链+清单+设置联动原子更新（含重命名 `notes/`/`private/` 自动延续保护）、`trash_item` 安全进废纸篓并清理配置、`settings.yaml` 热刷新 `PathGuard`、录音态拒绝 `switch_vault`。
2. **真浏览器 Playwright E2E（外环回归）**：
   - 挂载含 `.omx`、普通目录、嵌套目录、内置 `.git`+`node_modules` 的真实临时 Vault：冷启动不展示 `.omx` 与 `代码仓 未绑`；
   - 文件树一键新建文件夹/笔记/JSON 文件、右键设为特殊文件夹、右键关联外部仓、树内拖拽移动自动修双链、点击标题改名、移入废纸篓；
   - 打开内置代码仓源码文件验证关闭自动保存且显示「仅手动保存 · Agent 只读」，关闭源码出站时 Agent 不自动带入该文件；
   - 左右栏拖拽调宽与折叠恢复、普通笔记自动保存刷新持久化、`⌘F` 查找、大纲跳转、`⌘,` 设置中心修改保护区即时生效、切换 Vault 隔离数据；
   - 睡眠 `dry-run` 仅扫特殊文件夹（含单空间一键回扫历史验证）、跳过普通目录/保护区/内置代码仓依赖，并在配置 `inbox` 时仅对 `inbox` 输出归类范围。
3. **`docs/TRUTH.md` 同步**：本设计稿获批准后，按 `living-truth` 规则将已拍板的新架构与边界更新至 `docs/TRUTH.md`（同步术语「沉淀空间」、Owner 边界与白名单睡眠规则）并单独提交 `docs(truth):`。
