# Knote 当前真相

> 本文件是项目当前真相；`docs/superpowers/` 等其他文档只是历史记录，冲突时以本文件为准。

## 1. 定位与主流程
- **Knote** 是一款面向 macOS 的 **Local-First、Agent-Native、彻底替代 Obsidian** 的个人知识与记忆工作台，服务长期项目复盘、求职积累、个人学习与低摩擦资料归档。
- 核心主流程：在单窗口 Apple / iPhone 风格工作台内直接读写纯 Markdown Vault（默认 `~/Documents/KnoteVault`，可通过 `KNOTE_VAULT_ROOT` 指定任意已有 Markdown 库），按项目聚合「Vault 文档 + 双入口录音 + 外部只读代码仓 + Wiki 沉淀」，通过内置 Agent 与外部 MCP（Antigravity / Claude Code / Codex）共享同一套原子原语，所有跨文件整理、术语修订与 `wiki/` 沉淀经红绿 Diff 提案审批后原子落盘。

### 核心术语与避用词
- **影子索引**：存放于本机应用目录（`~/Library/Application Support/Knote/`）的衍生检索与图数据，可随时删除并从纯 Markdown Vault 全量重建（避用：主数据库、笔记库）。
- **硬禁区**：`PathGuard` 不可绕过屏蔽的敏感目录（默认 `秘钥存储/`、`.git/`、`.vault-meta/`、`.obsidian/`），禁止任何读、写、索引与出站（避用：普通忽略目录）。
- **只读保护区**：允许检索与双链引用、仅允许人类在编辑器按键保存、严禁任何 Agent 或提案改写的个人成品区（默认 `notes/`、`private/`，可通过 `KNOTE_PROTECTED_PATHS` 环境变量追加个人文件或目录）。
- **出站边界**：与本地访问权限正交的第二策略轴，约束各区域内容何时允许发送给外部云端 LLM（`never` / `explicit_only` / `metadata_only` / `allowed`）。
- **提案队列**：承接跨文件移动重链、`wiki/` 沉淀、术语合并与代码仓绑定的类型化多文件原子事务待审列表，须人类显式批准才落盘（避用：草稿箱）。
- **双轨物理分人**：录音侧车将本地麦克风录在左声道（`我`）、系统会议音频录在右声道（`对方`），实现免声纹模型的零配置说话人基础分离。

### 系统拓扑与 Owner 边界
```mermaid
flowchart LR
  UI["Tauri v2 UI (React + CM6)"] <-->|IPC / WS Events| Core["Knote.app 单宿主 Rust Core"]
  CLI["knote CLI / mcp --stdio"] <-->|Local UDS + Bearer| Core
  Core -->|JSONL| Audio["Swift 6 Core Audio Helper"]
  Core -->|串行白名单| Mem["memsearch 语义侧车(可选)"]
  Core -->|BYOK HTTPS| Cloud["外部 LLM / ASR API"]
  Core <-->|PathGuard 原子读写| Vault["纯 Markdown Vault + .agent-kb/"]
  Core -->|严格只读| Repo["绑定外部代码仓"]
  Core <--> Shadow["shadow.sqlite + proposals + Keychain"]
```

| 核心数据 / 能力 | 唯一写入 Owner | 允许调用方 / 禁止跨层路径 | 契约方式 |
|---|---|---|---|
| Vault 正文、`.agent-kb/*.yaml`、`.gitignore` | `crates/core`（`VaultService` + `ProposalService`） | 允许：经 `ToolRegistry` 校验三级 ACL；禁止：前端或 CLI/MCP 绕过 Core 直写磁盘，禁止 Agent 直写 `wiki/`、保护区与 `projects.yaml` | 同步 IPC / Local UDS |
| 影子索引（`shadow.sqlite`）与 `memsearch` 向量库 | `crates/core`（`MarkdownGraphEngine` + 串行桥） | 允许：Core 内部监听与 `memory.reindex`；禁止：多进程并发直连 Milvus Lite 或向 `memsearch` 传入禁区路径 | 内部调用 / 串行子进程 |
| 提案队列与审批落盘（`proposals/`） | `crates/core`（`ProposalService`） | 允许：全调用者 `create`，仅 `HumanUI`（或显式人类确认 CLI）`approve`/`reject`；禁止：睡眠任务或 Agent 自审落盘 | 同步 IPC / 异步事件广播 |
| macOS Keychain 凭据与双轨录音采集 | `Knote.app` 单宿主（内嵌 Swift Audio Helper） | 允许：UI 与 CLI/MCP 经 UDS 委托宿主执行；禁止：独立 `knote` 进程直接读 Keychain 或绕开 `.app` 申请录音 TCC | UDS 代理 / JSONL stdio |

## 2. 当前生效规则
### 安全与权限边界
- **三级调用者 ACL**：`HumanUI` 可直写非禁区文件、通过原生目录选择器绑定外部代码仓并审批提案；`InteractiveAgent`（内置 Agent + 外部 MCP + CLI）仅可安全新增非 `wiki/` 非保护区笔记与导入清洗稿，其余改写、跨文件移动与代码仓绑定一律走 `proposal.create`；`SleepAgent` 仅拥有 `proposal.create` 写权限。
- **双轴出站默认克制**：外部代码仓默认 `metadata_only`（仅出站 Git 提交日志与目录结构，源码 Diff 需按项目手动开开关）；`notes/`、`private/` 等只读保护区默认 `explicit_only`（仅主动提问或显式引用时出站，睡眠巩固默认跳过）；`归档/` 定时睡眠默认跳过。
- **保护区反链禁改**：`move_and_relink` 移动文件若波及只读保护区内的 `[[wikilink]]`，必须跳过改写该保护区文件并在提案中显式告警。

