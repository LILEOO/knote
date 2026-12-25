# Knote 当前真相

> 本文件是项目当前真相；`docs/superpowers/` 等其他文档只是历史记录，冲突时以本文件为准。

## 1. 定位与主流程
- **Knote** 是一款面向 macOS 的 **Local-First、Agent-Native、彻底替代 Obsidian** 的个人知识与记忆工作台，服务长期项目复盘、求职积累、个人学习与低摩擦资料归档。
- 核心主流程：在单窗口 Apple / iPhone 风格可拖拽折叠三栏工作台内，以 Obsidian 级单一真实文件树直接读写纯 Markdown 与纯文本 Vault（默认 `~/Documents/KnoteVault`，支持可视化切换与多库隔离），用户显式将树中任意层级的围绕同一件事的文件夹标为「沉淀空间」，聚合「子树文档 + 双入口录音 + 0..N 外部/内置只读代码仓 + Wiki 沉淀」；通过内置 Agent 与外部 MCP（Antigravity / Claude Code / Codex）共享同一套原子原语，所有跨文件整理、术语修订与 `wiki/` 沉淀经红绿 Diff 提案审批后原子落盘。

### 核心术语与避用词
- **沉淀空间（特殊文件夹）**：用户在真实文件树中显式标记（支持任意嵌套层级、按最近祖先归属）的语义与睡眠沉淀边界，可关联 0..N 个外部或内置代码仓并拥有独立睡眠游标（避用：自动项目、顶层项目）。
- **影子索引**：存放于本机应用目录按 Vault 隔离的衍生检索与图数据（`~/Library/Application Support/Knote/vaults/<hash>/`），可随时删除并从纯 Markdown Vault 全量重建（避用：主数据库、笔记库）。
- **硬禁区**：`PathGuard` 不可绕过屏蔽的敏感目录（默认 `秘钥存储/`、`.git/`、`.vault-meta/`、`.obsidian/`，支持设置页追加），禁止任何读、写、索引与出站（避用：普通忽略目录）。
- **只读保护区**：允许检索与双链引用、仅允许人类在编辑器保存、严禁任何 Agent 或提案改写的个人成品区（默认 `notes/`、`private/`，支持设置页与 `KNOTE_PROTECTED_PATHS` 追加；人类重命名内置根目录时自动迁入 `.agent-kb/settings.yaml` 延续保护）。
- **出站边界**：与本地访问权限正交的第二策略轴，约束各区域内容何时允许发送给外部云端 LLM（`never` / `explicit_only` / `metadata_only` / `allowed`）。
- **提案队列**：承接跨文件移动重链、`wiki/` 沉淀、术语合并与代码仓绑定的类型化多文件原子事务待审列表，须人类显式批准才落盘（避用：草稿箱）。
- **双轨物理分人**：录音侧车将本地麦克风录在左声道（`我`）、系统会议音频录在右声道（`对方`），实现免声纹模型的零配置说话人基础分离。

### 系统拓扑与 Owner 边界
```mermaid
flowchart LR
  UI["Tauri v2 UI (React + CM6 + Resizable Panels)"] <-->|IPC / WS Events| Core["Knote.app 单宿主 Rust Core"]
  CLI["knote CLI / mcp --stdio"] <-->|Local UDS + Bearer| Core
  Core -->|JSONL| Audio["Swift 6 Core Audio Helper"]
  Core -->|串行白名单| Mem["memsearch 语义侧车(可选)"]
  Core -->|BYOK HTTPS| Cloud["外部 LLM / ASR API"]
  Core <-->|PathGuard + ignore + Trash| Vault["纯 Markdown Vault + .agent-kb/"]
  Core -->|严格只读/出站门控| Repo["0..N 外部与内置代码仓"]
  Core <--> Shadow["app-config.json + vaults/<hash>/* + Keychain"]
```

