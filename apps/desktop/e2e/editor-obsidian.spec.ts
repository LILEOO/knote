import { spawn, type ChildProcess } from 'node:child_process';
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

// Real 4x4 solid #007AFF PNG binary fixture (not mocked, decoded by browser).
const REAL_PNG_BASE64 =
  'iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAD0lEQVR4nGP4z8BAEmAAAAMRAQ+x9e0BAAAAAElFTkSuQmCC';

function buildMinimalValidPdf(): Buffer {
  const objects = [
    '1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n',
    '2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n',
    '3 0 obj\n<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /MediaBox [0 0 420 260] /Contents 5 0 R >>\nendobj\n',
    '4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n',
    '5 0 obj\n<< /Length 70 >>\nstream\nBT\n/F1 18 Tf\n48 180 Td\n(Knote PDF Preview Fixture) Tj\nET\nendstream\nendobj\n',
  ];

  let out = '%PDF-1.4\n';
  const offsets: number[] = [0];
  for (const obj of objects) {
    offsets.push(Buffer.byteLength(out, 'utf8'));
    out += obj;
  }

  const xrefStart = Buffer.byteLength(out, 'utf8');
  out += `xref\n0 ${objects.length + 1}\n`;
  out += '0000000000 65535 f \n';
  for (let i = 1; i < offsets.length; i += 1) {
    out += `${String(offsets[i]).padStart(10, '0')} 00000 n \n`;
  }
  out += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xrefStart}\n%%EOF\n`;
  return Buffer.from(out, 'utf8');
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
      const line = stdoutBuf.split('\n').find((l) => l.startsWith('KNOTE_READY '));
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

test.describe('Task 2 Obsidian Replacement Core: FTS5, Wikilinks, Live Preview, Cmd+K, Media', () => {
  const TARGET_REL = '2026平台迁移/4. 现场对接与陈工沟通录音.md';
  const SOURCE_REL = 'wiki/index.md';
  const PDF_REL = 'docs/架构预览.pdf';

  let tempRoot = '';
  let vaultDir = '';
  let runtimeDir = '';
  let pngFixturePath = '';
  let coreProc: ChildProcess | null = null;
  let viteProc: ChildProcess | null = null;
  let coreReady: ReadyPayload;
  let viteUrl = '';

  test.beforeAll(async () => {
    if (!fs.existsSync(KNOTE_BIN)) {
      throw new Error(`Expected compiled knote binary at ${KNOTE_BIN}`);
    }

    tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'knote-editor-e2e-'));
    vaultDir = path.join(tempRoot, 'vault');
    runtimeDir = path.join(tempRoot, 'rt');
    pngFixturePath = path.join(tempRoot, 'sample-embed.png');

    fs.writeFileSync(pngFixturePath, Buffer.from(REAL_PNG_BASE64, 'base64'));

    fs.mkdirSync(path.join(vaultDir, '秘钥存储'), { recursive: true });
    fs.writeFileSync(path.join(vaultDir, '秘钥存储/api-token.md'), 'SECRET_TOKEN=never-indexed');

    fs.mkdirSync(path.join(vaultDir, '2026平台迁移'), { recursive: true });
    fs.writeFileSync(
      path.join(vaultDir, TARGET_REL),
      [
        '---',
        'title: 现场对接与陈工沟通录音',
        'tags:',
        '  - 迁移',
        '  - 录音',
        '---',
        '# 现场对接总结',
        '',
        '陈工确认后台域名切换完成后统一验收。',
        '',
        '- [x] 完成域名解析核验',
        '- [ ] 联调支付回调接口',
        '',
        '| 模块 | 负责人 | 状态 |',
        '| --- | --- | --- |',
        '| 后台 | 陈工 | 进行中 |',
        '| 知识库 | 周工 | 已完成 |',
        '',
        '公式示例：$$E = mc^2$$',
        '',
        '```mermaid',
        'flowchart LR',
        '  A["Vault"] --> B["SQLite FTS5"]',
        '  B --> C["Cmd+K"]',
        '```',
        '',
      ].join('\n'),
    );

    fs.mkdirSync(path.join(vaultDir, 'wiki'), { recursive: true });
    fs.writeFileSync(
      path.join(vaultDir, SOURCE_REL),
      '# Wiki 索引\n\n这是知识库入口页。\n\n> 输入双链自动补全并支持 Cmd+Click 跳转。\n\n',
    );

    fs.mkdirSync(path.join(vaultDir, 'docs'), { recursive: true });
    fs.writeFileSync(path.join(vaultDir, PDF_REL), buildMinimalValidPdf());

    fs.writeFileSync(
      path.join(vaultDir, 'wiki/broken-yaml.md'),
      '---\ntitle: [unclosed\n---\n损坏头部源码应当可见。\n',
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

  test('Cmd+K CJK search, [[ autocomplete + Cmd+Click + Backlinks, image embed persistence, and PDF canvas', async ({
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
    await expect(page.getByTestId('vault-tree')).toBeVisible();

    // 1. Open Cmd+K Command Palette (0ms transition check) & search CJK "陈工"
    await page.keyboard.press('Meta+k');
    const palette = page.getByTestId('command-palette');
    await expect(palette).toBeVisible();
    const transitionDuration = await palette.evaluate(
      (el) => window.getComputedStyle(el).transitionDuration,
    );
    expect(transitionDuration).toBe('0s');

    const paletteInput = page.getByTestId('command-palette-input');
    await paletteInput.fill('陈工');
    const targetHit = page.getByTestId(`palette-item-${TARGET_REL}`);
    await expect(targetHit).toBeVisible();

    if (SCREENSHOT_DIR) {
      fs.mkdirSync(SCREENSHOT_DIR, { recursive: true });
      await page.screenshot({ path: path.join(SCREENSHOT_DIR, 'editor-cmdk.png'), fullPage: true });
    }

    await page.keyboard.press('Enter');
    await expect(palette).toBeHidden();
    await expect(page.getByTestId('note-title')).toContainText('4. 现场对接与陈工沟通录音');
    await expect(page.getByTestId('note-sha')).toHaveCount(0);
    await expect(page.getByTestId('note-eol')).toHaveCount(0);
    await expect(page.getByTestId('frontmatter-card')).toBeVisible();
    await expect(page.getByTestId('outline-panel')).toBeVisible();

    // Verify Cmd+F in-page search opens and highlights matches cleanly
    await page.keyboard.press('Meta+f');
    const searchInput = page.locator('.cm-search input[name="search"]');
    await expect(searchInput).toBeVisible();
    await searchInput.fill('陈工');
    await expect(page.locator('.cm-searchMatch').first()).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(searchInput).toBeHidden();

    // Confirm Live Preview widgets render cleanly (table, checkboxes, KaTeX, Mermaid)
    await expect(page.locator('.knote-lp-table')).toBeVisible();
    await expect(page.locator('.knote-lp-checkbox')).toHaveCount(2);
    await expect(page.locator('[data-katex="true"]').first()).toBeVisible();
    await expect(page.locator('[data-mermaid="true"] svg').first()).toBeVisible();

    // Verify 秘钥存储 is never searchable via Cmd+K
    await page.keyboard.press('Meta+k');
    await page.getByTestId('command-palette-input').fill('api-token');
    await page.waitForTimeout(150);
    await expect(page.getByTestId('command-palette-results')).not.toContainText('api-token.md');
    await page.keyboard.press('Escape');

    if (SCREENSHOT_DIR) {
      await page.screenshot({ path: path.join(SCREENSHOT_DIR, 'editor-live-preview.png'), fullPage: true });
      await page.locator('[data-mermaid="true"]').scrollIntoViewIfNeeded();
      await page.screenshot({ path: path.join(SCREENSHOT_DIR, 'editor-live-preview-scrolled.png'), fullPage: true });
    }

    // 2. Navigate to wiki/index.md, type [[ autocomplete, insert link, save, then Cmd+Click back
    await page.getByTestId(`tree-item-${SOURCE_REL}`).click();
    await expect(page.getByTestId('note-title')).toContainText('index');

    const cmContent = page.locator('[data-testid="cm-editor"] .cm-content');
    await cmContent.click();
    await page.keyboard.press('Meta+ArrowDown');
    await page.keyboard.press('End');
    await page.keyboard.press('Enter');
    await page.keyboard.type('[[陈工');

    const autocompletePopup = page.locator('.cm-tooltip-autocomplete');
    await expect(autocompletePopup).toBeVisible();
    await expect(autocompletePopup).toContainText('4. 现场对接与陈工沟通录音');
    await page.keyboard.press('Enter');

    // Move caret to line 1 so the inserted wikilink renders as a clickable Live Preview chip
    await page.keyboard.press('Meta+ArrowUp');
    const wikilinkChip = page.locator('[data-wikilink-target="4. 现场对接与陈工沟通录音"]');
    await expect(wikilinkChip).toBeVisible();

    // Save wiki/index.md so graph index persists the new link
    await page.keyboard.press('Meta+s');
    await expect(page.getByTestId('save-status')).toContainText('已保存');

    // Cmd+Click wikilink navigates back to target note & BacklinksPanel lists wiki/index.md
    await wikilinkChip.click({ modifiers: ['Meta'] });
    await expect(page.getByTestId('note-title')).toContainText('4. 现场对接与陈工沟通录音');
    await expect(page.getByTestId(`backlink-item-${SOURCE_REL}`)).toBeVisible();

    // 3. Upload/attach a real local PNG fixture, move cursor away, save, reload & assert img naturalWidth > 0
    await page.getByTestId('attachment-file-input').setInputFiles(pngFixturePath);
    await expect(page.getByTestId('dirty-indicator')).toBeVisible();

    // Move cursor to top of note so ![[Attachments/...]] renders as inline <img>
    await page.keyboard.press('Meta+ArrowUp');
    const embedImg = page.locator('img.knote-embed-image');
    await expect(embedImg).toBeVisible();
    const imgOk = await embedImg.evaluate(
      (img: HTMLImageElement) => img.complete && img.naturalWidth > 0,
    );
    expect(imgOk, 'embedded PNG image must be complete && naturalWidth > 0').toBe(true);

    // Save and reload page to verify full persistence
    await page.keyboard.press('Meta+s');
    await expect(page.getByTestId('save-status')).toContainText('已保存');

    await page.reload({ waitUntil: 'networkidle' });
    await expect(page.getByTestId('note-title')).toContainText('4. 现场对接与陈工沟通录音');
    const reloadedImg = page.locator('img.knote-embed-image');
    await expect(reloadedImg).toBeVisible();
    const reloadedImgCheck = await reloadedImg.evaluate(
      (img: HTMLImageElement) => ({ complete: img.complete, naturalWidth: img.naturalWidth }),
    );
    expect(reloadedImgCheck.complete && reloadedImgCheck.naturalWidth > 0).toBe(true);

    // Global image hard-gate check (exclude CM6's internal empty aria-hidden cm-widgetBuffer spacers)
    const brokenImages = await page.evaluate(() =>
      Array.from(document.querySelectorAll('img'))
        .filter((img) => {
          if (img.classList.contains('cm-widgetBuffer') && img.getAttribute('aria-hidden') === 'true') {
            return false;
          }
          const st = window.getComputedStyle(img);
          return st.display !== 'none' && st.visibility !== 'hidden' && (!img.complete || img.naturalWidth === 0);
        })
        .map((img) => img.src),
    );
    expect(brokenImages).toEqual([]);

    if (SCREENSHOT_DIR) {
      await page.screenshot({ path: path.join(SCREENSHOT_DIR, 'editor-image-backlinks.png'), fullPage: true });
    }

    // 3b. Click image asset in sidebar -> opens ImageViewer in split pane (not empty EditorPane)
    await page.getByTestId('tree-item-Attachments/sample-embed.png').click();
    const splitImageViewer = page.getByTestId('image-viewer');
    await expect(splitImageViewer).toBeVisible();
    await expect(page.getByTestId('split-pane').getByRole('button', { name: '设为主编辑' })).toBeHidden();
    const splitImg = splitImageViewer.locator('img');
    await expect(splitImg).toBeVisible();
    const splitImgOk = await splitImg.evaluate(
      (img: HTMLImageElement) => img.complete && img.naturalWidth > 0,
    );
    expect(splitImgOk, 'sidebar ImageViewer img must be complete && naturalWidth > 0').toBe(true);
    await page.getByTestId('split-pane').getByRole('button', { name: '关闭分屏' }).click();
    await expect(splitImageViewer).toBeHidden();

    // 3c. Malformed YAML frontmatter note shows warning AND keeps raw YAML visible in plain text
    await page.getByTestId('tree-item-wiki/broken-yaml.md').click();
    await expect(page.getByTestId('frontmatter-card')).toContainText('YAML Frontmatter 解析失败');
    await expect(page.locator('[data-testid="cm-editor"] .cm-content')).toContainText('title: [unclosed');

    // 4. Open real minimal PDF fixture -> assert PDF.js renders canvas with width > 0
    await page.getByTestId(`tree-item-${PDF_REL}`).click();
    await expect(page.getByTestId('pdf-viewer')).toBeVisible();
    const canvas = page.getByTestId('pdf-canvas');
    await expect(canvas).toBeVisible();
    const canvasWidth = await canvas.evaluate((c: HTMLCanvasElement) => c.width);
    expect(canvasWidth).toBeGreaterThan(0);
    await expect(page.getByTestId('pdf-page-indicator')).toContainText('1 / 1');

    if (SCREENSHOT_DIR) {
      await page.screenshot({ path: path.join(SCREENSHOT_DIR, 'editor-pdf.png'), fullPage: true });
    }

    // Strict hard-gate assertions
    expect(unexpectedHttpErrors, `unexpected HTTP >= 400: ${unexpectedHttpErrors.join(', ')}`).toEqual([]);
    expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
    expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
  });
});
