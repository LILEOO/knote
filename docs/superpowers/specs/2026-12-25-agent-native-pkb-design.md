# Knote — Agent-Native 个人知识与记忆工作台设计文档

- **日期**：2026-12-25
- **项目目录**：`knote/`
- **应用名称**：`Knote`（CLI：`knote`，Bundle ID：`dev.knote.app`，运行态目录：`~/Library/Application Support/Knote/`）
- **状态**：Ready for Approval（已通过独立 Builder Check 并合入全部修订）

---

## 1. 产品意图与核心动机（Intent & Why）

### 1.1 要解决的真实问题
用户当前的个人知识与研发工作流存在明显的**多应用与数据割裂**：
- 文档与笔记放在本地 Markdown Vault（如 `~/Documents/KnoteVault`），但代码项目散落在独立代码目录（如 `~/workspace/<project>`）且不能塞进 Vault（会引发嵌套 Git 冲突与性能崩溃）；
- 沟通录音依赖豆包 / 元宝等外部工具录制和转写，再手工导出、去重、替人名、归类；
- 整理与知识沉淀在外部 AI 工具里完成，缺乏统一视角把「同一个项目的文档 + 录音 + 代码仓 + 长期沉淀」关联起来。

**终极目的**：服务**长期项目复盘与未来求职**（留存可溯源的一手工程与业务事实，跨项目沉淀职业档案与踩坑经验），同时承接个人定向学习（`学习/`）与零负担日常暂存/冷归档（`归档/`）。

### 1.2 核心定位
打造一款 **macOS 桌面端、Local-First、Agent-Native、彻底替代 Obsidian** 的一体化个人知识与记忆工作台：
1. **单窗口闭环，彻底替代 Obsidian**：阅读、编辑 Markdown、双链关联、录音采集、项目聚合、AI 问答与沉淀审批全部在 `Knote` 内闭环完成，尽量不切换应用。
2. **Agent-Native 架构（Parity + Atomic Primitives）**：业务能力先作为无头原子原语存在（Headless Core），桌面 UI、内置 Agent、外部编程代理（Antigravity / Claude Code / Codex）与 CLI 共享同一套原子工具、安全边界与实时状态。
3. **人主权分层 + 零黑盒绑定**：100% 直接读写标准纯 Markdown Vault（原生兼容既有 Obsidian 目录），所有内部数据库均为可随时删除重建的**影子索引**；所有破坏性、跨文件、绑定外部目录及 `wiki/` 沉淀操作均通过**类型化原子提案队列**经人类审批落盘。

---

## 2. 目标、非目标与反目标（Goals / Non-Goals / Anti-Goals）

### 2.1 V0.1 核心目标（Goals）
1. **完整替代 Obsidian 的日常写作与阅读能力**：
   - 文件树浏览、多标签/分屏、CodeMirror 6 所见即所得实时预览（Live Preview：光标离开渲染样式，光标进入行内展开源码）、YAML Frontmatter 属性卡片、`[[wikilinks]]` 自动补全与 `Cmd+Click` 跳转、反向链接面板、表格/代码块/KaTeX 公式/Mermaid 图表、内嵌图片（粘贴自动落盘）与 PDF 预览、`Cmd+K` 全局秒搜（词法检索 `<50ms`）。
2. **项目聚合视角（关联文档、录音与外部代码仓，不混 Git）**：
   - 每个项目绑定：Vault 内项目资料目录 + 可选外部只读代码仓路径（展示分支、近期提交摘要及按授权查阅源码，绝不把代码迁入 Vault）+ 关联的 `wiki/` 沉淀页。
   - 右侧上下文栏自动聚合：同项目原件、反向链接、语义相似笔记、代码仓近期动态与沉淀状态。
3. **双入口录音采集与音频时间戳联动**：
   - **入口 A（豆包/元宝文字稿一键导入）**：粘贴或拖入外部转写稿，结合项目术语/说话人表自动去重、纠错、标准化为干净 Markdown 并落入目标项目目录（Vault 内只保留干净单份，原始粘贴稿在应用本地缓存短期保留 7 天供反悔重洗）。
   - **入口 B（App 内一键录音 + 纯 API Key BYOK ASR）**：基于 macOS 14.2+ 原生 Core Audio Process Tap 双轨录制（左声道 = 自己麦克风「我」，右声道 = 系统会议音频「对方」），免装 BlackHole 虚拟声卡；停止后在本地按静音分片直传 BYOK ASR API（零云对象存储配置），音频原件 `.m4a` 留在项目目录（自动写 `.gitignore` 不推 GitHub），正文支持点击 `[mm:ss]` 时间戳跳转播放。
4. **Agent-Native 统一内核与外部联动**：
   - 单宿主 `Knote.app` 常驻 macOS 菜单栏，持有唯一 Headless Core，同时服务桌面 UI、内置右侧 Agent 面板、外部 MCP（`knote mcp --stdio` 代理）与本地 CLI（`knote` 代理）。