| 核心数据 / 能力 | 唯一写入 Owner | 允许调用方 / 禁止跨层路径 | 契约方式 |
|---|---|---|---|
| Vault 正文、目录增删改移、`.agent-kb/projects.yaml` & `settings.yaml`、`.gitignore` | `crates/core`（`VaultService` + `ProjectRegistry` + `VaultSettingsService` + `ProposalService`） | 允许：经 `ToolRegistry` 校验三级 ACL（目录创建/改名/移入废纸篓与 `settings.yaml` 仅 `HumanUI`）；禁止：前端或 CLI/MCP 绕过 Core 直写磁盘，禁止 Agent 直写 `wiki/`、保护区、内置代码仓与 `.agent-kb/*.yaml` | 同步 IPC / Local UDS |
| 全局配置（`app-config.json`）、每库隔离影子索引与 `memsearch` 向量库 | `crates/core`（`AppConfigStore` + `MarkdownGraphEngine` + 串行桥） | 允许：`HumanUI` 改配置与切换 Vault（录音中禁止切库），Core 内部监听与 `memory.reindex`；禁止：多进程并发直连 Milvus Lite、向检索传入禁区/点文件/内置代码仓文件 | 同步 IPC / 内部调用 / 串行子进程 |
| 提案队列与审批落盘（`vaults/<hash>/proposals/`） | `crates/core`（`ProposalService`） | 允许：全调用者 `create`（`SleepAgent` 仅限白名单 `wiki/`、`glossary_merge` 与 `inbox_dir` 归类，严禁 `ProjectBind`），仅 `HumanUI`（或显式人类确认 CLI）`approve`/`reject`；禁止：睡眠任务或 Agent 自审落盘 | 同步 IPC / 异步事件广播 |
| macOS Keychain 凭据与双轨录音采集 | `Knote.app` 单宿主（内嵌 Swift Audio Helper） | 允许：UI 与 CLI/MCP 经 UDS 委托宿主执行；禁止：独立 `knote` 进程直接读 Keychain 或绕开 `.app` 申请录音 TCC | UDS 代理 / JSONL stdio |

## 2. 当前生效规则
### 安全与权限边界
- **三级调用者 ACL**：`HumanUI` 可直写非禁区文件、管理目录（删除统一进 macOS 废纸篓）、配置沉淀空间/代码仓/保护区并审批提案；`InteractiveAgent`（内置 Agent + 外部 MCP + CLI）仅可安全新增非 `wiki/` 非保护区非内置代码仓笔记与导入清洗稿，其余改写、跨文件移动与代码仓绑定一律走 `proposal.create`；`SleepAgent` 仅拥有白名单内 `proposal.create` 写权限（严禁 `ProjectBind`）。
- **双轴出站默认克制**：外部代码仓与内置本地代码仓均默认 `metadata_only`（仅出站 Git 提交日志与经 `ignore` 过滤的目录结构，源码正文/Diff 需按仓手动开开关）；内置代码仓全文件不进 Vault FTS5/`memsearch` 索引，非人类 `vault.*` 禁读，人类编辑时自动关闭 1.5s 自动保存（仅手动 `⌘S`）；`notes/`、`private/` 及用户保护区默认 `explicit_only`（睡眠严格跳过，Agent 聊天绝不自动带入）。
- **睡眠巩固严格白名单与每空间独立游标**：仅扫描 `sleep_enabled: true` 的沉淀空间子树（父空间自动跳过子沉淀空间与内置代码仓，安全保护区优先级始终高于特殊标记）；首次将已有目录标为沉淀空间时游标默认取当前时刻 `now_ms`（防误烧 Token），支持单空间一键历史回扫；仅在显式配置 `inbox_dir` 时对其执行轻量 `move_and_relink` 归类建议；所有边界在 Rust 代码层硬强制。
- **点文件与构建产物隔离**：`show_dotfiles` 仅控制侧栏可见性，检索索引与睡眠巩固永久排除所有 `.` 开头目录/文件（如 `.omx`）及重型构建产物（`node_modules`、`target`、`.venv` 等 + 仓内 `.gitignore`）。
- **保护区反链禁改**：`move_and_relink` 及人类重命名/移动文件若波及只读保护区内的 `[[wikilink]]`，必须跳过改写该保护区文件并显式告警。

