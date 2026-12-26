import type { ProjectManifest, RepoManifest, TreeEntry } from './coreClient';

export type ThemePreference = 'light' | 'dark' | 'system';
export type SaveBadgeState = 'idle' | 'saved' | 'conflict' | 'error';

export interface EditorPreferences {
  theme: ThemePreference;
  fontSize: number;
  lineHeight: number;
  maxWidthCh: number;
  autoSaveEnabled: boolean;
  autoSaveDelayMs: number;
  showTechMeta: boolean;
  autoCheckUpdates: boolean;
}

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export interface StyleTargetLike {
  dataset: Record<string, string | undefined>;
  style: {
    setProperty(name: string, value: string): void;
  };
}

export interface MarkdownHeading {
  level: 1 | 2 | 3 | 4 | 5 | 6;
  text: string;
  line: number;
  id: string;
}

export type BreadcrumbItem =
  | {
      kind: 'segment';
      label: string;
      fullPath: string;
      isDir: boolean;
      isLast: boolean;
    }
  | {
      kind: 'ellipsis';
      hiddenPaths: string[];
    };

export const PREFERENCES_STORAGE_KEY = 'knote.editor_preferences';
export const LEGACY_THEME_STORAGE_KEY = 'knote.theme';

export const DEFAULT_EDITOR_PREFERENCES: EditorPreferences = {
  theme: 'system',
  fontSize: 15.5,
  lineHeight: 1.72,
  maxWidthCh: 76,
  autoSaveEnabled: true,
  autoSaveDelayMs: 1500,
  showTechMeta: false,
  autoCheckUpdates: true,
};

function clampNumber(raw: unknown, fallback: number, min: number, max: number): number {
  if (typeof raw !== 'number' || !Number.isFinite(raw)) return fallback;
  return Math.min(max, Math.max(min, raw));
}

function normalizePreferences(raw: Partial<Record<keyof EditorPreferences, unknown>>): EditorPreferences {
  const theme: ThemePreference =
    raw.theme === 'light' || raw.theme === 'dark' || raw.theme === 'system'
      ? raw.theme
      : DEFAULT_EDITOR_PREFERENCES.theme;
  const maxWidthRaw = raw.maxWidthCh;
  const maxWidthCh =
    maxWidthRaw === 0
      ? 0
      : clampNumber(maxWidthRaw, DEFAULT_EDITOR_PREFERENCES.maxWidthCh, 60, 120);

  return {
    theme,
    fontSize: clampNumber(raw.fontSize, DEFAULT_EDITOR_PREFERENCES.fontSize, 13, 20),
    lineHeight: clampNumber(raw.lineHeight, DEFAULT_EDITOR_PREFERENCES.lineHeight, 1.4, 2.0),
    maxWidthCh,
    autoSaveEnabled:
      typeof raw.autoSaveEnabled === 'boolean'
        ? raw.autoSaveEnabled
        : DEFAULT_EDITOR_PREFERENCES.autoSaveEnabled,
    autoSaveDelayMs: clampNumber(
      raw.autoSaveDelayMs,
      DEFAULT_EDITOR_PREFERENCES.autoSaveDelayMs,
      300,
      10_000,
    ),
    showTechMeta:
      typeof raw.showTechMeta === 'boolean'
        ? raw.showTechMeta
        : DEFAULT_EDITOR_PREFERENCES.showTechMeta,
    autoCheckUpdates:
      typeof raw.autoCheckUpdates === 'boolean'
        ? raw.autoCheckUpdates
        : DEFAULT_EDITOR_PREFERENCES.autoCheckUpdates,
  };
}

function defaultStorage(): StorageLike | null {
  if (typeof window === 'undefined') return null;
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

export function loadPreferences(storage?: StorageLike | null): EditorPreferences {
  const store = storage === undefined ? defaultStorage() : storage;
  if (!store) return { ...DEFAULT_EDITOR_PREFERENCES };

  try {
    const raw = store.getItem(PREFERENCES_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as unknown;
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        return normalizePreferences(parsed as Partial<Record<keyof EditorPreferences, unknown>>);
      }
    }
  } catch {
    // Fall back to defaults / legacy theme key on corrupt JSON.
  }

  try {
    const legacyTheme = store.getItem(LEGACY_THEME_STORAGE_KEY);
    if (legacyTheme === 'light' || legacyTheme === 'dark') {
      return { ...DEFAULT_EDITOR_PREFERENCES, theme: legacyTheme };
    }
  } catch {
    // Ignore storage read failures.
  }

  return { ...DEFAULT_EDITOR_PREFERENCES };
}

export function savePreferences(prefs: EditorPreferences, storage?: StorageLike | null): void {
  const store = storage === undefined ? defaultStorage() : storage;
  if (!store) return;
  const normalized = normalizePreferences(prefs);
  try {
    store.setItem(PREFERENCES_STORAGE_KEY, JSON.stringify(normalized));
    if (normalized.theme === 'light' || normalized.theme === 'dark') {
      store.setItem(LEGACY_THEME_STORAGE_KEY, normalized.theme);
    }
  } catch {
    // Ignore storage quota or privacy-mode failures.
  }
}