5. **人机共治的沉淀与睡眠巩固（Typed Multi-Op Proposal Engine）**：
   - 支持**主动沉淀**与**定时睡眠巩固**（支持 Mac 休眠/退出错过窗口后的下次唤醒自动补跑）；
   - 所有跨文件移动/重链、改写 `wiki/`、更新术语表、提议绑定外部代码仓，统一产出带原文出处指针与多文件 `base_sha256` 乐观锁的结构化提案，在主区红绿 Diff 审批台逐条确认后原子落盘。
6. **Apple / iPhone 原生级外观与交互质感**：
   - 遵循 Apple HIG、`/apple-design` 与 `/emil-design-eng`：macOS 原生毛玻璃侧边栏、大圆角克制卡片层级、SF Pro + PingFang SC 光学排版、浅/深双主题；高频操作（`Cmd+K`、切文件、菜单栏呼出）**0ms 零动画瞬开**；按压 `scale(0.97)` 即时反馈；抽屉/面板使用物理阻尼弹簧且 **100% 中途可中断**。

### 2.2 V0.1 明确非目标（Non-Goals，后置至 V0.2+）
- 2D / 3D 知识关系图谱可视化、无限白板（Canvas）；
- 兼容加载 Obsidian 社区 JS 插件生态；
- iOS / iPadOS 独立客户端（纯 Markdown + Git 保留未来扩展能力）；
- 内置 2 GB+ 本地离线 ASR 模型（如 `mlx-whisper` / `FunASR`，V0.1 仅预留 `AsrProvider` 扩展接口）；
- 24/7 全天候常驻录麦、Apple Photos 搜图、IMAP 邮件与日历同步；
- 云端账号体系、在线同步服务、云对象存储（TOS/OSS）依赖或多人实时协同。

### 2.3 反目标（Anti-Goals，触碰即视为架构失败）
- **数据黑盒化**：正文、双链、项目清单或术语映射锁在私有数据库，脱离 `Knote` 后无法在文件系统直接阅读维护。
- **硬禁区泄漏（P0 红线）**：`秘钥存储/` 被任意模块读取、扫描、建索引、传给 `memsearch`、暴露给 MCP 或发往外部模型。
- **未授权云端出站（P0 红线）**：未经项目显式授权把公司/客户闭源代码仓源码 Diff 发送至云端 LLM，或定时睡眠任务静默扫描并外发 `notes/`、`private/` 等只读保护区。
- **Agent 越权逃逸或静默写脏 Vault**：Agent 擅自绑定宿主机任意路径（如 `~/.ssh`）、改写只读保护区（`notes/`、`private/` 及配置追加路径），或未经人类审批直接覆写 `wiki/`。
- **假 Agent-Native（双轨逻辑）**：前端私藏业务写盘逻辑，绕过 Core 导致 UI 与 MCP/CLI 能力不对等。

---

## 3. 已评估的架构方案与选型结论（Approaches）

在架构收敛阶段对比了 3 条真实路线，用户最终拍板 **路线 A**：

| 路线 | 核心做法 | 权衡与代价 | 结论 |
| --- | --- | --- | --- |
| **路线 A（已拍板）**：自建 Agent-Native Core + Tauri v2 + CodeMirror 6 编辑器内核 | 以 Rust Headless Core 为唯一内核，集成 `Knote.app` 菜单栏单宿主（内含 Swift Core Audio 采集、Keychain、SQLite FTS5、可选 `memsearch` 串行桥接），前端用 Tauri v2 + React + Obsidian 同款内核 **CodeMirror 6** 打造 Apple/iPhone 风格完整工作台 | **优点**：100% 干净的 Agent-Native 基因，零重型第三方 GUI 历史债，完全掌控安全/出站红线与苹果视觉质感。<br>**代价**：编辑器高级细节（Live Preview、表格、快捷键）需按阶段迭代打磨。 | **✅ 采纳** |
| **路线 B（已否决）**：Fork 开源 Tauri Obsidian 替代品（`CatVinci-Studio/Textus`，MIT）二次开发 | 基于 `Textus` 裁剪插件并叠加录音、项目绑定、睡眠巩固与完整 MCP | **优点**：首日即可拿到接近成品的 Markdown 编辑器壳。<br>**代价**：编辑器中心架构改造成严格 Agent-Native Parity 成本高；年轻项目 Fork 后脱离上游且背负无关插件/白板债务。 | **❌ 否决** |
| **路线 C（已否决）**：与真 Obsidian 共生（轻量预览壳或纯菜单栏浮窗） | 不做完整编辑器，复杂阅读/写作一键唤起本机 Obsidian | **优点**：V0.1 工程量最小。<br>**代价**：违背“彻底替代 Obsidian、单窗口尽量不切应用”的核心体验目标。 | **❌ 否决** |