### 录音、Vault 与运行时
- **单宿主菜单栏运行**：因本机无 Apple Developer ID 签名证书，`Knote.app` 关主窗口后常驻菜单栏独占 Core/Keychain/音频/写锁；彻底退出后 CLI/MCP 默认静默拉起菜单栏宿主，错过的定时睡眠巩固在 Mac 唤醒或下次启动自动补跑。
- **音频不进 Git、豆包不留脏副本**：`.m4a` 留在目标目录便于联动播放并自动受 `.gitignore` 忽略不推 GitHub；豆包原始粘贴稿仅在本地 `import-cache/` 留存 7 天，Vault 内只存 1 份干净 Markdown。
- **纯 API Key 本地分片 ASR**：禁止强依赖云对象存储（如火山 TOS），长录音在本地按静音分片并利用双轨立体声（`L=我 / R=对方`）直传外部 ASR。
- **`wiki/` 自由 Markdown**：不再维护 `claude-obsidian` 的 `claim-ledger`/`source-ledger` 与 `.vault-meta/` 账本；更新 `wiki/` 的提案可顺带附带 `wiki/index.md` 与 `wiki/log.md` 的轻量增量 Diff。

### 外观与交互
- 采用 Apple / iPhone 原生风格（macOS `Overlay` 标题栏、原生毛玻璃侧栏、大圆角克制卡片、SF Pro / 苹方排版、单强调色 `#007AFF`）；左侧采用单一 Obsidian 级真实文件树（带 `全部文件 / ★沉淀空间` 筛选，未绑代码仓绝不占行），三栏与分屏可拖拽调宽并阈值折叠持久化；默认 1.5s 防抖自动保存（内置代码仓除外）；`Cmd+K` / 切文档 / 筛选切换 **0ms 零动画**，按钮按压 `scale(0.97)`，面板/抽屉弹簧 100% 可中断。

## 3. ⛔ 已废弃 / 明确不做
- Fork 开源 Obsidian 仿品（如 `Textus` / `Logseq` / `SiYuan` / `Zettlr` / `Tolaria` / `KbWrite` / `Mdit` / `Flint`）→ 采纳自建 Rust Core + Tauri v2 + CodeMirror 6 + 聚焦开源轮子。
- 固定 5 分区侧栏 + 自动将全部顶层目录升格为项目 + 未绑代码仓占位行 → 采纳 Obsidian 级单一真树 + 显式右键标记「沉淀空间」。
- 全库黑名单睡眠巩固 + 全局单一睡眠游标 → 采纳沉淀空间白名单 + 每空间独立游标 + 可选 `inbox_dir` 分拣。
- Fork `hyprnote/Anarlog` 或使用 `BlackHole` 虚拟声卡 / `Screenpipe` → 采纳内嵌 Swift 6 Core Audio Process Tap。
- 与真 Obsidian 共生跳转写作 → 彻底替代 Obsidian，单窗口闭环。
- 维护 `claude-obsidian` 重型 JSON 账本 → 自由纯 Markdown + 轻量同步 `index.md`/`log.md`。
- 明确不做：2D/3D 关系图谱、Canvas 白板、Office 二进制编辑器、Obsidian 社区 JS 插件加载器、iOS 客户端、内置 2GB+ 本地离线 ASR 模型、24/7 常驻监听/相册/邮件同步、云对象存储（TOS/OSS）强依赖。

## 4. ⚠️ 代码与真相不一致（待清理）
| 条目 | 当前代码偏差 | 状态 |
|---|---|---|
| 侧栏与项目自动升格 | `ProjectRegistry::list()` 仍自动升格顶层目录且写死单 `repo_path`；`Sidebar.tsx` 仍为 5 分区与 `代码仓 未绑` 占位行，且未过滤 `.omx` 点目录 | 已批准（V0.2 阶段 1 清理） |
| 睡眠全库黑名单与单游标 | `SleepScheduler` 仍做全库黑名单扫描与全局单游标，未接入沉淀空间白名单、`inbox_dir` 硬 ACL 与内置代码仓隔离 | 已批准（V0.2 阶段 1 清理） |
| 工作台基础管理与设置 | 缺文件树增删改移/废纸篓/右键菜单、三栏拖拽折叠、自动保存、`⌘F`、大纲、可视化 Vault 切换与保护区设置 | 已批准（V0.2 阶段 1 清理） |

