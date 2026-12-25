import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import crypto from 'node:crypto';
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

const DOUBAO_RAW_SAMPLE = [
  '现场沟通与域名核对',
  '',
  '00:00',
  '今天我们核对星尘平台的后台域名切换方案，确保周五上线。',
  '',
  '项目负责人  00:12',
  '今天我们核对星尘平台的后台域名切换方案，确保周五上线。',
  '',
  '@说话人 1  00:17',
  'javascript 不用改，但 java 任务流得同步到最新状态。',
  '',
  '00:17',
  'javascript 不用改，但 java 任务流得同步到最新状态。',
  '',
  '发言人2  01:05',
  '好的，我来整理接口清单并同步群里。',
].join('\n');

function generateShortStereoWav(wavPath: string, durationSec = 4, sampleRate = 16000): void {
  const totalFrames = durationSec * sampleRate;
  const numChannels = 2;
  const bitsPerSample = 16;
  const blockAlign = numChannels * (bitsPerSample / 8);
  const byteRate = sampleRate * blockAlign;
  const dataBytes = totalFrames * blockAlign;

  const buf = Buffer.alloc(44 + dataBytes);
  buf.write('RIFF', 0);
  buf.writeUInt32LE(36 + dataBytes, 4);
  buf.write('WAVE', 8);
  buf.write('fmt ', 12);
  buf.writeUInt32LE(16, 16);
  buf.writeUInt16LE(1, 20);
  buf.writeUInt16LE(numChannels, 22);
  buf.writeUInt32LE(sampleRate, 24);
  buf.writeUInt32LE(byteRate, 28);
  buf.writeUInt16LE(blockAlign, 32);
  buf.writeUInt16LE(bitsPerSample, 34);
  buf.write('data', 36);
  buf.writeUInt32LE(dataBytes, 40);

  for (let i = 0; i < totalFrames; i += 1) {
    const t = i / sampleRate;
    // Left channel speaks [0..1.8s], right channel speaks [2.0..3.8s]
    const l = t < 1.8 ? Math.round(Math.sin(2 * Math.PI * 440 * t) * 11000) : 0;
    const r = t >= 2.0 && t < 3.8 ? Math.round(Math.sin(2 * Math.PI * 660 * t) * 11000) : 0;
    const off = 44 + i * 4;
    buf.writeInt16LE(l, off);
    buf.writeInt16LE(r, off + 2);
  }
  fs.writeFileSync(wavPath, buf);
}

function generateM4aFixture(outM4aPath: string, tempRoot: string): void {
  const wavPath = path.join(tempRoot, 'fixture-src.wav');
  generateShortStereoWav(wavPath, 4, 16000);
  execFileSync('/usr/bin/afconvert', ['-f', 'm4af', '-d', 'aac', wavPath, outM4aPath], {
    stdio: 'pipe',
  });
  fs.rmSync(wavPath, { force: true });
}

