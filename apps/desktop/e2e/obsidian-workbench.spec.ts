import { spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { expect, test, type Page } from '@playwright/test';

interface ReadyPayload {
  socket_path: string;
  http_port: number;
  bearer_token: string;
  pid: number;
}

const THIS_DIR = path.dirname(fileURLToPath(import.meta.url));
const DESKTOP_DIR = path.resolve(THIS_DIR, '..');
const REPO_ROOT = path.resolve(DESKTOP_DIR, '../..');
const KNOTE_BIN = path.join(REPO_ROOT, 'target/debug/knote');
const SCREENSHOT_PATH = path.join(
  REPO_ROOT,
  '.superpowers/sdd/2026-12-26-obsidian-workbench-spaces-plan/task-1-screenshot.png',
);
const TASK2_SCREENSHOT_PATH = path.join(
  REPO_ROOT,
  '.superpowers/sdd/2026-12-26-obsidian-workbench-spaces-plan/task-2-screenshot.png',
);

function readHumanToken(runtimeDir: string): string {
  const raw = fs.readFileSync(path.join(runtimeDir, 'human-runtime.json'), 'utf8');
  const parsed = JSON.parse(raw) as { human_token: string };
  if (!parsed.human_token) {
    throw new Error('Missing human_token in human-runtime.json');
  }
  return parsed.human_token;
}

async function getFreePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.listen(0, '127.0.0.1', () => {
      const addr = server.address();
      if (!addr || typeof addr === 'string') {
        reject(new Error('Failed to get free port'));
        return;
      }
      const { port } = addr;
      server.close(() => resolve(port));
    });
    server.on('error', reject);
  });
}

async function waitForHttp(url: string, timeoutMs = 15_000): Promise<void> {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    try {
      const res = await fetch(url);
      if (res.ok) return;
    } catch {
      // Retry until ready.
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`Timed out waiting for ${url}`);
}

function startCoreServer(vaultDir: string, runtimeDir: string): Promise<{
  proc: ChildProcess;
  ready: ReadyPayload;
}> {
  return new Promise((resolve, reject) => {
    const proc = spawn(
      KNOTE_BIN,
      ['serve', '--vault', vaultDir, '--runtime-dir', runtimeDir, '--http-port', '0'],
      { stdio: ['ignore', 'pipe', 'pipe'] },
    );

    let stdoutBuf = '';
    let stderrBuf = '';
    const timer = setTimeout(() => {
      proc.kill('SIGTERM');
      reject(new Error(`knote serve timed out. stderr=${stderrBuf}`));
    }, 10_000);

    proc.stdout.on('data', (chunk: Buffer) => {
      stdoutBuf += chunk.toString('utf8');
      const line = stdoutBuf
        .split('\n')
        .find((l) => l.startsWith('KNOTE_READY '));
      if (line) {
        clearTimeout(timer);
        const payload = JSON.parse(line.slice('KNOTE_READY '.length)) as ReadyPayload;
        resolve({ proc, ready: payload });
      }
    });

    proc.stderr.on('data', (chunk: Buffer) => {
      stderrBuf += chunk.toString('utf8');
    });

    proc.once('exit', (code) => {
      clearTimeout(timer);
      reject(new Error(`knote serve exited early (${code}): ${stderrBuf}`));
    });
  });
}

function stopProcess(proc: ChildProcess | null): Promise<void> {
  if (!proc || proc.exitCode !== null) return Promise.resolve();
  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      proc.kill('SIGKILL');
      resolve();
    }, 3_000);
    proc.once('exit', () => {
      clearTimeout(timer);
      resolve();
    });
    proc.kill('SIGTERM');
  });
}

async function assertMediaIntact(page: Page): Promise<void> {
  const brokenImages = await page.evaluate(() => {
    const imgs = Array.from(document.querySelectorAll('img'));
    return imgs
      .filter((img) => {
        if (img.classList.contains('cm-widgetBuffer') && img.getAttribute('aria-hidden') === 'true') {
          return false;
        }
        const style = window.getComputedStyle(img);
        const visible = style.display !== 'none' && style.visibility !== 'hidden';
        return visible && (!img.complete || img.naturalWidth === 0);
      })
      .map((img) => img.src);
  });
  expect(brokenImages).toEqual([]);
}