> 同步排除的其他开源底座：Obsidian 本体（闭源）、Logseq（大纲块语法强绑定）、SiYuan（私有 `.sy` JSON 非纯 `.md`）、Zettlr（Electron 学术向）、Anarlog/hyprnote（144 crates + GPUI + SQLite 主库，仅借鉴其 MIT Core Audio 思路不 Fork）、Screenpipe（非纯开源且全天截屏噪音大）、BlackHole（需装虚拟声卡驱动）。

---

## 4. 系统架构、进程所有权与安全边界（Architecture & Security）

### 4.1 单宿主菜单栏运行时模型（适配本机无 Apple Developer ID 现实）

实测本机无 Apple Developer 代码签名证书（`0 valid identities found`），针对 macOS TCC 权限（麦克风/系统录音）与 Keychain 跨二进制访问限制，确定采用 **「菜单栏常驻单宿主 `.app` + 极薄 CLI/MCP 代理」** 架构（我方工程定案）：

```text
┌────────────────────────────────────────────────────────────────────────────┐
│  外部入口（极薄代理，不直接持锁/不直接读 Keychain/不直接采音频）               │
│  • `knote` CLI / `knote mcp --stdio`（供 Antigravity / Claude Code / Codex） │
│    └─ 读取 ~/Library/Application Support/Knote/runtime.json (0600)          │
│       通过 Unix Domain Socket + 会话 Bearer Token 转发至常驻宿主              │
└────────────────────────────────────┬───────────────────────────────────────┘
                                     │ Local UDS / HTTP+WS (Bearer Auth)
┌────────────────────────────────────▼───────────────────────────────────────┐
│  唯一常驻单宿主：Knote.app（Tauri v2，关主窗后轻驻留 macOS 菜单栏）            │
│                                                                            │
│  [React 19 + TS + CodeMirror 6 UI]  ◄── IPC / Event Bus ──► [Rust Core]    │
│                                                                            │
│  Rust Core 唯一业务内核（crates/core）：                                     │
│   1. PathGuard & EgressPolicy   双轴门禁（本地访问权 × 云端 LLM 出站策略）   │
│   2. VaultService               原子写盘、SHA-256 锁、.gitignore 音频护栏    │
│   3. MarkdownGraphEngine        notify 监听、[[双链]]/反链、SQLite FTS5     │
│   4. ProjectRegistry            Vault 目录 ↔ 外部只读代码仓 ↔ Wiki 聚合     │
│   5. GlossaryService            专有名词/错词与说话人映射（.agent-kb/）       │
│   6. ProposalService            类型化多文件原子事务提案引擎                 │
│   7. CaptureOrchestrator        豆包清洗 + 内嵌 Swift 音频 + 本地分片 BYOK ASR│
│   8. AgentRuntime & ToolRegistry统一原语注册表 + 内置 BYOK LLM Agent Loop    │
│   9. SleepScheduler             定时巩固 + 休眠/退出错过窗口唤醒补跑         │
│                                                                            │
│  宿主内受控执行器：                                                          │
│   • macOS Keychain 凭据管理（唯一持有进程，避免跨二进制弹窗）                 │
│   • Swift 6 Core Audio Process Tap（随 Knote.app 签名边界打包与调度，TCC统一）│
│   • 可选 memsearch 串行桥接（单写者队列 + 仅扫 PathGuard 白名单，故障平滑降级）│
└────────────────────────────────────┬───────────────────────────────────────┘
                                     │ 本地文件 I/O
┌────────────────────────────────────▼───────────────────────────────────────┐
│  唯一真相源：<VAULT_ROOT>（纯 .md + Git） + 外部代码仓（只读）              │
└────────────────────────────────────────────────────────────────────────────┘
```

- **App 彻底退出时的兜底**：若用户显式 `Cmd+Q` 退出 `Knote.app`，外部执行 `knote` 或 MCP 连接时，默认自动以静默菜单栏模式唤醒宿主（`open -g -j -a Knote --args --background`）等待 socket 就绪后执行；传入 `--no-autolaunch` 则直接返回明确错误码。
- **Mac 休眠 / 错过的定时巩固**：不另装易与主 App 争锁的独立 `launchd` 守护进程；`Knote.app` 内的 `SleepScheduler` 持久化上次执行游标与计划时间表，一旦 Mac 唤醒或 App 重新启动发现已错过窗口（且距上次成功超过最小冷却间隔），自动补跑并推送轻提醒。

### 4.2 数据与存储所有权（Data Ownership）