function writeMockAudioHelper(helperPath: string): void {
  const script = `#!/usr/bin/env python3
import json, math, struct, sys, threading, time, wave

stop_evt = threading.Event()
out_path = None
mode = "both"

def pump_levels():
    start = time.time()
    step = 0
    while not stop_evt.is_set():
        elapsed = time.time() - start
        mic_db = -14.0 if (step % 2 == 0) else -22.0
        sys_db = -32.0 if mode == "mic" else (-18.0 if (step % 2 == 1) else -26.0)
        print(json.dumps({"event": "level", "mic_db": mic_db, "sys_db": sys_db, "elapsed_sec": elapsed}), flush=True)
        step += 1
        time.sleep(0.18)

level_thread = None
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    cmd = json.loads(line)
    kind = cmd.get("cmd")
    if kind == "check_permissions":
        print(json.dumps({"event": "permissions", "mic": "granted", "system_audio": "granted"}), flush=True)
    elif kind == "start":
        out_path = cmd["output_path"]
        mode = cmd.get("mode", "both")
        stop_evt.clear()
        level_thread = threading.Thread(target=pump_levels, daemon=True)
        level_thread.start()
    elif kind == "stop":
        stop_evt.set()
        if level_thread:
            level_thread.join(timeout=1.0)
        if out_path:
            import subprocess, tempfile
            sr = 16000
            frames = sr
            with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as tmp_wav:
                wav_path = tmp_wav.name
            with wave.open(wav_path, "wb") as wf:
                wf.setnchannels(2)
                wf.setsampwidth(2)
                wf.setframerate(sr)
                buf = bytearray()
                for i in range(frames):
                    s = int(math.sin(2.0 * math.pi * 440.0 * i / sr) * 10000)
                    buf += struct.pack("<hh", s, 0)
                wf.writeframes(buf)
            subprocess.run(["/usr/bin/afconvert", "-f", "m4af", "-d", "aac", wav_path, out_path], check=True)
            import os
            os.remove(wav_path)
        print(json.dumps({"event": "stopped", "output_path": out_path or "", "duration_sec": 1.0, "channels": 2}), flush=True)
        break
`;
  fs.writeFileSync(helperPath, script, 'utf8');
  fs.chmodSync(helperPath, 0o755);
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
  mockHelperPath: string,
): Promise<{ proc: ChildProcess; ready: ReadyPayload }> {
  return new Promise((resolve, reject) => {
    const proc = spawn(
      KNOTE_BIN,
      ['serve', '--vault', vaultDir, '--runtime-dir', runtimeDir, '--http-port', '0'],
      {
        env: { ...process.env, KNOTE_AUDIO_CAPTURE_BIN: mockHelperPath },
        stdio: ['ignore', 'pipe', 'pipe'],
      },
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

test.describe('Task 6: Doubao Cleaner, Recording Pill, .gitignore Guard, and Audio-Transcript Sync', () => {
  let tempRoot = '';
  let vaultDir = '';
  let runtimeDir = '';
  let mockHelperPath = '';
  let coreProc: ChildProcess | null = null;
  let viteProc: ChildProcess | null = null;
  let whisperServer: http.Server | null = null;
  let whisperBaseUrl = '';
  let coreReady: ReadyPayload;
  let viteUrl = '';

  test.beforeAll(async () => {
    if (!fs.existsSync(KNOTE_BIN)) {
      throw new Error(`Expected compiled knote binary at ${KNOTE_BIN}`);
    }

    tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'knote-capture-e2e-'));
    vaultDir = path.join(tempRoot, 'vault');
    runtimeDir = path.join(tempRoot, 'rt');
    mockHelperPath = path.join(tempRoot, 'mock-knote-audio-capture');

    fs.mkdirSync(path.join(vaultDir, '星辰平台'), { recursive: true });
    fs.mkdirSync(path.join(vaultDir, '.agent-kb'), { recursive: true });

    // Register 星辰平台 as a V2 space (V0.2 no longer auto-promotes top-level dirs).
    fs.writeFileSync(
      path.join(vaultDir, '.agent-kb/projects.yaml'),
      [
        'version: 2',
        'spaces:',
        '  星辰平台:',
        '    vault_dir: 星辰平台',
        '    display_name: 星辰平台',
        '    sleep_enabled: true',
        '    repos: []',
        '',
      ].join('\n'),
    );

    // Seed glossary with term + speaker aliases
    fs.writeFileSync(
      path.join(vaultDir, '.agent-kb/glossary.yaml'),
      [
        'entries:',
        '  - canonical: 星辰',
        '    aliases:',
        '      - 星尘',
        '    description: 星辰项目标准名称',
        '    project_id: 星辰平台',
        '    kind: term',
        '  - canonical: Jira',
        '    aliases:',
        '      - java',
        '    description: 任务追踪系统',
        '    kind: term',
        '  - canonical: 陈工',
        '    aliases:',
        '      - 说话人 2',
        '    description: 架构技术负责人',
        '    project_id: 星辰平台',
        '    kind: speaker',
        '',
      ].join('\n'),
    );

    // Seed .gitignore WITHOUT *.m4a / *.wav so confirmation banner triggers cleanly
    fs.writeFileSync(path.join(vaultDir, '.gitignore'), '.DS_Store\n');

    // Generate real short 4s stereo AAC .m4a fixture via macOS afconvert
    generateM4aFixture(path.join(vaultDir, '星辰平台/sample.m4a'), tempRoot);

    // Paired transcript note with [00:00] and [00:02] timestamps
    fs.writeFileSync(
      path.join(vaultDir, '星辰平台/现场录音转写.md'),
      [
        '---',
        'title: 现场录音转写示例',
        'audio: ./sample.m4a',
        'tags:',
        '  - 录音',
        '---',
        '',
        '[00:00] **我**：先确认星辰平台的静态资源和后台域名切换范围。',
        '',
        '[00:02] **对方**：没问题，接口文档和 Jira 任务流今天下午同步完成。',
        '',
      ].join('\n'),
    );

    writeMockAudioHelper(mockHelperPath);

    // Local mock OpenAI-compatible Whisper endpoint for end-to-end Retry verification
    whisperServer = http.createServer((req, res) => {
      req.resume();
      req.on('end', () => {
        if (req.method === 'POST' && req.url === '/v1/audio/transcriptions') {
          res.writeHead(200, { 'Content-Type': 'application/json' });
          res.end(
            JSON.stringify({
              text: '重试转写成功，验证双轨录音与本地音频联动。',
              segments: [
                {
                  start: 0.0,
                  end: 0.9,
                  text: '重试转写成功，验证双轨录音与本地音频联动。',
                },
              ],
            }),
          );
          return;
        }
        res.writeHead(404);
        res.end('not found');
      });
    });
    await new Promise<void>((resolve) => {
      whisperServer!.listen(0, '127.0.0.1', () => resolve());
    });
    const addr = whisperServer.address();
    if (!addr || typeof addr === 'string') {
      throw new Error('Failed to bind mock whisper server');
    }
    whisperBaseUrl = `http://127.0.0.1:${addr.port}/v1`;

    const started = await startCoreServer(vaultDir, runtimeDir, mockHelperPath);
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
    if (whisperServer) {
      await new Promise<void>((resolve) => whisperServer!.close(() => resolve()));
      whisperServer = null;
    }
    if (tempRoot && fs.existsSync(tempRoot)) {
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  test('imports cleaned Doubao transcript, syncs audio timestamp seek + highlight, updates .gitignore, and shows live RecordingPill', async ({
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

    // Verify HTTP Range support (206 Partial Content) on vault/asset
    const rangeRes = await fetch(
      `${apiBase}/api/v1/vault/asset?path=${encodeURIComponent('星辰平台/sample.m4a')}`,
      {
        headers: {
          Authorization: `Bearer ${humanToken}`,
          Range: 'bytes=0-1023',
        },
      },
    );
    expect(rangeRes.status).toBe(206);
    expect(rangeRes.headers.get('accept-ranges')).toBe('bytes');
    expect(rangeRes.headers.get('content-range')).toMatch(/^bytes 0-1023\/\d+$/);

    await page.goto(appUrl, { waitUntil: 'networkidle' });

    // (a) Doubao raw transcript import with live preview
    await page.getByTestId('capture-trigger').click();
    await expect(page.getByTestId('capture-modal')).toBeVisible();
    await page.getByTestId('capture-project-select').selectOption('星辰平台');
    await page.getByTestId('capture-title-input').fill('豆包清洗演示纪要');
    await page.getByTestId('capture-raw-textarea').fill(DOUBAO_RAW_SAMPLE);

    await expect(page.getByTestId('capture-preview')).toBeVisible();
    await expect(page.getByTestId('capture-dedup-badge')).toContainText('已去重 2 段');
    await expect(page.getByTestId('capture-hint-星尘')).toBeVisible();
    await expect(page.getByTestId('capture-preview-body')).toContainText('**陈工** `[01:05]`');
    await expect(page.getByTestId('capture-preview-body')).toContainText('javascript');
    await expect(page.getByTestId('capture-preview-body')).toContainText('Jira 任务流');

    if (SCREENSHOT_DIR) {
      fs.mkdirSync(SCREENSHOT_DIR, { recursive: true });
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'capture-modal-doubao-light.png'),
        fullPage: true,
      });
      // Capture dark mode sheet as well
      await page.evaluate(() => {
        document.documentElement.dataset.theme = 'dark';
      });
      await page.waitForTimeout(60);
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'capture-modal-doubao-dark.png'),
        fullPage: true,
      });
      await page.evaluate(() => {
        document.documentElement.dataset.theme = 'light';
      });
    }

    await page.getByTestId('capture-import-confirm-btn').click();
    await expect(page.getByTestId('capture-modal')).toBeHidden();
    await expect(page.getByTestId('note-title')).toContainText('豆包清洗演示纪要');
    await expect(page.getByTestId('cm-editor')).toContainText('星辰平台');
    await expect(page.getByTestId('cm-editor')).not.toContainText('星尘');

    // Reload to confirm Vault persistence & single-file cleanliness
    await page.reload({ waitUntil: 'networkidle' });
    await page.getByTestId('tree-item-星辰平台/豆包清洗演示纪要.md').click();
    await expect(page.getByTestId('note-title')).toContainText('豆包清洗演示纪要');

    const projectFiles = fs.readdirSync(path.join(vaultDir, '星辰平台'));
    const importedMds = projectFiles.filter((name) => name.includes('豆包清洗演示纪要'));
    expect(importedMds).toEqual(['豆包清洗演示纪要.md']);
    const vaultId = crypto
      .createHash('sha256')
      .update(fs.realpathSync(vaultDir))
      .digest('hex')
      .slice(0, 16);
    const cacheFiles = fs.readdirSync(path.join(runtimeDir, 'vaults', vaultId, 'import-cache'));
    expect(cacheFiles.length).toBe(1);

    // (b) AudioTimelineBar + CM6 [mm:ss] click-to-seek + active paragraph highlight
    await page.getByTestId('tree-item-星辰平台/现场录音转写.md').click();
    await expect(page.getByTestId('audio-timeline-bar')).toBeVisible();

    const audioEl = page.getByTestId('audio-element');
    await expect(audioEl).toBeAttached();
    await page.waitForFunction(() => {
      const el = document.querySelector('[data-testid="audio-element"]') as HTMLAudioElement | null;
      return Boolean(el && !el.error && el.readyState >= 1 && el.duration >= 3.0);
    });

    // Click [00:02] badge inside CodeMirror 6
    await page.locator('[data-ts-sec="2"]').click();
    await page.waitForFunction(() => {
      const el = document.querySelector('[data-testid="audio-element"]') as HTMLAudioElement | null;
      return Boolean(el && el.currentTime >= 1.5);
    });

    const activeLines = page.locator('[data-ts-active="true"]');
    await expect(activeLines.first()).toContainText('接口文档和 Jira 任务流');
    await expect(activeLines.first()).not.toContainText('先确认星辰平台');

    // Cycle playback speed 1x -> 1.25x
    await expect(page.getByTestId('audio-speed-btn')).toHaveText('1x');
    await page.getByTestId('audio-speed-btn').click();
    await expect(page.getByTestId('audio-speed-btn')).toHaveText('1.25x');

    if (SCREENSHOT_DIR) {
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'audio-timeline-light.png'),
        fullPage: true,
      });
      await page.getByTestId('theme-toggle').click();
      await page.waitForTimeout(80);
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'audio-timeline-dark.png'),
        fullPage: true,
      });
      await page.getByTestId('theme-toggle').click();
    }

    // Verify readOnly split pane ALSO renders AudioTimelineBar (Finding #6)
    await page.getByTestId('split-toggle').click();
    await expect(page.getByTestId('split-pane').getByTestId('audio-timeline-bar')).toBeVisible();
    await page.getByTestId('split-toggle').click();

    // (c) Recording tab: .gitignore confirmation gate + live RecordingPill + retry recovery loop
    await page.getByTestId('capture-trigger').click();
    await page.getByTestId('capture-tab-record').click();
    await expect(page.getByTestId('gitignore-confirm-banner')).toBeVisible();
    // Start button MUST remain disabled until human explicitly confirms .gitignore
    await expect(page.getByTestId('capture-start-recording-btn')).toBeDisabled();

    if (SCREENSHOT_DIR) {
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'capture-modal-record-light.png'),
        fullPage: true,
      });
    }

    await page.getByTestId('gitignore-confirm-btn').click();
    await expect(page.getByTestId('gitignore-confirm-banner')).toBeHidden();
    await expect(page.getByTestId('capture-start-recording-btn')).toBeEnabled();
    const gi = fs.readFileSync(path.join(vaultDir, '.gitignore'), 'utf8');
    expect(gi).toContain('*.m4a');
    expect(gi).toContain('*.wav');

    // Start recording against mock audio helper -> RecordingPill appears with live levels
    await page.getByTestId('capture-start-recording-btn').click();
    await expect(page.getByTestId('capture-modal')).toBeHidden();
    const pill = page.getByTestId('recording-pill');
    await expect(pill).toHaveAttribute('data-visible', 'true');
    await page.waitForTimeout(450);

    if (SCREENSHOT_DIR) {
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'recording-pill-active-light.png'),
        fullPage: true,
      });
      await page.getByTestId('theme-toggle').click();
      await page.waitForTimeout(80);
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, 'recording-pill-active-dark.png'),
        fullPage: true,
      });
      await page.getByTestId('theme-toggle').click();
    }

    // Stop recording WITHOUT ASR key -> flushes audio file cleanly, reopens CaptureModal on Record tab with Retry
    await page.getByTestId('recording-pill-stop').click();
    await expect(pill).toHaveAttribute('data-visible', 'false');
    const recFiles = fs
      .readdirSync(path.join(vaultDir, '星辰平台'))
      .filter((f) => f.startsWith('recording-') && f.endsWith('.m4a'));
    expect(recFiles.length).toBe(1);
    const recStem = recFiles[0].replace(/\.m4a$/i, '');

    await expect(page.getByTestId('capture-modal')).toBeVisible();
    await expect(page.getByTestId('capture-tab-record')).toHaveAttribute('aria-selected', 'true');
    const retryBtn = page.locator('[data-testid^="capture-job-retry-"]').first();
    await expect(retryBtn).toBeVisible();

    // Configure local mock OpenAI-compatible Whisper provider + key, then rotate key with blank base URL
    // and verify the saved mock base_url is preserved when retrying.
    await page.getByTestId('asr-provider-openai_whisper').click();
    await page.getByTestId('asr-config-key-btn').click();
    await page.getByTestId('asr-api-key-input').fill('sk-e2e-mock-key');
    await page.getByTestId('asr-base-url-input').fill(whisperBaseUrl);
    await page.getByTestId('asr-save-key-btn').click();
    await expect(page.getByTestId('asr-provider-openai_whisper')).toContainText('已配置');

    // Rotate key with blank Base URL input -> MUST NOT wipe saved mock whisperBaseUrl
    await page.getByTestId('asr-config-key-btn').click();
    await page.getByTestId('asr-api-key-input').fill('sk-e2e-rotated-key');
    await expect(page.getByTestId('asr-base-url-input')).toHaveValue('');
    await page.getByTestId('asr-save-key-btn').click();
    await expect(page.getByTestId('asr-provider-openai_whisper')).toContainText('已配置');

    await retryBtn.click();
    const openTranscriptBtn = page.locator('[data-testid^="capture-job-open-"]').first();
    await expect(openTranscriptBtn).toBeVisible();
    await openTranscriptBtn.click();
    await expect(page.getByTestId('capture-modal')).toBeHidden();
    await expect(page.getByTestId('note-title')).toContainText(recStem);
    await expect(page.getByTestId('cm-editor')).toContainText('重试转写成功，验证双轨录音与本地音频联动。');
    const generatedMd = fs.readFileSync(
      path.join(vaultDir, '星辰平台', `${recStem}.md`),
      'utf8',
    );
    expect(generatedMd).toContain(`audio: ./${recFiles[0]}`);

    // Media & runtime hard-gate assertions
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