test.describe('V0.2 Obsidian Workbench Tracer Bullet', () => {
  const NESTED_SPACE_DIR = '简历文档库/2026年11月FDE驻场项目';
  const NESTED_NOTE = '简历文档库/2026年11月FDE驻场项目/方案.md';

  let tempRoot = '';
  let vaultDir = '';
  let runtimeDir = '';
  let coreProc: ChildProcess | null = null;
  let viteProc: ChildProcess | null = null;
  let coreReady: ReadyPayload;
  let viteUrl = '';

  test.beforeAll(async () => {
    if (!fs.existsSync(KNOTE_BIN)) {
      throw new Error(`Expected compiled knote binary at ${KNOTE_BIN}. Run cargo build -p knote-cli first.`);
    }

    tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'knote-v02-e2e-'));
    vaultDir = path.join(tempRoot, 'vault');
    runtimeDir = path.join(tempRoot, 'rt');

    fs.mkdirSync(path.join(vaultDir, '.omx/tmp'), { recursive: true });
    fs.writeFileSync(
      path.join(vaultDir, '.omx/tmp/ch03_ocr.md'),
      '# ch03_ocr\n\n临时 OCR 脏稿，绝对不能出现在侧栏或冷启动打开。\n',
    );

    fs.mkdirSync(path.join(vaultDir, 'inbox'), { recursive: true });
    fs.writeFileSync(path.join(vaultDir, 'inbox/draft.md'), '# 收件箱草稿\n\n待整理内容。\n');

    fs.mkdirSync(path.join(vaultDir, '未命名'), { recursive: true });
    fs.writeFileSync(path.join(vaultDir, '未命名/note.md'), '# 未命名笔记\n');

    fs.mkdirSync(path.join(vaultDir, '2026网站复刻交接'), { recursive: true });
    fs.writeFileSync(
      path.join(vaultDir, '2026网站复刻交接/交接说明.md'),
      '# 2026网站复刻交接\n\n站点交接文档。\n',
    );

    fs.mkdirSync(path.join(vaultDir, NESTED_SPACE_DIR), { recursive: true });
    fs.writeFileSync(
      path.join(vaultDir, '简历文档库/summary.md'),
      '# 简历文档库总览\n\n父目录总览。\n',
    );
    fs.writeFileSync(
      path.join(vaultDir, NESTED_NOTE),
      '# 2026年11月FDE驻场项目方案\n\n## 背景\n围绕现场交付沉淀可复用经验。\n\n## 行动项\n- 对齐需求边界\n- 梳理交付清单\n',
    );

    const started = await startCoreServer(vaultDir, runtimeDir);
    coreProc = started.proc;
    coreReady = started.ready;

    const vitePort = await getFreePort();
    viteUrl = `http://127.0.0.1:${vitePort}`;
    viteProc = spawn(
      path.join(DESKTOP_DIR, 'node_modules/.bin/vite'),
      ['--host', '127.0.0.1', '--port', String(vitePort), '--strictPort'],
      {
        cwd: DESKTOP_DIR,
        env: { ...process.env, KNOTE_VITE_PORT: String(vitePort) },
        stdio: ['ignore', 'pipe', 'pipe'],
      },
    );

    await waitForHttp(viteUrl);
  });

  test.afterAll(async () => {
    await stopProcess(viteProc);
    await stopProcess(coreProc);
    if (tempRoot && fs.existsSync(tempRoot)) {
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  test('renders clean single Obsidian tree, marks nested special folder, persists filter & resizable 3-pane layout', async ({
    page,
  }) => {
    const consoleErrors: string[] = [];
    const pageErrors: string[] = [];
    const unexpectedHttpErrors: string[] = [];

    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('response', (res) => {
      if (res.status() >= 400) {
        unexpectedHttpErrors.push(`${res.status()} ${res.url()}`);
      }
    });

    const appUrl = `${viteUrl}/?api=${encodeURIComponent(
      `http://127.0.0.1:${coreReady.http_port}`,
    )}&token=${encodeURIComponent(readHumanToken(runtimeDir))}`;

    await page.goto(appUrl, { waitUntil: 'networkidle' });

    const vaultTree = page.getByTestId('vault-tree');
    await expect(vaultTree).toBeVisible();

    // Clean cold start shows WelcomePane instead of blindly opening .omx or first alphabetical file
    await expect(page.getByTestId('welcome-pane')).toBeVisible();
    const initialBodyText = await page.locator('body').innerText();
    expect(initialBodyText).not.toContain('.omx');
    expect(initialBodyText).not.toContain('ch03_ocr');
    expect(initialBodyText).not.toContain('学习/ 暂无资料');
    expect(initialBodyText).not.toContain('代码仓 未绑');
    expect(initialBodyText).not.toContain('未绑');

    // No auto-promoted spaces on fresh vault
    await expect(page.getByTestId('sidebar-filter-spaces')).toContainText('沉淀空间 (0)');

    // Verify nested real directory is visible in the single tree
    const nestedDirRow = page.getByTestId(`tree-item-${NESTED_SPACE_DIR}`);
    await expect(nestedDirRow).toBeVisible();

    // Right-click nested directory -> mark as Special Folder (沉淀空间)
    await nestedDirRow.click({ button: 'right' });
    await page.getByTestId('ctx-mark-space').click();

    await expect(page.getByTestId(`space-star-${NESTED_SPACE_DIR}`)).toBeVisible();
    await expect(page.getByTestId('sidebar-filter-spaces')).toContainText('沉淀空间 (1)');

    // Switch filter capsule to ★沉淀空间 -> nested special folder appears
    await page.getByTestId('sidebar-filter-spaces').click();
    await expect(page.getByTestId(`space-item-${NESTED_SPACE_DIR}`)).toBeVisible();

    // Switch back to 全部文件 and open the nested note to verify 3-pane workbench & longest-prefix context
    await page.getByTestId('sidebar-filter-all').click();
    await page.getByTestId(`tree-item-${NESTED_NOTE}`).click();
    await expect(page.getByTestId('note-title')).toContainText('方案');
    await expect(page.locator('[data-testid="cm-editor"] .cm-content')).toContainText(
      '2026年11月FDE驻场项目方案',
    );
    await expect(page.getByTestId('right-context-rail')).toContainText('2026年11月FDE驻场项目');

    // Capture full-page visual review screenshot for HITL inspection
    fs.mkdirSync(path.dirname(SCREENSHOT_PATH), { recursive: true });
    await page.screenshot({ path: SCREENSHOT_PATH, fullPage: true });

    // Drag right resize separator left to widen the right rail
    const rightRail = page.getByTestId('right-context-rail');
    const rightSep = page.getByTestId('resize-handle-right');
    const initialRailBox = await rightRail.boundingBox();
    const sepBox = await rightSep.boundingBox();
    expect(initialRailBox).not.toBeNull();
    expect(sepBox).not.toBeNull();
    const startX = sepBox!.x + sepBox!.width / 2;
    const startY = sepBox!.y + sepBox!.height / 2;
    await page.mouse.move(startX, startY);
    await page.mouse.down();
    await page.mouse.move(startX - 70, startY, { steps: 6 });
    await page.mouse.up();
    await page.waitForTimeout(100);
    const resizedRailBox = await rightRail.boundingBox();
    expect(resizedRailBox).not.toBeNull();
    expect(resizedRailBox!.width).toBeGreaterThan(initialRailBox!.width + 30);

    // Reload and verify special folder mark & open tab persisted
    await page.reload({ waitUntil: 'networkidle' });
    await expect(page.getByTestId(`space-star-${NESTED_SPACE_DIR}`)).toBeVisible();
    await expect(page.getByTestId('sidebar-filter-spaces')).toContainText('沉淀空间 (1)');
    await expect(page.getByTestId('note-title')).toContainText('方案');
    await expect(page.locator('[data-testid="cm-editor"] .cm-content')).toContainText(
      '2026年11月FDE驻场项目方案',
    );

    // Toggle right rail collapse with Cmd+\ -> verify collapsed -> reload -> persists collapsed
    await page.keyboard.press('Meta+\\');
    await page.waitForTimeout(120);
    const collapsedBox = await page.getByTestId('right-context-rail').boundingBox();
    expect(collapsedBox?.width ?? 0).toBeLessThanOrEqual(2);

    await page.reload({ waitUntil: 'networkidle' });
    await expect(page.getByTestId(`space-star-${NESTED_SPACE_DIR}`)).toBeVisible();
    const reloadedCollapsedBox = await page.getByTestId('right-context-rail').boundingBox();
    expect(reloadedCollapsedBox?.width ?? 0).toBeLessThanOrEqual(2);

    // Expand right rail back with Cmd+\
    await page.keyboard.press('Meta+\\');
    await page.waitForTimeout(120);
    const expandedBox = await page.getByTestId('right-context-rail').boundingBox();
    expect(expandedBox?.width ?? 0).toBeGreaterThan(200);

    // Ensure no .omx leaked after reloads
    const finalBodyText = await page.locator('body').innerText();
    expect(finalBodyText).not.toContain('.omx');
    expect(finalBodyText).not.toContain('ch03_ocr');

    // Hard-gate assertions
    await assertMediaIntact(page);
    expect(unexpectedHttpErrors, `unexpected HTTP >= 400: ${unexpectedHttpErrors.join(', ')}`).toEqual([]);
    expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
    expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
  });

  test('supports full file CRUD: create folder/md/json, H1 rename with wikilink relink, drag-drop move, binary card, and Trash cleanup', async ({
    page,
  }) => {
    const consoleErrors: string[] = [];
    const pageErrors: string[] = [];
    const unexpectedHttpErrors: string[] = [];

    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('response', (res) => {
      if (res.status() >= 400) {
        unexpectedHttpErrors.push(`${res.status()} ${res.url()}`);
      }
    });

    // Seed a referencing note and a binary file in the temp vault
    const refNotePath = path.join(vaultDir, '2026网站复刻交接/交接说明.md');
    fs.writeFileSync(
      refNotePath,
      '# 2026网站复刻交接\n\n关联文档：[[待改名文档|初始别名]]。\n',
    );
    const binPath = path.join(vaultDir, '2026网站复刻交接/演示文稿.docx');
    fs.writeFileSync(binPath, Buffer.from([0x50, 0x4b, 0x03, 0x04, 0x00, 0x00]));
    const trashSpaceName = `临时空间-${Date.now()}`;
    fs.mkdirSync(path.join(vaultDir, trashSpaceName), { recursive: true });
    fs.writeFileSync(path.join(vaultDir, trashSpaceName, 'scratch.md'), '# 临时记录\n');

    const appUrl = `${viteUrl}/?api=${encodeURIComponent(
      `http://127.0.0.1:${coreReady.http_port}`,
    )}&token=${encodeURIComponent(readHumanToken(runtimeDir))}`;
    await page.goto(appUrl, { waitUntil: 'networkidle' });

    // 1. Sidebar topbar one-click new folder
    await page.getByTestId('new-folder-btn').click();
    await expect(page.getByTestId('file-dialog-new_folder')).toBeVisible();
    await page.getByTestId('file-dialog-input').fill('目标归档夹');
    await page.getByTestId('file-dialog-submit').click();
    await expect(page.getByTestId('tree-item-目标归档夹')).toBeVisible();

    // 2. Right-click folder -> create `.md` note and `.json` file
    await page.getByTestId('tree-item-2026网站复刻交接').click({ button: 'right' });
    await page.getByTestId('ctx-new-note').click();
    await expect(page.getByTestId('file-dialog-new_note')).toBeVisible();
    await page.getByTestId('file-dialog-input').fill('待改名文档');
    await page.getByTestId('file-dialog-submit').click();
    await expect(page.getByTestId('tree-item-2026网站复刻交接/待改名文档.md')).toBeVisible();
    await expect(page.getByTestId('note-title')).toContainText('待改名文档');

    await page.getByTestId('tree-item-2026网站复刻交接').click({ button: 'right' });
    await page.getByTestId('ctx-new-file').click();
    await expect(page.getByTestId('file-dialog-new_file')).toBeVisible();
    await page.getByTestId('file-dialog-input').fill('config.json');
    await page.getByTestId('file-dialog-submit').click();
    await expect(page.getByTestId('tree-item-2026网站复刻交接/config.json')).toBeVisible();

    // 3. Re-open the markdown note, click H1 title to rename, verify referring wikilink updated automatically
    await page.getByTestId('tree-item-2026网站复刻交接/待改名文档.md').click();
    await expect(page.getByTestId('note-title')).toContainText('待改名文档');
    await page.getByTestId('note-title').click();
    const h1Input = page.getByTestId('note-title-input');
    await expect(h1Input).toBeVisible();
    await h1Input.fill('最终命名文档');
    await h1Input.press('Enter');

    await expect(page.getByTestId('note-title')).toContainText('最终命名文档');
    await expect(page.getByTestId('tree-item-2026网站复刻交接/最终命名文档.md')).toBeVisible();
    await expect
      .poll(() => fs.readFileSync(refNotePath, 'utf8'))
      .toContain('最终命名文档');

    // 4. Drag-and-drop renamed note into target folder and verify persistence across reload
    const dragSrc = page.getByTestId('tree-item-2026网站复刻交接/最终命名文档.md');
    const dropDst = page.getByTestId('tree-item-目标归档夹');
    await dragSrc.dragTo(dropDst);
    await expect(page.getByTestId('tree-item-目标归档夹/最终命名文档.md')).toBeVisible();
    await page.reload({ waitUntil: 'networkidle' });
    await expect(page.getByTestId('tree-item-目标归档夹/最终命名文档.md')).toBeVisible();

    // Open binary `.docx` card and verify friendly browser notice on opener click
    await page.getByTestId('tree-item-2026网站复刻交接/演示文稿.docx').click();
    await expect(page.getByTestId('binary-file-view')).toBeVisible();
    await expect(page.getByTestId('binary-file-title')).toContainText('演示文稿.docx');
    await page.getByTestId('binary-open-external-btn').click();
    await expect(page.getByTestId('binary-file-notice')).toContainText('桌面端');

    // 5. Mark temporary folder as Special Folder, verify inline rename in 沉淀空间 tab,
    // capture context-menu screenshot for HITL, then Trash it
    const trashDirRow = page.getByTestId(`tree-item-${trashSpaceName}`);
    await trashDirRow.click({ button: 'right' });
    await page.getByTestId('ctx-mark-space').click();
    await expect(page.getByTestId(`space-star-${trashSpaceName}`)).toBeVisible();

    // Switch to 沉淀空间 tab and rename directly there
    const renamedSpaceName = `${trashSpaceName}-已重命名`;
    await page.getByTestId('sidebar-filter-spaces').click();
    const spaceTabRow = page.getByTestId(`space-item-${trashSpaceName}`);
    await expect(spaceTabRow).toBeVisible();
    await spaceTabRow.click({ button: 'right' });
    await page.getByTestId('ctx-rename').click();
    const spaceRenameInput = spaceTabRow.getByTestId('tree-rename-input');
    await expect(spaceRenameInput).toBeVisible();
    await spaceRenameInput.fill(renamedSpaceName);
    await spaceRenameInput.press('Enter');
    await expect(page.getByTestId(`space-item-${renamedSpaceName}`)).toBeVisible();

    // Reload to confirm space rename persisted, and ensure no leaked inline rename input appears in 全部文件
    await page.reload({ waitUntil: 'networkidle' });
    await page.getByTestId('sidebar-filter-all').click();
    await expect(page.getByTestId('tree-rename-input')).toHaveCount(0);

    const renamedTrashDirRow = page.getByTestId(`tree-item-${renamedSpaceName}`);
    await expect(renamedTrashDirRow).toBeVisible();
    await renamedTrashDirRow.click({ button: 'right' });
    await expect(page.getByTestId(`context-menu-${renamedSpaceName}`)).toBeVisible();
    fs.mkdirSync(path.dirname(TASK2_SCREENSHOT_PATH), { recursive: true });
    await page.screenshot({ path: TASK2_SCREENSHOT_PATH, fullPage: true });

    await page.getByTestId('ctx-trash').click();
    await expect(page.getByTestId('trash-confirm-dialog')).toBeVisible();
    await expect(page.getByTestId('trash-space-warning')).toBeVisible();
    await page.getByTestId('trash-confirm-btn').click();

    await expect(page.getByTestId(`tree-item-${renamedSpaceName}`)).toHaveCount(0);
    await expect(page.getByTestId('sidebar-filter-spaces')).toContainText('沉淀空间 (1)');

    // Cleanup the trashed folder from ~/.Trash so test runs leave zero residue
    const home = os.homedir();
    const trashedCopy = path.join(home, '.Trash', renamedSpaceName);
    if (fs.existsSync(trashedCopy)) {
      fs.rmSync(trashedCopy, { recursive: true, force: true });
    }

    // Hard-gate assertions
    await assertMediaIntact(page);
    expect(unexpectedHttpErrors, `unexpected HTTP >= 400: ${unexpectedHttpErrors.join(', ')}`).toEqual([]);
    expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
    expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
  });
});