| 层级 | 存储位置 | 内容与格式 | 所有权与规则 |
| --- | --- | --- | --- |
| **Vault 业务正文** | `<VAULT_ROOT>/`（默认 `~/Documents/KnoteVault`，可由 `KNOTE_VAULT_ROOT` 指定） | 纯 `.md`、YAML Frontmatter、`[[wikilinks]]`、图片/PDF/录音 `.m4a` | 人类第一主权；保持既有目录结构（根目录项目文件夹、`学习/`、`wiki/`、`归档/`、`Attachments/`） |
| **Vault 轻量清单** | `<VAULT_ROOT>/.agent-kb/`（纯文本 YAML，可入 Git） | `config.yaml`（目录边界与出站策略）、`projects.yaml`（项目 ↔ 代码仓 ↔ Wiki 映射）、`glossary.yaml`（专有名词/错词与说话人映射） | 人类可读可手改，严禁向 Vault 写入二进制数据库 |
| **音频 `.m4a` 与 Git 隔离** | 物理留在对应项目目录（`<=5` 文件平铺，`>5` 放 `录音/`），同时写入 `<VAULT_ROOT>/.gitignore` | `*.m4a` / `*.wav` 不推 GitHub，只把轻量的 `.md` 逐字稿推入 Git 远端 | 首次接入 Vault 或首次保存录音时，若 `.gitignore` 未覆盖音频后缀则经一次确认自动追加；移动逐字稿时同步联动移动伴生音频并更新 `audio:` 路径 |
| **影子索引与运行态** | `~/Library/Application Support/Knote/` | `shadow.sqlite`（FTS5/双链边表/哈希）、`proposals/`（待审提案队列）、`sessions/`（对话历史）、`import-cache/`（豆包原始粘贴稿 7 天短期缓存）、`memsearch-data/`（Milvus Lite 衍生库）、`runtime.json`（`0600`） | 影子索引删掉后重启数秒内可全量重建；`import-cache/` 不进入搜索与睡眠巩固 |
| **敏感凭据** | macOS Keychain（归属 `Knote.app`） | 外部 LLM / ASR API Key | 严禁明文落盘至 Vault 或任何配置文件 |

### 4.3 双轴安全与隐私门禁（`PathGuard` × `EgressPolicy`）

所有文件读写、索引、搜索、MCP、内置 Agent、睡眠巩固与 `memsearch` 同步必须经过 `PathGuard`（先做 `canonicalize()` 防软链接逃逸），并强制执行**两套正交策略轴**：

| 区域 / 路径 | 轴 1：本地访问与写权限 | 轴 2：云端 LLM 出站策略（`egress_policy`） |
| --- | --- | --- |
| **硬禁区**（默认 `秘钥存储/`、`.git/`、`.vault-meta/`、`.obsidian/`，不可由 Agent 移除） | `hard_deny`：全面禁止读、写、扫描、建索引与传给 `memsearch` | `never`：严禁任何形式出站 |
| **只读个人保护区**（默认 `notes/`、`private/`，可通过 `KNOTE_PROTECTED_PATHS` 追加） | `human_only_write`：仅桌面编辑器内人类显式按键保存可写；**所有 Agent 与提案禁止改写**（允许读取、建索引与被 `[[双链]]` 引用） | `explicit_only`：仅当用户主动向 Agent 提问或显式 `@引用` 时允许出站；**定时睡眠巩固默认不扫描、不出站** |
| **绑定外部代码仓**（仅限人类在 UI 或审批提案注册的路径） | `read_only_repo`：全局严格只读，绝不向外部代码仓写文件 | 默认 `metadata_only`（仅出站 Git 提交日志、分支、文件树）；**源码正文与代码 Diff 必须由用户在项目卡片显式开启 `allow_source_egress: true` 才允许出站** |
| **`wiki/` 与 `.agent-kb/glossary.yaml` / `projects.yaml`** | `proposal_only`：人类可在编辑器/设置直改；**Agent 仅能通过 `proposal.create` 提议变更** | `allowed`（归属公开/可沉淀工作上下文） |
| **项目文件夹 & `学习/`** | `normal`：人类直写；Agent 可做安全新增（新建笔记/导入清洗稿），**已有文件改写与跨文件移动统一走 `proposal.create`** | `allowed` |
| **冷归档区（`归档/`）** | `normal`（允许人工查阅与主动检索） | 主动搜索命中时允许出站；**定时睡眠巩固默认跳过** |

### 4.4 三级调用者 ACL（彻底消除权限矛盾与目录绑定越权）

Core 在 `ToolRegistry` 入口强制区分三类调用者身份：
1. **`HumanUI`**（来自 `Knote.app` 主界面显式操作）：拥有 `vault.write_note_human`、`project.upsert_binding`（经 macOS 原生目录选择器）、`proposal.approve`、`proposal.reject` 与全部只读原语权限。
2. **`InteractiveAgent`**（App 内置右侧 Agent 面板 + 外部 MCP + CLI）：
   - 允许全部受 `PathGuard` & `EgressPolicy` 约束的只读与检索原语；
   - 允许**无破坏性 L1 新增**：`vault.create_note`（目标非 `wiki/`、非保护区且文件尚不存在）、`capture.import_transcript`（写入新清洗稿至项目目录，不覆盖已有文件）、`capture.recording_*`（路由给 `Knote.app` 执行）；
   - **禁止直接调用** `project.upsert_binding`（杜绝 Prompt 注入绑定 `~/.ssh` 等宿主机目录！Agent 只能提交 `project_bind` 提案由人类审批）及所有覆盖/跨文件写操作（统一走 `proposal.create`）。