### 录音、Vault 与运行时
- **单宿主菜单栏运行**：因本机无 Apple Developer ID 签名证书，`Knote.app` 关主窗口后常驻菜单栏独占 Core/Keychain/音频/写锁；彻底退出后 CLI/MCP 默认静默拉起菜单栏宿主，错过的定时睡眠巩固在 Mac 唤醒或下次启动自动补跑。
- **音频不进 Git、豆包不留脏副本**：`.m4a` 留在项目目录便于联动播放并自动受 `.gitignore` 忽略不推 GitHub；豆包原始粘贴稿仅在本地 `import-cache/` 留存 7 天，Vault 内只存 1 份干净 Markdown。
- **纯 API Key 本地分片 ASR**：禁止强依赖云对象存储（如火山 TOS），长录音在本地按静音分片并利用双轨立体声（`L=我 / R=对方`）直传外部 ASR。
- **`wiki/` 自由 Markdown**：不再维护 `claude-obsidian` 的 `claim-ledger`/`source-ledger` 与 `.vault-meta/` 账本；更新 `wiki/` 的提案可顺带附带 `wiki/index.md` 与 `wiki/log.md` 的轻量增量 Diff。

### 外观与交互
- 采用 Apple / iPhone 原生风格（macOS `Overlay` 标题栏、原生毛玻璃侧栏、大圆角克制卡片、SF Pro / 苹方排版、单强调色 `#007AFF`）；`Cmd+K` / 切文档 / 菜单栏呼出 **0ms 零动画**，按钮按压 `scale(0.97)`，面板/抽屉弹簧 100% 可中断。

## 3. ⛔ 已废弃 / 明确不做
- Fork 开源 Obsidian 仿品（如 `Textus` / `Logseq` / `SiYuan` / `Zettlr`）→ 采纳自建 Rust Core + Tauri v2 + CodeMirror 6。
- Fork `hyprnote/Anarlog` 或使用 `BlackHole` 虚拟声卡 / `Screenpipe` → 采纳内嵌 Swift 6 Core Audio Process Tap。
- 与真 Obsidian 共生跳转写作 → 彻底替代 Obsidian，单窗口闭环。
- 维护 `claude-obsidian` 重型 JSON 账本 → 自由纯 Markdown + 轻量同步 `index.md`/`log.md`。
- V0.1 明确不做：2D/3D 关系图谱、Canvas 白板、Obsidian 社区 JS 插件加载器、iOS 客户端、内置 2GB+ 本地离线 ASR 模型、24/7 常驻监听/相册/邮件同步、云对象存储（TOS/OSS）强依赖。

## 4. ⚠️ 代码与真相不一致（待清理）
（暂无，新项目初始化中）

## 5. 拍板记录
> 仅记同时满足「逆转成本高 + 缺上下文会困惑 + 有被否决替代方案」的拍板；被彻底推翻的旧行直接删除（旧方案写入新行“否决了什么”，历史靠 Git 留痕）。

| 日期 | 决定 | 否决了什么 | 原因 |
|---|---|---|---|
| 2026-12-25 | 自建 Rust Agent-Native Core + Tauri v2 + CodeMirror 6，单窗口彻底替代 Obsidian | Fork `Textus`/`Logseq`/`SiYuan` 或仅做共生轻预览壳 | 避免背负 Human-GUI-First 历史债，同时满足用户不切换应用与严格 Agent-Native Parity 诉求 |
| 2026-12-25 | `Knote.app` 菜单栏常驻单宿主 + `knote` UDS 极薄代理 | 独立常驻 `launchd` 后台守护进程 + 跨二进制共享 Keychain | 实测本机无 Apple Developer ID，单宿主可彻底消除跨二进制 Keychain 弹窗、TCC 归属错乱与 Milvus Lite 并发锁冲突 |
| 2026-12-25 | 双轴安全门禁（本地访问权 × 云端 LLM 出站策略）+ 三级 ACL + 多文件原子提案 | 仅做单一路径读写权限、允许 Agent 直接调 `project.upsert_binding` | 封堵 Prompt 注入读取宿主机敏感目录（如 `~/.ssh`），并防止闭源代码与个人私有笔记无感知外发云端模型 |
| 2026-12-25 | 纯 API Key 本地静音分片 + 双轨立体声物理分人 + `.m4a` 自动 `.gitignore` | 强制配置火山 TOS 对象存储、把 `.m4a` 直接提交进 GitHub | 降低配置门槛、零模型区分「我/对方」，且避免多场长会音频撑爆 GitHub 100 MB 仓库限制 |
| 2026-12-25 | `wiki/` 采用自由纯 Markdown + 轻量同步 `index.md`/`log.md` | 继续维护 `claude-obsidian` 的 `claim-ledger`/`source-ledger` 账本 | 去掉偏重的学术账本仪式，保持提案引擎简洁且人眼目录清晰 |