export function resolveEffectiveTheme(
  theme: ThemePreference,
  prefersDark?: boolean,
): 'light' | 'dark' {
  if (theme === 'light' || theme === 'dark') return theme;
  if (typeof prefersDark === 'boolean') return prefersDark ? 'dark' : 'light';
  if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  }
  return 'light';
}

export function applyPreferencesToDom(
  prefs: EditorPreferences,
  root?: StyleTargetLike | null,
  prefersDark?: boolean,
): 'light' | 'dark' {
  const normalized = normalizePreferences(prefs);
  const resolved = resolveEffectiveTheme(normalized.theme, prefersDark);
  const target =
    root !== undefined
      ? root
      : typeof document !== 'undefined'
        ? document.documentElement
        : null;
  if (target) {
    target.dataset.theme = resolved;
    target.style.setProperty('--editor-font-size', `${normalized.fontSize}px`);
    target.style.setProperty('--editor-line-height', String(normalized.lineHeight));
    target.style.setProperty(
      '--editor-max-width',
      normalized.maxWidthCh === 0 ? 'none' : `${normalized.maxWidthCh}ch`,
    );
  }
  return resolved;
}

export function shouldSuppressAutoSave(opts: {
  hasDoc: boolean;
  isDirty: boolean;
  inEmbeddedRepo: boolean;
  saveBadge: SaveBadgeState;
  autoSaveEnabled: boolean;
  readOnly?: boolean;
}): boolean {
  if (opts.readOnly) return true;
  if (!opts.hasDoc || !opts.isDirty) return true;
  if (!opts.autoSaveEnabled) return true;
  // Security/Git invariant: embedded repos are strictly manual Cmd+S save only.
  if (opts.inEmbeddedRepo) return true;
  // Safety invariant: pause auto-save on 409 SHA mismatch to prevent retry loops.
  if (opts.saveBadge === 'conflict') return true;
  return false;
}

function normRelKey(s: string): string {
  return s
    .replace(/\\/g, '/')
    .split('/')
    .filter((seg) => seg.length > 0 && seg !== '.')
    .map((seg) => seg.normalize('NFC').toLowerCase())
    .join('/');
}

export function findEmbeddedRepoForPath(
  relPath: string,
  projects: ProjectManifest[],
): RepoManifest | null {
  const targetKey = normRelKey(relPath);
  if (!targetKey) return null;
  let best: { len: number; repo: RepoManifest } | null = null;
  for (const space of projects) {
    for (const repo of space.repos) {
      if (repo.kind !== 'embedded' || repo.repo_status === 'missing') continue;
      const repoKey = normRelKey(repo.path);
      if (!repoKey) continue;
      if (targetKey === repoKey || targetKey.startsWith(`${repoKey}/`)) {
        if (!best || repoKey.length > best.len) {
          best = { len: repoKey.length, repo };
        }
      }
    }
  }
  return best?.repo ?? null;
}

export function shouldAutoAttachAgentContext(opts: {
  activeNotePath: string | null;
  activeNoteProtected: boolean;
  activeNoteInEmbeddedRepo: boolean;
  projects: ProjectManifest[];
}): {
  attach: boolean;
  reason?: 'none' | 'protected' | 'embedded_no_egress';
  repoLabel?: string;
} {
  if (!opts.activeNotePath) {
    return { attach: false, reason: 'none' };
  }
  if (opts.activeNoteProtected) {
    return { attach: false, reason: 'protected' };
  }
  const embeddedRepo = findEmbeddedRepoForPath(opts.activeNotePath, opts.projects);
  if (embeddedRepo) {
    if (!embeddedRepo.allow_source_egress) {
      const label =
        embeddedRepo.label?.trim() ||
        embeddedRepo.path.replace(/\/+$/, '').split('/').pop() ||
        embeddedRepo.id;
      return { attach: false, reason: 'embedded_no_egress', repoLabel: label };
    }
    return { attach: true };
  }
  if (opts.activeNoteInEmbeddedRepo) {
    // Fail-closed when the note says it is in an embedded repo but manifest lookup missed it.
    return { attach: false, reason: 'embedded_no_egress' };
  }
  // Binary PDFs cannot be injected as text context via vault.read_note.
  if (/\.pdf$/i.test(opts.activeNotePath)) {
    return { attach: false, reason: 'none' };
  }
  return { attach: true };
}