3. **`SleepAgent`**（定时/手动睡眠巩固任务）：
   - 仅可读增量变更（自动排除 `秘钥存储/`、`归档/`、以及默认排除 `notes/` 与 `private/` 等保护区；外部代码仓按各项目 `egress_policy` 裁剪）；
   - **唯一写原语为 `proposal.create`**。

---

## 5. Agent-Native 原子原语与类型化多文件提案引擎

### 5.1 原子原语契约（UI / 内置 Agent / 外部 MCP / CLI 共享）

| 命名空间 | 原子原语 | 权限归属与关键行为 |
| --- | --- | --- |
| `vault.*` | `list_tree`, `read_note`, `search`, `get_links` | 全调用者可用；`search` 支持 `lexical`（SQLite FTS5）/ `semantic`（`memsearch`）/ `hybrid`；全部经 `PathGuard` 过滤 |
| `vault.*` (写) | `write_note_human`, `create_note` | `write_note_human` 仅限 `HumanUI`；`create_note` 仅允许在非 `wiki/`、非保护区新建不存在的文件；**任何改写已有文件或跨文件移动/归档（含重链）统一走 `proposal.create`** |
| `project.*` | `list`, `get`, `git_summary`, `list_repo_tree`, `read_repo_file`, `upsert_binding` | 外部代码仓严格只读；`read_repo_file` 受项目 `allow_source_egress` 校验；`upsert_binding` 仅限 `HumanUI`（Agent 提议绑定须走 `proposal.create(kind="project_bind")`） |
| `capture.*` | `import_transcript`, `recording_start`, `recording_stop`, `recording_status`, `transcribe_audio` | `import_transcript` 将原始粘贴暂存 `import-cache/`（7 天）并产出单份干净 Markdown；`recording_*` 统一由 `Knote.app` 宿主驱动内嵌 Swift 侧车；`transcribe_audio` 走本地分片直传 BYOK ASR |
| `glossary.*` | `list`, `lookup` | 读取 `.agent-kb/glossary.yaml`；新增或修正映射一律走 `proposal.create(kind="glossary_merge")` |
| `proposal.*` | `create`, `list`, `get`, `approve`, `reject` | `create` 全调用者可用；`approve` / `reject` 仅限 `HumanUI`（或带显式人类确认参数的本地 CLI） |
| `memory.*` | `sleep_run`, `index_status`, `reindex` | `sleep_run` 在 `SleepAgent` 受限权限下运行并仅产出提案；`reindex` 触发 FTS5 与可选 `memsearch` 增量/全量重建 |

### 5.2 类型化多文件原子事务提案引擎（`ProposalService`）

为了同时承接 L1 跨文件整理与 L2 知识沉淀，每条提案是一个**带多文件乐观锁的原子操作包**，支持 5 种操作类型（单条提案可组合多项操作，例如“更新 `wiki/` 职业档案 + 顺带同步 `wiki/index.md` 与 `wiki/log.md`”）：

1. **`edit_file`**：目标路径 + `base_sha256` + Unified Diff + 原文溯源 `source_refs[]`（文件路径 + 行号/音频时间戳）。
2. **`create_file`**：目标路径（校验尚不存在）+ 初始全文 + `source_refs[]`。
3. **`move_and_relink`**：将主笔记（及其 Frontmatter `audio:` 关联的伴生 `.m4a` 文件）移动/归档至新路径，并携带所有受影响非保护区笔记的 `[[wikilinks]]` 更新 Diff 与各自 `base_sha256`。
   - **只读保护区反链处理规则**：若扫描到指向被移动文件的 `[[wikilink]]` 位于 `notes/`、`private/` 等只读保护区内，Core **绝不将其加入自动写入集**，而是在提案警告栏明确提示（`“受保护文件 X 引用了此笔记，已跳过自动改写”`），保留 Obsidian 短名解析兼容或交由用户自行决定。
4. **`glossary_merge`**：向 `.agent-kb/glossary.yaml` 结构化追加/修订专有名词、错词映射或说话人别名（校验 `glossary.yaml` 的 `base_sha256`）。
5. **`project_bind`**：提议在 `.agent-kb/projects.yaml` 中新增或修改外部代码仓路径及默认出站级别（`metadata_only`），经人类审批生效。

**原子提交校验**：用户点击「接受」时，Core 一次性重算并比对所有涉及文件的当前 SHA-256——**任一文件已被外部修改则整单拒批并提示冲突，不留下半截落盘**；全部通过后通过临时文件 + `fsync` + `rename` 顺序原子落盘并广播事件刷新 UI 与影子索引。

