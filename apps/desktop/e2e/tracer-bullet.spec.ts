import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { expect, test } from '@playwright/test';

interface ReadyPayload {
  socket_path: string;
  http_port: number;
  bearer_token: string;
  pid: number;
}

function readHumanToken(runtimeDir: string): string {
  const raw = fs.readFileSync(path.join(runtimeDir, 'human-runtime.json'), 'utf8');
  const parsed = JSON.parse(raw) as { human_token: string };
  if (!parsed.human_token) {
    throw new Error('Missing human_token in human-runtime.json');
  }
  return parsed.human_token;
}

const THIS_DIR = path.dirname(fileURLToPath(import.meta.url));
const DESKTOP_DIR = path.resolve(THIS_DIR, '..');
const REPO_ROOT = path.resolve(DESKTOP_DIR, '../..');
const KNOTE_BIN = path.join(REPO_ROOT, 'target/debug/knote');
const SCREENSHOT_DIR = process.env.KNOTE_E2E_SCREENSHOT_DIR ?? '';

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

test.describe('Task 1 Tracer Bullet: Rust Core + CM6 + CLI parity', () => {
  const CJK_REL_PATH = '2026平台迁移/4. 现场对接与陈工沟通录音.md';
  const APPEND_TEXT = 'Playwright E2E 持久化校验完成';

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

    tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'knote-e2e-'));
    vaultDir = path.join(tempRoot, 'vault');
    runtimeDir = path.join(tempRoot, 'rt');

    fs.mkdirSync(path.join(vaultDir, '秘钥存储'), { recursive: true });
    fs.writeFileSync(path.join(vaultDir, '秘钥存储/keys.md'), 'SECRET_KEY=must-never-appear');

    fs.mkdirSync(path.join(vaultDir, '2026平台迁移'), { recursive: true });
    fs.writeFileSync(
      path.join(vaultDir, CJK_REL_PATH),
      '# 4. 现场对接与陈工沟通录音\r\n\r\n**我** `00:17`\r\n他这个网站，是不是有个后台呀？\r\n\r\n**陈工** `00:24`\r\n对，后台域名切换完成后我们统一对接。\r\n',
    );
    fs.writeFileSync(
      path.join(vaultDir, '2026平台迁移/全业务手册.md'),
      '# 全业务手册\n\n项目资料汇总占位笔记，用于验证侧栏 0ms 秒切。\n',
    );

    fs.mkdirSync(path.join(vaultDir, 'notes'), { recursive: true });
    fs.writeFileSync(
      path.join(vaultDir, 'notes/个人思考.md'),
      '# 个人思考\n\n只读保护区文件，仅人类可在编辑器保存。\n',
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

  test('omits 秘钥存储, edits CJK note via CM6, saves with Cmd+S, reloads, and matches knote CLI', async ({
    page,
  }) => {
    const consoleErrors: string[] = [];
    const pageErrors: string[] = [];
    const unexpectedHttpErrors: string[] = [];

    page.on('console', (msg) => {
      if (msg.type() === 'error') {
        consoleErrors.push(msg.text());
      }
    });
    page.on('pageerror', (err) => {
      pageErrors.push(err.message);
    });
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

    // Hard-deny directory must NEVER appear anywhere in DOM
    await expect(page.getByTestId(`tree-item-${CJK_REL_PATH}`)).toBeVisible();
    const bodyText = await page.locator('body').innerText();
    expect(bodyText).not.toContain('秘钥存储');
    expect(bodyText).not.toContain('SECRET_KEY');

    // Click CJK note (even if auto-selected, explicitly verify click behavior)
    await page.getByTestId(`tree-item-${CJK_REL_PATH}`).click();
    await expect(page.getByTestId('note-title')).toContainText('4. 现场对接与陈工沟通录音');

    // Focus CodeMirror 6 editor and append text
    const cmContent = page.locator('[data-testid="cm-editor"] .cm-content');
    await expect(cmContent).toBeVisible();
    await cmContent.click();
    await page.keyboard.press('Meta+ArrowDown');
    await page.keyboard.press('End');
    await page.keyboard.press('Enter');
    await page.keyboard.type(APPEND_TEXT);

    await expect(page.getByTestId('dirty-indicator')).toBeVisible();

    // Trigger Cmd+S (or Ctrl+S via Mod-s in CM6)
    await page.keyboard.press('Meta+s');
    await expect(page.getByTestId('save-status')).toContainText('已保存');
    await expect(page.getByTestId('dirty-indicator')).toBeHidden();

    // Capture screenshots for visual HITL review if requested
    if (SCREENSHOT_DIR) {
      fs.mkdirSync(SCREENSHOT_DIR, { recursive: true });
      await page.screenshot({ path: path.join(SCREENSHOT_DIR, 'knote-light.png'), fullPage: true });
      await page.getByTestId('theme-toggle').click();
      await page.waitForTimeout(80);
      await page.screenshot({ path: path.join(SCREENSHOT_DIR, 'knote-dark.png'), fullPage: true });
      await page.getByTestId('theme-toggle').click();
    }

    // Reload page and confirm persistence
    await page.reload({ waitUntil: 'networkidle' });
    await expect(page.getByTestId(`tree-item-${CJK_REL_PATH}`)).toBeVisible();
    await expect(page.locator('[data-testid="cm-editor"] .cm-content')).toContainText(APPEND_TEXT);

    // Check secret dir still absent after reload
    const reloadedBody = await page.locator('body').innerText();
    expect(reloadedBody).not.toContain('秘钥存储');

    // Verify any visible content <img> elements loaded cleanly (ignore CM6's empty aria-hidden cm-widgetBuffer spacers)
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

    // Verify live CLI parity against the exact same running UDS host
    const cliStdout = execFileSync(
      KNOTE_BIN,
      ['vault', 'read', CJK_REL_PATH, '--no-autolaunch', '--runtime-dir', runtimeDir],
      { encoding: 'utf8' },
    );
    const cliDoc = JSON.parse(cliStdout) as { path: string; content: string; sha256: string };
    expect(cliDoc.path).toBe(CJK_REL_PATH);
    expect(cliDoc.content).toContain(APPEND_TEXT);
    expect(cliDoc.content).toContain('\r\n'); // CRLF preserved end-to-end!
    expect(cliDoc.sha256).toHaveLength(64);

    // Strict hard-gate assertions
    expect(unexpectedHttpErrors, `unexpected HTTP >= 400: ${unexpectedHttpErrors.join(', ')}`).toEqual([]);
    expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
    expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
  });

  test('preserves concurrent typing during in-flight save and flushes dirty edits on switch', async ({
    page,
  }) => {
    const SECOND_REL_PATH = '2026平台迁移/全业务手册.md';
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

    // Delay the first PUT so we can type concurrently while the save is in flight.
    let delayedPutOnce = false;
    await page.route('**/api/v1/vault/note**', async (route) => {
      const req = route.request();
      if (req.method() === 'PUT' && !delayedPutOnce) {
        delayedPutOnce = true;
        await new Promise((r) => setTimeout(r, 450));
      }
      await route.continue();
    });

    const appUrl = `${viteUrl}/?api=${encodeURIComponent(
      `http://127.0.0.1:${coreReady.http_port}`,
    )}&token=${encodeURIComponent(readHumanToken(runtimeDir))}`;

    await page.goto(appUrl, { waitUntil: 'networkidle' });
    await expect(page.getByTestId(`tree-item-${CJK_REL_PATH}`)).toBeVisible();
    await page.getByTestId(`tree-item-${CJK_REL_PATH}`).click();
    await expect(page.getByTestId('note-title')).toContainText('4. 现场对接与陈工沟通录音');

    // 1. In-flight save must not clobber concurrent typing
    const cmContent = page.locator('[data-testid="cm-editor"] .cm-content');
    await cmContent.click();
    await page.keyboard.press('Meta+ArrowDown');
    await page.keyboard.press('End');
    await page.keyboard.press('Enter');
    await page.keyboard.type('FIRST_SAVE');
    await page.keyboard.press('Meta+s');
    // Immediately type while first PUT is still delayed in flight
    await page.keyboard.type('_CONCURRENT');
    await page.waitForTimeout(650);
    await expect(cmContent).toContainText('FIRST_SAVE_CONCURRENT');
    await expect(page.getByTestId('dirty-indicator')).toBeVisible();

    // 2. Switching away from a dirty note must flush-save it before switching
    await page.getByTestId(`tree-item-${SECOND_REL_PATH}`).click();
    await expect(page.getByTestId('note-title')).toContainText('全业务手册');
    const savedCli = execFileSync(
      KNOTE_BIN,
      ['vault', 'read', CJK_REL_PATH, '--no-autolaunch', '--runtime-dir', runtimeDir],
      { encoding: 'utf8' },
    );
    expect((JSON.parse(savedCli) as { content: string }).content).toContain(
      'FIRST_SAVE_CONCURRENT',
    );

    expect(unexpectedHttpErrors, `unexpected HTTP >= 400: ${unexpectedHttpErrors.join(', ')}`).toEqual([]);
    expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
    expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
  });

  test('aborts dirty switch on 409 conflict and preserves edits with conflict banner', async ({
    page,
  }) => {
    const SECOND_REL_PATH = '2026平台迁移/全业务手册.md';
    const consoleErrors: string[] = [];
    const pageErrors: string[] = [];
    const unexpectedHttpErrors: string[] = [];

    page.on('console', (msg) => {
      if (msg.type() === 'error') {
        const text = msg.text();
        // Browser logs the simulated 409 resource status; ignore only that expected conflict log.
        if (!text.includes('409 (Conflict)')) {
          consoleErrors.push(text);
        }
      }
    });
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('response', (res) => {
      if (res.status() >= 400 && res.status() !== 409) {
        unexpectedHttpErrors.push(`${res.status()} ${res.url()}`);
      }
    });

    await page.route('**/api/v1/vault/note**', async (route) => {
      if (route.request().method() === 'PUT') {
        await route.fulfill({
          status: 409,
          contentType: 'application/json',
          body: JSON.stringify({
            status: 409,
            code: 'conflict',
            error: 'conflict',
            message: 'simulated external conflict',
          }),
        });
        return;
      }
      await route.continue();
    });

    const appUrl = `${viteUrl}/?api=${encodeURIComponent(
      `http://127.0.0.1:${coreReady.http_port}`,
    )}&token=${encodeURIComponent(readHumanToken(runtimeDir))}`;

    await page.goto(appUrl, { waitUntil: 'networkidle' });
    await expect(page.getByTestId(`tree-item-${CJK_REL_PATH}`)).toBeVisible();
    await page.getByTestId(`tree-item-${CJK_REL_PATH}`).click();
    await expect(page.getByTestId('note-title')).toContainText('4. 现场对接与陈工沟通录音');

    const cmContent = page.locator('[data-testid="cm-editor"] .cm-content');
    await cmContent.click();
    await page.keyboard.press('Meta+ArrowDown');
    await page.keyboard.press('End');
    await page.keyboard.press('Enter');
    await page.keyboard.type('UNSAVED_CONFLICT_EDIT');

    // Attempt switch to B -> flush-save hits 409 -> must stay on Note A with edits intact
    await page.getByTestId(`tree-item-${SECOND_REL_PATH}`).click();
    await expect(page.getByTestId('conflict-banner')).toBeVisible();
    await expect(page.getByTestId('note-title')).toContainText('4. 现场对接与陈工沟通录音');
    await expect(cmContent).toContainText('UNSAVED_CONFLICT_EDIT');
    await expect(page.getByTestId('dirty-indicator')).toBeVisible();

    // Reload from disk clears conflict banner cleanly
    await page.getByRole('button', { name: '重新加载磁盘版本' }).click();
    await expect(page.getByTestId('conflict-banner')).toBeHidden();
    await expect(cmContent).not.toContainText('UNSAVED_CONFLICT_EDIT');

    expect(unexpectedHttpErrors, `unexpected HTTP >= 400: ${unexpectedHttpErrors.join(', ')}`).toEqual([]);
    expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
    expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
  });

  test('handles A -> slow B -> fast C race and cancels slow B when typing in A', async ({
    page,
  }) => {
    const NOTE_A = CJK_REL_PATH;
    const NOTE_B = '2026平台迁移/全业务手册.md';
    const NOTE_C = 'notes/个人思考.md';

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

    await page.route('**/api/v1/vault/note**', async (route) => {
      const req = route.request();
      const url = new URL(req.url());
      if (req.method() === 'GET' && url.searchParams.get('path') === NOTE_B) {
        await new Promise((r) => setTimeout(r, 600));
      }
      await route.continue();
    });

    const appUrl = `${viteUrl}/?api=${encodeURIComponent(
      `http://127.0.0.1:${coreReady.http_port}`,
    )}&token=${encodeURIComponent(readHumanToken(runtimeDir))}`;

    await page.goto(appUrl, { waitUntil: 'networkidle' });
    await expect(page.getByTestId(`tree-item-${NOTE_A}`)).toBeVisible();
    await page.getByTestId(`tree-item-${NOTE_A}`).click();
    await expect(page.getByTestId('note-title')).toContainText('4. 现场对接与陈工沟通录音');

    // 1. A -> slow B -> fast C: C must win and remain active after slow B resolves
    await page.getByTestId(`tree-item-${NOTE_B}`).click();
    await page.getByTestId(`tree-item-${NOTE_C}`).click();
    await expect(page.getByTestId('note-title')).toContainText('个人思考');
    await page.waitForTimeout(800);
    await expect(page.getByTestId('note-title')).toContainText('个人思考');

    // 2. Typing in A while slow B GET is in flight must cancel switch and keep edits intact
    await page.getByTestId(`tree-item-${NOTE_A}`).click();
    await expect(page.getByTestId('note-title')).toContainText('4. 现场对接与陈工沟通录音');
    const cmContent = page.locator('[data-testid="cm-editor"] .cm-content');
    await cmContent.click();
    await page.keyboard.press('Meta+ArrowDown');
    await page.keyboard.press('End');
    // Start slow readNote(B), then immediately type back into Note A
    await page.getByTestId(`tree-item-${NOTE_B}`).click();
    await cmContent.click();
    await page.keyboard.press('Enter');
    await page.keyboard.type('TYPED_DURING_SLOW_READ');
    await page.waitForTimeout(800);
    await expect(page.getByTestId('note-title')).toContainText('4. 现场对接与陈工沟通录音');
    await expect(cmContent).toContainText('TYPED_DURING_SLOW_READ');
    await expect(page.getByTestId('dirty-indicator')).toBeVisible();

    expect(unexpectedHttpErrors, `unexpected HTTP >= 400: ${unexpectedHttpErrors.join(', ')}`).toEqual([]);
    expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
    expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
  });
});
