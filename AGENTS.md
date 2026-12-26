# Knote — 仓库协作与工程护栏

<!-- living-truth:begin -->
## Living Truth & 工程护栏
- 开工（含 brainstorming、设计、改功能、修 bug）前先读 `docs/TRUTH.md`（若已拆为导航首页，按目录只加读本次波及的 `docs/truth/*.md`）。
- 代码与 `docs/TRUTH.md` 冲突时以 `docs/TRUTH.md` 为准；没写到的问用户；禁止按旧代码补已废弃功能。
- 用户纠正方向、否决方案或拍板规则时，当场按 living-truth Skill 处理：产品/架构边界真相更新 `docs/TRUTH.md` 并单独提交；重复出现的工程/代码错（≥2 次）走五级防错硬化。
- 收尾提交或放弃分支前，按 living-truth Skill 检查是否需要随代码同步更新或保留 `docs(truth):` 提交；大里程碑后可显式触发文档与架构体检/GC。
- 涉及状态流转、数据结构或跨模块接口变更进入 `writing-plans` 前，先对照 `docs/TRUTH.md` Owner 边界表核对/明确核心数据形状、唯一写入 Owner 与非法状态约束（纯样式/文案/小修跳过）。
- 代码审查缺陷必须附真实复现命令或测试失败输出，未验证推测单列且不阻塞主线。
- 提问分流：产品边界、架构越界、废弃项、第 4 栏待清理与不可逆操作停下来出决策卡片；纯内部可逆实现细节直接按最优实践执行并汇报结果。
- `docs/superpowers/` 下的文件是历史施工记录，不代表现状；严禁另建 `docs/ARCHITECTURE.md` 或提交 `archify` HTML/SVG 当真相源。
<!-- living-truth:end -->

## UI 工程护栏
- 前端界面与动效实现优先遵循 `/apple-design` 与 `/emil-design-eng`（高频键盘操作 0ms 零动画、按压 `scale(0.97)` 即时反馈、抽屉/面板阻尼弹簧 100% 可中断），交互成型后使用 `/interrupt-ui` 与 `/break-ui` 验收。
- 凡涉及核心交互或 UI 改动，必须先在真浏览器边看边改并补充可复跑的 Playwright 测试（内置 0 非预期 4xx/5xx、媒体 DOM 完整、Console 0 报错硬断言）。

## macOS Tauri v2 桌面端与发版硬护栏
- **应用内拖拽禁依赖原生 HTML5 `draggable`**：Tauri v2 macOS 默认 `dragDropEnabled: true` 会拦截 WKWebView 内 HTML5 拖拽；应用内树/列表拖拽一律使用 Pointer Events，悬浮拖拽胶囊等 `position: fixed` 浮层必须经 `createPortal(..., document.body)` 逃逸分栏 `overflow: hidden` 容器。
- **Playwright 必验 macOS Overlay 顶栏态**：涉及侧栏/顶栏布局改动时，E2E 必须显式给 `document.documentElement` 加上 `is-tauri`（模拟 80px 交通灯留白）并用 `boundingBox()` 断言关键元素零重叠。
- **DMG 发布前 `codesign` 硬门禁**：`tauri.conf.json` 无 Apple Developer ID 时必须显式配置 `"signingIdentity": "-"`；上传任何 `.dmg` 前必须先挂载并对其中 `.app` 执行 `codesign --verify --deep --strict` 确认 `valid on disk`，并在 Release 说明中写明未公证应用的 `xattr -cr` 解锁命令。