---

## 6. 关键业务链路详述

### 6.1 双入口录音与纯 API Key 本地分片 ASR 管线
1. **豆包 / 元宝文字稿一键导入**：
   - 在顶部点 `🎙 / 导豆包` 或直接将 `.txt`/`.md` 拖入窗口，选择目标项目（默认当前所在项目）。
   - 原始粘贴文本先写入 `~/Library/Application Support/Knote/import-cache/`（保留 7 天，不入 Vault 与索引）；Core 结合项目 `glossary.yaml` 去重、校准说话人与专有名词，在主区快速预览确认后，**在 Vault 目标项目目录只落盘 1 份干净的标准 Markdown**。
2. **App 内一键录音 + 双轨物理分人 + 本地分片直传 BYOK ASR**：
   - 点击录音按钮或全局快捷键，菜单栏出现红点计时与实时电平波形；`Knote.app` 内部启动 Swift 6 Core Audio Process Tap 采集：
     - 默认 **双轨模式（麦克风 + 系统会议音）**：录为双声道立体声 `.m4a`（**左声道 L = 本地麦克风「我」，右声道 R = 系统会议音频「对方」**）；也支持仅麦克风 / 仅系统音模式。
   - 停止录音后，音频原件 `.m4a` 先安全落盘至项目目录（并由 `.gitignore` 护栏确保不推 GitHub）。
   - **本地分片直传（零云对象存储配置）**：Core 在本地按静音/VAD 将 L/R 有效语音切分为每片 `<= 10–15` 分钟且 `< 20 MB` 的片段（避开 Whisper 25 MB 限制与长音频 URL 要求），带精确时间偏移直传已配置的 BYOK `AsrProvider`：
     - 首期内置统一 `AsrProvider` 适配：**Google Gemini 多模态音频**、**OpenAI / Groq Whisper 兼容接口**、**火山引擎/豆包直传与流式语音识别**。
   - **拼接与联动**：Core 按绝对时间戳把 L 轨（「我」）与 R 轨（「对方」或 ASR 返回的多说话人标签）按时序合并为干净逐字稿 `.md`（Frontmatter 写入 `audio: ./xxx.m4a`），并结合 `glossary.yaml` 提示疑似错词。
   - 打开逐字稿时，编辑器顶部吸附 Apple 风格音频播放条，点击正文中任意 `[mm:ss]` 时间戳跳转播放并联动高亮当前段落。
3. **内置 Agent 与睡眠 LLM Providers（BYOK）**：
   - 首期内置 **OpenAI-Compatible**（天然覆盖 DeepSeek、火山方舟、OpenRouter、本地 Ollama `127.0.0.1:11434`）与 **Google Gemini API**，API Key 统一存 `Knote.app` 的 macOS Keychain。

### 6.2 `wiki/` 共存规则与睡眠巩固（Sleep Consolidation）
- **自由 Markdown + 轻量目录同步（不再维护重型账本）**：
  - `Knote` 将 `<VAULT_ROOT>/wiki/` 视为标准纯 Markdown，**不再维护 `claude-obsidian` 的 `claim-ledger.json` / `source-ledger.json` 与 `.vault-meta/` 账本**。
  - 当提案新建或显著更新 `wiki/` 页面时，可在同一原子提案中顺带生成 `wiki/index.md`（目录项）和 `wiki/log.md`（一行变更摘要）的增量 Diff，一并交由用户审批，保持人类目录整洁。
- **睡眠巩固执行边界**：
  - 支持「手动一键运行」与「定时唤醒（默认关闭，用户开启后按计划运行，Mac 休眠错过则唤醒补跑）」；
  - 仅扫描自上次游标以来的增量变更，**严格跳过 `秘钥存储/`、`归档/`，且默认跳过只读个人区（`notes/`、`private/`）**；外部代码仓按项目配置默认仅拉取 Git 提交摘要；
  - 严禁生成冗长废话综述，仅产出 3 类高信噪比提案进入顶部 `🌙 收件箱`：① 疑似新术语/错词映射（`glossary_merge`）；② 已有 `wiki/` 职业档案/`三次法则`/项目总览的精确增量 Diff（附原文出处）；③ 根目录散乱文件的归类/归档建议（`move_and_relink`）。

---

## 7. 视觉与交互规范（Apple / iPhone 原生风格）

在 macOS 桌面端，将用户指定的 **iPhone 风格** 落地为 **Apple 第一方跨端统一设计语言**（参考 Apple Notes + Things 3 + Craft），并严格遵循 `/apple-design` 与 `/emil-design-eng`：

