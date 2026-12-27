import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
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
const TASK5_SCREENSHOT_PATH = path.join(
  REPO_ROOT,
  '.superpowers/sdd/2026-12-26-obsidian-workbench-spaces-plan/task-5-screenshot.png',
);
const TASK6_SCREENSHOT_PATH = path.join(
  REPO_ROOT,
  '.superpowers/sdd/2026-12-26-obsidian-workbench-spaces-plan/task-6-screenshot.png',
);

function initTempGitRepo(repoDir: string): void {
  fs.mkdirSync(path.join(repoDir, 'src'), { recursive: true });
  const env = {
    ...process.env,
    GIT_AUTHOR_NAME: 'Knote Test',
    GIT_AUTHOR_EMAIL: 'test@knote.local',
    GIT_COMMITTER_NAME: 'Knote Test',
    GIT_COMMITTER_EMAIL: 'test@knote.local',
  };
  const run = (args: string[]) => {
    execFileSync('git', args, { cwd: repoDir, env, stdio: 'pipe' });
  };
  run(['init', '-b', 'main']);
  fs.writeFileSync(
    path.join(repoDir, 'README.md'),
    '# Mini App\n\nEMBEDDED_SECRET_CANARY\n',
  );
  fs.writeFileSync(
    path.join(repoDir, 'src/index.ts'),
    [
      'export interface UserProfile {',
      '  id: string;',
      '  name: string;',
      '}',
      '',
      'export function greet(profile: UserProfile): string {',
      '  return `Hello, ${profile.name}!`;',
      '}',
      '',
    ].join('\n'),
  );
  run(['add', '.']);
  run(['commit', '-m', 'chore: init embedded repo']);
}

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

  test('Task 5: auto-save, 409 conflict pause, embedded repo manual-save, CM6 search/highlight, outline, breadcrumb, shortcuts, and Agent context/sessions', async ({
    page,
  }) => {
    const consoleErrors: string[] = [];
    const pageErrors: string[] = [];
    const unexpectedHttpErrors: string[] = [];
    let allowSingleConflictPut = false;
    let conflictPutCount = 0;

    page.on('console', (msg) => {
      if (msg.type() === 'error') {
        const text = msg.text();
        // Browser logs the expected provoked HTTP 409 resource error once.
        if (allowSingleConflictPut && conflictPutCount <= 1 && text.includes('409')) {
          return;
        }
        consoleErrors.push(text);
      }
    });
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('response', (res) => {
      if (
        res.status() === 409 &&
        res.request().method() === 'PUT' &&
        res.url().includes('/api/v1/vault/note')
      ) {
        conflictPutCount += 1;
        if (allowSingleConflictPut && conflictPutCount === 1) {
          return;
        }
      }
      if (res.status() >= 400) {
        unexpectedHttpErrors.push(`${res.status()} ${res.url()}`);
      }
    });

    // Seed fixtures: protected note + protected PDF, embedded .git repo with .ts & README.md, deep nested note
    fs.mkdirSync(path.join(vaultDir, 'notes'), { recursive: true });
    fs.writeFileSync(path.join(vaultDir, 'notes/private.md'), '# 私有笔记\n\nPRIVATE_CANARY\n');
    fs.writeFileSync(
      path.join(vaultDir, 'notes/secret.pdf'),
      (() => {
        const objects = [
          '1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n',
          '2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n',
          '3 0 obj\n<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /MediaBox [0 0 420 260] /Contents 5 0 R >>\nendobj\n',
          '4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n',
          '5 0 obj\n<< /Length 58 >>\nstream\nBT\n/F1 16 Tf\n40 160 Td\n(Protected Secret PDF) Tj\nET\nendstream\nendobj\n',
        ];
        let out = '%PDF-1.4\n';
        const offsets = [0];
        for (const obj of objects) {
          offsets.push(Buffer.byteLength(out, 'utf8'));
          out += obj;
        }
        const xrefStart = Buffer.byteLength(out, 'utf8');
        out += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
        for (let i = 1; i < offsets.length; i += 1) {
          out += `${String(offsets[i]).padStart(10, '0')} 00000 n \n`;
        }
        out += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xrefStart}\n%%EOF\n`;
        return Buffer.from(out, 'utf8');
      })(),
    );

    const spaceRoot = path.join(vaultDir, '代码实验空间');
    const embeddedDir = path.join(spaceRoot, 'mini-app');
    fs.mkdirSync(spaceRoot, { recursive: true });
    fs.writeFileSync(
      path.join(spaceRoot, '主说明.md'),
      [
        '# 主说明',
        '',
        '## 第一节 背景',
        '用于验证大纲跳转与页内查找关键字 KNOTE_SEARCH_HIT。',
        '',
        ...Array.from({ length: 18 }, (_, idx) => `补充段落 ${idx + 1}：保持页面充足滚动高度。`),
        '',
        '## 第二节 结论',
        '滚动定位终点段落。',
        '',
      ].join('\n'),
    );
    initTempGitRepo(embeddedDir);

    const deepRelDir = '根目录/二级/三级/四级';
    const deepRelNote = `${deepRelDir}/深层文档.md`;
    fs.mkdirSync(path.join(vaultDir, deepRelDir), { recursive: true });
    fs.writeFileSync(path.join(vaultDir, deepRelNote), '# 深层文档\n\n路径折叠测试。\n');

    const autoSaveRel = 'inbox/autosave-check.md';
    const autoSaveDisk = path.join(vaultDir, autoSaveRel);
    fs.writeFileSync(autoSaveDisk, '# 自动保存测试\n\n初始正文。\n');

    // Start a tiny mock OpenAI-compatible server for Agent session switcher E2E
    const capturedAgentBodies: string[] = [];
    const mockLlm = http.createServer((req, res) => {
      const chunks: Buffer[] = [];
      req.on('data', (c: Buffer) => chunks.push(c));
      req.on('end', () => {
        const body = Buffer.concat(chunks).toString('utf8');
        capturedAgentBodies.push(body);
        const reply = body.includes('会话甲')
          ? '回复：已记录会话甲的上下文。'
          : '回复：已记录会话乙的上下文。';
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(
          JSON.stringify({
            choices: [{ message: { role: 'assistant', content: reply }, finish_reason: 'stop' }],
          }),
        );
      });
    });
    await new Promise<void>((resolve) => mockLlm.listen(0, '127.0.0.1', () => resolve()));
    const llmAddr = mockLlm.address();
    if (!llmAddr || typeof llmAddr === 'string') {
      throw new Error('Failed to bind mock LLM');
    }

    const apiBase = `http://127.0.0.1:${coreReady.http_port}`;
    const humanToken = readHumanToken(runtimeDir);
    try {
      // Configure LLM and register 代码实验空间 via real Core API
      await fetch(`${apiBase}/api/v1/settings/llm`, {
        method: 'PUT',
        headers: {
          Authorization: `Bearer ${humanToken}`,
          'Content-Type': 'application/json',
          'X-Knote-Caller': 'human',
        },
        body: JSON.stringify({
          active_provider: 'open_ai_compatible',
          openai_base_url: `http://127.0.0.1:${llmAddr.port}/v1`,
          openai_model: 'mock-task5',
          openai_api_key: 'sk-task5-mock',
        }),
      });
      await fetch(`${apiBase}/api/v1/spaces/upsert`, {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${humanToken}`,
          'Content-Type': 'application/json',
          'X-Knote-Caller': 'human',
        },
        body: JSON.stringify({
          vault_dir: '代码实验空间',
          display_name: '代码实验空间',
          sleep_enabled: true,
        }),
      });

      const appUrl = `${viteUrl}/?api=${encodeURIComponent(apiBase)}&token=${encodeURIComponent(
        humanToken,
      )}`;
      await page.goto(appUrl, { waitUntil: 'networkidle' });

      // 1. Decluttered topbar: Settings & Theme toggle live in sidebar footer, NOT in topbar
      await expect(page.locator('.knote-toolbar [data-testid="settings-trigger"]')).toHaveCount(0);
      await expect(page.locator('.knote-toolbar [data-testid="theme-toggle"]')).toHaveCount(0);
      await expect(page.locator('.knote-sidebar-footer [data-testid="settings-trigger"]')).toBeVisible();
      await expect(page.locator('.knote-sidebar-footer [data-testid="theme-toggle"]')).toBeVisible();

      // 2. Shortcuts: Cmd+P opens CommandPalette alias; Cmd+, opens SettingsModal
      await page.keyboard.press('Meta+p');
      await expect(page.getByTestId('command-palette')).toBeVisible();
      await page.keyboard.press('Escape');
      await expect(page.getByTestId('command-palette')).toBeHidden();

      await page.keyboard.press('Meta+,');
      await expect(page.getByTestId('settings-modal')).toBeVisible();
      await page.keyboard.press('Escape');
      await expect(page.locator('.knote-settings-overlay')).toHaveAttribute('data-open', 'false');

      // 3. Normal note debounced auto-save + default hidden #sha256 / LF
      await page.getByTestId(`tree-item-${autoSaveRel}`).click();
      await expect(page.getByTestId('note-title')).toContainText('autosave-check');
      await expect(page.getByTestId('note-sha')).toHaveCount(0);
      await expect(page.getByTestId('note-eol')).toHaveCount(0);

      const cmContent = page.locator('[data-testid="cm-editor"] .cm-content');
      await cmContent.click();
      await page.keyboard.press('Meta+ArrowDown');
      await page.keyboard.type('\n自动保存持久化验证');
      await expect(page.getByTestId('save-status')).toContainText('已保存', { timeout: 4000 });
      expect(fs.readFileSync(autoSaveDisk, 'utf8')).toContain('自动保存持久化验证');

      await page.reload({ waitUntil: 'networkidle' });
      await expect(page.locator('[data-testid="cm-editor"] .cm-content')).toContainText(
        '自动保存持久化验证',
      );

      // 4. External disk overwrite -> 409 conflict pauses auto-save with zero retry loops
      allowSingleConflictPut = true;
      fs.writeFileSync(autoSaveDisk, '# 自动保存测试\n\n外部修改版本。\n');
      await page.locator('[data-testid="cm-editor"] .cm-content').click();
      await page.keyboard.press('Meta+ArrowDown');
      await page.keyboard.type(' 冲突编辑');
      await expect(page.getByTestId('conflict-banner')).toBeVisible({ timeout: 4500 });
      await expect(page.getByTestId('save-status')).toContainText('冲突未保存');
      expect(conflictPutCount).toBe(1);

      // Wait past another auto-save window and trigger blur — MUST NOT retry 409 PUT
      await page.evaluate(() => window.dispatchEvent(new Event('blur')));
      await page.waitForTimeout(2100);
      expect(conflictPutCount).toBe(1);

      // Attempting to switch away during conflict prompts instead of retrying PUT
      await page.getByTestId('tree-item-代码实验空间/主说明.md').click();
      await expect(page.getByTestId('unsaved-switch-dialog')).toBeVisible();
      await expect(page.getByTestId('unsaved-save-switch-btn')).toHaveCount(0);
      await page.getByTestId('unsaved-cancel-switch-btn').click();
      expect(conflictPutCount).toBe(1);

      // Reload from disk clears conflict cleanly
      await page.getByTestId('conflict-reload-btn').click();
      await expect(page.getByTestId('conflict-banner')).toBeHidden();
      await expect(page.locator('[data-testid="cm-editor"] .cm-content')).toContainText(
        '外部修改版本。',
      );
      allowSingleConflictPut = false;

      // 5. Embedded local code repo .ts file: syntax highlight + banner + NO auto-save / NO blur save + manual Cmd+S
      const embeddedTsRel = '代码实验空间/mini-app/src/index.ts';
      const embeddedTsDisk = path.join(vaultDir, embeddedTsRel);
      const originalTs = fs.readFileSync(embeddedTsDisk, 'utf8');
      await page.getByTestId(`tree-item-${embeddedTsRel}`).click();
      await expect(page.getByTestId('embedded-repo-banner')).toContainText(
        '本地代码仓 · 仅手动保存 · Agent 只读',
      );
      await expect(page.getByTestId('note-language')).toContainText('TypeScript');
      const tokenColorCount = await page.evaluate(() => {
        const spans = Array.from(document.querySelectorAll('[data-testid="cm-editor"] .cm-line span'));
        return new Set(spans.map((s) => window.getComputedStyle(s).color)).size;
      });
      expect(tokenColorCount).toBeGreaterThanOrEqual(3);

      await page.locator('[data-testid="cm-editor"] .cm-content').click();
      await page.keyboard.press('Meta+ArrowDown');
      await page.keyboard.type('\n// MANUAL_ONLY_EDIT');
      await page.evaluate(() => window.dispatchEvent(new Event('blur')));
      await page.waitForTimeout(2100);
      expect(fs.readFileSync(embeddedTsDisk, 'utf8')).toBe(originalTs);

      // Switching away prompts instead of silently auto-saving embedded file
      await page.getByTestId('tree-item-代码实验空间/主说明.md').click();
      await expect(page.getByTestId('unsaved-switch-dialog')).toBeVisible();
      await expect(page.getByTestId('unsaved-save-switch-btn')).toBeVisible();
      // Cmd+F MUST NOT open search panel while unsaved-switch-dialog is open
      await page.keyboard.press('Meta+f');
      await expect(page.locator('.cm-search input[name="search"]')).toHaveCount(0);
      // Escape cancels unsaved-switch-dialog cleanly
      await page.keyboard.press('Escape');
      await expect(page.getByTestId('unsaved-switch-dialog')).toBeHidden();
      expect(fs.readFileSync(embeddedTsDisk, 'utf8')).toBe(originalTs);

      // Ctrl+Cmd+F (macOS fullscreen) and Cmd+Shift+F MUST NOT be intercepted by in-page search
      await page.keyboard.press('Control+Meta+f');
      await expect(page.locator('.cm-search input[name="search"]')).toHaveCount(0);
      await page.keyboard.press('Meta+Shift+f');
      await expect(page.locator('.cm-search input[name="search"]')).toHaveCount(0);

      // Manual Cmd+S saves to disk
      await page.keyboard.press('Meta+s');
      await expect(page.getByTestId('save-status')).toContainText('已保存');
      expect(fs.readFileSync(embeddedTsDisk, 'utf8')).toContain('// MANUAL_ONLY_EDIT');

      // 6. Clickable collapsing breadcrumb on depth > 3 path
      await page.getByTestId(`tree-item-${deepRelNote}`).click();
      await expect(page.getByTestId('breadcrumb-ellipsis')).toBeVisible();
      await page.getByTestId('breadcrumb-dir-根目录/二级/三级/四级').click();
      await expect(page.getByTestId(`tree-item-${deepRelDir}`)).toHaveAttribute(
        'data-revealed',
        'true',
      );

      // 7. Outline jump + Cmd+F in-page search + HITL screenshot
      await page.getByTestId('tree-item-代码实验空间/主说明.md').click();
      await expect(page.getByTestId('outline-panel')).toBeVisible();
      await page.getByTestId('outline-item-25').click();
      await expect(page.getByText('滚动定位终点段落。')).toBeInViewport();
      await page.keyboard.press('Meta+f');
      const searchInput = page.locator('.cm-search input[name="search"]');
      await expect(searchInput).toBeVisible();
      await searchInput.fill('KNOTE_SEARCH_HIT');
      await searchInput.press('Enter');
      await expect(page.locator('.cm-searchMatch').first()).toBeVisible();
      // Scroll smoothly to top so the clean H1 header, decluttered topbar, search bar & highlight, and outline are all framed cleanly
      await page.locator('.knote-editor-scroll').evaluate((el) => {
        el.scrollTop = 0;
      });
      await page.waitForTimeout(80);

      fs.mkdirSync(path.dirname(TASK5_SCREENSHOT_PATH), { recursive: true });
      await page.screenshot({ path: TASK5_SCREENSHOT_PATH, fullPage: true });

      // 8. Agent auto-context capsule, suppression on protected & non-egress embedded repo, manual @ block, and session history switcher
      await page.getByTestId('context-tab-agent').click();
      await expect(page.getByTestId('agent-auto-context-pill')).toContainText('主说明.md');
      await expect(page.getByTestId('agent-auto-context-pill')).toContainText('代码实验空间');

      // Send session A turn (with auto-context active)
      await page.getByTestId('agent-input').fill('记录会话甲');
      await page.getByTestId('agent-send-btn').click();
      await expect(page.getByTestId('agent-msg-assistant').first()).toContainText('会话甲');

      // Create session B and send turn
      await page.getByTestId('agent-new-session-btn').click();
      await page.getByTestId('agent-input').fill('记录会话乙');
      await page.getByTestId('agent-send-btn').click();
      await expect(page.getByTestId('agent-msg-assistant').first()).toContainText('会话乙');

      // Reload -> session B restored from vault-scoped localStorage, switcher loads session A!
      await page.reload({ waitUntil: 'networkidle' });
      await page.getByTestId('context-tab-agent').click();
      await expect(page.getByTestId('agent-messages')).toContainText('会话乙');
      await page.getByTestId('agent-sessions-trigger').click();
      await expect(page.getByTestId('agent-sessions-menu')).toBeVisible();
      await page.getByTestId('agent-sessions-menu').getByText('记录会话甲').click();
      await expect(page.getByTestId('agent-messages')).toContainText('会话甲');

      // Protected note & protected PDF MUST suppress auto-context capsule
      await page.getByTestId('tree-item-notes/private.md').click();
      await expect(page.getByTestId('agent-auto-context-pill')).toHaveCount(0);
      await expect(page.getByTestId('agent-context-suppressed')).toContainText('保护区');

      await page.getByTestId('tree-item-notes/secret.pdf').click();
      await expect(page.getByTestId('pdf-viewer')).toBeVisible();
      await expect(page.getByTestId('agent-auto-context-pill')).toHaveCount(0);
      await expect(page.getByTestId('agent-context-suppressed')).toContainText('保护区');

      // Non-egress embedded repo file MUST suppress auto-context capsule AND block manual @-reference
      await page.getByTestId('tree-item-代码实验空间/mini-app/README.md').click();
      await expect(page.getByTestId('agent-auto-context-pill')).toHaveCount(0);
      await expect(page.getByTestId('agent-context-suppressed')).toContainText('未开启源码出站');
      await page.getByTestId('agent-ref-picker-btn').click();
      await page.getByTestId('agent-ref-picker').locator('input').fill('mini-app');
      await page.getByTestId('agent-ref-option-代码实验空间/mini-app/README.md').click();
      await expect(page.getByTestId('agent-explicit-refs')).toHaveCount(0);
      await expect(page.getByTestId('agent-egress-blocked-hint')).toContainText('已拦截引用');

      expect(capturedAgentBodies.join('\n')).not.toContain('EMBEDDED_SECRET_CANARY');
      expect(capturedAgentBodies.join('\n')).not.toContain('PRIVATE_CANARY');

      // Hard-gate assertions
      await assertMediaIntact(page);
      expect(unexpectedHttpErrors, `unexpected HTTP >= 400: ${unexpectedHttpErrors.join(', ')}`).toEqual([]);
      expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
      expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
    } finally {
      await new Promise<void>((resolve) => mockLlm.close(() => resolve()));
    }
  });

  test('Task 6: Obsidian settings center (Cmd+,), live protected paths, relocate missing space, and isolated multi-vault switching', async ({
    page,
  }) => {
    const consoleErrors: string[] = [];
    const pageErrors: string[] = [];
    const unexpectedHttpErrors: string[] = [];
    let allowExpectedSwitch400 = false;
    page.on('console', (msg) => {
      if (msg.type() === 'error') {
        const text = msg.text();
        if (allowExpectedSwitch400 && text.includes('status of 400 (Bad Request)')) {
          return;
        }
        consoleErrors.push(text);
      }
    });
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('response', (res) => {
      if (res.status() >= 400) {
        unexpectedHttpErrors.push(`${res.status()} ${res.url()}`);
      }
    });

    // Build two vaults sharing the EXACT same basename ("vault") to prove vault_id hash isolation.
    const pairA = path.join(tempRoot, 't6-pair-a');
    const vaultA = path.join(pairA, 'vault');
    const pairB = path.join(tempRoot, 't6-pair-b');
    const vaultB = path.join(pairB, 'vault');
    const rtDir = path.join(tempRoot, 't6-runtime');

    fs.mkdirSync(path.join(vaultA, 'notes'), { recursive: true });
    fs.mkdirSync(path.join(vaultA, '机密草稿'), { recursive: true });
    fs.mkdirSync(path.join(vaultA, '待整理'), { recursive: true });
    fs.mkdirSync(path.join(vaultA, '旧空间'), { recursive: true });
    fs.writeFileSync(path.join(vaultA, 'notes/locked.md'), '# Locked\n');
    fs.writeFileSync(path.join(vaultA, '机密草稿/draft.md'), '# Secret Draft\n');
    fs.writeFileSync(path.join(vaultA, '待整理/raw.md'), '# Raw Item\n');
    fs.writeFileSync(path.join(vaultA, '旧空间/note-a.md'), '# Space A Note\n');
    fs.writeFileSync(path.join(vaultA, 'sample.bin'), Buffer.from('# Converted UTF-8\n'));

    fs.mkdirSync(path.join(vaultB, 'Beta空间'), { recursive: true });
    fs.writeFileSync(path.join(vaultB, 'Beta空间/note-b.md'), '# Vault B Only\n');

    const { proc, ready } = await startCoreServer(vaultA, rtDir);
    const localCleanup = () => stopProcess(proc);

    try {
      const apiBase = `http://127.0.0.1:${ready.http_port}`;
      const humanToken = readHumanToken(rtDir);

      // Register a space & create a proposal strictly inside Vault A
      const upsertRes = await fetch(`${apiBase}/api/v1/spaces/upsert`, {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${humanToken}`,
          'Content-Type': 'application/json',
          'X-Knote-Caller': 'human',
        },
        body: JSON.stringify({
          space_id: 'legacy-space',
          vault_dir: '旧空间',
          display_name: '历史空间',
          sleep_enabled: true,
        }),
      });
      expect(upsertRes.ok).toBeTruthy();

      const propRes = await fetch(`${apiBase}/api/v1/proposals`, {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${humanToken}`,
          'Content-Type': 'application/json',
          'X-Knote-Caller': 'human',
        },
        body: JSON.stringify({
          title: 'Vault A 专属提案',
          rationale: '隔离校验',
          ops: [
            {
              kind: 'create_file',
              path: '旧空间/from-prop-a.md',
              content: '# Prop A\n',
            },
          ],
          source_refs: [],
        }),
      });
      expect(propRes.status).toBe(201);

      // Simulate external Finder rename so 'legacy-space' becomes dir_status: 'missing'
      fs.renameSync(path.join(vaultA, '旧空间'), path.join(vaultA, '新空间'));

      const appUrl = `${viteUrl}/?api=${encodeURIComponent(apiBase)}&token=${encodeURIComponent(humanToken)}`;
      await page.goto(appUrl, { waitUntil: 'networkidle' });

      // Open a note in Vault A so we can confirm tab restoration after switching away and back
      // (directories start expanded by default in the Obsidian file tree).
      await page.getByTestId('tree-item-新空间/note-a.md').click();
      await expect(page.getByTestId('breadcrumb')).toContainText('note-a');

      // 1. Open Obsidian Settings Center via Cmd+, / Ctrl+,
      await page.keyboard.press('ControlOrMeta+,');
      await expect(page.getByTestId('settings-modal')).toBeVisible();
      await expect(page.locator('.knote-settings-nav-label')).toHaveText(['工作台', 'AI 与集成']);

      // Verify keyboard shortcuts cheat-sheet under MCP 与快捷键
      await page.getByTestId('settings-nav-mcp').click();
      await expect(page.getByTestId('settings-shortcuts-table')).toContainText('⌘ ,');

      // 2. Appearance preferences apply immediately and persist across reload
      await page.getByTestId('settings-nav-appearance').click();
      await page.getByTestId('settings-font-size-input').fill('18');
      await page.getByTestId('settings-max-width-select').selectOption('88');
      await expect
        .poll(() =>
          page.evaluate(() => ({
            fontSize: document.documentElement.style.getPropertyValue('--editor-font-size'),
            maxWidth: document.documentElement.style.getPropertyValue('--editor-max-width'),
          })),
        )
        .toEqual({ fontSize: '18px', maxWidth: '88ch' });

      // Save screenshot of the new 2-group Settings Center (Appearance / Workbench view)
      fs.mkdirSync(path.dirname(TASK6_SCREENSHOT_PATH), { recursive: true });
      await page.screenshot({ path: TASK6_SCREENSHOT_PATH, fullPage: true });

      // 3. Add custom read-only protected path -> lock icon appears immediately on tree
      await page.getByTestId('settings-nav-security').click();
      await page.getByTestId('settings-protected-input').fill('机密草稿');
      await page.getByTestId('settings-protected-add-btn').click();
      await expect(page.getByTestId('settings-protected-remove-机密草稿')).toBeVisible();

      // 4. Relocate missing space inside Settings → 沉淀空间与睡眠
      await page.getByTestId('settings-nav-sleep').click();
      await expect(page.getByTestId('settings-space-row-legacy-space')).toContainText('目录失联');
      await page.getByTestId('settings-space-relocate-legacy-space').click();
      await page.getByTestId('settings-space-relocate-input-legacy-space').fill('新空间');
      await page.getByTestId('settings-space-relocate-confirm-legacy-space').click();
      await expect(page.getByTestId('settings-space-row-legacy-space')).not.toContainText('目录失联');
      await expect(page.getByTestId('settings-space-row-legacy-space')).toContainText('新空间');

      await page.getByTestId('settings-close-btn').click();
      await expect(page.getByTestId('lock-icon-机密草稿')).toBeVisible();

      // Verify Sidebar right-click: notes/ is locked non-removable; 待整理 can be marked as Inbox
      await page.getByTestId('tree-item-notes').click({ button: 'right' });
      await expect(page.getByTestId('ctx-toggle-protected')).toHaveAttribute('aria-disabled', 'true');
      await expect(page.getByTestId('ctx-toggle-protected')).toContainText('系统默认不可取消');
      await page.keyboard.press('Escape');

      await page.getByTestId('tree-item-待整理').click({ button: 'right' });
      await page.getByTestId('ctx-toggle-inbox').click();
      await expect(page.getByTestId('inbox-badge-待整理')).toBeVisible();

      // Reload confirms fontSize/maxWidth, protected lock, and inbox persist from backend app-config + settings.yaml
      await page.reload({ waitUntil: 'networkidle' });
      await expect
        .poll(() =>
          page.evaluate(() => ({
            fontSize: document.documentElement.style.getPropertyValue('--editor-font-size'),
            maxWidth: document.documentElement.style.getPropertyValue('--editor-max-width'),
          })),
        )
        .toEqual({ fontSize: '18px', maxWidth: '88ch' });
      await expect(page.getByTestId('lock-icon-机密草稿')).toBeVisible();
      await expect(page.getByTestId('inbox-badge-待整理')).toBeVisible();
      await expect(page.getByTestId('proposals-badge')).toHaveText('1');

      // Capture Vault A agent session id before switching to Vault B
      await page.getByTestId('context-tab-agent').click();
      const vaultAIdPre = ((await (
        await fetch(`${apiBase}/api/v1/health`, {
          headers: { Authorization: `Bearer ${humanToken}` },
        })
      ).json()) as { vault_id: string }).vault_id;
      const sessionA = await page.evaluate(
        (vid) => window.localStorage.getItem(`knote.agent_session.${vid}`),
        vaultAIdPre,
      );
      expect(sessionA).toBeTruthy();

      // 5. Switch to Vault B directly inside SettingsModal WITHOUT closing it ->
      // per-vault tabs (security, sleep, index) MUST immediately reflect Vault B with zero stale state.
      await page.keyboard.press('ControlOrMeta+,');
      await expect(page.getByTestId('settings-modal')).toBeVisible();
      await page.getByTestId('settings-nav-sleep').click();
      await page.getByTestId('settings-sleep-dryrun-btn').click();
      await expect(page.getByTestId('settings-sleep-report')).toBeVisible();
      await expect(page.getByTestId('settings-space-row-legacy-space')).toBeVisible();

      await page.getByTestId('settings-nav-index').click();
      await expect(page.getByTestId('settings-section-index')).toContainText('milvus.db');
      const vaultAHealth = (await (
        await fetch(`${apiBase}/api/v1/health`, {
          headers: { Authorization: `Bearer ${humanToken}` },
        })
      ).json()) as { vault_id: string };
      await expect(page.getByTestId('settings-section-index')).toContainText(vaultAHealth.vault_id);

      await page.getByTestId('settings-nav-general').click();
      await page.getByTestId('settings-vault-path-input').fill(vaultB);
      await page.getByTestId('settings-vault-switch-btn').click();
      await expect(page.getByTestId('settings-section-general')).toContainText('已安全切换至新 Vault');

      const vaultBHealth = (await (
        await fetch(`${apiBase}/api/v1/health`, {
          headers: { Authorization: `Bearer ${humanToken}` },
        })
      ).json()) as { vault_id: string };
      expect(vaultBHealth.vault_id).not.toBe(vaultAHealth.vault_id);

      // Without closing SettingsModal, verify per-vault tabs cleared Vault A state immediately
      await page.getByTestId('settings-nav-sleep').click();
      await expect(page.getByTestId('settings-sleep-report')).toHaveCount(0);
      await expect(page.getByTestId('settings-space-row-legacy-space')).toHaveCount(0);

      await page.getByTestId('settings-nav-security').click();
      await expect(page.getByTestId('settings-protected-remove-机密草稿')).toHaveCount(0);

      await page.getByTestId('settings-nav-index').click();
      await expect(page.getByTestId('settings-section-index')).toContainText(vaultBHealth.vault_id);
      await expect(page.getByTestId('settings-section-index')).not.toContainText(vaultAHealth.vault_id);

      await page.getByTestId('settings-close-btn').click();

      // Confirm workspace tree & proposals reflect Vault B with ZERO stale Vault A data
      await expect(page.getByTestId('tree-item-Beta空间')).toBeVisible();
      await expect(page.getByTestId('tree-item-新空间')).toHaveCount(0);
      await expect(page.getByTestId('tree-item-机密草稿')).toHaveCount(0);
      await expect(page.getByTestId('proposals-badge')).toHaveText('0');
      await expect(page.getByTestId('sidebar-filter-spaces')).toContainText('0');

      // AgentChatPanel must NEVER leak Vault A's session ID into Vault B's localStorage key
      const sessionB = await page.evaluate(
        (vid) => window.localStorage.getItem(`knote.agent_session.${vid}`),
        vaultBHealth.vault_id,
      );
      expect(sessionB).toBeTruthy();
      expect(sessionB).not.toBe(sessionA);

      // 6. Switch back to Vault A via Sidebar dropdown recent vaults list -> tab, space, and proposal restored
      await page.getByTestId('vault-switcher-trigger').click();
      const recentItems = page.getByTestId('vault-switcher-menu').locator('[role="menuitem"][data-active="false"]');
      await recentItems.first().click();

      await expect(page.getByTestId('tree-item-新空间')).toBeVisible();
      await expect(page.getByTestId('tree-item-Beta空间')).toHaveCount(0);
      await expect(page.getByTestId('breadcrumb')).toContainText('note-a');
      await expect(page.getByTestId('proposals-badge')).toHaveText('1');
      await expect(page.getByTestId('sidebar-filter-spaces')).toContainText('1');

      // Cmd+W while 术语纠偏表 is open must close glossary view WITHOUT closing background tab
      await page.getByTestId('open-glossary-btn').click();
      await expect(page.getByTestId('glossary-view')).toBeVisible();
      await page.keyboard.press('ControlOrMeta+w');
      await expect(page.getByTestId('glossary-view')).toHaveCount(0);
      await expect(page.getByTestId('breadcrumb')).toContainText('note-a');

      // Renaming active binary file to .md must unmount BinaryFileView and open the editor
      await page.getByTestId('tree-item-sample.bin').click();
      await expect(page.getByTestId('binary-file-view')).toBeVisible();
      await page.getByTestId('tree-item-sample.bin').click({ button: 'right' });
      await page.getByTestId('ctx-rename').click();
      const binRenameInput = page.getByTestId('tree-rename-input');
      await expect(binRenameInput).toBeVisible();
      await binRenameInput.fill('converted.md');
      await binRenameInput.press('Enter');
      await expect(page.getByTestId('binary-file-view')).toHaveCount(0);
      await expect(page.locator('.cm-editor')).toBeVisible();
      await expect(page.getByTestId('breadcrumb')).toContainText('converted');

      // Verify Sidebar dropdown handles failed Vault switch gracefully (error banner, zero unhandled rejections)
      const missingVaultPath = path.join(tempRoot, 'does-not-exist-vault');
      allowExpectedSwitch400 = true;
      await page.getByTestId('vault-switcher-trigger').click();
      await page.getByTestId('vault-switcher-open-other').click();
      await page.getByTestId('vault-switcher-path-input').fill(missingVaultPath);
      await page.getByTestId('vault-switcher-open-submit').click();
      await expect(page.getByTestId('error-banner')).toContainText('无法访问 Vault 目录');
      allowExpectedSwitch400 = false;
      await page.getByTestId('error-banner').getByRole('button', { name: '关闭提示' }).click();

      // Hard-gate assertions
      await assertMediaIntact(page);
      const expectedSwitch400s = unexpectedHttpErrors.filter(
        (e) => e.startsWith('400 ') && e.includes('/api/v1/app/switch-vault'),
      );
      expect(expectedSwitch400s.length).toBe(1);
      const filteredHttpErrors = unexpectedHttpErrors.filter(
        (e) => !(e.startsWith('400 ') && e.includes('/api/v1/app/switch-vault')),
      );
      expect(filteredHttpErrors, `unexpected HTTP >= 400: ${filteredHttpErrors.join(', ')}`).toEqual([]);
      expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
      expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
    } finally {
      await localCleanup();
    }
  });

  test('macOS titlebar non-overlap, root-default create dialog, pointer drag to root dropzone, and context-menu move', async ({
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

    const nestedNotePath = path.join(vaultDir, '2026网站复刻交接/焦点笔记.md');
    fs.writeFileSync(nestedNotePath, '# 焦点笔记\n\n用于验证顶栏新建目录默认落在根目录。\n');

    const appUrl = `${viteUrl}/?api=${encodeURIComponent(
      `http://127.0.0.1:${coreReady.http_port}`,
    )}&token=${encodeURIComponent(readHumanToken(runtimeDir))}`;
    await page.goto(appUrl, { waitUntil: 'networkidle' });

    // 1. Simulate macOS Tauri Overlay titlebar (`html.is-tauri` adds 80px traffic-light padding)
    await page.evaluate(() => {
      document.documentElement.classList.add('is-tauri');
    });
    const brandBox = await page.getByTestId('sidebar-brand').boundingBox();
    const collapseBox = await page.getByTestId('sidebar-collapse-btn').boundingBox();
    const newNoteBox = await page.getByTestId('new-note-btn').boundingBox();
    const newFolderBox = await page.getByTestId('new-folder-btn').boundingBox();
    const vaultRowBox = await page.getByTestId('vault-root-dropzone').boundingBox();
    expect(brandBox).not.toBeNull();
    expect(collapseBox).not.toBeNull();
    expect(newNoteBox).not.toBeNull();
    expect(newFolderBox).not.toBeNull();
    expect(vaultRowBox).not.toBeNull();
    // Brand text and collapse button must never intersect on the top overlay bar
    expect(brandBox!.x + brandBox!.width).toBeLessThanOrEqual(collapseBox!.x + 1);
    // Create buttons live below the titlebar inside the Vault row and never overlap Knote brand
    expect(newNoteBox!.y).toBeGreaterThanOrEqual(brandBox!.y + brandBox!.height - 1);
    expect(newFolderBox!.y).toBeGreaterThanOrEqual(vaultRowBox!.y - 2);
    expect(newFolderBox!.x + newFolderBox!.width).toBeLessThanOrEqual(
      vaultRowBox!.x + vaultRowBox!.width + 2,
    );

    // Top bar across all 3 columns must expose data-tauri-drag-region and Tauri capabilities must allow window dragging
    await expect(page.getByTestId('sidebar-brand')).toHaveAttribute('data-tauri-drag-region', 'true');
    await expect(page.locator('.knote-toolbar')).toHaveAttribute('data-tauri-drag-region', 'true');
    await expect(page.getByTestId('breadcrumb')).toHaveAttribute('data-tauri-drag-region', 'true');
    await expect(page.locator('.knote-context-header')).toHaveAttribute('data-tauri-drag-region', 'true');
    const capJson = JSON.parse(
      fs.readFileSync(
        path.resolve(process.cwd(), 'src-tauri/capabilities/default.json'),
        'utf8',
      ),
    ) as { permissions: string[] };
    expect(capJson.permissions).toContain('core:window:allow-start-dragging');
    expect(capJson.permissions).toContain('core:window:allow-toggle-maximize');

    // 2. Open a nested note inside 2026网站复刻交接/, click top [+文件夹], verify default is Vault root ("")
    await page.getByTestId('tree-item-2026网站复刻交接/焦点笔记.md').click();
    await expect(page.getByTestId('note-title')).toContainText('焦点笔记');

    await page.getByTestId('new-folder-btn').click();
    await expect(page.getByTestId('file-dialog-new_folder')).toBeVisible();
    await expect(page.getByTestId('file-dialog-parent-select')).toHaveValue('');
    await page.getByTestId('file-dialog-input').fill('戴文相关研究');
    await page.getByTestId('file-dialog-submit').click();
    await expect(page.getByTestId('tree-item-戴文相关研究')).toBeVisible();
    await expect(page.getByTestId('tree-item-2026网站复刻交接/戴文相关研究')).toHaveCount(0);

    // Switch target directory inside dialog to create a subfolder inside 2026网站复刻交接/
    // Also verify background vault_changed refresh does NOT wipe user input or reset directory selection
    await page.getByTestId('new-folder-btn').click();
    await page.getByTestId('file-dialog-parent-select').selectOption('2026网站复刻交接');
    await page.getByTestId('file-dialog-input').fill('子调研');
    fs.writeFileSync(
      path.join(vaultDir, '2026网站复刻交接/外部触发同步.md'),
      '# 外部同步\n',
    );
    await page.waitForTimeout(700);
    await expect(page.getByTestId('file-dialog-input')).toHaveValue('子调研');
    await expect(page.getByTestId('file-dialog-parent-select')).toHaveValue('2026网站复刻交接');
    await page.getByTestId('file-dialog-submit').click();
    await expect(page.getByTestId('tree-item-2026网站复刻交接/子调研')).toBeVisible();

    // 3. Pointer-Event drag edge cases:
    // (a) Ctrl+Click + move (macOS secondary click) must NOT start drag
    const nestedDirRow = page.getByTestId('tree-item-2026网站复刻交接/子调研');
    const rootDropzone = page.getByTestId('vault-root-dropzone');
    const srcBox = (await nestedDirRow.boundingBox())!;
    const rootBox = (await rootDropzone.boundingBox())!;
    await page.keyboard.down('Control');
    await page.mouse.move(srcBox.x + srcBox.width / 2, srcBox.y + srcBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(srcBox.x + srcBox.width / 2 + 20, srcBox.y + srcBox.height / 2, {
      steps: 4,
    });
    await expect(page.getByTestId('tree-drag-ghost')).toHaveCount(0);
    await page.mouse.up();
    await page.keyboard.up('Control');
    // Dismiss context menu if macOS Chromium opened it on Ctrl+Click
    await page.keyboard.press('Escape');

    // (b) Dragging over a file row or 术语纠偏表 must NOT fall through to <nav> Vault-root drop
    const fileRowBox = (await page
      .getByTestId('tree-item-2026网站复刻交接/焦点笔记.md')
      .boundingBox())!;
    const glossaryBox = (await page.getByTestId('open-glossary-btn').boundingBox())!;
    await page.mouse.move(srcBox.x + srcBox.width / 2, srcBox.y + srcBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(fileRowBox.x + fileRowBox.width / 2, fileRowBox.y + fileRowBox.height / 2, {
      steps: 6,
    });
    await expect(page.getByTestId('tree-drag-ghost')).toBeVisible();
    // Vault row must keep identical height (no vertical layout shift) when showing root drop hint
    const dragRootBox = (await rootDropzone.boundingBox())!;
    expect(Math.abs(dragRootBox.height - rootBox.height)).toBeLessThanOrEqual(0.5);
    await expect(page.getByTestId('vault-tree')).not.toHaveAttribute('data-drop-target', 'true');
    await page.mouse.move(glossaryBox.x + glossaryBox.width / 2, glossaryBox.y + glossaryBox.height / 2, {
      steps: 6,
    });
    await expect(page.getByTestId('vault-tree')).not.toHaveAttribute('data-drop-target', 'true');
    await page.mouse.up();
    await expect(page.getByTestId('tree-item-2026网站复刻交接/子调研')).toBeVisible();
    await expect(page.getByTestId('tree-item-子调研')).toHaveCount(0);

    // (c) Pressing Escape mid-drag and releasing 150ms later ON THE SAME ROW must NOT toggle folder
    const parentFolderRow = page.getByTestId('tree-item-2026网站复刻交接');
    const parentBox = (await parentFolderRow.boundingBox())!;
    await page.mouse.move(parentBox.x + 40, parentBox.y + parentBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(parentBox.x + 65, parentBox.y + parentBox.height / 2, { steps: 5 });
    await expect(page.getByTestId('tree-drag-ghost')).toBeVisible();
    await page.keyboard.press('Escape');
    await page.waitForTimeout(150);
    await page.mouse.up();
    await expect(page.getByTestId('tree-drag-ghost')).toHaveCount(0);
    // Folder must remain expanded (child still visible)
    await expect(page.getByTestId('tree-item-2026网站复刻交接/子调研')).toBeVisible();

    // (d) Window blur mid-drag must abort drag cleanly (no stuck ghost)
    await page.mouse.move(srcBox.x + srcBox.width / 2, srcBox.y + srcBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(rootBox.x + rootBox.width / 2, rootBox.y + rootBox.height / 2, {
      steps: 8,
    });
    await expect(page.getByTestId('tree-drag-ghost')).toBeVisible();
    await expect(rootDropzone).toHaveAttribute('data-drop-target', 'true');
    await page.evaluate(() => window.dispatchEvent(new Event('blur')));
    await page.mouse.up();
    await expect(page.getByTestId('tree-drag-ghost')).toHaveCount(0);
    await expect(page.getByTestId('tree-item-2026网站复刻交接/子调研')).toBeVisible();
    await expect(page.getByTestId('tree-item-子调研')).toHaveCount(0);

    // 4. Pointer-Event drag nested folder out to LEO_NOTE root dropzone -> moves to root & persists
    await page.mouse.move(srcBox.x + srcBox.width / 2, srcBox.y + srcBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(rootBox.x + rootBox.width / 2, rootBox.y + rootBox.height / 2, {
      steps: 8,
    });
    await expect(rootDropzone).toHaveAttribute('data-drop-target', 'true');
    await page.mouse.up();
    await expect(page.getByTestId('tree-item-子调研')).toBeVisible();
    await expect(page.getByTestId('tree-item-2026网站复刻交接/子调研')).toHaveCount(0);
    await page.reload({ waitUntil: 'networkidle' });
    await expect(page.getByTestId('tree-item-子调研')).toBeVisible();

    // Dragging a root-level folder over root dropzone must NOT highlight root dropzone or move
    const rootDirRow = page.getByTestId('tree-item-戴文相关研究');
    const rootDirBox = (await rootDirRow.boundingBox())!;
    const reloadedRootBox = (await page.getByTestId('vault-root-dropzone').boundingBox())!;
    await page.mouse.move(rootDirBox.x + rootDirBox.width / 2, rootDirBox.y + rootDirBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(
      reloadedRootBox.x + reloadedRootBox.width / 2,
      reloadedRootBox.y + reloadedRootBox.height / 2,
      { steps: 8 },
    );
    await expect(page.getByTestId('vault-root-dropzone')).not.toHaveAttribute(
      'data-drop-target',
      'true',
    );
    await page.mouse.up();
    await expect(page.getByTestId('tree-item-戴文相关研究')).toBeVisible();

    // 5. Context menu 「移动到…」 moves folder into 2026网站复刻交接/ and persists across reload
    await page.getByTestId('tree-item-戴文相关研究').click({ button: 'right' });
    await page.getByTestId('ctx-move-entry').click();
    await expect(page.getByTestId('file-dialog-move_entry')).toBeVisible();
    await page.getByTestId('file-dialog-move-select').selectOption('2026网站复刻交接');
    await page.getByTestId('file-dialog-submit').click();
    await expect(page.getByTestId('tree-item-2026网站复刻交接/戴文相关研究')).toBeVisible();
    await page.reload({ waitUntil: 'networkidle' });
    await expect(page.getByTestId('tree-item-2026网站复刻交接/戴文相关研究')).toBeVisible();

    // Hard-gate assertions
    await assertMediaIntact(page);
    expect(unexpectedHttpErrors, `unexpected HTTP >= 400: ${unexpectedHttpErrors.join(', ')}`).toEqual([]);
    expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
    expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
  });

  test('auto-updater: silent startup banner, dismiss persistence, settings toggle, progress install, and error handling', async ({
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

    await page.addInitScript(() => {
      const w = window as unknown as {
        __KNOTE_RELAUNCH_COUNT__?: number;
        __KNOTE_CHECK_COUNT__?: number;
        __KNOTE_UPDATER_MODE__?: string;
        __KNOTE_FAIL_DOWNLOAD__?: boolean;
      };
      w.__KNOTE_RELAUNCH_COUNT__ = 0;
      w.__KNOTE_CHECK_COUNT__ = 0;
      w.__KNOTE_UPDATER_MODE__ = 'available';
      w.__KNOTE_FAIL_DOWNLOAD__ = false;
      window.__KNOTE_UPDATER_MOCK__ = {
        async check() {
          w.__KNOTE_CHECK_COUNT__ = (w.__KNOTE_CHECK_COUNT__ ?? 0) + 1;
          if (w.__KNOTE_UPDATER_MODE__ === 'error') {
            throw new Error('网络不可达（模拟）');
          }
          if (w.__KNOTE_UPDATER_MODE__ === 'up_to_date') {
            return null;
          }
          return {
            version: '0.2.9',
            currentVersion: '0.2.0',
            date: '2026-12-26T12:00:00Z',
            body: '- 修复侧栏拖拽\n- 新增应用内自动更新',
            async download(onProgress) {
              if (w.__KNOTE_FAIL_DOWNLOAD__) {
                throw new Error('下载中断（模拟）');
              }
              onProgress({ downloadedBytes: 2 * 1024 * 1024, totalBytes: 8 * 1024 * 1024, percent: 25 });
              await new Promise((r) => setTimeout(r, 150));
              onProgress({ downloadedBytes: 8 * 1024 * 1024, totalBytes: 8 * 1024 * 1024, percent: 100 });
            },
            async install() {},
            async relaunch() {
              w.__KNOTE_RELAUNCH_COUNT__ = (w.__KNOTE_RELAUNCH_COUNT__ ?? 0) + 1;
            },
          };
        },
      };
    });

    const appUrl = `${viteUrl}/?api=${encodeURIComponent(
      `http://127.0.0.1:${coreReady.http_port}`,
    )}&token=${encodeURIComponent(readHumanToken(runtimeDir))}`;
    await page.goto(appUrl, { waitUntil: 'networkidle' });

    // 1. Silent startup check shows dismissible banner; install failure on banner surfaces error inline
    const banner = page.getByTestId('update-available-banner');
    await expect(banner).toBeVisible();
    await expect(banner).toContainText('v0.2.9');

    await page.evaluate(() => {
      (window as unknown as { __KNOTE_FAIL_DOWNLOAD__?: boolean }).__KNOTE_FAIL_DOWNLOAD__ = true;
    });
    await page.getByTestId('update-banner-install-btn').click();
    await expect(page.getByTestId('update-banner-error')).toContainText('下载中断（模拟）');
    await page.evaluate(() => {
      (window as unknown as { __KNOTE_FAIL_DOWNLOAD__?: boolean }).__KNOTE_FAIL_DOWNLOAD__ = false;
    });

    // Switch Settings to appearance, close it, then click banner "查看详情" -> must switch back to general!
    await page.getByTestId('settings-trigger').click();
    await page.getByTestId('settings-nav-appearance').click();
    await expect(page.getByTestId('settings-section-appearance')).toBeVisible();
    await page.getByTestId('settings-close-btn').click();

    await page.getByTestId('update-banner-details-btn').click();
    await expect(page.getByTestId('settings-section-general')).toBeVisible();
    await expect(page.getByTestId('settings-updater-card')).toBeVisible();
    await expect(page.getByTestId('settings-update-available')).toContainText('v0.2.9');
    await expect(page.getByTestId('settings-update-notes')).toContainText('新增应用内自动更新');
    await page.getByTestId('settings-close-btn').click();

    // Dismissing banner hides it for this session
    await page.getByTestId('update-banner-dismiss-btn').click();
    await expect(banner).toHaveCount(0);

    // 2. Open Settings -> toggle auto-check off, click install -> observe progress bar + relaunch
    await page.getByTestId('settings-trigger').click();
    const autoToggle = page.getByTestId('settings-auto-update-toggle');
    await expect(autoToggle).toHaveAttribute('aria-checked', 'true');
    await autoToggle.click();
    await expect(autoToggle).toHaveAttribute('aria-checked', 'false');

    await page.getByTestId('settings-install-update-btn').click();
    await expect(page.getByTestId('settings-update-progress')).toBeVisible();
    await expect
      .poll(() =>
        page.evaluate(
          () => (window as unknown as { __KNOTE_RELAUNCH_COUNT__?: number }).__KNOTE_RELAUNCH_COUNT__ ?? 0,
        ),
      )
      .toBe(1);

    // 3. Manual check error surfaces readable error state without console errors
    await page.evaluate(() => {
      (window as unknown as { __KNOTE_UPDATER_MODE__?: string }).__KNOTE_UPDATER_MODE__ = 'error';
    });
    await page.getByTestId('settings-check-update-btn').click();
    await expect(page.getByTestId('settings-update-error')).toContainText('网络不可达（模拟）');

    // 4. Clear sessionStorage and reload -> autoCheckUpdates === false truly suppresses check() (count === 0)
    await page.evaluate(() => window.sessionStorage.clear());
    await page.reload({ waitUntil: 'networkidle' });
    await page.waitForTimeout(300);
    const checkCountAfterReload = await page.evaluate(
      () => (window as unknown as { __KNOTE_CHECK_COUNT__?: number }).__KNOTE_CHECK_COUNT__ ?? 0,
    );
    expect(checkCountAfterReload).toBe(0);
    await expect(page.getByTestId('update-available-banner')).toHaveCount(0);
    await page.getByTestId('settings-trigger').click();
    await expect(page.getByTestId('settings-auto-update-toggle')).toHaveAttribute(
      'aria-checked',
      'false',
    );

    // Hard-gate assertions
    await assertMediaIntact(page);
    expect(unexpectedHttpErrors, `unexpected HTTP >= 400: ${unexpectedHttpErrors.join(', ')}`).toEqual([]);
    expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
    expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
  });
});
