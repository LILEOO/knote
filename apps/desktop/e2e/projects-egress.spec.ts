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
const SCREENSHOT_PATH = path.join(
  REPO_ROOT,
  '.superpowers/sdd/2026-12-26-obsidian-workbench-spaces-plan/task-3-screenshot.png',
);
const SHEET_SCREENSHOT_PATH = path.join(
  REPO_ROOT,
  '.superpowers/sdd/2026-12-26-obsidian-workbench-spaces-plan/task-3-sheet-screenshot.png',
);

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

function initTempGitRepo(repoDir: string, marker: string): void {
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
  fs.writeFileSync(path.join(repoDir, 'README.md'), `# ${marker}\n\n${marker}_TOKEN\n`);
  run(['add', 'README.md']);
  run(['commit', '-m', `chore: init ${marker}`]);

  fs.writeFileSync(
    path.join(repoDir, 'src/main.rs'),
    `pub fn check() -> &'static str { "${marker}" }\n`,
  );
  run(['add', 'src/main.rs']);
  run(['commit', '-m', `fix: ${marker} 域名切换与健康探针`]);
}

test.describe('Task 3: Unified 0..N External & Embedded Code Repos with Non-Human Isolation', () => {
  let tempRoot = '';
  let vaultDir = '';
  let runtimeDir = '';
  let extGitRepo = '';
  let extPlainDir = '';
  let coreProc: ChildProcess | null = null;
  let viteProc: ChildProcess | null = null;
  let coreReady: ReadyPayload;
  let viteUrl = '';

  test.beforeAll(async () => {
    if (!fs.existsSync(KNOTE_BIN)) {
      throw new Error(`Expected compiled knote binary at ${KNOTE_BIN}`);
    }

    tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'knote-unified-repos-e2e-'));
    vaultDir = path.join(tempRoot, 'vault');
    runtimeDir = path.join(tempRoot, 'rt');
    extGitRepo = path.join(tempRoot, 'acme-web');
    extPlainDir = path.join(tempRoot, 'ops-scripts');

    initTempGitRepo(extGitRepo, 'acme-web');
    fs.mkdirSync(path.join(extPlainDir, 'node_modules/dep'), { recursive: true });
    fs.writeFileSync(path.join(extPlainDir, 'deploy.sh'), '#!/bin/sh\necho deploy_ok\n');
    fs.writeFileSync(path.join(extPlainDir, 'node_modules/dep/index.js'), '');

    // Pure-doc space (0 repos)
    fs.mkdirSync(path.join(vaultDir, '纯文档空间'), { recursive: true });
    fs.writeFileSync(path.join(vaultDir, '纯文档空间/笔记.md'), '# 纯文档空间\n\n无需绑定代码仓。\n');

    // Multi-repo space containing an auto-detected embedded .git repo + node_modules
    const spaceRoot = path.join(vaultDir, '星辰平台');
    fs.mkdirSync(spaceRoot, { recursive: true });
    fs.mkdirSync(path.join(vaultDir, 'notes'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, 'wiki/projects'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, '秘钥存储'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, '.agent-kb'), { recursive: true });

    fs.writeFileSync(
      path.join(spaceRoot, '交接纪要.md'),
      '# 星辰平台现场交接\n\n确认后台域名切换与 Jira 任务流同步。\n',
    );
    fs.writeFileSync(
      path.join(spaceRoot, '全业务手册.md'),
      '# 全业务手册\n\n参见 [[交接纪要]] 获取最新进度。\n',
    );
    fs.writeFileSync(path.join(vaultDir, 'notes/个人思考.md'), '# 个人思考\n只读保护区。\n');
    fs.writeFileSync(path.join(vaultDir, 'wiki/projects/星辰平台.md'), '# 星辰平台沉淀总览\n');
    fs.writeFileSync(path.join(vaultDir, '秘钥存储/secret.md'), 'MUST_NOT_APPEAR');

    const embeddedRepo = path.join(spaceRoot, 'mini-app');
    initTempGitRepo(embeddedRepo, 'EMBAPP_NOISE');
    fs.mkdirSync(path.join(embeddedRepo, 'node_modules/big-pkg'), { recursive: true });
    fs.writeFileSync(
      path.join(embeddedRepo, 'node_modules/big-pkg/README.md'),
      'NODE_MODULES_POLLUTION_TOKEN\n',
    );
    fs.writeFileSync(
      path.join(embeddedRepo, '.gitignore'),
      'node_modules/\ndist/\n',
    );
    fs.mkdirSync(path.join(embeddedRepo, 'dist'), { recursive: true });
    fs.writeFileSync(path.join(embeddedRepo, 'dist/app.js'), '/* ignored */');

    fs.writeFileSync(
      path.join(vaultDir, '.agent-kb/glossary.yaml'),
      [
        'entries:',
        '  - canonical: 星辰',
        '    aliases:',
        '      - 星尘',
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

  test('supports 0-repo clean UI, binds 2 external repos (git + plain dir), auto-detects embedded .git ignoring node_modules, and isolates non-human reads', async ({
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

    // Confirm no hard-deny leak & no legacy "代码仓 未绑" noise
    const bodyText = await page.locator('body').innerText();
    expect(bodyText).not.toContain('秘钥存储');
    expect(bodyText).not.toContain('代码仓 未绑');

    // 1. Mark pure-doc folder as Special Folder -> 0 repos, clean empty hint (no warning noise)
    await page.getByTestId('tree-item-纯文档空间').click({ button: 'right' });
    await page.getByTestId('ctx-mark-space').click();
    await page.getByTestId('tree-item-纯文档空间/笔记.md').click();
    await expect(page.getByTestId('context-repo-empty')).toBeVisible();
    await expect(page.getByTestId('context-repo-list')).toHaveCount(0);

    // 2. Right-click 星辰平台 -> "关联代码仓…" -> opens SpaceSettingsSheet directly bound to 星辰平台
    await page.getByTestId('tree-item-星辰平台').click({ button: 'right' });
    await page.getByTestId('ctx-bind-repo').click();
    await expect(page.getByTestId('space-settings-sheet')).toBeVisible();
    await expect(page.getByTestId('sheet-bound-dir')).toContainText('星辰平台');

    // Fill wiki_page in SpaceSettingsSheet and save metadata before adding repos
    await page.getByTestId('space-wiki-page-input').fill('wiki/projects/星辰平台.md');
    await page.getByTestId('space-meta-save-btn').click();

    // Bind external Git repo #1 (default egress OFF)
    await page.getByTestId('sheet-new-repo-path-input').fill(extGitRepo);
    await page.getByTestId('sheet-new-repo-label-input').fill('前端主仓');
    await page.getByTestId('sheet-new-repo-focus-input').fill('src, README.md');
    await page.getByTestId('sheet-add-repo-btn').click();
    await expect(page.getByTestId('sheet-repo-row-acme-web')).toBeVisible();

    // Auto-detected embedded .git subrepo appears automatically!
    await expect(page.getByTestId('sheet-repo-row-mini-app')).toBeVisible();
    await expect(page.getByTestId('sheet-repo-row-mini-app')).toContainText('本地内置');
    await expect(page.getByTestId('sheet-repo-row-mini-app')).toContainText('自动识别');

    // Bind external non-Git directory #2 (directory_connected)
    await page.getByTestId('sheet-new-repo-path-input').fill(extPlainDir);
    await page.getByTestId('sheet-new-repo-label-input').fill('运维脚本');
    await page.getByTestId('sheet-add-repo-btn').click();
    await expect(page.getByTestId('sheet-repo-row-ops-scripts')).toBeVisible();
    await expect(page.getByTestId('sheet-repo-row-ops-scripts')).toContainText('目录');

    // Save SpaceSettingsSheet screenshot
    fs.mkdirSync(path.dirname(SHEET_SCREENSHOT_PATH), { recursive: true });
    await page.screenshot({ path: SHEET_SCREENSHOT_PATH, fullPage: true });

    await page.getByRole('button', { name: '完成' }).click();
    await expect(page.getByTestId('space-settings-sheet')).toBeHidden();

    // Verify open note inside 星辰平台 shows all 3 repos in RightContextRail!
    await page.getByTestId('tree-item-星辰平台/交接纪要.md').click();
    await expect(page.getByTestId('note-title')).toContainText('交接纪要');
    await expect(page.getByTestId('context-repo-card-acme-web')).toBeVisible();
    await expect(page.getByTestId('context-repo-card-ops-scripts')).toBeVisible();
    await expect(page.getByTestId('context-repo-card-mini-app')).toBeVisible();
    await expect(page.getByTestId('context-repo-branch-acme-web')).toContainText('main');
    await expect(page.getByTestId('context-repo-commits-acme-web')).toContainText('acme-web 域名切换与健康探针');
    await expect(page.getByTestId('context-repo-card-ops-scripts')).toContainText('目录');
    await expect(page.getByTestId('context-repo-card-mini-app')).toContainText('本地内置');
    await expect(page.getByTestId('context-repo-card-mini-app')).toContainText('自动识别');
    await expect(page.getByTestId('egress-toggle-btn-acme-web')).toHaveAttribute('aria-checked', 'false');
    await expect(page.getByTestId('egress-toggle-btn-ops-scripts')).toHaveAttribute('aria-checked', 'false');
    await expect(page.getByTestId('egress-toggle-btn-mini-app')).toHaveAttribute('aria-checked', 'false');

    // Verify backlink & Agent tab switch & dark mode & right rail collapse toggle
    const rail = page.getByTestId('right-context-rail');
    await expect(page.getByTestId('backlink-item-星辰平台/全业务手册.md')).toBeVisible();
    await page.getByTestId('context-tab-agent').click();
    await expect(page.getByTestId('agent-chat-panel')).toBeVisible();
    await page.getByTestId('context-tab-relations').click();
    await expect(page.getByTestId('context-repo-card-acme-web')).toBeVisible();

    await page.getByTestId('theme-toggle').click();
    await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
    await page.getByTestId('theme-toggle').click();
    await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');

    await page.getByTestId('context-rail-toggle').click();
    await expect(rail).toHaveAttribute('data-open', 'false');
    await page.getByTestId('context-rail-toggle').click();
    await expect(rail).toHaveAttribute('data-open', 'true');

    // Verify node_modules & dist are hidden from sidebar tree inside embedded repo
    const sidebarText = await page.getByTestId('vault-tree').innerText();
    expect(sidebarText).not.toContain('big-pkg');
    expect(sidebarText).not.toContain('dist');

    // Verify embedded README.md is excluded from Cmd+K search while glossary synonym still hits normal notes
    await page.keyboard.press('Meta+k');
    await expect(page.getByTestId('command-palette')).toBeVisible();
    await page.getByTestId('command-palette-input').fill('EMBAPP_NOISE');
    await page.waitForTimeout(200);
    await expect(page.getByTestId('palette-item-星辰平台/mini-app/README.md')).toHaveCount(0);
    await page.getByTestId('command-palette-input').fill('星尘');
    await expect(page.getByTestId('palette-item-星辰平台/交接纪要.md')).toBeVisible();
    await page.keyboard.press('Escape');

    // Toggle ONLY acme-web egress ON; ops-scripts and mini-app remain OFF!
    await page.getByTestId('egress-toggle-btn-acme-web').click();
    await expect(page.getByTestId('egress-toggle-btn-acme-web')).toHaveAttribute('aria-checked', 'true');
    await expect(page.getByTestId('egress-toggle-btn-ops-scripts')).toHaveAttribute('aria-checked', 'false');
    await expect(page.getByTestId('egress-toggle-btn-mini-app')).toHaveAttribute('aria-checked', 'false');

    // Save main multi-repo RightContextRail screenshot for visual review
    fs.mkdirSync(path.dirname(SCREENSHOT_PATH), { recursive: true });
    await page.screenshot({ path: SCREENSHOT_PATH, fullPage: true });

    // Reload and confirm independent egress state persisted!
    await page.reload({ waitUntil: 'networkidle' });
    await expect(page.getByTestId('egress-toggle-btn-acme-web')).toHaveAttribute('aria-checked', 'true');
    await expect(page.getByTestId('egress-toggle-btn-ops-scripts')).toHaveAttribute('aria-checked', 'false');
    await expect(page.getByTestId('egress-toggle-btn-mini-app')).toHaveAttribute('aria-checked', 'false');

    // Verify backend API enforcement (using Node fetch so Playwright page network stays 0 4xx/5xx):
    const spacesRes = await fetch(`${apiBase}/api/v1/projects`, {
      headers: { Authorization: `Bearer ${coreReady.bearer_token}` },
    });
    const spacesJson = (await spacesRes.json()) as { projects: Array<{ id: string; vault_dir: string }> };
    const starSpaceId = spacesJson.projects.find((p) => p.vault_dir === '星辰平台')!.id;

    // acme-web (ON) succeeds
    const acmeOk = await fetch(
      `${apiBase}/api/v1/projects/${encodeURIComponent(starSpaceId)}/repo-file?repo_id=acme-web&path=src/main.rs`,
      { headers: { Authorization: `Bearer ${coreReady.bearer_token}` } },
    );
    expect(acmeOk.status).toBe(200);
    expect(((await acmeOk.json()) as { content: string }).content).toContain('acme-web');

    // ops-scripts (OFF) & mini-app (OFF) return 403 egress_denied
    const opsDenied = await fetch(
      `${apiBase}/api/v1/projects/${encodeURIComponent(starSpaceId)}/repo-file?repo_id=ops-scripts&path=deploy.sh`,
      { headers: { Authorization: `Bearer ${coreReady.bearer_token}` } },
    );
    expect(opsDenied.status).toBe(403);
    expect(((await opsDenied.json()) as { code: string }).code).toBe('egress_denied');

    const embDenied = await fetch(
      `${apiBase}/api/v1/projects/${encodeURIComponent(starSpaceId)}/repo-file?repo_id=mini-app&path=README.md`,
      { headers: { Authorization: `Bearer ${coreReady.bearer_token}` } },
    );
    expect(embDenied.status).toBe(403);
    expect(((await embDenied.json()) as { code: string }).code).toBe('egress_denied');

    // Non-human agent token reading embedded repo via vault/note MUST return 403 access_denied
    const agentVaultDenied = await fetch(
      `${apiBase}/api/v1/vault/note?path=${encodeURIComponent('星辰平台/mini-app/README.md')}`,
      { headers: { Authorization: `Bearer ${coreReady.bearer_token}` } },
    );
    expect(agentVaultDenied.status).toBe(403);
    expect(((await agentVaultDenied.json()) as { code: string }).code).toBe('access_denied');

    // Human token reading embedded repo via vault/note succeeds with in_embedded_repo: true
    const humanVaultOk = await fetch(
      `${apiBase}/api/v1/vault/note?path=${encodeURIComponent('星辰平台/mini-app/README.md')}`,
      { headers: { Authorization: `Bearer ${humanToken}` } },
    );
    expect(humanVaultOk.status).toBe(200);
    expect(((await humanVaultOk.json()) as { in_embedded_repo: boolean }).in_embedded_repo).toBe(true);

    // Non-human agent token reading embedded repo via vault/asset (full & Range) MUST return 403 access_denied
    const agentAssetDenied = await fetch(
      `${apiBase}/api/v1/vault/asset?path=${encodeURIComponent('星辰平台/mini-app/README.md')}`,
      { headers: { Authorization: `Bearer ${coreReady.bearer_token}` } },
    );
    expect(agentAssetDenied.status).toBe(403);
    expect(((await agentAssetDenied.json()) as { code: string }).code).toBe('access_denied');

    const agentAssetRangeDenied = await fetch(
      `${apiBase}/api/v1/vault/asset?path=${encodeURIComponent('星辰平台/mini-app/README.md')}`,
      {
        headers: {
          Authorization: `Bearer ${coreReady.bearer_token}`,
          Range: 'bytes=0-10',
        },
      },
    );
    expect(agentAssetRangeDenied.status).toBe(403);
    expect(((await agentAssetRangeDenied.json()) as { code: string }).code).toBe('access_denied');

    // Non-human token checking embedded repo tree returns node_modules/dist omitted and valid deploy.sh
    const opsTreeRes = await fetch(
      `${apiBase}/api/v1/projects/${encodeURIComponent(starSpaceId)}/repo-tree?repo_id=ops-scripts`,
      { headers: { Authorization: `Bearer ${coreReady.bearer_token}` } },
    );
    expect(opsTreeRes.status).toBe(200);
    const opsTree = (await opsTreeRes.json()) as { entries: Array<{ name: string }> };
    expect(opsTree.entries.map((e) => e.name)).toContain('deploy.sh');
    expect(opsTree.entries.map((e) => e.name)).not.toContain('node_modules');

    // Switching to an unrelated non-space note MUST hide repo egress controls
    await page.getByTestId('tree-item-notes/个人思考.md').click();
    await expect(page.getByTestId('note-title')).toContainText('个人思考');
    await expect(page.getByTestId('egress-toggle-btn-acme-web')).toBeHidden();
    await expect(page.getByTestId('context-repo-list')).toHaveCount(0);
    await expect(page.getByTestId('context-normal-hint')).toBeVisible();

    // Open GlossaryView and verify entries + live lookup
    await page.getByTestId('open-glossary-btn').click();
    await expect(page.getByTestId('glossary-view')).toBeVisible();
    await expect(page.getByTestId('glossary-item-星辰')).toBeVisible();
    await expect(page.getByTestId('glossary-item-Jira')).toBeVisible();
    await page.getByTestId('glossary-lookup-input').fill('java');
    await expect(page.getByTestId('glossary-item-Jira')).toBeVisible();
    await expect(page.getByTestId('glossary-item-星辰')).toBeHidden();

    // Clear wiki_page in SpaceSettingsSheet and verify removed from projects.yaml
    const projectsYamlPath = path.join(vaultDir, '.agent-kb/projects.yaml');
    expect(fs.readFileSync(projectsYamlPath, 'utf8')).toContain('wiki_page:');
    await page.getByTestId('tree-item-星辰平台').click({ button: 'right' });
    await page.getByTestId('ctx-bind-repo').click();
    await expect(page.getByTestId('space-settings-sheet')).toBeVisible();
    await page.getByTestId('space-wiki-page-input').fill('');
    await page.getByTestId('space-meta-save-btn').click();
    await page.getByRole('button', { name: '完成' }).click();
    await expect(page.getByTestId('space-settings-sheet')).toBeHidden();
    expect(fs.readFileSync(projectsYamlPath, 'utf8')).not.toContain('wiki_page:');

    // Move external Git repo away -> reload -> graceful missing-repo card without breaking Vault notes
    const movedRepo = path.join(tempRoot, 'acme-web-moved');
    fs.renameSync(extGitRepo, movedRepo);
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
