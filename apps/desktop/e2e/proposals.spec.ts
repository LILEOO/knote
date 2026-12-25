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

test.describe('Task 3: 3-Tier ACL, Live Proposal Badge, Red/Green Diff & Conflict Banner', () => {
  let tempRoot = '';
  let vaultDir = '';
  let runtimeDir = '';
  let coreProc: ChildProcess | null = null;
  let viteProc: ChildProcess | null = null;
  let coreReady: ReadyPayload;
  let viteUrl = '';

  const PRIVATE_CONTENT = '# 个人私有笔记\n\n此处引用 [[kickoff]]，严禁自动修改。\n';

  test.beforeAll(async () => {
    if (!fs.existsSync(KNOTE_BIN)) {
      throw new Error(`Expected compiled knote binary at ${KNOTE_BIN}`);
    }

    tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'knote-proposals-e2e-'));
    vaultDir = path.join(tempRoot, 'vault');
    runtimeDir = path.join(tempRoot, 'rt');

    fs.mkdirSync(path.join(vaultDir, 'meetings'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, 'projects'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, 'notes'), { recursive: true });

    fs.writeFileSync(
      path.join(vaultDir, 'meetings/kickoff.md'),
      [
        '---',
        'title: 项目启动会',
        'audio: kickoff.m4a',
        '---',
        '# 项目启动会纪要',
        '',
        '确认 V0.1 以 Rust Core + Tauri v2 交付。',
        '',
      ].join('\n'),
    );
    fs.writeFileSync(path.join(vaultDir, 'meetings/kickoff.m4a'), Buffer.from('M4A_FIXTURE_DATA'));
    fs.writeFileSync(
      path.join(vaultDir, 'projects/alpha.md'),
      '# Alpha 项目\n\n启动讨论见 [[kickoff]]。\n',
    );
    fs.writeFileSync(path.join(vaultDir, 'notes/private.md'), PRIVATE_CONTENT);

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

  test('live WS badge, protected-zone warning, approve persistence, and 409 conflict banner', async ({
    page,
  }) => {
    const consoleErrors: string[] = [];
    const pageErrors: string[] = [];
    const httpErrors: { status: number; url: string }[] = [];

    page.on('console', (msg) => {
      if (msg.type() === 'error') {
        // Ignore the single browser console log emitted by Chromium on the deliberate 409 conflict test.
        if (allowConflict409 && msg.text().includes('409 (Conflict)')) {
          return;
        }
        consoleErrors.push(msg.text());
      }
    });
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('response', (res) => {
      if (res.status() >= 400) {
        httpErrors.push({ status: res.status(), url: res.url() });
      }
    });

    let allowConflict409 = false;

    const apiBase = `http://127.0.0.1:${coreReady.http_port}`;
    const humanToken = readHumanToken(runtimeDir);
    expect(humanToken).not.toBe(coreReady.bearer_token);
    const appUrl = `${viteUrl}/?api=${encodeURIComponent(apiBase)}&token=${encodeURIComponent(
      humanToken,
    )}`;

    await page.goto(appUrl, { waitUntil: 'networkidle' });
    await expect(page.getByTestId('vault-tree')).toBeVisible();
    await expect(page.getByTestId('proposals-badge')).toHaveText('0');

    // 1. Submit a multi-file MoveAndRelink proposal over HTTP (simulating external MCP Agent).
    const createRes = await fetch(`${apiBase}/api/v1/proposals`, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${coreReady.bearer_token}`,
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({
        title: '归档启动会并联动更新双链',
        rationale: '将已完成启动会纪要及伴随录音迁入 archive/，同时保护 notes/ 只读区。',
        ops: [
          {
            kind: 'move_and_relink',
            from: 'meetings/kickoff.md',
            to: 'archive/2026-kickoff.md',
            companion_audio_moves: [],
            relink_edits: [],
          },
        ],
        source_refs: [
          {
            path: 'projects/alpha.md',
            line: 3,
            excerpt: '启动讨论见 [[kickoff]]。',
          },
        ],
      }),
    });
    expect(createRes.status).toBe(201);
    const createdProp = (await createRes.json()) as { id: string; created_by: string };
    expect(createdProp.created_by).toBe('interactive_agent');

    // Topbar badge MUST update live to 1 via WebSocket event WITHOUT page reload.
    await expect(page.getByTestId('proposals-badge')).toHaveText('1');

    if (SCREENSHOT_DIR) {
      fs.mkdirSync(SCREENSHOT_DIR, { recursive: true });
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'proposal-topbar-badge.png'),
        fullPage: true,
      });
    }

    // Verify agent token cannot self-approve even when spoofing X-Knote-Caller: human.
    const selfApproveRes = await fetch(`${apiBase}/api/v1/proposals/${createdProp.id}/approve`, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${coreReady.bearer_token}`,
        'X-Knote-Caller': 'human',
        'Content-Type': 'application/json',
      },
      body: '{}',
    });
    expect(selfApproveRes.status).toBe(403);

    // 2. Open ProposalWorkbench and inspect interruptible spring transition + mid-flight Esc.
    await page.getByTestId('proposals-trigger').click();
    const workbench = page.getByTestId('proposal-workbench');
    const transitionStr = await workbench.evaluate((el) => {
      const st = window.getComputedStyle(el);
      return `${st.transitionDuration} ${st.transitionTimingFunction}`;
    });
    expect(transitionStr).toContain('0.32s');
    // Immediately interrupt mid-flight with Esc and verify clicks remain unlocked.
    await page.keyboard.press('Escape');
    await expect(workbench).toBeHidden();

    // Reopen ProposalWorkbench and verify warning + diff + citation chip.
    await page.getByTestId('proposals-trigger').click();
    await expect(workbench).toBeVisible();
    await expect
      .poll(() =>
        workbench.evaluate((el) => Math.round(el.getBoundingClientRect().right) <= window.innerWidth),
      )
      .toBe(true);
    await expect(page.getByTestId('proposal-warning-banner')).toContainText('notes/private.md');
    const diffBlock = page.getByTestId('proposal-diff-block').first();
    await expect(diffBlock).toBeVisible();
    await expect(diffBlock).toContainText('[[2026-kickoff]]');
    await expect(page.getByTestId('source-ref-chip-projects/alpha.md')).toBeVisible();

    if (SCREENSHOT_DIR) {
      fs.mkdirSync(SCREENSHOT_DIR, { recursive: true });
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'proposal-workbench-diff.png'),
        fullPage: true,
      });
    }

    // 3. Approve proposal -> reload page -> verify persisted disk changes & badge drops to 0.
    await page.getByTestId('proposal-approve-btn').click();
    await expect(page.getByTestId('proposals-badge')).toHaveText('0');

    await page.reload({ waitUntil: 'networkidle' });
    await expect(page.getByTestId('proposals-badge')).toHaveText('0');

    expect(fs.existsSync(path.join(vaultDir, 'meetings/kickoff.md'))).toBe(false);
    expect(fs.existsSync(path.join(vaultDir, 'archive/2026-kickoff.md'))).toBe(true);
    expect(fs.existsSync(path.join(vaultDir, 'archive/kickoff.m4a'))).toBe(true);
    expect(fs.readFileSync(path.join(vaultDir, 'projects/alpha.md'), 'utf8')).toContain(
      '[[2026-kickoff]]',
    );
    expect(fs.readFileSync(path.join(vaultDir, 'notes/private.md'), 'utf8')).toBe(PRIVATE_CONTENT);

    // 4. Submit a second EditFile proposal, mutate file externally, verify 409 conflict banner renders cleanly.
    const alphaBefore = fs.readFileSync(path.join(vaultDir, 'projects/alpha.md'), 'utf8');
    const secondRes = await fetch(`${apiBase}/api/v1/proposals`, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${coreReady.bearer_token}`,
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({
        title: '补充 Alpha 验收标准',
        rationale: '在项目笔记末尾追加验收检查项。',
        ops: [
          {
            kind: 'edit_file',
            path: 'projects/alpha.md',
            base_sha256: '',
            new_content: `${alphaBefore}\n- [ ] 完成红绿 Diff 审批验收\n`,
            unified_diff: '',
          },
        ],
        source_refs: [],
      }),
    });
    expect(secondRes.status).toBe(201);
    const secondProp = (await secondRes.json()) as { id: string };
    await expect(page.getByTestId('proposals-badge')).toHaveText('1');

    // Mutate target externally before human clicks accept.
    const externalMutation = `${alphaBefore}\n> 外部编辑并发写入！\n`;
    fs.writeFileSync(path.join(vaultDir, 'projects/alpha.md'), externalMutation);

    allowConflict409 = true;
    await page.getByTestId('proposals-trigger').click();
    await expect(page.getByTestId(`proposal-list-item-${secondProp.id}`)).toBeVisible();
    await page.getByTestId('proposal-approve-btn').click();

    await expect(page.getByTestId('proposal-conflict-banner')).toBeVisible();
    await expect(page.getByTestId('proposal-conflict-banner')).toContainText('409');
    await expect(page.getByTestId('proposals-badge')).toHaveText('1');

    // Confirm zero mutation on disk despite failed approve.
    expect(fs.readFileSync(path.join(vaultDir, 'projects/alpha.md'), 'utf8')).toBe(
      externalMutation,
    );

    if (SCREENSHOT_DIR) {
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'proposal-workbench-conflict.png'),
        fullPage: true,
      });
    }

    // Strict hard-gate assertions: zero 5xx, zero unexpected 4xx (only deliberate 409 on approve), zero console/page errors.
    const badHttp = httpErrors.filter(
      (e) => !(e.status === 409 && e.url.includes(`/api/v1/proposals/${secondProp.id}/approve`)),
    );
    expect(badHttp, `unexpected HTTP >= 400: ${JSON.stringify(badHttp)}`).toEqual([]);
    expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
    expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
  });
});
