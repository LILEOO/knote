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
  fs.writeFileSync(path.join(repoDir, 'README.md'), '# acme-web\n');
  run(['add', 'README.md']);
  run(['commit', '-m', 'chore: initialize repository']);

  fs.writeFileSync(
    path.join(repoDir, 'src/main.rs'),
    'pub fn health_check() -> bool { true }\n',
  );
  run(['add', 'src/main.rs']);
  run(['commit', '-m', 'fix: 域名切换与健康探针']);
}

test.describe('Task 4: Project Spaces, Read-Only Repo Binding, Egress Toggle & Glossary', () => {
  let tempRoot = '';
  let vaultDir = '';
  let runtimeDir = '';
  let repoDir = '';
  let coreProc: ChildProcess | null = null;
  let viteProc: ChildProcess | null = null;
  let coreReady: ReadyPayload;
  let viteUrl = '';

  test.beforeAll(async () => {
    if (!fs.existsSync(KNOTE_BIN)) {
      throw new Error(`Expected compiled knote binary at ${KNOTE_BIN}`);
    }

    tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'knote-projects-e2e-'));
    vaultDir = path.join(tempRoot, 'vault');
    runtimeDir = path.join(tempRoot, 'rt');
    repoDir = path.join(tempRoot, 'acme-web');

    initTempGitRepo(repoDir);

    fs.mkdirSync(path.join(vaultDir, '星辰平台'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, '学习'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, 'wiki/projects'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, '归档'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, 'notes'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, '秘钥存储'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, '.agent-kb'), { recursive: true });

    fs.writeFileSync(
      path.join(vaultDir, '星辰平台/交接纪要.md'),
      [
        '---',
        'title: 星辰平台现场交接',
        'tags:',
        '  - 星辰',
        '  - 交接',
        '---',
        '# 星辰平台现场交接',
        '',
        '确认后台域名切换与 Jira 任务流同步，完成后归档复盘。',
        '',
      ].join('\n'),
    );
    fs.writeFileSync(
      path.join(vaultDir, '星辰平台/全业务手册.md'),
      '# 全业务手册\n\n参见 [[交接纪要]] 获取最新进度。\n',
    );
    fs.writeFileSync(path.join(vaultDir, '星辰平台/sync.m4a'), Buffer.from('M4A_AUDIO_STUB'));
    fs.writeFileSync(path.join(vaultDir, '学习/Rust并发模型.md'), '# Rust 并发模型\n');
    fs.writeFileSync(path.join(vaultDir, 'wiki/projects/星辰平台.md'), '# 星辰平台沉淀总览\n');
    fs.writeFileSync(path.join(vaultDir, '归档/2025旧纪要.md'), '# 2025 旧纪要\n');
    fs.writeFileSync(path.join(vaultDir, 'notes/个人思考.md'), '# 个人思考\n只读保护区。\n');
    fs.writeFileSync(path.join(vaultDir, '秘钥存储/secret.md'), 'MUST_NOT_APPEAR');
    fs.writeFileSync(
      path.join(vaultDir, '.agent-kb/glossary.yaml'),
      [
        'entries:',
        '  - canonical: 星辰',
        '    aliases:',
        '      - 星尘',
        '    description: 星辰项目标准名称（ASR 常误识为星尘）',
        '    project_id: 星辰平台',
        '    kind: term',
        '  - canonical: Jira',
        '    aliases:',
        '      - java',
        '    description: 任务追踪系统',
        '',
      ].join('\n'),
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

  test('binds external repo, shows commits & default egress off, persists toggle, expands glossary in Cmd+K, and handles missing repo', async ({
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

    const apiBase = `http://127.0.0.1:${coreReady.http_port}`;
    const humanToken = readHumanToken(runtimeDir);
    const appUrl = `${viteUrl}/?api=${encodeURIComponent(apiBase)}&token=${encodeURIComponent(
      humanToken,
    )}`;

    await page.goto(appUrl, { waitUntil: 'networkidle' });

    // Confirm 5-section sidebar structure and hard-deny omission
    await expect(page.getByTestId('sidebar-section-projects')).toBeVisible();
    await expect(page.getByTestId('sidebar-section-learning')).toBeVisible();
    await expect(page.getByTestId('sidebar-section-wiki')).toBeVisible();
    await expect(page.getByTestId('sidebar-section-archive')).toBeVisible();
    await expect(page.getByTestId('open-glossary-btn')).toBeVisible();
    expect(await page.locator('body').innerText()).not.toContain('秘钥存储');

    // Open project settings sheet and bind temp git repo
    await page.getByTestId('project-repo-btn-星辰平台').click();
    await expect(page.getByTestId('project-settings-sheet')).toBeVisible();
    await page.getByTestId('project-repo-path-input').fill(repoDir);
    await page.getByTestId('project-wiki-page-input').fill('wiki/projects/星辰平台.md');
    await expect(page.getByTestId('sheet-egress-toggle')).toHaveAttribute('aria-checked', 'false');
    await page.getByTestId('project-settings-save-btn').click();
    await expect(page.getByTestId('project-settings-sheet')).toBeHidden();

    // Verify .agent-kb/projects.yaml persisted on disk
    const projectsYamlPath = path.join(vaultDir, '.agent-kb/projects.yaml');
    expect(fs.existsSync(projectsYamlPath)).toBe(true);
    expect(fs.readFileSync(projectsYamlPath, 'utf8')).toContain('allow_source_egress: false');

    // Reload page to confirm full persistence
    await page.reload({ waitUntil: 'networkidle' });
    await page.getByTestId('tree-item-星辰平台/交接纪要.md').click();
    await expect(page.getByTestId('note-title')).toContainText('交接纪要');

    // RightContextRail displays branch, recent commits, default egress OFF badge, and backlink
    const rail = page.getByTestId('right-context-rail');
    await expect(rail).toBeVisible();
    await expect(page.getByTestId('context-repo-branch')).toContainText('main');
    await expect(page.getByTestId('context-repo-commits')).toContainText('fix: 域名切换与健康探针');
    await expect(page.getByTestId('context-repo-commits')).toContainText('chore: initialize repository');
    const egressBtn = page.getByTestId('egress-toggle-btn');
    await expect(egressBtn).toContainText('源码出站: 关');
    await expect(egressBtn).toHaveAttribute('aria-checked', 'false');
    await expect(page.getByTestId('backlink-item-星辰平台/全业务手册.md')).toBeVisible();

    // Agent tab switches cleanly to real AgentChatPanel
    await page.getByTestId('context-tab-agent').click();
    await expect(page.getByTestId('agent-chat-panel')).toBeVisible();
    await page.getByTestId('context-tab-relations').click();
    await expect(page.getByTestId('context-repo-card')).toBeVisible();

    // Verify API enforces egress_denied while allow_source_egress == false
    const deniedRes = await fetch(
      `${apiBase}/api/v1/projects/${encodeURIComponent('星辰平台')}/repo-file?path=src/main.rs`,
      { headers: { Authorization: `Bearer ${coreReady.bearer_token}` } },
    );
    expect(deniedRes.status).toBe(403);
    expect(((await deniedRes.json()) as { code: string }).code).toBe('egress_denied');

    // Capture HITL light & dark 3-pane screenshots
    if (SCREENSHOT_DIR) {
      fs.mkdirSync(SCREENSHOT_DIR, { recursive: true });
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'projects-3pane-light.png'),
        fullPage: true,
      });
      await page.getByTestId('theme-toggle').click();
      await page.waitForTimeout(80);
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'projects-3pane-dark.png'),
        fullPage: true,
      });
      await page.getByTestId('theme-toggle').click();
    }

    // Verify RightContextRail toggles cleanly (collapsible spring)
    await page.getByTestId('context-rail-toggle').click();
    await expect(rail).toHaveAttribute('data-open', 'false');
    await page.getByTestId('context-rail-toggle').click();
    await expect(rail).toHaveAttribute('data-open', 'true');

    // Toggle [源码出站: 关] -> [源码出站: 开] and reload to verify persistence
    await egressBtn.click();
    await expect(egressBtn).toContainText('源码出站: 开');
    await expect(egressBtn).toHaveAttribute('aria-checked', 'true');

    await page.reload({ waitUntil: 'networkidle' });
    await expect(page.getByTestId('egress-toggle-btn')).toContainText('源码出站: 开');
    expect(fs.readFileSync(projectsYamlPath, 'utf8')).toContain('allow_source_egress: true');

    // Confirm repo source read is now allowed
    const okRes = await fetch(
      `${apiBase}/api/v1/projects/${encodeURIComponent('星辰平台')}/repo-file?path=src/main.rs`,
      { headers: { Authorization: `Bearer ${coreReady.bearer_token}` } },
    );
    expect(okRes.status).toBe(200);
    expect(((await okRes.json()) as { content: string }).content).toContain('health_check');

    // Cmd+K glossary synonym search: typing "星尘" MUST find "星辰平台/交接纪要.md"
    await page.keyboard.press('Meta+k');
    await expect(page.getByTestId('command-palette')).toBeVisible();
    await page.getByTestId('command-palette-input').fill('星尘');
    await expect(page.getByTestId('palette-item-星辰平台/交接纪要.md')).toBeVisible();
    await page.keyboard.press('Escape');

    // Switching to an unrelated non-project note MUST hide the project's egress pill!
    await page.getByTestId('tree-item-notes/个人思考.md').click();
    await expect(page.getByTestId('note-title')).toContainText('个人思考');
    await expect(page.getByTestId('egress-toggle-btn')).toBeHidden();
    await expect(page.getByTestId('context-repo-card')).toBeHidden();

    // Open GlossaryView and verify entries + live lookup
    await page.getByTestId('open-glossary-btn').click();
    await expect(page.getByTestId('glossary-view')).toBeVisible();
    await expect(page.getByTestId('glossary-item-星辰')).toBeVisible();
    await expect(page.getByTestId('glossary-item-Jira')).toBeVisible();
    if (SCREENSHOT_DIR) {
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'glossary-view-light.png'),
        fullPage: true,
      });
    }
    await page.getByTestId('glossary-lookup-input').fill('java');
    await expect(page.getByTestId('glossary-item-Jira')).toBeVisible();
    await expect(page.getByTestId('glossary-item-星辰')).toBeHidden();

    // Verify ProjectSettingsSheet can clear wiki_page AND auto-fills full projectId -> vaultDir
    await page.getByTestId('add-project-binding-btn').click();
    await expect(page.getByTestId('project-settings-sheet')).toBeVisible();
    await page.getByTestId('project-id-input').fill('启明看板');
    await expect(page.getByTestId('project-vault-dir-input')).toHaveValue('启明看板');
    await page.getByRole('button', { name: '取消' }).click();
    await expect(page.getByTestId('project-settings-sheet')).toBeHidden();

    await page.getByTestId('project-repo-btn-星辰平台').click();
    await expect(page.getByTestId('project-settings-sheet')).toBeVisible();
    await page.getByTestId('project-wiki-page-input').fill('');
    await page.getByTestId('project-settings-save-btn').click();
    await expect(page.getByTestId('project-settings-sheet')).toBeHidden();
    expect(fs.readFileSync(projectsYamlPath, 'utf8')).not.toContain('wiki_page:');

    // Move external repo away -> reload -> graceful missing-repo card without breaking Vault notes
    const movedRepo = path.join(tempRoot, 'acme-web-moved');
    fs.renameSync(repoDir, movedRepo);
    await page.reload({ waitUntil: 'networkidle' });
    await page.getByTestId('tree-item-星辰平台/交接纪要.md').click();
    await expect(page.getByTestId('note-title')).toContainText('交接纪要');
    await expect(page.getByTestId('context-repo-missing')).toBeVisible();

    // Strict hard-gate assertions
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
    expect(unexpectedHttpErrors, `unexpected HTTP >= 400: ${unexpectedHttpErrors.join(', ')}`).toEqual([]);
    expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
    expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
  });
});
