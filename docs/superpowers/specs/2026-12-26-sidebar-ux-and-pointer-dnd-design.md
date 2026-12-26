# Knote 侧栏顶栏防重叠、新建目录归属与指针拖拽修复设计

- **日期**：2026-12-26
- **工作规模**：Small Change（纯前端交互与布局修复，不改后端 API 与数据格式，不改 `docs/TRUTH.md` 边界）
- **关联问题**：
  1. macOS Tauri Overlay 顶栏中 `Knote` 品牌文字与 `[+笔记]` 图标重叠。
  2. 点击顶部 `[+文件夹]` / `[+笔记]` 时默认跟随当前打开笔记所在子目录（如 `2026网站复刻交接/`），而非 `LEO_NOTE` 根目录，且弹窗无法切换目标目录。
  3. macOS Tauri v2 WKWebView 下原生 HTML5 `draggable` 拖拽失效，且目录占满时缺乏将嵌套项拖回 Vault 根目录的显式落点。

## 意图与目标

- **目标**：
  1. 彻底消除 macOS 侧栏顶栏碰撞，保持原生 Overlay 标题栏清爽可拖拽。
  2. 让顶栏新建操作与 Obsidian 一致（默认落到 Vault 根目录），同时在弹窗中显式可切换目标目录，杜绝误建。
  3. 在 macOS Tauri WKWebView 与浏览器中实现可靠、跟手、可中断的文件树拖拽移动，且能轻松将任意子目录/文件拖回 Vault 根目录，并提供右键「移动到…」作为无拖拽替代路径。
- **非目标 / 反目标**：
  - 不引入第三方重型拖拽库（如 dnd-kit / react-dnd）。
  - 不关闭 Tauri 原生 `dragDropEnabled`（保留未来 Finder 外部拖入绝对路径的能力）。
  - 不做树内手动排序（保持按目录/名称确定性排序，拖拽仅表示“移动到目标目录”）。

## 方案对比与决策（Approaches）

| 方案 | 做法 | 权衡 | 结论 |
| --- | --- | --- | --- |
| **方案 A（已选）** | 改用 Pointer Events 指针拖拽（5px 阈值启动 + 半透明跟随胶囊 + 顶栏 `LEO_NOTE` 根目录落点）+ 右键「移动到…」弹窗/快捷操作 | 需维护约百行指针状态与边缘自动滚动；但彻底绕开 macOS WKWebView HTML5 拖拽劫持、视觉手感贴近 Apple HIG、不破坏 Tauri 原生外部拖放能力，且与 Playwright `dragTo` 兼容 | **采用** |
| **方案 B** | 在 `tauri.conf.json` 设置 `dragDropEnabled: false` 恢复 HTML5 `draggable` + 增加根目录落点 | 改动最小；但 WKWebView HTML5 拖影粗糙、嵌套 `dragleave` 易闪烁，且禁用 Tauri 原生路径拖放事件 | 放弃 |

## 具体设计

### 1. 侧栏顶栏与 Vault 行布局重排
- **Overlay 顶栏（`46px`）**：仅保留左侧品牌图标 + `Knote` 文案，以及右侧单个 `[收起侧栏]` 按钮（`PanelLeftClose`）；macOS 交通灯 `80px` 左边距外留出宽裕拖拽区，侧栏缩至最小宽度（`200px`）也绝不重叠。
- **Vault 行（`.knote-sidebar-vault-row`）**：左侧为 `LEO_NOTE ▾` 切库下拉按钮，右侧直接承接 `[+笔记]`（`data-testid="new-note-btn"`）、`[+文件夹]`（`data-testid="new-folder-btn"`）与 `[刷新]` 三个紧凑图标按钮；移除原先孤立的 `+`（`add-project-binding-btn`），空间管理统一通过文件夹右键菜单或筛选标签完成。

### 2. 新建默认位置与可切换目录选择器
- **默认规则**（我方建议并写入设计，如偏好不同可随时调整）：
  - 顶栏 `[+文件夹]`、`[+笔记]` 及全局快捷键 `⌘N` / `⌘⇧N` 一律默认目标目录为 **Vault 根目录（`""`）**。
  - 右键某文件夹 → 新建笔记/文件夹/文件，以及在右侧栏空白处右键，分别默认对应**该文件夹**与 **Vault 根目录**。
- **弹窗升级（`FileActionDialog`）**：
  - 将原只读灰字 `位置：...` 升级为交互式**目标目录 `<select>` 选择器**（`data-testid="file-dialog-parent-select"`），选项包含 `Vault 根目录（<vaultName>/）` 及当前文件树所有非只读隐藏目录（过滤 `.agent-kb`），打开时自动选中传入的默认 `parentDir`，用户可随时在提交前一键切换。

### 3. Pointer-Event 指针拖拽 + 根目录落点 + 右键「移动到…」
- **指针拖拽核心（`Sidebar.tsx`）**：
  - 移除树节点 `draggable` 与原生 HTML5 `onDrag*`/`onDrop` 绑定，改为 `onPointerDown`（仅主按键 `button === 0`，非重命名态、非右键菜单打开态）。
  - 移动距离超过 `5px` 进入拖拽态（`< 5px` 正常触发 `onClick`，0ms 零延迟）；进入拖拽态后在 `window` 上监听 `pointermove`、`pointerup`、`pointercancel` 与 `Escape`（可随时取消），拖拽结束抑制紧随其后的误点击。
  - 实时通过 `document.elementFromPoint(clientX, clientY)` 查找最近的 `[data-drop-dir]` 容器（`""` 代表 Vault 根目录，`<dirPath>` 代表对应文件夹），复用既有 `canDropIntoDir(src, targetDir)` 校验（禁止拖入自身、自身子目录或原父目录）。
  - **视觉反馈**：
    - 跟随指针的半透明 Apple 风格悬浮胶囊（`pointer-events: none`，展示图标 + 名称 + 目标提示）。
    - 合法目标文件夹高亮蓝框/浅蓝底。
    - 拖拽任意**嵌套层级项**（父目录非空）时，顶部 `LEO_NOTE` 行自动亮起柔和虚线边框与「移至根目录」提示并作为 `data-drop-dir=""` 落点（`data-testid="vault-root-dropzone"`）；`<nav>` 空白区域仍保留 `data-drop-dir=""` 落点。
    - 指针接近 `<nav>` 顶部/底部 `32px` 区域时平滑自动滚动列表。
- **右键「移动到…」与快捷移至根目录（`FileContextMenu.tsx` + `FileActionDialog.tsx`）**：
  - 在文件夹与文件的右键菜单中增加 **「移动到…」**（`data-testid="ctx-move-entry"`），打开复用的 `FileActionDialog`（`kind: 'move_entry'` 模式），提供目标目录 `<select>`（首项为 `Vault 根目录`，自动排除自身及自身子孙目录与当前父目录），回车即可完成移动。

## 留给实现阶段与验证的约束
- 保持既有 `data-testid`（`new-note-btn`、`new-folder-btn`、`tree-item-*`、`file-dialog-*`）兼容。
- 复用既有后端 `coreClient.renameEntry(from, to)` / `handleMoveEntry(src, destDir)`，无需后端改动。
- 必须补齐并跑绿 Playwright 回归用例（含 macOS `is-tauri` 顶栏零重叠 bounding-box 断言、打开子目录笔记后点顶栏 `[+文件夹]` 默认建在根目录及弹窗切目录、Pointer 拖拽将嵌套文件夹拖到顶部 `LEO_NOTE` 根目录落点并刷新持久化、右键「移动到…」移动成功，以及 0 非预期 4xx/5xx、Console 0 报错）。
