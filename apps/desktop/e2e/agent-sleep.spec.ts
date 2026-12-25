import { spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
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

const THIS_DIR = path.dirname(fileURLToPath(import.meta.url));
const DESKTOP_DIR = path.resolve(THIS_DIR, '..');
const REPO_ROOT = path.resolve(DESKTOP_DIR, '../..');
const KNOTE_BIN = path.join(REPO_ROOT, 'target/debug/knote');
const SCREENSHOT_DIR = process.env.KNOTE_E2E_SCREENSHOT_DIR ?? '';

function readHumanToken(runtimeDir: string): string {
  const raw = fs.readFileSync(path.join(runtimeDir, 'human-runtime.json'), 'utf8');
  return (JSON.parse(raw) as { human_token: string }).human_token;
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

function startCoreServer(
  vaultDir: string,
  runtimeDir: string,
): Promise<{ proc: ChildProcess; ready: ReadyPayload }> {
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
        resolve({ proc, ready: JSON.parse(line.slice('KNOTE_READY '.length)) as ReadyPayload });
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

test.describe('Task 7: MCP/Agent Panel, SettingsModal, Sleep Consolidation, /interrupt-ui & /break-ui', () => {
  let tempRoot = '';
  let vaultDir = '';
  let runtimeDir = '';
  let emptyVaultDir = '';
  let emptyRuntimeDir = '';
  let coreProc: ChildProcess | null = null;
  let emptyCoreProc: ChildProcess | null = null;
  let viteProc: ChildProcess | null = null;
  let mockLlmServer: http.Server | null = null;
  let mockLlmBaseUrl = '';
  let coreReady: ReadyPayload;
  let emptyCoreReady: ReadyPayload;
  let viteUrl = '';

  const capturedLlmBodies: string[] = [];

  test.beforeAll(async () => {
    if (!fs.existsSync(KNOTE_BIN)) {
      throw new Error(`Expected compiled knote binary at ${KNOTE_BIN}`);
    }

    tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'knote-agent-e2e-'));
    vaultDir = path.join(tempRoot, 'vault');
    runtimeDir = path.join(tempRoot, 'rt');
    emptyVaultDir = path.join(tempRoot, 'empty-vault');
    emptyRuntimeDir = path.join(tempRoot, 'empty-rt');

    const longProjectName =
      '2026年Q4跨区域多端统一身份认证与低延迟分布式知识索引平台重构项目交接全周期复盘资料汇总';

    fs.mkdirSync(path.join(vaultDir, '星辰平台'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, '普通未标记'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, longProjectName), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, 'notes'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, '秘钥存储'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, '归档'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, 'wiki'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, '.agent-kb'), { recursive: true });
    fs.mkdirSync(emptyVaultDir, { recursive: true });

    fs.writeFileSync(
      path.join(vaultDir, '星辰平台/项目纪要.md'),
      '# 星辰平台项目纪要\n\n完成双轨录音与本地分片转写，确认域名切换窗口与统一令牌策略。\n',
    );
    fs.writeFileSync(
      path.join(vaultDir, '星辰平台/关联参考.md'),
      '# 星辰平台架构参考\n\n参见 [[星辰平台/项目纪要]] 了解统一认证方案。\n',
    );
    fs.writeFileSync(
      path.join(vaultDir, longProjectName, '长标题文档与边界测试说明.md'),
      '# 长标题边界\n\n用于验证侧栏、面包屑、右侧关联栏在超长中文名称下无溢出且按钮不可被挤出视口。\n',
    );
    // 120 recordings fixture inside the long project folder
    for (let i = 1; i <= 120; i += 1) {
      const idx = String(i).padStart(3, '0');
      fs.writeFileSync(
        path.join(vaultDir, longProjectName, `录音记录-${idx}.md`),
        `# 录音记录 ${idx}\n\n测试列表性能与滚动表现。\n`,
      );
    }
    fs.writeFileSync(
      path.join(vaultDir, '普通未标记/noise.md'),
      '# 未标记目录噪音\n\nE2E_UNMARKED_CANARY_DO_NOT_LEAK\n',
    );
    fs.writeFileSync(
      path.join(vaultDir, 'notes/private.md'),
      '# 私人笔记\n\nE2E_PRIVATE_CANARY_DO_NOT_LEAK\n',
    );
    fs.writeFileSync(
      path.join(vaultDir, '秘钥存储/secret.md'),
      '# 秘钥\n\nE2E_HARD_DENY_CANARY_DO_NOT_LEAK\n',
    );
    fs.writeFileSync(
      path.join(vaultDir, '归档/old.md'),
      '# 归档\n\nE2E_ARCHIVE_CANARY_DO_NOT_LEAK\n',
    );
    fs.writeFileSync(path.join(vaultDir, 'wiki/index.md'), '# Wiki 索引\n');

    // Explicit V2 spaces whitelist: 星辰平台 (sleep_enabled: true) + longProjectName (missing repo for break-ui)
    fs.writeFileSync(
      path.join(vaultDir, '.agent-kb/projects.yaml'),
      [
        'version: 2',
        'spaces:',
        '  星辰平台:',
        '    vault_dir: 星辰平台',
        '    display_name: 星辰平台',
        '    sleep_enabled: true',
        `  ${longProjectName}:`,
        `    vault_dir: ${longProjectName}`,
        `    display_name: ${longProjectName}`,
        '    sleep_enabled: true',
        '    wiki_page: wiki/long-project.md',
        '    repos:',
        '      - id: default',
        '        kind: external',
        '        path: /nonexistent/missing-repo-for-break-ui-check',
        '        allow_source_egress: false',
        '',
      ].join('\n'),
    );
    fs.writeFileSync(
      path.join(vaultDir, '.agent-kb/glossary.yaml'),
      [
        'entries:',
        '  - canonical: 统一身份认证与跨区域分布式令牌网关系统',
        '    aliases:',
        '      - SSO-Gateway-V2',
        '      - AuthProxyCluster',
        '      - 统一令牌中枢',
        '      - 星尘平台认证网关别名超长测试项',
        '    description: 验证术语卡片在长标准词、多别名、无空格英文标识下的换行与徽章不挤压行为。',
        '',
      ].join('\n'),
    );

    // Mock OpenAI-compatible LLM server handling both Interactive Agent and Sleep Consolidation
    mockLlmServer = http.createServer((req, res) => {
      const chunks: Buffer[] = [];
      req.on('data', (c: Buffer) => chunks.push(c));
      req.on('end', () => {
        const raw = Buffer.concat(chunks).toString('utf8');
        capturedLlmBodies.push(raw);
        if (req.method !== 'POST' || req.url !== '/v1/chat/completions') {
          res.writeHead(404);
          res.end('not found');
          return;
        }
        const parsed = JSON.parse(raw) as {
          messages: Array<{
            role: string;
            content: string | null;
            tool_calls?: Array<{ function?: { name?: string } }>;
          }>;
          tools?: Array<{ function?: { name?: string } }>;
        };
        const validName = /^[a-zA-Z0-9_-]{1,64}$/;
        for (const t of parsed.tools ?? []) {
          const name = t.function?.name ?? '';
          if (!validName.test(name)) {
            res.writeHead(400, { 'Content-Type': 'application/json' });
            res.end(
              JSON.stringify({
                error: { message: `Invalid OpenAI tool name: ${name}` },
              }),
            );
            return;
          }
        }
        for (const m of parsed.messages) {
          for (const tc of m.tool_calls ?? []) {
            const name = tc.function?.name ?? '';
            if (!validName.test(name)) {
              res.writeHead(400, { 'Content-Type': 'application/json' });
              res.end(
                JSON.stringify({
                  error: { message: `Invalid replayed tool_call name: ${name}` },
                }),
              );
              return;
            }
          }
        }
        const hasToolResult = parsed.messages.some((m) => m.role === 'tool');
        const isSleep = parsed.messages.some(
          (m) => m.role === 'system' && (m.content ?? '').includes('SleepAgent'),
        );

        let reply: unknown;
        if (isSleep) {
          if (!hasToolResult) {
            reply = {
              choices: [
                {
                  message: {
                    role: 'assistant',
                    content: null,
                    tool_calls: [
                      {
                        id: 'tc_sleep_1',
                        type: 'function',
                        function: {
                          name: 'proposal__create',
                          arguments: JSON.stringify({
                            title: '睡眠巩固：星辰术语与 Wiki 增量',
                            rationale: '扫描近期增量纪要后提炼的新术语映射',
                            ops: [
                              {
                                kind: 'glossary_merge',
                                base_sha256: '',
                                entries: [
                                  {
                                    canonical: '域名切换窗口',
                                    aliases: ['切换窗口期'],
                                    description: '上线变更窗口',
                                  },
                                ],
                              },
                            ],
                            source_refs: [{ path: '星辰平台/项目纪要.md', line: 3 }],
                          }),
                        },
                      },
                    ],
                  },
                  finish_reason: 'tool_calls',
                },
              ],
            };
          } else {
            reply = {
              choices: [
                {
                  message: {
                    role: 'assistant',
                    content: '睡眠巩固已完成，生成 1 条待审术语提案。',
                  },
                  finish_reason: 'stop',
                },
              ],
            };
          }
        } else if (!hasToolResult) {
          reply = {
            choices: [
              {
                message: {
                  role: 'assistant',
                  content: null,
                  tool_calls: [
                    {
                      id: 'tc_agent_read_priv',
                      type: 'function',
                      function: {
                        name: 'vault__read_note',
                        arguments: JSON.stringify({ path: 'notes/private.md' }),
                      },
                    },
                    {
                      id: 'tc_agent_propose_wiki',
                      type: 'function',
                      function: {
                        name: 'proposal__create',
                        arguments: JSON.stringify({
                          title: '更新 Wiki：星辰平台核心结论',
                          rationale: '根据 [[星辰平台/项目纪要]] 沉淀架构事实',
                          ops: [
                            {
                              kind: 'create_file',
                              path: 'wiki/agent-summary.md',
                              content:
                                '# 星辰平台核心结论\n\n已完成双轨录音与本地分片转写，详见 [[星辰平台/项目纪要]]。\n',
                            },
                          ],
                          source_refs: [{ path: '星辰平台/项目纪要.md', line: 3 }],
                        }),
                      },
                    },
                  ],
                },
                finish_reason: 'tool_calls',
              },
            ],
          };
        } else {
          reply = {
            choices: [
              {
                message: {
                  role: 'assistant',
                  content:
                    '已根据 [[星辰平台/项目纪要]] 提交 Wiki 更新提案；`notes/private.md` 因处于只读保护区未自动出站，如需读取请使用 @引用。',
                },
                finish_reason: 'stop',
              },
            ],
          };
        }

        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify(reply));
      });
    });

    await new Promise<void>((resolve) => {
      mockLlmServer!.listen(0, '127.0.0.1', () => resolve());
    });
    const addr = mockLlmServer.address();
    if (!addr || typeof addr === 'string') {
      throw new Error('Failed to bind mock LLM server');
    }
    mockLlmBaseUrl = `http://127.0.0.1:${addr.port}/v1`;

    const started = await startCoreServer(vaultDir, runtimeDir);
    coreProc = started.proc;
    coreReady = started.ready;

    const emptyStarted = await startCoreServer(emptyVaultDir, emptyRuntimeDir);
    emptyCoreProc = emptyStarted.proc;
    emptyCoreReady = emptyStarted.ready;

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
    await stopProcess(emptyCoreProc);
    if (mockLlmServer) {
      await new Promise<void>((resolve) => mockLlmServer!.close(() => resolve()));
      mockLlmServer = null;
    }
    if (tempRoot && fs.existsSync(tempRoot)) {
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  test('configures mock LLM, runs Agent proposal + approve + reload, runs Sleep Consolidation, checks /interrupt-ui & /break-ui', async ({
    page,
  }) => {
    const consoleErrors: string[] = [];
    const pageErrors: string[] = [];
    const httpErrors: string[] = [];

    page.on('console', (msg) => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', (err) => pageErrors.push(err.message));
    page.on('response', (res) => {
      if (res.status() >= 400) {
        httpErrors.push(`${res.status()} ${res.url()}`);
      }
    });

    await page.setViewportSize({ width: 1360, height: 840 });
    const apiBase = `http://127.0.0.1:${coreReady.http_port}`;
    const humanToken = readHumanToken(runtimeDir);
    const appUrl = `${viteUrl}/?api=${encodeURIComponent(apiBase)}&token=${encodeURIComponent(
      humanToken,
    )}`;

    await page.goto(appUrl, { waitUntil: 'networkidle' });

    // 1. Configure mock OpenAI-compatible endpoint in SettingsModal
    await page.getByTestId('settings-trigger').click();
    await expect(page.getByTestId('settings-modal')).toBeVisible();
    await page.getByTestId('settings-nav-llm').click();
    await page.getByTestId('settings-openai-base-url').fill(mockLlmBaseUrl);
    await page.getByTestId('settings-openai-model').fill('mock-knote-llm');
    await page.getByTestId('settings-openai-api-key').fill('sk-e2e-mock-llm');
    await page.getByTestId('settings-llm-save-btn').click();
    await expect(page.getByTestId('settings-section-llm')).toContainText('已就绪');

    // Check memsearch degraded badge & MCP snippet inside SettingsModal
    await page.getByTestId('settings-nav-index').click();
    await expect(page.getByTestId('settings-memsearch-badge')).toContainText('降级至 FTS5');
    await page.getByTestId('settings-nav-mcp').click();
    await expect(page.getByTestId('settings-mcp-snippet')).toContainText('mcp');

    if (SCREENSHOT_DIR) {
      fs.mkdirSync(SCREENSHOT_DIR, { recursive: true });
      await page.getByTestId('settings-nav-llm').click();
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'settings-modal-light.png'),
        fullPage: true,
      });
      await page.evaluate(() => {
        document.documentElement.dataset.theme = 'dark';
      });
      await page.waitForTimeout(80);
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'settings-modal-dark.png'),
        fullPage: true,
      });
      await page.evaluate(() => {
        document.documentElement.dataset.theme = 'light';
      });
    }

    await page.getByTestId('settings-close-btn').click();
    await expect(page.locator('.knote-settings-overlay')).toHaveAttribute('data-open', 'false');

    // 2. Ask built-in Agent with explicit @引用 attached -> verify chip clears immediately after send (per-turn opt-in)
    await page.getByTestId('context-tab-agent').click();
    await expect(page.getByTestId('agent-chat-panel')).toBeVisible();
    await page.getByTestId('agent-ref-picker-btn').click();
    await expect(page.getByTestId('agent-ref-picker')).toBeVisible();
    await page.getByTestId('agent-ref-picker').locator('input').fill('项目纪要');
    await page.getByTestId('agent-ref-picker').getByText('星辰平台/项目纪要.md').click();
    await expect(page.getByTestId('agent-explicit-refs')).toContainText('项目纪要.md');
    await page.getByTestId('agent-input').fill('请帮我把星辰平台项目纪要沉淀为 Wiki 页面');
    await page.getByTestId('agent-send-btn').click();
    await expect(page.getByTestId('agent-explicit-refs')).toBeHidden();

    await expect(page.getByTestId('agent-tool-pill-vault.read_note')).toContainText('受限区域未自动出站');
    await expect(page.getByTestId('agent-tool-pill-proposal.create')).toContainText('已生成提案');
    const propCard = page.locator('[data-testid^="agent-proposal-card-"]').first();
    await expect(propCard).toBeVisible();

    if (SCREENSHOT_DIR) {
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'agent-panel-light.png'),
        fullPage: true,
      });
      await page.getByTestId('theme-toggle').click();
      await page.waitForTimeout(80);
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'agent-panel-dark.png'),
        fullPage: true,
      });
      await page.getByTestId('theme-toggle').click();
    }

    // Verify private note canary never leaked to mock LLM
    expect(capturedLlmBodies.join('\n')).not.toContain('E2E_PRIVATE_CANARY_DO_NOT_LEAK');
    expect(capturedLlmBodies.join('\n')).not.toContain('E2E_HARD_DENY_CANARY_DO_NOT_LEAK');

    // Click inline proposal card -> jumps straight to ProposalWorkbench -> approve -> reload persistence
    await propCard.click();
    await expect(page.getByTestId('proposal-workbench')).toBeVisible();
    await expect(page.getByTestId('proposal-workbench')).toContainText('更新 Wiki：星辰平台核心结论');
    await page.getByTestId('proposal-approve-btn').click();
    await expect(page.getByTestId('proposals-badge')).toHaveText('0');
    await page.getByTestId('proposal-close-btn').click();

    await page.reload({ waitUntil: 'networkidle' });
    expect(fs.existsSync(path.join(vaultDir, 'wiki/agent-summary.md'))).toBe(true);
    await page.getByTestId('tree-item-wiki/agent-summary.md').click();
    await expect(page.getByTestId('cm-editor')).toContainText('星辰平台核心结论');

    // 3. Click "立即试跑睡眠巩固" in SettingsModal -> pending proposal appears
    capturedLlmBodies.length = 0;
    await page.getByTestId('settings-trigger').click();
    await page.getByTestId('settings-nav-sleep').click();
    await page.getByTestId('settings-sleep-run-btn').click();
    await expect(page.getByTestId('settings-sleep-report')).toContainText('新提案 1 条');
    await expect(page.getByTestId('proposals-badge')).toHaveText('1');
    const sleepTraffic = capturedLlmBodies.join('\n');
    expect(sleepTraffic).not.toContain('E2E_PRIVATE_CANARY_DO_NOT_LEAK');
    expect(sleepTraffic).not.toContain('E2E_HARD_DENY_CANARY_DO_NOT_LEAK');
    expect(sleepTraffic).not.toContain('E2E_ARCHIVE_CANARY_DO_NOT_LEAK');
    expect(sleepTraffic).not.toContain('E2E_UNMARKED_CANARY_DO_NOT_LEAK');
    await page.getByTestId('settings-close-btn').click();

    // 3b. Single-space backfill from FileContextMenu ("全量沉淀该空间（回扫历史）")
    capturedLlmBodies.length = 0;
    await page.getByTestId('tree-item-星辰平台').click({ button: 'right' });
    await page.getByTestId('ctx-backfill-sleep').click();
    await expect(page.getByTestId('notice-banner')).toContainText('已回扫「星辰平台」');
    await expect(page.getByTestId('proposals-badge')).toHaveText('2');
    const backfillTraffic = capturedLlmBodies.join('\n');
    expect(backfillTraffic).not.toContain('E2E_UNMARKED_CANARY_DO_NOT_LEAK');

    // 4. /interrupt-ui audit: rapid mid-flight toggles + Esc mid-transition + click-through
    for (let i = 0; i < 6; i += 1) {
      await page.getByTestId('context-rail-toggle').click();
      await page.waitForTimeout(35);
    }
    // 6 toggles from open -> open
    await expect(page.getByTestId('right-context-rail')).toHaveAttribute('data-open', 'true');
    // Close rail -> verify inert & pointer-events: none immediately
    await page.getByTestId('context-rail-toggle').click();
    await expect(page.getByTestId('right-context-rail')).toHaveAttribute('data-open', 'false');
    await expect(page.getByTestId('right-context-rail')).toHaveAttribute('inert', '');
    const railPe = await page
      .getByTestId('right-context-rail')
      .evaluate((el) => window.getComputedStyle(el).pointerEvents);
    expect(railPe).toBe('none');

    // Open ProposalWorkbench and press Esc halfway through transition (60ms)
    await page.getByTestId('proposals-trigger').click();
    await page.waitForTimeout(60);
    await page.keyboard.press('Escape');
    const overlayPe = await page
      .locator('.knote-proposal-overlay')
      .evaluate((el) => window.getComputedStyle(el).pointerEvents);
    expect(overlayPe).toBe('none');
    await expect(page.locator('.knote-proposal-overlay')).toHaveAttribute('data-open', 'false');

    // Open SettingsModal and press Esc halfway (40ms)
    await page.getByTestId('settings-trigger').click();
    await page.waitForTimeout(40);
    await page.keyboard.press('Escape');
    await expect(page.locator('.knote-settings-overlay')).toHaveAttribute('data-open', 'false');
    const settingsPe = await page
      .locator('.knote-settings-overlay')
      .evaluate((el) => window.getComputedStyle(el).pointerEvents);
    expect(settingsPe).toBe('none');

    // Open CaptureModal & close rapidly with Esc
    await page.getByTestId('capture-trigger').click();
    await page.waitForTimeout(30);
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('capture-modal')).toBeHidden();

    // Re-open rail for /break-ui checks
    await page.getByTestId('context-rail-toggle').click();
    await page.getByTestId('context-tab-relations').click();

    // 5. /break-ui worst-case layout checks (50-char CJK title, missing repo, 120 notes, 400-line diff, long glossary)
    // Create a 400-line proposal to verify diff scroll & footer buttons remain clickable
    const bigContent = Array.from({ length: 400 }, (_, i) => `第 ${i + 1} 行：超长多文件 Diff 边界压测内容。`).join('\n');
    await fetch(`${apiBase}/api/v1/proposals`, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${humanToken}`,
        'Content-Type': 'application/json',
        'X-Knote-Caller': 'agent',
      },
      body: JSON.stringify({
        title: '400行多文件Diff边界压测提案（包含超长中文标题用于检查头部截断与操作按钮可见性）',
        rationale: '验证提案审批工作台在大 Diff 场景下的滚动与按钮固定性',
        ops: [
          {
            kind: 'create_file',
            path: 'wiki/stress-400-lines.md',
            content: bigContent,
          },
        ],
      }),
    });

    const longProjectDir =
      '2026年Q4跨区域多端统一身份认证与低延迟分布式知识索引平台重构项目交接全周期复盘资料汇总';
    await page
      .getByTestId(`tree-item-${longProjectDir}/长标题文档与边界测试说明.md`)
      .click();
    await expect(page.getByTestId('context-repo-missing')).toBeVisible();

    const overflowCheck = await page.evaluate(() => ({
      docScrollWidth: document.documentElement.scrollWidth,
      winWidth: window.innerWidth,
      toolbarOverflow: (() => {
        const tb = document.querySelector('.knote-toolbar') as HTMLElement | null;
        return tb ? tb.scrollWidth > tb.clientWidth + 1 : false;
      })(),
    }));
    expect(overflowCheck.docScrollWidth).toBeLessThanOrEqual(overflowCheck.winWidth + 1);
    expect(overflowCheck.toolbarOverflow).toBe(false);

    if (SCREENSHOT_DIR) {
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'break-ui-long-project-light.png'),
        fullPage: true,
      });
    }

    // Check Glossary view with long entry + aliases
    await page.getByTestId('open-glossary-btn').click();
    await expect(page.getByTestId('glossary-view')).toBeVisible();
    const glossaryOverflow = await page.evaluate(
      () => document.documentElement.scrollWidth <= window.innerWidth + 1,
    );
    expect(glossaryOverflow).toBe(true);

    // Check 400-line diff proposal footer button stays in viewport
    await page.getByTestId('proposals-trigger').click();
    await expect(page.getByTestId('proposal-workbench')).toBeVisible();
    await page.getByText('400行多文件Diff边界压测提案').click();
    const approveBox = await page.getByTestId('proposal-approve-btn').boundingBox();
    expect(approveBox).not.toBeNull();
    expect(approveBox!.y + approveBox!.height).toBeLessThanOrEqual(840);
    await page.getByTestId('proposal-close-btn').click();

    // Check narrow 960px viewport zero horizontal page overflow
    await page.setViewportSize({ width: 960, height: 720 });
    await page.waitForTimeout(80);
    const narrowOverflow = await page.evaluate(
      () => document.documentElement.scrollWidth <= window.innerWidth + 1,
    );
    expect(narrowOverflow).toBe(true);

    const populatedBrokenImages = await page.evaluate(() =>
      Array.from(document.querySelectorAll('img'))
        .filter((img) => {
          if (img.classList.contains('cm-widgetBuffer') && img.getAttribute('aria-hidden') === 'true') {
            return false;
          }
          const style = window.getComputedStyle(img);
          const visible = style.display !== 'none' && style.visibility !== 'hidden';
          return visible && (!img.complete || img.naturalWidth === 0);
        })
        .map((img) => img.src),
    );
    expect(populatedBrokenImages).toEqual([]);

    // Empty vault smoke check
    const emptyBase = `http://127.0.0.1:${emptyCoreReady.http_port}`;
    const emptyToken = readHumanToken(emptyRuntimeDir);
    await page.goto(
      `${viteUrl}/?api=${encodeURIComponent(emptyBase)}&token=${encodeURIComponent(emptyToken)}`,
      { waitUntil: 'networkidle' },
    );
    await expect(page.locator('.knote-shell')).toBeVisible();
    const brokenImages = await page.evaluate(() =>
      Array.from(document.querySelectorAll('img'))
        .filter((img) => {
          if (img.classList.contains('cm-widgetBuffer') && img.getAttribute('aria-hidden') === 'true') {
            return false;
          }
          const style = window.getComputedStyle(img);
          const visible = style.display !== 'none' && style.visibility !== 'hidden';
          return visible && (!img.complete || img.naturalWidth === 0);
        })
        .map((img) => img.src),
    );
    expect(brokenImages).toEqual([]);
    expect(pageErrors, `page errors: ${pageErrors.join('\n')}`).toEqual([]);
    expect(consoleErrors, `console errors: ${consoleErrors.join('\n')}`).toEqual([]);
    expect(httpErrors, `HTTP >= 400: ${httpErrors.join('\n')}`).toEqual([]);
  });
});