### 7.1 视觉系统
- **窗口与材质**：Tauri v2 启用 macOS `titleBarStyle: Overlay`（交通灯融入左侧栏顶部），左侧导航栏使用原生毛玻璃半透明材质（macOS Vibrancy / `NSVisualEffectView`）；主阅读区采用纯净高对比度底色（浅色 `#FFFFFF` / 卡片 `#F5F5F7`；深色 `#1C1C1E` / 卡片 `#2C2C2E`），禁用纯黑 `#000000` 与廉价霓虹渐变。
- **圆角与层级**：连续大圆角卡片层级（面板/卡片 `12px–16px`，输入框/选中态 `8px–10px`，胶囊按钮 `9999px`），靠细腻层级明暗差与低透明度 `1px` 发丝线分隔空间。
- **字体排版**：西文 `-apple-system, BlinkMacSystemFont, "SF Pro Text"`，中文 `"PingFang SC"`，等宽 `"SF Mono"`；阅读正文 `68–76ch` 舒适行宽、`1.65–1.75` 行高，支持字号档位切换。
- **色彩克制**：全局单一系统强调色（iOS Blue `#007AFF` / 暗色 `#0A84FF`），语义色仅限录音红（`#FF3B30`）、审批通过绿（`#34C759`）与警告橙（`#FF9500`）。

### 7.2 交互与动效铁律（`/emil-design-eng` + `/apple-design`）
- **高频 0ms 零动画**：`Cmd+K` 全局搜索、侧栏切文档、Tab 切换、菜单栏呼出——**瞬开瞬切，绝不加过渡延迟**。
- **即时按压反馈**：所有按钮与胶囊控件 `:active` 施加 `transform: scale(0.97)`（`120ms cubic-bezier(0.23, 1, 0.32, 1)`）。
- **100% 可中断物理弹簧**：右侧面板展开/收起、提案审批抽屉、录音悬浮条采用 critically damped 弹簧（`bounce: 0, duration: 0.32`），任意时刻反向操作或按 `Esc` 从当前呈现值平滑折返，绝不锁定点击输入；动效仅用 `transform` / `opacity`，尊重 `prefers-reduced-motion`。
- **前端验收路径**：实现阶段走 `/emil-design-eng` + `/apple-design` 边看边改；交互完成后执行 `/interrupt-ui`（测快速连点打断）与 `/break-ui`（测超长中文项目名、空 Vault、100+ 录音条目、超长多文件 Diff 边界）。

---

## 8. 单窗口信息架构与线框布局

```text
┌────────────────────────────────────────────────────────────────────────────┐
│ ● ● ●  │  [🔍 搜索项目/笔记/录音  ⌘K]    [🎙 录音 / 导豆包]    [🌙 3]  [⚙] │
├────────┴───────┬───────────────────────────────────────┬───────────────────┤
│ 左侧毛玻璃栏    │  中间主区（多标签 / 分屏）              │ 右侧栏（可折叠）   │
│                │                                       │ [关联] | [Agent]  │
│ 📂 项目空间     │  # 4. 现场对接与陈工沟通录音            │                   │
│  ▸ 星辰平台     │  [▶ 01:12 ━━━●━━━━━━━━ 08:45  1.25x] │ 🔗 同项目原件 (3)  │
│    • 文档 (2)   │  ──────────────────────────────────  │  • 全业务手册.md   │
│    • 录音 (2)   │  **我** `[00:17]`                    │  • 星辰汇总.md     │
│    • 代码仓 🔗  │  他这个网站，是不是有个后台呀？       │                   │
│    • Wiki ↗    │  ...                                  │ 💻 代码仓 (只读)   │
│  ▸ 启明看板     │  CodeMirror 6 实时预览：              │  acme-web @main   │
│                │  • [[双链]] 补全、悬停预览、跳转        │  [源码出站: 关]    │
│ 📚 学习区       │  • 表格/KaTeX/Mermaid/图片/PDF        │  • fix: 域名切换   │
│ 🧠 Wiki 沉淀    │                                       │                   │
│ 📦 归档         │  [写作/阅读]  [Diff 审批台]           │ 🧠 语义相关 & 反链 │
│ ─────────────  │                                       │  • [[星辰总览]]   │
│ 🏷 术语纠偏表   │                                       │  • [[三次法则]]   │
└────────────────┴───────────────────────────────────────┴───────────────────┘
```

---

## 9. 关键边界与容错处理

1. **并发编辑冲突**：Approve 多文件提案时，若任一目标文件已被用户在编辑器或外部修改（`base_sha256` 不匹配），整单拒批并保留双方内容提示重新生成/合并，绝不静默覆盖。
2. **macOS 权限未授权**：音频采集返回结构化权限码（`microphone_denied` / `system_audio_denied`），UI 展示原生风格引导卡并一键打开系统隐私设置；权限与异常完全隔离不崩主进程。
3. **外部 ASR / LLM 断网或超额**：录音 `.m4a` 先安全落盘，转写任务记为 `pending_asr` / `failed` 支持一键重试或切换 Provider，绝不丢失录音原件。
4. **`memsearch` 不可用或锁冲突**：单写者串行调用且只传 `PathGuard` 白名单路径；未安装或报错时无缝降级至内置 SQLite FTS5 + 术语同义词扩展，不阻塞启动与日常使用。
5. **外部代码仓路径失效**：项目卡片优雅提示“代码仓路径已失效 — 重新绑定”，不影响 Vault 文档和录音读写。