## 5. 拍板记录
> 仅记同时满足「逆转成本高 + 缺上下文会困惑 + 有被否决替代方案」的拍板；被彻底推翻的旧行直接删除（旧方案写入新行“否决了什么”，历史靠 Git 留痕）。

| 日期 | 决定 | 否决了什么 | 原因 |
|---|---|---|---|
| 2026-12-25 | 自建 Rust Agent-Native Core + Tauri v2 + CodeMirror 6，单窗口彻底替代 Obsidian | Fork 整包开源 Obsidian 仿品（`Textus`/`Logseq`/`SiYuan`/`Tolaria`/`KbWrite`/`Mdit`）或仅做轻预览壳 | 避免背负块编辑器改写纯 Markdown 或 Human-GUI-First 历史债，仅引入聚焦成熟小库（`react-resizable-panels`、`@radix-ui/react-context-menu`、`trash`、`ignore`、`@codemirror/language-data` & `search`、`tauri-plugin-opener`） |
| 2026-12-25 | `Knote.app` 菜单栏常驻单宿主 + `knote` UDS 极薄代理 | 独立常驻 `launchd` 后台守护进程 + 跨二进制共享 Keychain | 实测本机无 Apple Developer ID，单宿主可彻底消除跨二进制 Keychain 弹窗、TCC 归属错乱与 Milvus Lite 并发锁冲突 |
| 2026-12-25 | 双轴安全门禁（本地访问权 × 云端 LLM 出站策略）+ 三级 ACL + 多文件原子提案 | 仅做单一路径读写权限、允许 Agent 直接调 `project.upsert_binding` | 封堵 Prompt 注入读取宿主机敏感目录（如 `~/.ssh`），并防止闭源代码与个人私有笔记无感知外发云端模型 |
| 2026-12-25 | 纯 API Key 本地静音分片 + 双轨立体声物理分人 + `.m4a` 自动 `.gitignore` | 强制配置火山 TOS 对象存储、把 `.m4a` 直接提交进 GitHub | 降低配置门槛、零模型区分「我/对方」，且避免多场长会音频撑爆 GitHub 100 MB 仓库限制 |
| 2026-12-25 | `wiki/` 采用自由纯 Markdown + 轻量同步 `index.md`/`log.md` | 继续维护 `claude-obsidian` 的 `claim-ledger`/`source-ledger` 账本 | 去掉偏重的学术账本仪式，保持提案引擎简洁且人眼目录清晰 |
| 2026-12-26 | Obsidian 级单一真实文件树 + 集中清单 `.agent-kb/projects.yaml` V2 显式标记「沉淀空间」 + 白名单每空间独立游标睡眠（首次打标 `now_ms`，一键回扫历史） | 固定 5 分区自动升格顶层目录、每目录散落 `.knote-space.yaml` 隐藏文件、全库黑名单睡眠 | 保持纯 Markdown 目录洁净与单 Owner 安全边界，彻底消除 `inbox`/`.omx`/OCR 噪音与首跑烧 Token 风险 |
| 2026-12-26 | 内外统一 0..N 代码仓（外部仓/目录 + 自动发现内置 `.git` 子仓）+ `ignore` 构建产物屏蔽 + 人类手动 `⌘S` 保存 / Agent 严格只读与 Vault 检索隔离 | 强制 1 对 1 外部 Git 仓、禁止 Vault 内部代码仓、或允许散绑无上下文零散单文件 | 兼顾多仓工程与本地交付源码包，同时守住不卡顿、不误改 Git 工作区与不绕过 `metadata_only` 出站门禁 |