function stripInlineMarkdownForHeading(text: string): string {
  return text
    .replace(/\s+#+\s*$/, '')
    .replace(/\*\*([^*]+)\*\*/g, '$1')
    .replace(/__([^_]+)__/g, '$1')
    .replace(/`([^`]+)`/g, '$1')
    .replace(/\*([^*]+)\*/g, '$1')
    .replace(/\[\[([^\]|]+)\|([^\]]+)\]\]/g, '$2')
    .replace(/\[\[([^\]]+)\]\]/g, '$1')
    .replace(/\[([^\]]+)\]\([^)]+\)/g, '$1')
    .trim();
}

export function parseMarkdownHeadings(content: string): MarkdownHeading[] {
  const lines = content.replace(/\r\n/g, '\n').split('\n');
  const out: MarkdownHeading[] = [];
  let idx = 0;

  // Skip leading YAML frontmatter block if properly terminated.
  if (lines[0]?.trim() === '---') {
    for (let i = 1; i < lines.length; i += 1) {
      const trimmed = lines[i].trim();
      if (trimmed === '---' || trimmed === '...') {
        idx = i + 1;
        break;
      }
    }
  }

  let activeFence: { char: '`' | '~'; len: number } | null = null;
  for (; idx < lines.length; idx += 1) {
    const line = lines[idx];
    const fenceMatch = line.match(/^\s*(`{3,}|~{3,})/);
    if (fenceMatch) {
      const marker = fenceMatch[1];
      const char = marker[0] as '`' | '~';
      if (!activeFence) {
        activeFence = { char, len: marker.length };
      } else if (char === activeFence.char && marker.length >= activeFence.len) {
        activeFence = null;
      }
      continue;
    }
    if (activeFence) continue;

    const match = line.match(/^(#{1,6})\s+(.+)$/);
    if (!match) continue;
    const level = match[1].length as 1 | 2 | 3 | 4 | 5 | 6;
    const text = stripInlineMarkdownForHeading(match[2]);
    if (!text) continue;
    out.push({
      level,
      text,
      line: idx + 1,
      id: `h-${idx + 1}-${level}`,
    });
  }
  return out;
}

export function collapseBreadcrumbSegments(parts: string[]): BreadcrumbItem[] {
  if (parts.length === 0) return [];
  const makeSeg = (index: number): BreadcrumbItem => ({
    kind: 'segment',
    label: parts[index],
    fullPath: parts.slice(0, index + 1).join('/'),
    isDir: index < parts.length - 1,
    isLast: index === parts.length - 1,
  });

  if (parts.length <= 3) {
    return parts.map((_, idx) => makeSeg(idx));
  }

  const hiddenPaths: string[] = [];
  for (let i = 1; i < parts.length - 2; i += 1) {
    hiddenPaths.push(parts.slice(0, i + 1).join('/'));
  }
  return [
    makeSeg(0),
    { kind: 'ellipsis', hiddenPaths },
    makeSeg(parts.length - 2),
    makeSeg(parts.length - 1),
  ];
}

function normalizeCaptureDirKey(path: string): string {
  return path
    .replace(/\\/g, '/')
    .replace(/^\/+|\/+$/g, '')
    .normalize('NFC')
    .toLowerCase();
}

const RESTRICTED_CAPTURE_TOP_DIRS = new Set([
  '.agent-kb',
  'wiki',
  'notes',
  'private',
  '归档',
]);

export function collectAllowedCaptureDirs(
  entries: TreeEntry[],
  projects: ProjectManifest[],
): string[] {
  const embeddedKeys: string[] = [];
  for (const p of projects) {
    for (const r of p.repos) {
      if (r.kind === 'embedded' && r.repo_status !== 'missing') {
        const key = normalizeCaptureDirKey(r.path);
        if (key) embeddedKeys.push(key);
      }
    }
  }
  const isEmbedded = (norm: string) =>
    embeddedKeys.some((k) => norm === k || norm.startsWith(`${k}/`));

  const out: string[] = [];
  const walk = (list: TreeEntry[]) => {
    for (const e of list) {
      if (e.kind !== 'dir') continue;
      const norm = normalizeCaptureDirKey(e.path);
      const top = norm.split('/')[0] ?? '';
      if (
        !norm ||
        e.readonly_protected ||
        isEmbedded(norm) ||
        RESTRICTED_CAPTURE_TOP_DIRS.has(top)
      ) {
        continue;
      }
      out.push(e.path);
      if (e.children) walk(e.children);
    }
  };
  walk(entries);
  return out;
}

export function resolveCaptureCurrentDir(
  activeDoc: { path: string; readonly_protected?: boolean; in_embedded_repo?: boolean } | null,
  allowedDirs: string[],
): string | null {
  if (!activeDoc || activeDoc.readonly_protected || activeDoc.in_embedded_repo) {
    return null;
  }
  const slashIdx = activeDoc.path.lastIndexOf('/');
  if (slashIdx <= 0) return null;
  const dir = activeDoc.path.slice(0, slashIdx);
  const key = normalizeCaptureDirKey(dir);
  if (!key) return null;
  const match = allowedDirs.find((d) => normalizeCaptureDirKey(d) === key);
  return match ?? null;
}