---

## 10. 仓库骨架与 Living Truth 护栏

设计文档获批后，在 `knote/` 初始化 Git 仓库，第 0 天同步接入 **`/living-truth`**（创建 `docs/TRUTH.md` + `AGENTS.md` 指针），固化核心定位、双轴安全边界、三级 ACL、单宿主运行时与已否决路线。

```text
knote/
├── AGENTS.md                   # 含 living-truth 指针与协作红线
├── docs/
│   ├── TRUTH.md                # 项目当前真相与架构 Owner 边界
│   └── superpowers/specs/      # 本设计文档
├── crates/
│   ├── core/                   # 唯一业务内核（PathGuard/Egress/Vault/Graph/Project/Proposal/Agent/MCP）
│   └── cli/                    # 极薄 CLI 与 `knote mcp --stdio` 代理二进制
├── sidecars/
│   ├── audio-capture/          # Swift 6 Core Audio Process Tap（随 Knote.app 签名边界内嵌打包）
│   └── memsearch-bridge/       # 可选 memsearch 串行语义检索适配层
└── apps/
    └── desktop/                # Tauri v2 菜单栏单宿主 + React 19 + TypeScript + CodeMirror 6
```

---

## 11. 决策归属清单（供审阅核对）

### 用户已明确拍板
1. **底层路线**：路线 A（自建 Agent-Native Core + Tauri v2 + CodeMirror 6，不 Fork 开源 Obsidian 仿品）。
2. **产品边界**：彻底替代 Obsidian，单窗口闭环尽量不切应用；外观采用 Apple / iPhone 原生风格。
3. **应用命名与路径**：名称 **`Knote`**，默认读写 `~/Documents/KnoteVault`（可通过 `KNOTE_VAULT_ROOT` 指定任意已有本地 Markdown Vault）。
4. **云端 LLM 出站策略**：分级出站，默认克制（外部代码仓默认 `metadata_only`、源码 Diff 按项目手动授权；`notes/` 与 `private/` 等只读保护区仅显式提问/引用时出站，睡眠巩固默认跳过）。
5. **录音大文件与 Git 策略**：`.m4a` 物理留在项目目录，自动写入 `.gitignore` 不推 GitHub，只同步轻量 `.md` 逐字稿。
6. **长录音 BYOK ASR 策略**：纯 API Key 零对象存储直传（本地静音切片 + 双轨立体声 `L=我 / R=对方` 物理分人）。
7. **`wiki/` 共存策略**：自由纯 Markdown + 轻量同步 `wiki/index.md` 与 `wiki/log.md`，不再维护 `claude-obsidian` 重型账本。

### 我方做出的工程默认决策（请你审阅时一并确认，有异议随时调整）
1. **单宿主菜单栏运行架构**：因本机实测无 Apple Developer ID 签名证书，确定 `Knote.app` 常驻菜单栏独占持有 Core、Keychain、Core Audio 采集与索引写锁，`knote` CLI 与 MCP 为极薄 Unix Socket 代理，错过的定时睡眠巩固在 Mac 唤醒/启动时自动补跑。
2. **三级 ACL 与安全收口**：`project.upsert_binding` 与所有破坏性/跨文件操作对 Agent 关闭直写权（防止 Prompt 注入绑定 `~/.ssh` 或任意宿主机目录），统一升级为**类型化多文件原子提案引擎**（`edit_file` / `create_file` / `move_and_relink` / `glossary_merge` / `project_bind`）；跨文件移动若命中只读保护区反链则跳过改写并显式告警。
3. **豆包原始导入文本清理策略**：原始粘贴文本仅在应用本地 `import-cache/` 保留 7 天供反悔重洗，不落入 Vault、不污染搜索与睡眠巩固，Vault 内只存 1 份干净 Markdown。
4. **Core 技术栈与可选语义外挂**：Core 选用 **Rust**（与 Tauri 宿主共享 crate，内建 SQLite FTS5，零 Node/Bun 打包负担）；`memsearch` 作为可选串行语义外挂，未装或异常时无缝降级 FTS5。
5. **首期 BYOK Provider 默认集**：LLM 默认支持 **OpenAI-Compatible + Google Gemini**；ASR 默认支持 **Google Gemini 多模态音频 + OpenAI/Groq Whisper 兼容 + 火山/豆包直传流式**。

### 留给实施者（Builder）自行决定的细节
- Rust 与前端具体三方依赖版本及模块拆包细节；
- CodeMirror 6 内部扩展组织方式与浅/深主题精确色阶 Token；
- 垂直切片实施计划排期与自动化测试夹具设计。
