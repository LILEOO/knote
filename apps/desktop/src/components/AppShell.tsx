import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Group,
  Panel,
  Separator,
  useDefaultLayout,
  usePanelRef,
} from 'react-resizable-panels';
import {
  AlertTriangle,
  ArrowUpCircle,
  Check,
  Columns2,
  FileText,
  FileType,
  Loader2,
  Mic,
  PanelLeftOpen,
  PanelRightClose,
  PanelRightOpen,
  Paperclip,
  Save,
  Search,
  X,
} from 'lucide-react';
import {
  clearAssetBlobCache,
  CoreApiError,
  coreClient,
  isTauriRuntime,
  type BindRepoReq,
  type CaptureJob,
  type GitSummary,
  type GlossaryEntry,
  type ImportResult,
  type NoteDocument,
  type ProjectManifest,
  type Proposal,
  type RecentVaultEntry,
  type RecordingSession,
  type RecordingState,
  type RecordingStatus,
  type RepoManifest,
  type TreeEntry,
  type UpsertSpaceReq,
  type VaultSettings,
} from '../lib/coreClient';
import { Sidebar } from './Sidebar';
import { EditorPane, type EditorPaneHandle } from './EditorPane';
import { CommandPalette } from './CommandPalette';
import { ImageViewer } from './ImageViewer';
import { PdfViewer } from './PdfViewer';
import { BinaryFileView } from './BinaryFileView';
import { FileActionDialog, type FileActionDialogState } from './FileActionDialog';
import {
  checkForAppUpdate,
  installAppUpdate,
  isUpdaterSupported,
  type UpdateDownloadProgress,
  type UpdateInstallHandle,
  type UpdateMetadata,
  type UpdaterState,
} from '../lib/updater';
import { ProposalWorkbench } from './ProposalWorkbench';
import { RightContextRail } from './RightContextRail';
import { WelcomePane } from './WelcomePane';
import { GlossaryView } from './GlossaryView';
import { SpaceSettingsSheet } from './SpaceSettingsSheet';
import { CaptureModal } from './CaptureModal';
import { RecordingPill } from './RecordingPill';
import { SettingsModal } from './SettingsModal';
import {
  applyPreferencesToDom,
  collapseBreadcrumbSegments,
  collectAllowedCaptureDirs,
  findEmbeddedRepoForPath,
  loadPreferences,
  resolveCaptureCurrentDir,
  resolveEffectiveTheme,
  savePreferences,
  shouldSuppressAutoSave,
  type EditorPreferences,
  type SaveBadgeState,
} from '../lib/preferences';
import type { NoteIndexEntry } from './cm6/wikilinks';

type PendingSwitchAction =
  | {
      kind: 'open_note';
      path: string;
      label: string;
      reason: 'embedded' | 'conflict';
    }
  | {
      kind: 'close_tab';
      path: string;
      fallback: string | null;
      label: string;
      reason: 'embedded' | 'conflict';
    };

function detectSystemPrefersDark(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return false;
  return window.matchMedia('(prefers-color-scheme: dark)').matches;
}

function isPdfPath(path: string): boolean {
  return /\.pdf$/i.test(path);
}

function isImagePath(path: string): boolean {
  return /\.(png|jpe?g|gif|webp|svg|bmp|ico)$/i.test(path);
}

const EDITABLE_TEXT_EXT_RE =
  /\.(md|markdown|txt|json|ya?ml|toml|csv|tsv|html?|css|scss|less|js|jsx|mjs|cjs|ts|tsx|py|rs|go|java|c|h|cc|cpp|hpp|swift|kt|sh|zsh|bash|sql|xml|ini|conf|cfg|log|env|gitignore|diff|patch)$/i;

function isEditableTextPath(path: string): boolean {
  const name = path.split('/').pop() ?? path;
  if (EDITABLE_TEXT_EXT_RE.test(name)) return true;
  if (/^(Makefile|Dockerfile|LICENSE|README|CHANGELOG)$/i.test(name)) return true;
  return false;
}

function isBinaryPath(path: string): boolean {
  return !isPdfPath(path) && !isImagePath(path) && !isEditableTextPath(path);
}

function parentDirOf(relPath: string): string {
  const idx = relPath.lastIndexOf('/');
  return idx === -1 ? '' : relPath.slice(0, idx);
}

function remapMovedPath(path: string, fromPath: string, toPath: string): string {
  const normP = normRelKey(path);
  const normF = normRelKey(fromPath);
  if (normP === normF) return toPath;
  if (normP.startsWith(`${normF}/`)) {
    const fromSegs = fromPath.split('/').filter(Boolean).length;
    const rest = path.split('/').filter(Boolean).slice(fromSegs).join('/');
    return `${toPath}/${rest}`;
  }
  return path;
}

function isSameOrChildPath(path: string, target: string): boolean {
  const normP = normRelKey(path);
  const normT = normRelKey(target);
  return normP === normT || normP.startsWith(`${normT}/`);
}

function findTreeEntry(entries: TreeEntry[], target: string): TreeEntry | null {
  for (const entry of entries) {
    if (entry.path === target) return entry;
    if (entry.kind === 'dir' && entry.children) {
      const found = findTreeEntry(entry.children, target);
      if (found) return found;
    }
  }
  return null;
}

function normRelKey(s: string): string {
  return s
    .replace(/\\/g, '/')
    .split('/')
    .filter((seg) => seg.length > 0 && seg !== '.')
    .map((seg) => seg.normalize('NFC').toLowerCase())
    .join('/');
}

function tabsStorageKey(vaultName: string): string {
  return `knote.tabs.${vaultName || 'default'}`;
}

function readPersistedTabs(vaultName: string): { tabs: string[]; activePath: string | null } {
  try {
    const raw = window.localStorage.getItem(tabsStorageKey(vaultName));
    if (!raw) return { tabs: [], activePath: null };
    const parsed = JSON.parse(raw) as { tabs?: unknown; activePath?: unknown };
    const tabs = Array.isArray(parsed.tabs)
      ? parsed.tabs.filter((t): t is string => typeof t === 'string' && t.length > 0)
      : [];
    const activePath =
      typeof parsed.activePath === 'string' && parsed.activePath.length > 0
        ? parsed.activePath
        : null;
    return { tabs, activePath };
  } catch {
    return { tabs: [], activePath: null };
  }
}

function writePersistedTabs(vaultName: string, tabs: string[], activePath: string | null): void {
  try {
    window.localStorage.setItem(
      tabsStorageKey(vaultName),
      JSON.stringify({ tabs, activePath }),
    );
  } catch {
    // Ignore storage quota / privacy failures.
  }
}

function treeContainsPath(entries: TreeEntry[], target: string): boolean {
  for (const entry of entries) {
    if (entry.kind === 'file' && entry.path === target) return true;
    if (entry.kind === 'dir' && entry.children && treeContainsPath(entry.children, target)) {
      return true;
    }
  }
  return false;
}

function flattenIndexEntries(entries: TreeEntry[], out: NoteIndexEntry[] = []): NoteIndexEntry[] {
  for (const entry of entries) {
    if (entry.kind === 'file') {
      if (/\.(md|markdown|pdf)$/i.test(entry.path)) {
        const stem = entry.name.replace(/\.(md|markdown)$/i, '');
        out.push({ path: entry.path, title: stem, stem });
      }
    } else if (entry.children) {
      flattenIndexEntries(entry.children, out);
    }
  }
  return out;
}

function tabLabel(path: string): string {
  const base = path.split('/').pop() ?? path;
  return base.replace(/\.(md|markdown)$/i, '');
}

function normalizeText(content: string): string {
  return content.replace(/\r\n/g, '\n');
}

function normalizeEol(content: string): { text: string; eol: '\r\n' | '\n' } {
  const eol: '\r\n' | '\n' = content.includes('\r\n') ? '\r\n' : '\n';
  return { text: normalizeText(content), eol };
}

function restoreEol(text: string, eol: '\r\n' | '\n'): string {
  return eol === '\r\n' ? text.replace(/\r?\n/g, '\r\n') : text;
}

export function AppShell() {
  const [prefs, setPrefs] = useState<EditorPreferences>(() => loadPreferences());
  const [systemPrefersDark, setSystemPrefersDark] = useState<boolean>(detectSystemPrefersDark);
  const theme = resolveEffectiveTheme(prefs.theme, systemPrefersDark);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [revealedDir, setRevealedDir] = useState<{ path: string; seq: number } | null>(null);
  const [ellipsisMenuOpen, setEllipsisMenuOpen] = useState(false);
  const [pendingSwitch, setPendingSwitch] = useState<PendingSwitchAction | null>(null);
  const [pendingSwitchBusy, setPendingSwitchBusy] = useState(false);
  const [vaultName, setVaultName] = useState('Vault');
  const [vaultRoot, setVaultRoot] = useState('');
  const [vaultId, setVaultId] = useState('');
  const [appVersion, setAppVersion] = useState('0.2.1');
  const [updaterState, setUpdaterState] = useState<UpdaterState>('idle');
  const [pendingUpdate, setPendingUpdate] = useState<UpdateMetadata | null>(null);
  const [updateProgress, setUpdateProgress] = useState<UpdateDownloadProgress | null>(null);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [dismissedUpdateVersion, setDismissedUpdateVersion] = useState<string | null>(() => {
    try {
      return window.sessionStorage.getItem('knote.dismissed_update_version');
    } catch {
      return null;
    }
  });
  const pendingUpdateHandleRef = useRef<UpdateInstallHandle | null>(null);
  const updaterBusyRef = useRef<boolean>(false);
  const recordingStateRef = useRef<RecordingState>('idle');
  const [recentVaults, setRecentVaults] = useState<RecentVaultEntry[]>([]);
  const [vaultSettings, setVaultSettings] = useState<VaultSettings>({
    protected_paths: [],
    extra_deny_paths: [],
    inbox_dir: null,
    attachments_dir: 'Attachments',
    show_dotfiles: false,
  });
  const [connected, setConnected] = useState(false);
  const [loadingTree, setLoadingTree] = useState(true);
  const [entries, setEntries] = useState<TreeEntry[]>([]);
  const [errorBanner, setErrorBanner] = useState<string | null>(null);
  const [noticeBanner, setNoticeBanner] = useState<string | null>(null);
  const [fileDialog, setFileDialog] = useState<FileActionDialogState | null>(null);
  const [fileDialogBusy, setFileDialogBusy] = useState(false);
  const [fileDialogError, setFileDialogError] = useState<string | null>(null);

  const [tabs, setTabs] = useState<string[]>([]);
  const [activePath, setActivePath] = useState<string | null>(null);
  const [activePdfPath, setActivePdfPath] = useState<string | null>(null);
  const [activeBinaryPath, setActiveBinaryPath] = useState<string | null>(null);
  const [binaryNotice, setBinaryNotice] = useState<string | null>(null);
  const [splitPath, setSplitPath] = useState<string | null>(null);
  const [splitDoc, setSplitDoc] = useState<NoteDocument | null>(null);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [proposalsOpen, setProposalsOpen] = useState(false);
  const [focusedProposalId, setFocusedProposalId] = useState<string | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsSectionReq, setSettingsSectionReq] = useState<{
    section: 'general';
    seq: number;
  } | null>(null);
  const [proposals, setProposals] = useState<Proposal[]>([]);
  const [pendingProposalsCount, setPendingProposalsCount] = useState(0);
  const [loadingProposals, setLoadingProposals] = useState(false);
  const [refreshLinksTick, setRefreshLinksTick] = useState(0);

  const [projects, setProjects] = useState<ProjectManifest[]>([]);
  const [selectedProjectId, setSelectedProjectId] = useState<string | null>(null);
  const [rightRailOpen, setRightRailOpen] = useState(true);
  const [gitSummaries, setGitSummaries] = useState<Record<string, GitSummary>>({});
  const [loadingGit, setLoadingGit] = useState(false);
  const [togglingRepoId, setTogglingRepoId] = useState<string | null>(null);
  const [glossaryViewOpen, setGlossaryViewOpen] = useState(false);
  const [glossaryEntries, setGlossaryEntries] = useState<GlossaryEntry[]>([]);
  const [glossarySha, setGlossarySha] = useState<string | null>(null);
  const [spaceSheetOpen, setSpaceSheetOpen] = useState(false);
  const [editingSpaceId, setEditingSpaceId] = useState<string | null>(null);
  const [editingTargetFolder, setEditingTargetFolder] = useState<{
    path: string;
    name: string;
  } | null>(null);

  const [captureOpen, setCaptureOpen] = useState(false);
  const [captureInitialTab, setCaptureInitialTab] = useState<'doubao' | 'record'>('doubao');
  const [recordingState, setRecordingState] = useState<RecordingState>('idle');
  recordingStateRef.current = recordingState;
  const [recordingSession, setRecordingSession] = useState<RecordingSession | null>(null);
  const [recordingStatus, setRecordingStatus] = useState<RecordingStatus | null>(null);
  const [captureJobs, setCaptureJobs] = useState<CaptureJob[]>([]);
  const [recElapsedSec, setRecElapsedSec] = useState(0);
  const [recMicDb, setRecMicDb] = useState(-60);
  const [recSysDb, setRecSysDb] = useState(-60);
  const [stoppingRec, setStoppingRec] = useState(false);

  const [activeDoc, setActiveDoc] = useState<NoteDocument | null>(null);
  const [draft, setDraft] = useState('');
  const [eol, setEol] = useState<'\r\n' | '\n'>('\n');
  const [saving, setSaving] = useState(false);
  const [saveBadge, setSaveBadge] = useState<SaveBadgeState>('idle');
  const [conflictMessage, setConflictMessage] = useState<string | null>(null);

  const initialAutoSelectedRef = useRef(false);
  const vaultNameRef = useRef('Vault');
  const vaultIdRef = useRef('');
  const tabsHydratedRef = useRef(false);
  const appPrefsHydratedRef = useRef(false);
  const skipNextAppPrefsSyncRef = useRef(false);
  const editorRef = useRef<EditorPaneHandle | null>(null);
  const ellipsisRef = useRef<HTMLDivElement | null>(null);
  const autoSaveTimerRef = useRef<number | null>(null);
  const saveBadgeRef = useRef<SaveBadgeState>('idle');
  const prefsRef = useRef<EditorPreferences>(prefs);
  prefsRef.current = prefs;
  saveBadgeRef.current = saveBadge;

  const clearAutoSaveTimer = useCallback(() => {
    if (autoSaveTimerRef.current !== null) {
      window.clearTimeout(autoSaveTimerRef.current);
      autoSaveTimerRef.current = null;
    }
  }, []);
  const leftPanelRef = usePanelRef();
  const rightPanelRef = usePanelRef();
  const { defaultLayout, onLayoutChanged } = useDefaultLayout({
    id: 'knote-workbench-v2',
    panelIds: ['sidebar', 'main', 'right-rail'],
    storage: typeof window !== 'undefined' ? window.localStorage : undefined,
  });
  const activeDocRef = useRef<NoteDocument | null>(null);
  const draftRef = useRef('');
  const eolRef = useRef<'\r\n' | '\n'>('\n');
  const docEpochRef = useRef(0);
  const vaultSwitchEpochRef = useRef(0);
  const openSeqRef = useRef(0);
  const gitSummarySeqRef = useRef(0);
  const pendingNavRef = useRef(false);
  const saveIdRef = useRef(0);
  const inFlightSaveRef = useRef<{
    id: number;
    epoch: number;
    promise: Promise<boolean>;
  } | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const attachmentTriggerRef = useRef<((file: File) => void) | null>(null);

  const noteEntries = useMemo(() => flattenIndexEntries(entries), [entries]);
  const topScopes = useMemo(
    () => entries.filter((e) => e.kind === 'dir').map((e) => e.name),
    [entries],
  );

  const currentDisplayPath = activeBinaryPath ?? activePdfPath ?? activeDoc?.path ?? null;
  const activeBinaryEntry = useMemo(
    () => (activeBinaryPath ? findTreeEntry(entries, activeBinaryPath) : null),
    [entries, activeBinaryPath],
  );
  const activeContextEntry = useMemo(
    () => (!glossaryViewOpen && activePdfPath ? findTreeEntry(entries, activePdfPath) : null),
    [entries, glossaryViewOpen, activePdfPath],
  );
  const activeContextProtected = activeDoc
    ? Boolean(activeDoc.readonly_protected)
    : Boolean(activeContextEntry?.readonly_protected);
  const activeContextInEmbeddedRepo = activeDoc
    ? Boolean(activeDoc.in_embedded_repo)
    : activePdfPath
      ? Boolean(findEmbeddedRepoForPath(activePdfPath, projects))
      : false;

  const activeProject = useMemo(() => {
    if (projects.length === 0 || glossaryViewOpen) return null;
    if (currentDisplayPath) {
      const targetKey = normRelKey(currentDisplayPath);
      let best: { len: number; proj: ProjectManifest } | null = null;
      for (const p of projects) {
        if (p.dir_status !== 'ok') continue;
        const dirKey = normRelKey(p.vault_dir);
        if (!dirKey) continue;
        if (targetKey === dirKey || targetKey.startsWith(`${dirKey}/`)) {
          if (!best || dirKey.length > best.len) {
            best = { len: dirKey.length, proj: p };
          }
        }
      }
      if (best) return best.proj;
      return (
        projects.find((p) => p.wiki_page && normRelKey(p.wiki_page) === targetKey) ?? null
      );
    }
    if (selectedProjectId) {
      return projects.find((p) => p.id === selectedProjectId) ?? null;
    }
    return null;
  }, [projects, currentDisplayPath, selectedProjectId, glossaryViewOpen]);

  const isBufferDirty = useCallback(() => {
    const doc = activeDocRef.current;
    return doc !== null && draftRef.current !== normalizeText(doc.content);
  }, []);

  const baselineText = useMemo(
    () => (activeDoc ? normalizeText(activeDoc.content) : ''),
    [activeDoc],
  );
  const isDirty = activeDoc !== null && draft !== baselineText;

  const dirtyPaths = useMemo(() => {
    const set = new Set<string>();
    if (isDirty && activeDoc) set.add(activeDoc.path);
    return set;
  }, [isDirty, activeDoc]);

  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const onChange = (e: MediaQueryListEvent) => setSystemPrefersDark(e.matches);
    mq.addEventListener('change', onChange);
    return () => mq.removeEventListener('change', onChange);
  }, []);

  useEffect(() => {
    applyPreferencesToDom(prefs, document.documentElement, systemPrefersDark);
    savePreferences(prefs);
    if (!appPrefsHydratedRef.current) return;
    if (skipNextAppPrefsSyncRef.current) {
      skipNextAppPrefsSyncRef.current = false;
      return;
    }
    const timer = window.setTimeout(() => {
      void coreClient
        .updateAppSettings(prefs as unknown as Record<string, unknown>)
        .catch(() => {});
    }, 180);
    return () => window.clearTimeout(timer);
  }, [prefs, systemPrefersDark]);

  useEffect(() => {
    if (!ellipsisMenuOpen) return;
    const onDocDown = (e: MouseEvent) => {
      if (ellipsisRef.current && !ellipsisRef.current.contains(e.target as Node)) {
        setEllipsisMenuOpen(false);
      }
    };
    window.addEventListener('mousedown', onDocDown);
    return () => window.removeEventListener('mousedown', onDocDown);
  }, [ellipsisMenuOpen]);

  useEffect(() => {
    setEllipsisMenuOpen(false);
  }, [currentDisplayPath]);

  useEffect(() => () => clearAutoSaveTimer(), [clearAutoSaveTimer]);

  useEffect(() => {
    if (!tabsHydratedRef.current) return;
    const key = vaultIdRef.current || vaultNameRef.current;
    writePersistedTabs(key, tabs, activePath);
  }, [tabs, activePath, vaultId]);

  useEffect(() => {
    if (isTauriRuntime()) {
      document.documentElement.classList.add('is-tauri');
    }
  }, []);

  useEffect(() => {
    if (!splitPath || isPdfPath(splitPath) || isImagePath(splitPath) || isBinaryPath(splitPath)) {
      setSplitDoc(null);
      return;
    }
    let cancelled = false;
    void coreClient
      .readNote(splitPath)
      .then((doc) => {
        if (!cancelled) setSplitDoc(doc);
      })
      .catch(() => {
        if (!cancelled) setSplitDoc(null);
      });
    return () => {
      cancelled = true;
    };
  }, [splitPath, refreshLinksTick]);

  const handleSave = useCallback(async (): Promise<boolean> => {
    clearAutoSaveTimer();
    const targetDoc = activeDocRef.current;
    if (!targetDoc) return true;

    const currentEpoch = docEpochRef.current;
    if (inFlightSaveRef.current?.epoch === currentEpoch) {
      return inFlightSaveRef.current.promise;
    }

    const saveId = ++saveIdRef.current;
    const sentDraft = draftRef.current;
    const sentEol = eolRef.current;
    const payload = restoreEol(sentDraft, sentEol);

    const runSave = async (): Promise<boolean> => {
      setSaving(true);
      setConflictMessage(null);
      try {
        const saved = await coreClient.writeNoteHuman(
          targetDoc.path,
          payload,
          targetDoc.sha256,
        );
        // Ignore stale save responses from before a note switch or reload.
        if (docEpochRef.current !== currentEpoch) {
          return true;
        }
        activeDocRef.current = saved;
        setActiveDoc(saved);
        if (draftRef.current === sentDraft) {
          const normalizedSaved = normalizeText(saved.content);
          draftRef.current = normalizedSaved;
          setDraft(normalizedSaved);
          saveBadgeRef.current = 'saved';
          setSaveBadge('saved');
        } else {
          // Concurrent edits arrived while PUT was in flight; preserve them and stay dirty.
          saveBadgeRef.current = 'idle';
          setSaveBadge('idle');
        }
        setRefreshLinksTick((t) => t + 1);
        return true;
      } catch (err) {
        if (docEpochRef.current === currentEpoch) {
          if (err instanceof CoreApiError && err.status === 409) {
            clearAutoSaveTimer();
            saveBadgeRef.current = 'conflict';
            setSaveBadge('conflict');
            setConflictMessage('该文件已在外部被修改（SHA-256 冲突），自动保存已暂停，请重新加载磁盘版本后再编辑。');
          } else {
            saveBadgeRef.current = 'error';
            setSaveBadge('error');
            setErrorBanner(err instanceof Error ? err.message : '保存失败');
          }
        }
        return false;
      } finally {
        if (inFlightSaveRef.current?.id === saveId) {
          inFlightSaveRef.current = null;
          setSaving(false);
        }
      }
    };

    const promise = runSave();
    inFlightSaveRef.current = { id: saveId, epoch: currentEpoch, promise };
    return promise;
  }, [clearAutoSaveTimer]);

  // Pause auto-save immediately whenever saveBadge enters conflict state.
  useEffect(() => {
    if (saveBadge === 'conflict') {
      clearAutoSaveTimer();
    }
  }, [saveBadge, clearAutoSaveTimer]);

  // Debounced auto-save for normal notes (strictly disabled for embedded repos and 409 conflict).
  useEffect(() => {
    clearAutoSaveTimer();
    const doc = activeDoc;
    const dirty = doc !== null && draft !== normalizeText(doc.content);
    if (
      shouldSuppressAutoSave({
        hasDoc: doc !== null,
        isDirty: dirty,
        inEmbeddedRepo: Boolean(doc?.in_embedded_repo),
        saveBadge,
        autoSaveEnabled: prefs.autoSaveEnabled,
      })
    ) {
      return;
    }

    autoSaveTimerRef.current = window.setTimeout(() => {
      autoSaveTimerRef.current = null;
      const liveDoc = activeDocRef.current;
      const liveDirty = liveDoc !== null && draftRef.current !== normalizeText(liveDoc.content);
      if (
        shouldSuppressAutoSave({
          hasDoc: liveDoc !== null,
          isDirty: liveDirty,
          inEmbeddedRepo: Boolean(liveDoc?.in_embedded_repo),
          saveBadge: saveBadgeRef.current,
          autoSaveEnabled: prefsRef.current.autoSaveEnabled,
        })
      ) {
        return;
      }
      void handleSave();
    }, prefs.autoSaveDelayMs);

    return () => clearAutoSaveTimer();
  }, [draft, activeDoc, saveBadge, prefs.autoSaveEnabled, prefs.autoSaveDelayMs, clearAutoSaveTimer, handleSave]);

  // Flush dirty normal notes on window blur (never flush embedded repos or conflicted docs).
  useEffect(() => {
    const onBlur = () => {
      const liveDoc = activeDocRef.current;
      const liveDirty = liveDoc !== null && draftRef.current !== normalizeText(liveDoc.content);
      if (
        shouldSuppressAutoSave({
          hasDoc: liveDoc !== null,
          isDirty: liveDirty,
          inEmbeddedRepo: Boolean(liveDoc?.in_embedded_repo),
          saveBadge: saveBadgeRef.current,
          autoSaveEnabled: prefsRef.current.autoSaveEnabled,
        })
      ) {
        return;
      }
      void handleSave();
    };
    window.addEventListener('blur', onBlur);
    return () => window.removeEventListener('blur', onBlur);
  }, [handleSave]);

  const addTab = useCallback((path: string) => {
    setTabs((prev) => (prev.includes(path) ? prev : [...prev, path]));
  }, []);

  const openNote = useCallback(
    async (
      path: string,
      options?: {
        forceReload?: boolean;
        split?: boolean;
        suppressNotFoundBanner?: boolean;
        skipDirtyCheck?: boolean;
      },
    ): Promise<boolean> => {
      const forceReload = options?.forceReload ?? false;
      const skipDirtyCheck = options?.skipDirtyCheck ?? false;
      if (options?.split) {
        setSplitPath(path);
        return true;
      }

      const guardBeforeLeave = (): boolean => {
        if (forceReload || skipDirtyCheck) return true;
        const current = activeDocRef.current;
        if (!current || !isBufferDirty()) return true;
        if (current.in_embedded_repo) {
          clearAutoSaveTimer();
          setPendingSwitch({
            kind: 'open_note',
            path,
            label: tabLabel(current.path),
            reason: 'embedded',
          });
          return false;
        }
        if (saveBadgeRef.current === 'conflict') {
          clearAutoSaveTimer();
          setPendingSwitch({
            kind: 'open_note',
            path,
            label: tabLabel(current.path),
            reason: 'conflict',
          });
          return false;
        }
        return true;
      };

      if (isPdfPath(path)) {
        if (!guardBeforeLeave()) return false;
        clearAutoSaveTimer();
        const seq = ++openSeqRef.current;
        pendingNavRef.current = true;
        try {
          if (!skipDirtyCheck) {
            while (inFlightSaveRef.current?.epoch === docEpochRef.current || isBufferDirty()) {
              const ok = await handleSave();
              if (openSeqRef.current !== seq) return false;
              if (!ok) {
                pendingNavRef.current = false;
                return false;
              }
            }
          }
          docEpochRef.current += 1;
          inFlightSaveRef.current = null;
          setSaving(false);
          activeDocRef.current = null;
          draftRef.current = '';
          setActiveDoc(null);
          setDraft('');
          setActiveBinaryPath(null);
          setBinaryNotice(null);
          setActivePdfPath(path);
          setActivePath(path);
          setGlossaryViewOpen(false);
          setErrorBanner(null);
          setConflictMessage(null);
          saveBadgeRef.current = 'idle';
          setSaveBadge('idle');
          addTab(path);
          pendingNavRef.current = false;
          try {
            window.sessionStorage.setItem('knote.last_note', path);
          } catch {
            // Ignore storage error.
          }
          return true;
        } catch (err) {
          if (openSeqRef.current !== seq) return false;
          pendingNavRef.current = false;
          setErrorBanner(err instanceof Error ? err.message : '打开 PDF 失败');
          return false;
        }
      }

      if (isImagePath(path)) {
        setSplitPath(path);
        return true;
      }

      if (isBinaryPath(path)) {
        if (!guardBeforeLeave()) return false;
        clearAutoSaveTimer();
        const seq = ++openSeqRef.current;
        pendingNavRef.current = true;
        try {
          if (!skipDirtyCheck) {
            while (inFlightSaveRef.current?.epoch === docEpochRef.current || isBufferDirty()) {
              const ok = await handleSave();
              if (openSeqRef.current !== seq) return false;
              if (!ok) {
                pendingNavRef.current = false;
                return false;
              }
            }
          }
          docEpochRef.current += 1;
          inFlightSaveRef.current = null;
          setSaving(false);
          activeDocRef.current = null;
          draftRef.current = '';
          setActiveDoc(null);
          setDraft('');
          setActivePdfPath(null);
          setActiveBinaryPath(path);
          setBinaryNotice(null);
          setActivePath(path);
          setGlossaryViewOpen(false);
          setErrorBanner(null);
          setConflictMessage(null);
          saveBadgeRef.current = 'idle';
          setSaveBadge('idle');
          addTab(path);
          pendingNavRef.current = false;
          try {
            window.sessionStorage.setItem('knote.last_note', path);
          } catch {
            // Ignore storage error.
          }
          return true;
        } catch (err) {
          if (openSeqRef.current !== seq) return false;
          pendingNavRef.current = false;
          setErrorBanner(err instanceof Error ? err.message : '打开文件失败');
          return false;
        }
      }

      const current = activeDocRef.current;
      if (!forceReload && current?.path === path && !activePdfPath && !activeBinaryPath) {
        openSeqRef.current += 1;
        pendingNavRef.current = false;
        addTab(path);
        return true;
      }

      if (!guardBeforeLeave()) return false;
      clearAutoSaveTimer();
      const seq = ++openSeqRef.current;
      pendingNavRef.current = !forceReload;

      try {
        if (!forceReload && !skipDirtyCheck) {
          // Drain in-flight saves and keep flushing until live buffer is completely clean.
          while (inFlightSaveRef.current?.epoch === docEpochRef.current || isBufferDirty()) {
            const ok = await handleSave();
            if (openSeqRef.current !== seq) return false;
            if (!ok) {
              pendingNavRef.current = false;
              return false;
            }
          }
        }

        setErrorBanner(null);
        setConflictMessage(null);
        saveBadgeRef.current = 'idle';
        setSaveBadge('idle');

        const doc = await coreClient.readNote(path);
        if (openSeqRef.current !== seq) return false;
        if (!forceReload && !skipDirtyCheck && isBufferDirty()) {
          pendingNavRef.current = false;
          return false;
        }

        const normalized = normalizeEol(doc.content);
        docEpochRef.current += 1;
        inFlightSaveRef.current = null;
        setSaving(false);
        activeDocRef.current = doc;
        draftRef.current = normalized.text;
        eolRef.current = normalized.eol;
        setActivePdfPath(null);
        setActiveBinaryPath(null);
        setBinaryNotice(null);
        setActivePath(doc.path);
        setActiveDoc(doc);
        setDraft(normalized.text);
        setEol(normalized.eol);
        setGlossaryViewOpen(false);
        addTab(doc.path);
        pendingNavRef.current = false;
        try {
          window.sessionStorage.setItem('knote.last_note', doc.path);
        } catch {
          // Ignore storage error.
        }
        return true;
      } catch (err) {
        if (openSeqRef.current !== seq) return false;
        pendingNavRef.current = false;
        if (
          options?.suppressNotFoundBanner &&
          err instanceof CoreApiError &&
          err.status === 404
        ) {
          return false;
        }
        const message = err instanceof Error ? err.message : '读取笔记失败';
        setErrorBanner(message);
        return false;
      }
    },
    [handleSave, isBufferDirty, addTab, activePdfPath, activeBinaryPath, clearAutoSaveTimer],
  );

  const closeTab = useCallback(
    async (path: string, options?: { skipDirtyCheck?: boolean }) => {
      const skipDirtyCheck = options?.skipDirtyCheck ?? false;
      const idx = tabs.indexOf(path);
      if (idx === -1) return;
      const next = tabs.filter((p) => p !== path);

      if (activePath === path) {
        const fallback = next[Math.min(idx, next.length - 1)] ?? null;
        const current = activeDocRef.current;
        if (!skipDirtyCheck && current && isBufferDirty()) {
          if (current.in_embedded_repo) {
            clearAutoSaveTimer();
            setPendingSwitch({
              kind: 'close_tab',
              path,
              fallback,
              label: tabLabel(current.path),
              reason: 'embedded',
            });
            return;
          }
          if (saveBadgeRef.current === 'conflict') {
            clearAutoSaveTimer();
            setPendingSwitch({
              kind: 'close_tab',
              path,
              fallback,
              label: tabLabel(current.path),
              reason: 'conflict',
            });
            return;
          }
        }

        if (fallback) {
          const ok = await openNote(fallback, { skipDirtyCheck });
          if (!ok) return;
        } else {
          if (!skipDirtyCheck) {
            // Flush any dirty edits before closing the last open tab.
            while (inFlightSaveRef.current?.epoch === docEpochRef.current || isBufferDirty()) {
              const ok = await handleSave();
              if (!ok) return;
            }
          }
          clearAutoSaveTimer();
          docEpochRef.current += 1;
          inFlightSaveRef.current = null;
          setSaving(false);
          activeDocRef.current = null;
          draftRef.current = '';
          setActiveDoc(null);
          setActivePdfPath(null);
          setActiveBinaryPath(null);
          setBinaryNotice(null);
          setActivePath(null);
          setDraft('');
          saveBadgeRef.current = 'idle';
          setSaveBadge('idle');
          setConflictMessage(null);
        }
      }

      setTabs((prev) => prev.filter((p) => p !== path));
    },
    [tabs, activePath, openNote, handleSave, isBufferDirty, clearAutoSaveTimer],
  );

  const handlePendingSwitchSave = useCallback(async () => {
    const action = pendingSwitch;
    if (!action) return;
    setPendingSwitchBusy(true);
    try {
      const ok = await handleSave();
      if (!ok) return;
      setPendingSwitch(null);
      if (action.kind === 'open_note') {
        await openNote(action.path, { skipDirtyCheck: true });
      } else {
        await closeTab(action.path, { skipDirtyCheck: true });
      }
    } finally {
      setPendingSwitchBusy(false);
    }
  }, [pendingSwitch, handleSave, openNote, closeTab]);

  const handlePendingSwitchDiscard = useCallback(async () => {
    const action = pendingSwitch;
    if (!action) return;
    setPendingSwitch(null);
    clearAutoSaveTimer();
    if (action.kind === 'open_note') {
      await openNote(action.path, { skipDirtyCheck: true });
    } else {
      await closeTab(action.path, { skipDirtyCheck: true });
    }
  }, [pendingSwitch, openNote, closeTab, clearAutoSaveTimer]);

  const openTarget = useCallback(
    async (rawTarget: string, opts: { split: boolean }) => {
      try {
        const resolved = await coreClient.resolveLink(rawTarget, activeDocRef.current?.path ?? activePdfPath);
        if (resolved) {
          await openNote(resolved, { split: opts.split });
        } else {
          setErrorBanner(`未找到双链目标：[[${rawTarget}]]`);
        }
      } catch (err) {
        setErrorBanner(err instanceof Error ? err.message : `解析双链失败：${rawTarget}`);
      }
    },
    [openNote, activePdfPath],
  );

  const refreshProjects = useCallback(async () => {
    const epoch = vaultSwitchEpochRef.current;
    try {
      const list = await coreClient.listProjects();
      if (vaultSwitchEpochRef.current !== epoch) return;
      setProjects(list);
    } catch {
      // Non-fatal during initial disconnect state.
    }
  }, []);

  const refreshGlossary = useCallback(async () => {
    const epoch = vaultSwitchEpochRef.current;
    try {
      const res = await coreClient.listGlossary();
      if (vaultSwitchEpochRef.current !== epoch) return;
      setGlossaryEntries(res.entries);
      setGlossarySha(res.sha256 ?? null);
    } catch {
      // Non-fatal during initial disconnect state.
    }
  }, []);

  const editingSpace = useMemo(
    () => (editingSpaceId ? (projects.find((p) => p.id === editingSpaceId) ?? null) : null),
    [editingSpaceId, projects],
  );

  const refreshGitSummaries = useCallback(async (project: ProjectManifest | null) => {
    const epoch = vaultSwitchEpochRef.current;
    const seq = ++gitSummarySeqRef.current;
    if (!project || project.repos.length === 0) {
      setGitSummaries({});
      setLoadingGit(false);
      return;
    }
    const connectedRepos = project.repos.filter((r) => r.repo_status === 'connected');
    if (connectedRepos.length === 0) {
      setGitSummaries({});
      setLoadingGit(false);
      return;
    }
    setLoadingGit(true);
    try {
      const results = await Promise.all(
        connectedRepos.map(async (repo) => {
          try {
            const summary = await coreClient.getProjectGitSummary(project.id, undefined, repo.id);
            return [repo.id, summary] as const;
          } catch {
            return null;
          }
        }),
      );
      if (vaultSwitchEpochRef.current !== epoch || gitSummarySeqRef.current !== seq) return;
      const next: Record<string, GitSummary> = {};
      for (const pair of results) {
        if (pair) next[pair[0]] = pair[1];
      }
      setGitSummaries(next);
    } finally {
      if (vaultSwitchEpochRef.current === epoch && gitSummarySeqRef.current === seq) {
        setLoadingGit(false);
      }
    }
  }, []);

  const refreshProposals = useCallback(async () => {
    const epoch = vaultSwitchEpochRef.current;
    setLoadingProposals(true);
    try {
      const res = await coreClient.listProposals();
      if (vaultSwitchEpochRef.current !== epoch) return;
      setProposals(res.proposals);
      setPendingProposalsCount(res.pending_count);
    } catch {
      // Non-fatal during initial disconnect state.
    } finally {
      if (vaultSwitchEpochRef.current === epoch) {
        setLoadingProposals(false);
      }
    }
  }, []);

  const refreshCaptureState = useCallback(async () => {
    const epoch = vaultSwitchEpochRef.current;
    try {
      const [status, jobs] = await Promise.all([
        coreClient.getRecordingStatus(),
        coreClient.listCaptureJobs(),
      ]);
      if (vaultSwitchEpochRef.current !== epoch) return;
      setRecordingStatus(status);
      setRecordingState(status.state);
      setRecordingSession(status.session ?? null);
      setCaptureJobs(jobs);
    } catch {
      // Non-fatal during initial disconnect state.
    }
  }, []);

  const refreshVaultSettings = useCallback(async () => {
    const epoch = vaultSwitchEpochRef.current;
    try {
      const vs = await coreClient.getVaultSettings();
      if (vaultSwitchEpochRef.current !== epoch) return;
      setVaultSettings(vs);
    } catch {
      // Non-fatal during initial disconnect or agent-token dev contexts.
    }
  }, []);

  const refreshAppSettings = useCallback(async (hydratePrefs = false) => {
    const epoch = vaultSwitchEpochRef.current;
    try {
      const cfg = await coreClient.getAppSettings();
      if (vaultSwitchEpochRef.current !== epoch) return;
      setRecentVaults(cfg.recent_vaults ?? []);
      if (hydratePrefs && cfg.ui_preferences && Object.keys(cfg.ui_preferences).length > 0) {
        skipNextAppPrefsSyncRef.current = true;
        setPrefs((prev) => ({
          ...prev,
          ...(cfg.ui_preferences as Partial<EditorPreferences>),
        }));
      }
      if (hydratePrefs) {
        appPrefsHydratedRef.current = true;
      }
    } catch {
      if (vaultSwitchEpochRef.current === epoch && hydratePrefs) {
        appPrefsHydratedRef.current = true;
      }
    }
  }, []);

  const refreshTree = useCallback(
    async (autoSelect = false) => {
      const epoch = vaultSwitchEpochRef.current;
      setLoadingTree(true);
      try {
        const [health, tree] = await Promise.all([
          coreClient.health(),
          coreClient.listTree(),
        ]);
        if (vaultSwitchEpochRef.current !== epoch) return;
        const nextVaultKey = health.vault_id || health.vault_name;
        setConnected(health.ok);
        if (health.version) setAppVersion(health.version);
        setVaultName(health.vault_name);
        vaultNameRef.current = health.vault_name;
        if (health.vault_root) setVaultRoot(health.vault_root);
        if (health.vault_id) {
          setVaultId(health.vault_id);
          vaultIdRef.current = health.vault_id;
        }
        setEntries(tree);
        setErrorBanner(null);
        void refreshProposals();
        void refreshProjects();
        void refreshGlossary();
        void refreshCaptureState();
        void refreshVaultSettings();
        void refreshAppSettings(autoSelect && !initialAutoSelectedRef.current);

        if (autoSelect && !initialAutoSelectedRef.current) {
          initialAutoSelectedRef.current = true;
          const persisted = readPersistedTabs(nextVaultKey);
          const validTabs = persisted.tabs.filter((p) => treeContainsPath(tree, p));
          const preferred =
            persisted.activePath && validTabs.includes(persisted.activePath)
              ? persisted.activePath
              : (validTabs[validTabs.length - 1] ?? null);

          if (validTabs.length > 0) {
            setTabs(validTabs);
          }

          if (preferred) {
            const opened = await openNote(preferred, { suppressNotFoundBanner: true });
            if (vaultSwitchEpochRef.current !== epoch) return;
            if (!opened) {
              setTabs((prev) => prev.filter((p) => p !== preferred));
            }
          }
          // Never auto-open the alphabetically first file on fresh cold start — show WelcomePane.
          tabsHydratedRef.current = true;
        }
      } catch (err) {
        if (vaultSwitchEpochRef.current !== epoch) return;
        setConnected(false);
        const message = err instanceof Error ? err.message : '无法连接 Knote Core';
        setErrorBanner(message);
      } finally {
        if (vaultSwitchEpochRef.current === epoch) {
          setLoadingTree(false);
        }
      }
    },
    [
      openNote,
      refreshProposals,
      refreshProjects,
      refreshGlossary,
      refreshCaptureState,
      refreshVaultSettings,
      refreshAppSettings,
    ],
  );

  const reloadForSwitchedVault = useCallback(
    async (info: {
      vault_root: string;
      vault_name: string;
      vault_id: string;
      recent_vaults?: RecentVaultEntry[];
    }) => {
      if (info.vault_id && vaultIdRef.current === info.vault_id) {
        if (info.recent_vaults) setRecentVaults(info.recent_vaults);
        return;
      }

      clearAutoSaveTimer();
      clearAssetBlobCache();
      tabsHydratedRef.current = false;
      vaultSwitchEpochRef.current += 1;
      const switchEpoch = vaultSwitchEpochRef.current;
      docEpochRef.current += 1;
      openSeqRef.current += 1;
      inFlightSaveRef.current = null;
      pendingNavRef.current = false;
      setSaving(false);

      activeDocRef.current = null;
      draftRef.current = '';
      setActiveDoc(null);
      setDraft('');
      setActivePdfPath(null);
      setActiveBinaryPath(null);
      setBinaryNotice(null);
      setSplitPath(null);
      setSplitDoc(null);
      setSelectedProjectId(null);
      setGitSummaries({});
      setCaptureJobs([]);
      setGlossaryEntries([]);
      setGlossarySha(null);
      setGlossaryViewOpen(false);
      setEditingSpaceId(null);
      setEditingTargetFolder(null);
      setSpaceSheetOpen(false);
      setPendingSwitch(null);
      setProposals([]);
      setPendingProposalsCount(0);
      setConflictMessage(null);
      saveBadgeRef.current = 'idle';
      setSaveBadge('idle');
      setErrorBanner(null);
      setTabs([]);
      setActivePath(null);

      setVaultRoot(info.vault_root);
      setVaultName(info.vault_name);
      vaultNameRef.current = info.vault_name;
      setVaultId(info.vault_id);
      vaultIdRef.current = info.vault_id;
      if (info.recent_vaults) setRecentVaults(info.recent_vaults);

      setLoadingTree(true);
      try {
        const tree = await coreClient.listTree();
        if (vaultSwitchEpochRef.current !== switchEpoch) return;
        setEntries(tree);
        setConnected(true);
        void refreshProposals();
        void refreshProjects();
        void refreshGlossary();
        void refreshCaptureState();
        void refreshVaultSettings();
        void refreshAppSettings(false);
        setRefreshLinksTick((t) => t + 1);

        const persisted = readPersistedTabs(info.vault_id || info.vault_name);
        const validTabs = persisted.tabs.filter((p) => treeContainsPath(tree, p));
        const preferred =
          persisted.activePath && validTabs.includes(persisted.activePath)
            ? persisted.activePath
            : (validTabs[validTabs.length - 1] ?? null);
        setTabs(validTabs);
        if (preferred) {
          const opened = await openNote(preferred, {
            suppressNotFoundBanner: true,
            skipDirtyCheck: true,
          });
          if (vaultSwitchEpochRef.current !== switchEpoch) return;
          if (!opened) {
            setTabs((prev) => prev.filter((p) => p !== preferred));
          }
        }
        tabsHydratedRef.current = true;
      } catch (err) {
        if (vaultSwitchEpochRef.current !== switchEpoch) return;
        tabsHydratedRef.current = true;
        setErrorBanner(err instanceof Error ? err.message : '加载切换后的 Vault 失败');
      } finally {
        if (vaultSwitchEpochRef.current === switchEpoch) {
          setLoadingTree(false);
        }
      }
    },
    [
      clearAutoSaveTimer,
      openNote,
      refreshProposals,
      refreshProjects,
      refreshGlossary,
      refreshCaptureState,
      refreshVaultSettings,
      refreshAppSettings,
    ],
  );

  const handleUpdateVaultSettings = useCallback(
    async (next: VaultSettings): Promise<VaultSettings> => {
      const updated = await coreClient.updateVaultSettings(next);
      setVaultSettings(updated);
      await refreshTree(false);
      await refreshProjects();
      setRefreshLinksTick((t) => t + 1);
      return updated;
    },
    [refreshTree, refreshProjects],
  );

  const handleSwitchVault = useCallback(
    async (nextRoot: string) => {
      const trimmed = nextRoot.trim();
      if (!trimmed) return;
      if (recordingState !== 'idle') {
        const msg = '正在录音中，请先停止录音后再切换 Vault';
        setErrorBanner(msg);
        throw new Error(msg);
      }
      const cur = activeDocRef.current;
      if (cur && isBufferDirty()) {
        if (cur.in_embedded_repo || saveBadgeRef.current === 'conflict') {
          const msg = '当前文件存在未保存的本地代码仓修改或冲突，请先保存或放弃后再切换 Vault';
          setErrorBanner(msg);
          throw new Error(msg);
        }
        const ok = await handleSave();
        if (!ok) {
          const msg = '保存当前笔记失败，已取消切换 Vault';
          setErrorBanner(msg);
          throw new Error(msg);
        }
      }
      try {
        const res = await coreClient.switchVault(trimmed);
        await reloadForSwitchedVault(res);
        setNoticeBanner(`已切换至 Vault：${res.vault_name}`);
      } catch (err) {
        const msg = err instanceof Error ? err.message : '切换 Vault 失败';
        setErrorBanner(msg);
        throw err instanceof Error ? err : new Error(msg);
      }
    },
    [recordingState, isBufferDirty, handleSave, reloadForSwitchedVault],
  );

  const handlePickOtherVault = useCallback(async () => {
    const picked = await coreClient.pickVaultFolder();
    if (!picked) return;
    try {
      await handleSwitchVault(picked);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : '切换 Vault 失败');
    }
  }, [handleSwitchVault]);

  const handleToggleInbox = useCallback(
    (entry: TreeEntry, enabled: boolean) => {
      void handleUpdateVaultSettings({
        ...vaultSettings,
        inbox_dir: enabled ? entry.path : null,
      })
        .then(() => {
          setNoticeBanner(
            enabled
              ? `已将「${entry.path}」设为收件箱`
              : `已取消「${entry.path}」的收件箱标记`,
          );
        })
        .catch((err) => {
          setErrorBanner(err instanceof Error ? err.message : '更新收件箱失败');
        });
    },
    [vaultSettings, handleUpdateVaultSettings],
  );

  const handleToggleProtected = useCallback(
    (entry: TreeEntry, enabled: boolean) => {
      const targetKey = normRelKey(entry.path);
      if (targetKey === 'notes' || targetKey === 'private') return;
      const nextList = enabled
        ? Array.from(new Set([...vaultSettings.protected_paths, entry.path]))
        : vaultSettings.protected_paths.filter((p) => p.startsWith('/') || normRelKey(p) !== targetKey);
      void handleUpdateVaultSettings({
        ...vaultSettings,
        protected_paths: nextList,
      })
        .then(() => {
          setNoticeBanner(
            enabled
              ? `已将「${entry.path}」设为只读保护区（Agent 即刻禁写）`
              : `已取消「${entry.path}」的只读保护区`,
          );
        })
        .catch((err) => {
          setErrorBanner(err instanceof Error ? err.message : '更新只读保护区失败');
        });
    },
    [vaultSettings, handleUpdateVaultSettings],
  );

  const activeProjectIdRef = useRef<string | null>(null);
  activeProjectIdRef.current = activeProject?.id ?? null;

  const activeRepoSignature = activeProject
    ? `${activeProject.id}:${activeProject.repos
        .map((r) => `${r.id}:${r.repo_status}:${r.allow_source_egress}:${r.path}`)
        .join('|')}`
    : '';

  useEffect(() => {
    void refreshGitSummaries(activeProject);
  }, [activeRepoSignature, refreshGitSummaries]);

  useEffect(() => {
    void refreshTree(true);
  }, [refreshTree]);

  useEffect(() => {
    return coreClient.subscribeEvents((event) => {
      if (event.type === 'vault_changed') {
        void refreshTree(false);
        setRefreshLinksTick((t) => t + 1);
      } else if (event.type === 'proposal_updated') {
        setPendingProposalsCount(event.pending_count);
        void refreshProposals();
      } else if (event.type === 'recording_level') {
        setRecMicDb(event.mic_db);
        setRecSysDb(event.sys_db);
        setRecElapsedSec(event.elapsed_sec);
      } else if (event.type === 'recording_state_changed') {
        setRecordingState(event.state);
        setRecordingSession(event.session ?? null);
        if (event.state === 'idle') {
          setRecElapsedSec(0);
          setRecMicDb(-60);
          setRecSysDb(-60);
          setStoppingRec(false);
        }
        void refreshCaptureState();
      } else if (event.type === 'capture_job_updated') {
        void refreshCaptureState();
        if (event.status === 'completed' && event.transcript_path) {
          void refreshTree(false);
        }
      } else if (event.type === 'vault_switched') {
        void reloadForSwitchedVault(event);
      }
    });
  }, [refreshTree, refreshProposals, refreshCaptureState, reloadForSwitchedVault]);

  useEffect(() => {
    if (recordingState !== 'recording' || !recordingSession) return;
    const timer = window.setInterval(() => {
      const elapsed = Math.max(0, (Date.now() - recordingSession.started_at_ms) / 1000);
      setRecElapsedSec((prev) => (elapsed > prev ? elapsed : prev));
    }, 500);
    return () => window.clearInterval(timer);
  }, [recordingState, recordingSession]);

  const handleStopRecording = useCallback(
    async (provider?: string) => {
      if (!recordingSession) return;
      setStoppingRec(true);
      try {
        const job = await coreClient.stopRecording(recordingSession.session_id, provider);
        await refreshCaptureState();
        await refreshTree(false);
        if (job.status === 'completed' && job.transcript_path) {
          await openNote(job.transcript_path, { forceReload: true });
          if (job.gitignore_status?.status === 'needs_confirmation') {
            setCaptureInitialTab('record');
            setCaptureOpen(true);
          }
        } else if (job.status === 'failed') {
          setErrorBanner(
            `录音已安全保存，但转写失败：${job.last_error ?? '请配置 BYOK ASR API Key 后重试'}`,
          );
          setCaptureInitialTab('record');
          setCaptureOpen(true);
        }
      } catch (err) {
        setErrorBanner(err instanceof Error ? err.message : '停止录音失败');
      } finally {
        setStoppingRec(false);
      }
    },
    [recordingSession, refreshCaptureState, refreshTree, openNote],
  );

  const handleTranscriptImported = useCallback(
    (result: ImportResult) => {
      void refreshTree(false);
      void openNote(result.path, { forceReload: true });
    },
    [refreshTree, openNote],
  );

  const toggleLeftSidebar = useCallback(() => {
    const panel = leftPanelRef.current;
    if (!panel) {
      setSidebarCollapsed((prev) => !prev);
      return;
    }
    if (panel.isCollapsed()) {
      panel.expand();
    } else {
      panel.collapse();
    }
  }, [leftPanelRef]);

  const toggleRightRail = useCallback(() => {
    const panel = rightPanelRef.current;
    if (!panel) {
      setRightRailOpen((prev) => !prev);
      return;
    }
    if (panel.isCollapsed()) {
      panel.expand();
    } else {
      panel.collapse();
    }
  }, [rightPanelRef]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      if (e.key === 'Escape' && pendingSwitch) {
        e.preventDefault();
        if (!pendingSwitchBusy) setPendingSwitch(null);
        return;
      }
      if (e.key === 'Escape' && proposalsOpen && !paletteOpen) {
        e.preventDefault();
        setProposalsOpen(false);
        return;
      }
      if (
        (e.metaKey || e.ctrlKey) &&
        (e.key.toLowerCase() === 'k' || e.key.toLowerCase() === 'p')
      ) {
        e.preventDefault();
        setPaletteOpen((prev) => !prev);
        return;
      }
      if ((e.metaKey || e.ctrlKey) && e.key === ',') {
        e.preventDefault();
        setSettingsOpen(true);
        return;
      }
      if (e.defaultPrevented) return;
      if (
        (e.metaKey || e.ctrlKey) &&
        !(e.metaKey && e.ctrlKey) &&
        !e.shiftKey &&
        (e.key.toLowerCase() === 'f' || e.code === 'KeyF') &&
        activeDocRef.current &&
        !glossaryViewOpen &&
        !paletteOpen &&
        !settingsOpen &&
        !proposalsOpen &&
        !captureOpen &&
        !spaceSheetOpen &&
        !fileDialog &&
        !pendingSwitch
      ) {
        e.preventDefault();
        editorRef.current?.openSearch(e.altKey);
        return;
      }
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'n') {
        e.preventDefault();
        setFileDialogError(null);
        setFileDialog({ kind: e.shiftKey ? 'new_folder' : 'new_note', parentDir: '' });
      } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'w') {
        if (glossaryViewOpen) {
          e.preventDefault();
          setGlossaryViewOpen(false);
          return;
        }
        if (currentDisplayPath) {
          e.preventDefault();
          void closeTab(currentDisplayPath);
        }
      } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'b') {
        e.preventDefault();
        toggleLeftSidebar();
      } else if ((e.metaKey || e.ctrlKey) && e.key === '\\') {
        e.preventDefault();
        toggleRightRail();
      } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 's') {
        e.preventDefault();
        void handleSave();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    handleSave,
    proposalsOpen,
    paletteOpen,
    settingsOpen,
    captureOpen,
    spaceSheetOpen,
    fileDialog,
    pendingSwitch,
    pendingSwitchBusy,
    glossaryViewOpen,
    toggleLeftSidebar,
    toggleRightRail,
    currentDisplayPath,
    closeTab,
  ]);

  const handleApproveProposal = useCallback(
    async (id: string) => {
      const res = await coreClient.approveProposal(id);
      const movedMap = new Map<string, string>();
      const editedPaths = new Set<string>();
      for (const entry of res.applied_paths) {
        const arrowIdx = entry.indexOf(' -> ');
        if (arrowIdx !== -1) {
          const from = entry.slice(0, arrowIdx);
          const to = entry.slice(arrowIdx + 4);
          movedMap.set(from, to);
        } else {
          editedPaths.add(entry);
        }
      }

      if (movedMap.size > 0) {
        setTabs((prev) => prev.map((p) => movedMap.get(p) ?? p));
        if (splitPath && movedMap.has(splitPath)) {
          setSplitPath(movedMap.get(splitPath) ?? null);
        }
        try {
          const lastNote = window.sessionStorage.getItem('knote.last_note');
          if (lastNote && movedMap.has(lastNote)) {
            window.sessionStorage.setItem('knote.last_note', movedMap.get(lastNote)!);
          }
        } catch {
          // Ignore storage error.
        }
      }

      await refreshProposals();
      await refreshTree(false);
      setRefreshLinksTick((t) => t + 1);

      const current = activeDocRef.current;
      if (current && !isBufferDirty()) {
        const movedDest = movedMap.get(current.path);
        if (movedDest) {
          await openNote(movedDest, { forceReload: true });
        } else if (editedPaths.has(current.path)) {
          await openNote(current.path, { forceReload: true });
        }
      }
    },
    [refreshProposals, refreshTree, isBufferDirty, openNote, splitPath],
  );

  const handleRejectProposal = useCallback(
    async (id: string, reason?: string) => {
      await coreClient.rejectProposal(id, reason);
      await refreshProposals();
    },
    [refreshProposals],
  );

  const handleSaveSpaceMeta = useCallback(
    async (req: UpsertSpaceReq): Promise<ProjectManifest> => {
      const saved = await coreClient.upsertSpace(req);
      setSelectedProjectId(saved.id);
      setEditingSpaceId(saved.id);
      setEditingTargetFolder(null);
      await refreshProjects();
      if (saved.id === activeProjectIdRef.current) {
        await refreshGitSummaries(saved);
      }
      void refreshTree(false);
      return saved;
    },
    [refreshProjects, refreshGitSummaries, refreshTree],
  );

  const handleBindRepo = useCallback(
    async (req: BindRepoReq): Promise<ProjectManifest> => {
      const saved = await coreClient.bindRepo(req);
      setSelectedProjectId(saved.id);
      setEditingSpaceId(saved.id);
      await refreshProjects();
      if (saved.id === activeProjectIdRef.current) {
        await refreshGitSummaries(saved);
      }
      void refreshTree(false);
      return saved;
    },
    [refreshProjects, refreshGitSummaries, refreshTree],
  );

  const handleUnbindRepo = useCallback(
    async (spaceId: string, repoId: string): Promise<ProjectManifest> => {
      const saved = await coreClient.unbindRepo(spaceId, repoId);
      await refreshProjects();
      if (saved.id === activeProjectIdRef.current) {
        await refreshGitSummaries(saved);
      }
      void refreshTree(false);
      return saved;
    },
    [refreshProjects, refreshGitSummaries, refreshTree],
  );

  const handleSetEmbeddedCodeDir = useCallback(
    async (
      spaceId: string,
      relDir: string,
      enabled: boolean,
    ): Promise<ProjectManifest> => {
      const saved = await coreClient.setEmbeddedCodeDir(spaceId, relDir, enabled);
      await refreshProjects();
      if (saved.id === activeProjectIdRef.current) {
        await refreshGitSummaries(saved);
      }
      void refreshTree(false);
      return saved;
    },
    [refreshProjects, refreshGitSummaries, refreshTree],
  );

  const handleToggleRepoEgress = useCallback(
    async (project: ProjectManifest, repo: RepoManifest, nextAllow: boolean) => {
      setTogglingRepoId(repo.id);
      try {
        const updated = await coreClient.bindRepo({
          space_id: project.id,
          repo_id: repo.id,
          kind: repo.kind,
          path: repo.path,
          label: repo.label ?? null,
          allow_source_egress: nextAllow,
          focus_paths: repo.focus_paths ?? [],
        });
        await refreshProjects();
        if (updated.id === activeProjectIdRef.current) {
          await refreshGitSummaries(updated);
        }
      } catch (err) {
        setErrorBanner(err instanceof Error ? err.message : '更新出站策略失败');
      } finally {
        setTogglingRepoId(null);
      }
    },
    [refreshProjects, refreshGitSummaries],
  );

  const openSpaceSheetForEntry = useCallback(
    (entry: TreeEntry, currentSpace: ProjectManifest | null) => {
      setEditingSpaceId(currentSpace?.id ?? null);
      setEditingTargetFolder(currentSpace ? null : { path: entry.path, name: entry.name });
      setSpaceSheetOpen(true);
    },
    [],
  );

  const handleToggleSpace = useCallback(
    async (entry: TreeEntry, currentSpace: ProjectManifest | null) => {
      try {
        if (currentSpace) {
          await coreClient.removeSpace(currentSpace.id);
          if (selectedProjectId === currentSpace.id) {
            setSelectedProjectId(null);
          }
        } else {
          const created = await coreClient.upsertSpace({
            vault_dir: entry.path,
            display_name: entry.name,
            sleep_enabled: true,
          });
          setSelectedProjectId(created.id);
        }
        await refreshProjects();
      } catch (err) {
        setErrorBanner(err instanceof Error ? err.message : '更新特殊文件夹失败');
      }
    },
    [refreshProjects, selectedProjectId],
  );

  const handleBackfillSleep = useCallback(
    async (space: ProjectManifest) => {
      try {
        setErrorBanner(null);
        setNoticeBanner(`正在全量回扫空间「${space.display_name}」…`);
        const report = await coreClient.backfillSpaceSleep(space.id, false);
        await refreshProposals();
        setNoticeBanner(
          report.created_proposals.length > 0
            ? `已回扫「${space.display_name}」（${report.scanned_files.length} 篇），新提案 ${report.created_proposals.length} 条`
            : `已回扫「${space.display_name}」（${report.scanned_files.length} 篇）：${report.summary}`,
        );
      } catch (err) {
        setErrorBanner(err instanceof Error ? err.message : '全量沉淀回扫失败');
      }
    },
    [refreshProposals],
  );

  const handleRemoveSpaceById = useCallback(
    async (spaceId: string) => {
      try {
        await coreClient.removeSpace(spaceId);
        if (selectedProjectId === spaceId) {
          setSelectedProjectId(null);
        }
        await refreshProjects();
      } catch (err) {
        setErrorBanner(err instanceof Error ? err.message : '取消特殊文件夹失败');
      }
    },
    [refreshProjects, selectedProjectId],
  );

  const openCreateDialog = useCallback(
    (kind: 'new_note' | 'new_folder' | 'new_file', parentDir: string) => {
      setFileDialogError(null);
      setFileDialog({ kind, parentDir });
    },
    [],
  );

  const handleSubmitCreate = useCallback(
    async (
      kind: 'new_note' | 'new_folder' | 'new_file',
      parentDir: string,
      rawName: string,
    ) => {
      const cleanName = rawName.trim().replace(/^\/+|\/+$/g, '');
      if (!cleanName || cleanName === '.' || cleanName.includes('..')) {
        setFileDialogError('名称无效，请勿包含 .. 或留空');
        return;
      }
      let finalName = cleanName;
      if (kind === 'new_note' && !/\.(md|markdown)$/i.test(finalName)) {
        finalName = `${finalName}.md`;
      }
      const relPath = parentDir ? `${parentDir}/${finalName}` : finalName;

      setFileDialogBusy(true);
      setFileDialogError(null);
      try {
        if (kind === 'new_folder') {
          await coreClient.createFolder(relPath);
          setFileDialog(null);
          await refreshTree(false);
          setNoticeBanner(`已新建文件夹：${relPath}`);
        } else {
          const title = finalName.replace(/\.(md|markdown)$/i, '');
          const initialContent =
            kind === 'new_note'
              ? `# ${title}\n\n`
              : finalName.toLowerCase().endsWith('.json')
                ? '{\n  \n}\n'
                : '';
          const doc = await coreClient.createFileHuman(relPath, initialContent);
          setFileDialog(null);
          await refreshTree(false);
          setRefreshLinksTick((t) => t + 1);
          setGlossaryViewOpen(false);
          await openNote(doc.path, { forceReload: true });
        }
      } catch (err) {
        setFileDialogError(err instanceof Error ? err.message : '创建失败');
      } finally {
        setFileDialogBusy(false);
      }
    },
    [refreshTree, openNote],
  );

  const handleRenameOrMove = useCallback(
    async (fromPath: string, toPath: string): Promise<string | null> => {
      if (fromPath === toPath) return null;
      try {
        // Flush any dirty edit on the active note before moving it (or its parent folder).
        if (activeDocRef.current && isSameOrChildPath(activeDocRef.current.path, fromPath)) {
          while (inFlightSaveRef.current?.epoch === docEpochRef.current || isBufferDirty()) {
            const ok = await handleSave();
            if (!ok) return '当前笔记尚未保存成功，已取消移动';
          }
        }

        setErrorBanner(null);
        const res = await coreClient.renameOrMove(fromPath, toPath);

        setTabs((prev) => prev.map((p) => remapMovedPath(p, res.from, res.to)));
        if (splitPath && isSameOrChildPath(splitPath, res.from)) {
          setSplitPath(remapMovedPath(splitPath, res.from, res.to));
        }
        const remappedPdfPath =
          activePdfPath && isSameOrChildPath(activePdfPath, res.from)
            ? remapMovedPath(activePdfPath, res.from, res.to)
            : null;
        if (remappedPdfPath) {
          setActivePdfPath(isPdfPath(remappedPdfPath) ? remappedPdfPath : null);
        }
        const remappedBinaryPath =
          activeBinaryPath && isSameOrChildPath(activeBinaryPath, res.from)
            ? remapMovedPath(activeBinaryPath, res.from, res.to)
            : null;
        if (remappedBinaryPath) {
          setActiveBinaryPath(isBinaryPath(remappedBinaryPath) ? remappedBinaryPath : null);
        }
        if (activePath && isSameOrChildPath(activePath, res.from)) {
          setActivePath(remapMovedPath(activePath, res.from, res.to));
        }
        try {
          const lastNote = window.sessionStorage.getItem('knote.last_note');
          if (lastNote && isSameOrChildPath(lastNote, res.from)) {
            window.sessionStorage.setItem(
              'knote.last_note',
              remapMovedPath(lastNote, res.from, res.to),
            );
          }
        } catch {
          // Ignore storage error.
        }

        await refreshTree(false);
        await refreshProjects();
        setRefreshLinksTick((t) => t + 1);

        const current = activeDocRef.current;
        if (current && isSameOrChildPath(current.path, res.from)) {
          const nextPath = remapMovedPath(current.path, res.from, res.to);
          await openNote(nextPath, { forceReload: true });
        } else if (remappedBinaryPath && !isBinaryPath(remappedBinaryPath)) {
          await openNote(remappedBinaryPath, { forceReload: true, skipDirtyCheck: true });
        } else if (remappedPdfPath && !isPdfPath(remappedPdfPath)) {
          await openNote(remappedPdfPath, { forceReload: true, skipDirtyCheck: true });
        } else if (current && res.relinked_files.includes(current.path) && !isBufferDirty()) {
          await openNote(current.path, { forceReload: true });
        }

        if (res.warnings.length > 0) {
          setNoticeBanner(res.warnings.map((w) => w.message).join('；'));
        } else if (res.relinked_files.length > 0) {
          setNoticeBanner(
            `已移动至 ${res.to}，并自动更新 ${res.relinked_files.length} 处双链引用`,
          );
        } else {
          setNoticeBanner(`已重命名 / 移动至 ${res.to}`);
        }
        return null;
      } catch (err) {
        const msg = err instanceof Error ? err.message : '移动或重命名失败';
        setErrorBanner(msg);
        return msg;
      }
    },
    [
      handleSave,
      isBufferDirty,
      splitPath,
      activePdfPath,
      activeBinaryPath,
      activePath,
      refreshTree,
      refreshProjects,
      openNote,
    ],
  );

  const handleCheckForUpdate = useCallback(
    async (opts?: { silent?: boolean }) => {
      if (updaterBusyRef.current) return;
      const silent = opts?.silent ?? false;
      updaterBusyRef.current = true;
      if (!silent) {
        setUpdaterState('checking');
        setUpdateError(null);
      }
      try {
        const res = await checkForAppUpdate();
        if (res.status === 'unsupported') {
          if (!silent) setUpdaterState('unsupported');
          return;
        }
        if (res.status === 'up_to_date') {
          await pendingUpdateHandleRef.current?.close?.().catch(() => {});
          pendingUpdateHandleRef.current = null;
          setPendingUpdate(null);
          setUpdateProgress(null);
          if (!silent) setUpdaterState('up_to_date');
          return;
        }
        if (pendingUpdateHandleRef.current && pendingUpdateHandleRef.current !== res.handle) {
          await pendingUpdateHandleRef.current.close?.().catch(() => {});
        }
        pendingUpdateHandleRef.current = res.handle;
        setPendingUpdate(res.handle.meta);
        setUpdateProgress(null);
        setUpdateError(null);
        setUpdaterState('available');
      } catch (err) {
        if (!silent) {
          setUpdaterState('error');
          setUpdateError(err instanceof Error ? err.message : '检查更新失败，请稍后重试');
        }
      } finally {
        updaterBusyRef.current = false;
      }
    },
    [],
  );

  const handleInstallUpdate = useCallback(async () => {
    const handle = pendingUpdateHandleRef.current;
    if (!handle || updaterBusyRef.current) return;
    if (recordingStateRef.current !== 'idle') {
      setUpdateError('录音进行中，请先停止录音后再更新');
      return;
    }
    updaterBusyRef.current = true;
    setUpdateError(null);
    setUpdaterState(handle.downloaded ? 'installing' : 'downloading');
    if (!handle.downloaded) {
      setUpdateProgress({ downloadedBytes: 0, totalBytes: null, percent: null });
    }
    try {
      await installAppUpdate(
        handle,
        (progress) => {
          setUpdateProgress(progress);
          if (progress.percent === 100) {
            setUpdaterState('installing');
          }
        },
        async () => {
          if (recordingStateRef.current !== 'idle') {
            return '录音进行中，请先停止录音后再更新';
          }
          if (saveBadgeRef.current === 'conflict') {
            return '当前笔记存在未解决的保存冲突，请先处理后再更新';
          }
          if (activeDocRef.current?.in_embedded_repo && isBufferDirty()) {
            return '本地代码仓文件有未保存更改，请先手动 ⌘S 保存后再更新';
          }
          while (
            activeDocRef.current &&
            (inFlightSaveRef.current?.epoch === docEpochRef.current || isBufferDirty())
          ) {
            const ok = await handleSave();
            if (!ok) return '当前笔记保存失败，已取消更新';
          }
          return null;
        },
      );
      setUpdaterState('idle');
    } catch (err) {
      setUpdaterState('error');
      setUpdateError(err instanceof Error ? err.message : '下载或安装更新失败');
    } finally {
      updaterBusyRef.current = false;
    }
  }, [handleSave, isBufferDirty]);

  const handleDismissUpdateBanner = useCallback((version: string) => {
    setDismissedUpdateVersion(version);
    try {
      window.sessionStorage.setItem('knote.dismissed_update_version', version);
    } catch {
      // Ignore storage error.
    }
  }, []);

  useEffect(() => {
    if (!prefs.autoCheckUpdates || !isUpdaterSupported()) return;
    const delayMs =
      typeof window !== 'undefined' && window.__KNOTE_UPDATER_MOCK__ ? 120 : 3000;
    const timer = window.setTimeout(() => {
      void handleCheckForUpdate({ silent: true });
    }, delayMs);
    return () => window.clearTimeout(timer);
  }, [prefs.autoCheckUpdates, handleCheckForUpdate]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let unlisten: (() => void) | null = null;
    let disposed = false;
    void import('@tauri-apps/api/event')
      .then(({ listen }) =>
        listen('knote://open-update-check', () => {
          setSettingsSectionReq({ section: 'general', seq: Date.now() });
          setSettingsOpen(true);
          void handleCheckForUpdate({ silent: false });
        }),
      )
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {
        // Ignore event registration failure outside Tauri.
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [handleCheckForUpdate]);

  const handleMoveEntry = useCallback(
    (sourcePath: string, targetDir: string) => {
      const name = sourcePath.split('/').pop() ?? sourcePath;
      const destPath = targetDir ? `${targetDir}/${name}` : name;
      void handleRenameOrMove(sourcePath, destPath);
    },
    [handleRenameOrMove],
  );

  const handleRequestMove = useCallback((entry: TreeEntry) => {
    setFileDialogError(null);
    setFileDialog({ kind: 'move_entry', entry });
  }, []);

  const handleSubmitMove = useCallback(
    async (entry: TreeEntry, targetDir: string) => {
      const destPath = targetDir ? `${targetDir}/${entry.name}` : entry.name;
      setFileDialogBusy(true);
      setFileDialogError(null);
      try {
        const errMsg = await handleRenameOrMove(entry.path, destPath);
        if (errMsg) {
          setFileDialogError(errMsg);
        } else {
          setFileDialog(null);
        }
      } finally {
        setFileDialogBusy(false);
      }
    },
    [handleRenameOrMove],
  );

  const handleRenameActiveTitle = useCallback(
    (nextTitle: string) => {
      const doc = activeDocRef.current;
      if (!doc) return;
      const trimmed = nextTitle.trim();
      if (!trimmed || /[\\/]/.test(trimmed)) return;
      const parent = parentDirOf(doc.path);
      const oldName = doc.path.split('/').pop() ?? doc.path;
      const mdExtMatch = oldName.match(/\.(md|markdown)$/i);
      const finalName =
        mdExtMatch && !/\.(md|markdown)$/i.test(trimmed)
          ? `${trimmed}${mdExtMatch[0]}`
          : trimmed;
      const nextPath = parent ? `${parent}/${finalName}` : finalName;
      if (nextPath !== doc.path) {
        void handleRenameOrMove(doc.path, nextPath);
      }
    },
    [handleRenameOrMove],
  );

  const handleRequestTrash = useCallback(
    (entry: TreeEntry) => {
      const affectedSpaces = projects.filter((p) => isSameOrChildPath(p.vault_dir, entry.path));
      setFileDialogError(null);
      setFileDialog({ kind: 'trash_confirm', entry, affectedSpaces });
    },
    [projects],
  );

  const handleConfirmTrash = useCallback(
    async (entry: TreeEntry) => {
      setFileDialogBusy(true);
      setFileDialogError(null);
      try {
        const res = await coreClient.trashItem(entry.path);
        setFileDialog(null);

        const nextTabs = tabs.filter((p) => !isSameOrChildPath(p, res.path));
        setTabs(nextTabs);
        if (splitPath && isSameOrChildPath(splitPath, res.path)) {
          setSplitPath(null);
        }
        if (selectedProjectId && res.removed_spaces.includes(selectedProjectId)) {
          setSelectedProjectId(null);
        }

        const activeWasTrashed = activePath !== null && isSameOrChildPath(activePath, res.path);
        if (activeWasTrashed) {
          docEpochRef.current += 1;
          inFlightSaveRef.current = null;
          setSaving(false);
          activeDocRef.current = null;
          draftRef.current = '';
          setActiveDoc(null);
          setActivePdfPath(null);
          setActiveBinaryPath(null);
          setBinaryNotice(null);
          setActivePath(null);
          setDraft('');
          setSaveBadge('idle');
          setConflictMessage(null);
          const fallback = nextTabs[nextTabs.length - 1] ?? null;
          if (fallback) {
            void openNote(fallback, { forceReload: true });
          }
        }

        await refreshTree(false);
        await refreshProjects();
        setRefreshLinksTick((t) => t + 1);
        setNoticeBanner(
          res.removed_spaces.length > 0
            ? `已移入废纸篓，并清理 ${res.removed_spaces.length} 个沉淀空间配置`
            : `已移入废纸篓：${res.path}`,
        );
      } catch (err) {
        setFileDialogError(err instanceof Error ? err.message : '移入废纸篓失败');
      } finally {
        setFileDialogBusy(false);
      }
    },
    [tabs, splitPath, selectedProjectId, activePath, openNote, refreshTree, refreshProjects],
  );

  const handleCopyText = useCallback(async (text: string, label: string) => {
    try {
      await navigator.clipboard?.writeText(text);
    } catch {
      // Clipboard API may be unavailable in restricted contexts; still surface copied value.
    }
    setNoticeBanner(`已复制${label}：${text}`);
  }, []);

  const handleCopyWikilink = useCallback(
    (entry: TreeEntry) => {
      const target = entry.path.replace(/\.(md|markdown)$/i, '');
      void handleCopyText(`[[${target}]]`, '双链');
    },
    [handleCopyText],
  );

  const handleRevealInFinder = useCallback(async (path: string, fromBinaryCard = false) => {
    try {
      await coreClient.revealInFinder(path);
    } catch (err) {
      const msg = err instanceof Error ? err.message : '在 Finder 中显示失败';
      if (err instanceof CoreApiError && err.code === 'desktop_only') {
        if (fromBinaryCard) {
          setBinaryNotice(msg);
        } else {
          setNoticeBanner(msg);
        }
      } else {
        setErrorBanner(msg);
      }
    }
  }, []);

  const handleOpenExternal = useCallback(async (path: string, fromBinaryCard = false) => {
    try {
      await coreClient.openExternal(path);
    } catch (err) {
      const msg = err instanceof Error ? err.message : '用系统默认应用打开失败';
      if (err instanceof CoreApiError && err.code === 'desktop_only') {
        if (fromBinaryCard) {
          setBinaryNotice(msg);
        } else {
          setNoticeBanner(msg);
        }
      } else {
        setErrorBanner(msg);
      }
    }
  }, []);

  const vaultDirOptions = useMemo(
    () => collectAllowedCaptureDirs(entries, projects),
    [entries, projects],
  );
  const captureCurrentDir = useMemo(
    () => resolveCaptureCurrentDir(activeDoc, vaultDirOptions),
    [activeDoc, vaultDirOptions],
  );

  const revealFolderInSidebar = useCallback(
    (dirPath: string) => {
      if (!dirPath) return;
      if (sidebarCollapsed) {
        leftPanelRef.current?.expand();
      }
      setRevealedDir({ path: dirPath, seq: Date.now() });
      setEllipsisMenuOpen(false);
    },
    [sidebarCollapsed, leftPanelRef],
  );

  const breadcrumbParts = glossaryViewOpen
    ? ['术语纠偏表']
    : currentDisplayPath
      ? currentDisplayPath.split('/')
      : [];
  const breadcrumbItems = useMemo(
    () => (glossaryViewOpen ? [] : collapseBreadcrumbSegments(breadcrumbParts)),
    [glossaryViewOpen, breadcrumbParts],
  );

  return (
    <div className="knote-shell">
      <Group
        orientation="horizontal"
        id="knote-workbench-v2"
        className="knote-panel-group"
        defaultLayout={defaultLayout}
        onLayoutChanged={onLayoutChanged}
        resizeTargetMinimumSize={{ coarse: 20, fine: 10 }}
      >
        <Panel
          id="sidebar"
          panelRef={leftPanelRef}
          defaultSize="260px"
          minSize="180px"
          maxSize="420px"
          collapsedSize="0px"
          collapsible
          groupResizeBehavior="preserve-pixel-size"
          className="knote-panel-sidebar"
          onResize={(panelSize) => {
            setSidebarCollapsed(panelSize.inPixels <= 1);
          }}
        >
          <Sidebar
            vaultName={vaultName}
            vaultId={vaultId}
            vaultRoot={vaultRoot}
            recentVaults={recentVaults}
            inboxDir={vaultSettings.inbox_dir}
            protectedPaths={vaultSettings.protected_paths}
            recordingActive={recordingState !== 'idle'}
            entries={entries}
            projects={projects}
            activePath={glossaryViewOpen ? null : currentDisplayPath}
            activeProjectId={activeProject?.id ?? null}
            glossaryOpen={glossaryViewOpen}
            dirtyPaths={dirtyPaths}
            connected={connected}
            loading={loadingTree}
            collapsed={sidebarCollapsed}
            theme={theme}
            revealedDir={revealedDir}
            onToggleTheme={() =>
              setPrefs((prev) => ({
                ...prev,
                theme: resolveEffectiveTheme(prev.theme, systemPrefersDark) === 'light' ? 'dark' : 'light',
              }))
            }
            onOpenSettings={() => setSettingsOpen(true)}
            onSwitchVault={handleSwitchVault}
            onPickOtherVault={handlePickOtherVault}
            onSelectNote={(path, opts) => {
              setGlossaryViewOpen(false);
              void openNote(path, opts);
            }}
            onSelectProject={(projectId) => setSelectedProjectId(projectId)}
            onToggleSpace={(entry, currentSpace) => void handleToggleSpace(entry, currentSpace)}
            onRemoveSpaceById={(spaceId) => void handleRemoveSpaceById(spaceId)}
            onBindRepo={openSpaceSheetForEntry}
            onBackfillSleep={(space) => void handleBackfillSleep(space)}
            onToggleEmbeddedCodeDir={(space, entry, enabled) => {
              void handleSetEmbeddedCodeDir(space.id, entry.path, enabled).catch((err) => {
                setErrorBanner(err instanceof Error ? err.message : '更新本地代码目录失败');
              });
            }}
            onToggleInbox={handleToggleInbox}
            onToggleProtected={handleToggleProtected}
            onOpenGlossary={() => setGlossaryViewOpen(true)}
            onRefresh={() => void refreshTree(false)}
            onCollapse={toggleLeftSidebar}
            onNewNote={(dir) => openCreateDialog('new_note', dir)}
            onNewFolder={(dir) => openCreateDialog('new_folder', dir)}
            onNewFile={(dir) => openCreateDialog('new_file', dir)}
            onRenameEntry={(from, to) => void handleRenameOrMove(from, to)}
            onMoveEntry={handleMoveEntry}
            onRequestMove={handleRequestMove}
            onCopyPath={(p) => void handleCopyText(p, '路径')}
            onCopyWikilink={handleCopyWikilink}
            onRevealInFinder={(p) => void handleRevealInFinder(p)}
            onOpenExternal={(p) => void handleOpenExternal(p)}
            onRequestTrash={handleRequestTrash}
          />
        </Panel>

        <Separator
          id="sep-left"
          className="knote-resize-handle"
          data-testid="resize-handle-left"
          aria-label="调整左侧文件树宽度"
        />

        <Panel
          id="main"
          minSize="360px"
          className="knote-panel-main"
        >
          <main className="knote-main">
        <header className="knote-toolbar" data-tauri-drag-region>
          <div
            data-tauri-drag-region
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: 8,
              minWidth: 0,
              overflow: 'hidden',
              paddingLeft: sidebarCollapsed && isTauriRuntime() ? 68 : 0,
            }}
          >
            {sidebarCollapsed && (
              <button
                type="button"
                className="knote-btn knote-btn-icon"
                title="展开侧栏 (⌘B)"
                aria-label="展开侧栏"
                onClick={toggleLeftSidebar}
              >
                <PanelLeftOpen size={15} strokeWidth={1.75} />
              </button>
            )}

            <div
              data-testid="breadcrumb"
              className="knote-breadcrumb"
              data-tauri-drag-region
            >
              {glossaryViewOpen ? (
                <span className="knote-breadcrumb-current" data-tauri-drag-region>术语纠偏表</span>
              ) : breadcrumbItems.length === 0 ? (
                <span data-tauri-drag-region>工作台</span>
              ) : (
                breadcrumbItems.map((item, idx) => (
                  <span key={`${item.kind}-${idx}`} className="knote-breadcrumb-node" data-tauri-drag-region>
                    {idx > 0 && <span className="knote-breadcrumb-sep" data-tauri-drag-region>/</span>}
                    {item.kind === 'ellipsis' ? (
                      <div className="knote-breadcrumb-ellipsis-wrap" ref={ellipsisRef}>
                        <button
                          type="button"
                          className="knote-breadcrumb-ellipsis"
                          data-testid="breadcrumb-ellipsis"
                          title="展开中间路径"
                          aria-expanded={ellipsisMenuOpen}
                          onClick={() => setEllipsisMenuOpen((prev) => !prev)}
                        >
                          …
                        </button>
                        {ellipsisMenuOpen && (
                          <div className="knote-breadcrumb-menu" role="menu">
                            {item.hiddenPaths.map((hp) => (
                              <button
                                key={hp}
                                type="button"
                                role="menuitem"
                                className="knote-breadcrumb-menu-item"
                                onClick={() => revealFolderInSidebar(hp)}
                              >
                                {hp.split('/').pop()}
                              </button>
                            ))}
                          </div>
                        )}
                      </div>
                    ) : item.isDir ? (
                      <button
                        type="button"
                        className="knote-breadcrumb-btn"
                        data-testid={`breadcrumb-dir-${item.fullPath}`}
                        title={`在侧栏定位：${item.fullPath}`}
                        onClick={() => revealFolderInSidebar(item.fullPath)}
                      >
                        {item.label}
                      </button>
                    ) : (
                      <span className="knote-breadcrumb-current" data-tauri-drag-region>{item.label}</span>
                    )}
                  </span>
                ))
              )}
              {isDirty && (
                <span
                  data-testid="dirty-indicator"
                  title={activeDoc?.in_embedded_repo ? '有未保存更改（本地代码仓需手动 ⌘S）' : '有未保存更改'}
                  className="knote-dirty-dot"
                />
              )}
            </div>
          </div>

          <div data-tauri-drag-region style={{ display: 'flex', alignItems: 'center', gap: 5, flexShrink: 0 }}>
            <button
              type="button"
              className="knote-btn knote-btn-surface"
              data-testid="palette-trigger"
              title="快速搜索与跳转 (⌘K / ⌘P)"
              onClick={() => setPaletteOpen(true)}
            >
              <Search size={13} strokeWidth={1.85} />
              <span>搜索</span>
              <span style={{ opacity: 0.65, fontSize: 11, fontFamily: 'var(--font-mono)' }}>⌘K</span>
            </button>

            <button
              type="button"
              className={`knote-btn knote-capture-trigger${recordingState === 'recording' ? ' is-recording' : ''}`}
              data-testid="capture-trigger"
              title="一键双轨录音或导入豆包转写稿"
              onClick={() => {
                setCaptureInitialTab('doubao');
                setCaptureOpen(true);
              }}
            >
              <Mic size={13} strokeWidth={2} />
              <span>{recordingState === 'recording' ? '录音中…' : '录音 / 导豆包'}</span>
            </button>

            <button
              type="button"
              className={`knote-btn knote-proposal-pill${pendingProposalsCount > 0 ? ' has-pending' : ''}`}
              data-testid="proposals-trigger"
              title="待审提案队列"
              aria-label={`提案队列（${pendingProposalsCount} 条待审）`}
              onClick={() => {
                setProposalsOpen((prev) => !prev);
                void refreshProposals();
              }}
            >
              <span aria-hidden="true">🌙</span>
              <span data-testid="proposals-badge" className="knote-proposal-badge-num">
                {pendingProposalsCount}
              </span>
            </button>

            {activeDoc && !activePdfPath && (
              <>
                <input
                  ref={fileInputRef}
                  type="file"
                  accept="image/*,application/pdf"
                  data-testid="attachment-file-input"
                  style={{ display: 'none' }}
                  onChange={(e) => {
                    const file = e.target.files?.[0];
                    if (file) attachmentTriggerRef.current?.(file);
                    e.target.value = '';
                  }}
                />
                <button
                  type="button"
                  className="knote-btn knote-btn-icon"
                  title="插入本地图片或 PDF 附件"
                  aria-label="插入附件"
                  onClick={() => fileInputRef.current?.click()}
                >
                  <Paperclip size={15} strokeWidth={1.75} />
                </button>
              </>
            )}

            <button
              type="button"
              className={`knote-btn knote-btn-icon${splitPath ? ' knote-btn-icon-active' : ''}`}
              data-testid="split-toggle"
              title={splitPath ? '关闭分屏' : '分屏对照当前笔记'}
              aria-label={splitPath ? '关闭分屏' : '开启分屏'}
              onClick={() => {
                if (splitPath) {
                  setSplitPath(null);
                } else if (currentDisplayPath) {
                  setSplitPath(currentDisplayPath);
                }
              }}
            >
              <Columns2 size={15} strokeWidth={1.75} />
            </button>

            <button
              type="button"
              className={`knote-save-indicator${
                saving
                  ? ' is-saving'
                  : saveBadge === 'conflict'
                    ? ' is-conflict'
                    : saveBadge === 'error'
                      ? ' is-error'
                      : isDirty
                        ? ' is-dirty'
                        : saveBadge === 'saved'
                          ? ' is-saved'
                          : ''
              }`}
              data-testid="save-button"
              disabled={!activeDoc || saving}
              title={
                activeDoc?.in_embedded_repo
                  ? '本地代码仓仅手动保存 (⌘S)'
                  : '保存当前文档 (⌘S)'
              }
              aria-label={
                saving
                  ? '正在保存'
                  : saveBadge === 'conflict'
                    ? '冲突未保存'
                    : isDirty
                      ? '有未保存更改，点击保存'
                      : saveBadge === 'saved'
                        ? '已保存'
                        : '保存'
              }
              onClick={() => void handleSave()}
            >
              {saving ? (
                <>
                  <Loader2 size={12} className="knote-spin" />
                  <span data-testid="save-status">保存中</span>
                </>
              ) : saveBadge === 'conflict' ? (
                <>
                  <AlertTriangle size={12} strokeWidth={2.2} />
                  <span data-testid="save-status">冲突未保存</span>
                </>
              ) : saveBadge === 'error' ? (
                <>
                  <span className="knote-save-dot is-error" aria-hidden="true" />
                  <span data-testid="save-status">保存失败</span>
                </>
              ) : isDirty ? (
                <>
                  <span className="knote-save-dot" aria-hidden="true" />
                  <span data-testid="save-status">
                    {activeDoc?.in_embedded_repo ? '手动保存' : '未保存'}
                  </span>
                </>
              ) : saveBadge === 'saved' ? (
                <>
                  <Check size={12} strokeWidth={2.5} />
                  <span data-testid="save-status">已保存</span>
                </>
              ) : (
                <Save size={14} strokeWidth={1.75} />
              )}
            </button>

            <button
              type="button"
              className={`knote-btn knote-btn-icon${rightRailOpen ? ' knote-btn-icon-active' : ''}`}
              data-testid="context-rail-toggle"
              title={rightRailOpen ? '收起右侧关联栏 (⌘\\)' : '展开右侧关联栏 (⌘\\)'}
              aria-label={rightRailOpen ? '收起右侧关联栏' : '展开右侧关联栏'}
              onClick={toggleRightRail}
            >
              {rightRailOpen ? (
                <PanelRightClose size={15} strokeWidth={1.75} />
              ) : (
                <PanelRightOpen size={15} strokeWidth={1.75} />
              )}
            </button>
          </div>
        </header>

        {tabs.length > 1 && (
          <div className="knote-tabs" role="tablist" aria-label="已打开文档">
            {tabs.map((path) => {
              const active = path === currentDisplayPath;
              const dirty = dirtyPaths.has(path);
              return (
                <div
                  key={path}
                  className="knote-tab"
                  data-active={active}
                  role="tab"
                  aria-selected={active}
                >
                  <button
                    type="button"
                    className="knote-tab-label"
                    onClick={() => void openNote(path)}
                    title={path}
                  >
                    {isPdfPath(path) ? (
                      <FileType size={12} style={{ color: 'var(--semantic-orange)', flexShrink: 0 }} />
                    ) : (
                      <FileText size={12} style={{ flexShrink: 0, opacity: active ? 1 : 0.7 }} />
                    )}
                    <span className="knote-ellipsis">{tabLabel(path)}</span>
                    {dirty && <span className="knote-tab-dot" aria-label="未保存" />}
                  </button>
                  <button
                    type="button"
                    className="knote-tab-close"
                    aria-label={`关闭 ${tabLabel(path)}`}
                    onClick={() => void closeTab(path)}
                  >
                    <X size={11} />
                  </button>
                </div>
              );
            })}
          </div>
        )}

        {errorBanner && (
          <div
            role="alert"
            data-testid="error-banner"
            style={{
              margin: '12px 24px 0',
              padding: '10px 14px',
              borderRadius: 12,
              background: 'rgba(255, 59, 48, 0.10)',
              border: '1px solid rgba(255, 59, 48, 0.25)',
              color: 'var(--text-primary)',
              fontSize: 13,
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'space-between',
              gap: 12,
            }}
          >
            <span>{errorBanner}</span>
            <button
              type="button"
              className="knote-btn knote-btn-icon"
              aria-label="关闭提示"
              onClick={() => setErrorBanner(null)}
            >
              <X size={13} />
            </button>
          </div>
        )}

        {pendingUpdate && dismissedUpdateVersion !== pendingUpdate.version && (
          <div
            role="status"
            data-testid="update-available-banner"
            className="knote-update-banner"
          >
            <div className="knote-update-banner-main">
              <ArrowUpCircle size={15} strokeWidth={2} style={{ color: 'var(--accent)', flexShrink: 0 }} />
              <span>
                发现新版本 <strong>v{pendingUpdate.version}</strong>
                {updaterState === 'downloading' && updateProgress?.percent !== null && updateProgress?.percent !== undefined
                  ? `（正在下载 ${updateProgress.percent}%…）`
                  : updaterState === 'installing'
                    ? '（正在安装并重启…）'
                    : ''}
              </span>
              {updateError && (
                <span
                  data-testid="update-banner-error"
                  style={{ color: 'var(--semantic-red)', fontSize: 12 }}
                >
                  · {updateError}
                </span>
              )}
            </div>
            <div className="knote-update-banner-actions">
              <button
                type="button"
                className="knote-btn knote-btn-surface"
                data-testid="update-banner-details-btn"
                style={{ padding: '4px 9px', fontSize: 12 }}
                onClick={() => {
                  setSettingsSectionReq({ section: 'general', seq: Date.now() });
                  setSettingsOpen(true);
                }}
              >
                查看详情
              </button>
              <button
                type="button"
                className="knote-btn knote-btn-primary"
                data-testid="update-banner-install-btn"
                style={{ padding: '4px 10px', fontSize: 12 }}
                disabled={
                  recordingState !== 'idle' ||
                  updaterState === 'downloading' ||
                  updaterState === 'installing'
                }
                onClick={() => void handleInstallUpdate()}
              >
                {updaterState === 'downloading'
                  ? '下载中…'
                  : updaterState === 'installing'
                    ? '安装中…'
                    : '立即更新'}
              </button>
              <button
                type="button"
                className="knote-btn knote-btn-icon"
                data-testid="update-banner-dismiss-btn"
                aria-label="稍后提醒"
                onClick={() => handleDismissUpdateBanner(pendingUpdate.version)}
              >
                <X size={13} />
              </button>
            </div>
          </div>
        )}

        {noticeBanner && (
          <div
            role="status"
            data-testid="notice-banner"
            className="knote-notice-banner"
          >
            <span>{noticeBanner}</span>
            <button
              type="button"
              className="knote-btn knote-btn-icon"
              aria-label="关闭提示"
              onClick={() => setNoticeBanner(null)}
            >
              <X size={13} />
            </button>
          </div>
        )}

        <div className={`knote-workspace-panes${splitPath && !glossaryViewOpen ? ' is-split' : ''}`}>
          <div className="knote-pane-primary">
            {glossaryViewOpen ? (
              <GlossaryView
                entries={glossaryEntries}
                glossarySha={glossarySha}
                projects={projects}
                onRefresh={() => void refreshGlossary()}
                onProposed={() => void refreshProposals()}
                onClose={() => setGlossaryViewOpen(false)}
              />
            ) : activePdfPath ? (
              <PdfViewer path={activePdfPath} />
            ) : activeBinaryPath ? (
              <BinaryFileView
                path={activeBinaryPath}
                sizeBytes={activeBinaryEntry?.size_bytes}
                modifiedMs={activeBinaryEntry?.modified_ms}
                notice={binaryNotice}
                onOpenExternal={(p) => void handleOpenExternal(p, true)}
                onRevealInFinder={(p) => void handleRevealInFinder(p, true)}
              />
            ) : !activeDoc ? (
              <WelcomePane
                vaultName={vaultName}
                entries={entries}
                spaceCount={projects.length}
                onOpenNote={(p) => {
                  setGlossaryViewOpen(false);
                  void openNote(p);
                }}
                onOpenSearch={() => setPaletteOpen(true)}
                onOpenCapture={() => {
                  setCaptureInitialTab('doubao');
                  setCaptureOpen(true);
                }}
              />
            ) : (
              <EditorPane
                ref={editorRef}
                doc={activeDoc}
                draft={draft}
                eol={eol}
                theme={theme}
                conflictMessage={conflictMessage}
                notes={noteEntries}
                showTechMeta={prefs.showTechMeta}
                onChangeDraft={(next) => {
                  draftRef.current = next;
                  setDraft(next);
                  if (saveBadgeRef.current === 'saved') {
                    saveBadgeRef.current = 'idle';
                    setSaveBadge('idle');
                  }
                  if (pendingNavRef.current) {
                    openSeqRef.current += 1;
                    pendingNavRef.current = false;
                  }
                }}
                onSave={() => void handleSave()}
                onReloadFromDisk={() => {
                  if (activeDoc) void openNote(activeDoc.path, { forceReload: true });
                }}
                onRenameTitle={handleRenameActiveTitle}
                onOpenTarget={(raw, opts) => void openTarget(raw, opts)}
                onAttachmentError={(msg) => setErrorBanner(msg)}
                onRegisterAttachmentTrigger={(fn) => {
                  attachmentTriggerRef.current = fn;
                }}
              />
            )}
          </div>

          {splitPath && !glossaryViewOpen && (
            <div className="knote-pane-secondary" data-testid="split-pane">
              <div className="knote-split-header">
                <span className="knote-ellipsis" style={{ fontSize: 12, fontWeight: 550 }}>
                  {tabLabel(splitPath)}
                </span>
                <div style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
                  {!isImagePath(splitPath) && (
                    <button
                      type="button"
                      className="knote-btn knote-btn-surface"
                      style={{ padding: '3px 8px', fontSize: 11.5 }}
                      onClick={() => {
                        const target = splitPath;
                        setSplitPath(null);
                        void openNote(target);
                      }}
                    >
                      设为主编辑
                    </button>
                  )}
                  <button
                    type="button"
                    className="knote-btn knote-btn-icon"
                    aria-label="关闭分屏"
                    onClick={() => setSplitPath(null)}
                  >
                    <X size={13} />
                  </button>
                </div>
              </div>
              {isPdfPath(splitPath) ? (
                <PdfViewer path={splitPath} />
              ) : isImagePath(splitPath) ? (
                <ImageViewer path={splitPath} />
              ) : (
                <EditorPane
                  doc={splitDoc}
                  draft={splitDoc ? normalizeText(splitDoc.content) : ''}
                  eol={splitDoc && splitDoc.content.includes('\r\n') ? '\r\n' : '\n'}
                  theme={theme}
                  conflictMessage={null}
                  notes={noteEntries}
                  readOnly
                  onChangeDraft={() => {}}
                  onSave={() => {}}
                  onReloadFromDisk={() => {}}
                  onOpenTarget={(raw, opts) => void openTarget(raw, opts)}
                  onAttachmentError={(msg) => setErrorBanner(msg)}
                />
              )}
            </div>
          )}
        </div>
      </main>
      </Panel>

      <Separator
        id="sep-right"
        className="knote-resize-handle"
        data-testid="resize-handle-right"
        aria-label="调整右侧关联栏宽度"
      />

      <Panel
        id="right-rail"
        panelRef={rightPanelRef}
        defaultSize="296px"
        minSize="220px"
        maxSize="480px"
        collapsedSize="0px"
        collapsible
        groupResizeBehavior="preserve-pixel-size"
        className="knote-panel-right-rail"
        onResize={(panelSize) => {
          setRightRailOpen(panelSize.inPixels > 1);
        }}
      >
        <RightContextRail
          open={rightRailOpen}
          vaultName={vaultName}
          vaultId={vaultId}
          entries={entries}
          projects={projects}
          activePath={glossaryViewOpen ? null : activeDoc?.path ?? activePdfPath}
          activeSha256={activeDoc?.sha256 ?? null}
          activeContent={activeDoc ? draft : ''}
          activeNoteProtected={activeContextProtected}
          activeNoteInEmbeddedRepo={activeContextInEmbeddedRepo}
          refreshLinksTick={refreshLinksTick}
          project={activeProject}
          gitSummaries={gitSummaries}
          loadingGit={loadingGit}
          togglingRepoId={togglingRepoId}
          onOpenNote={(path, opts) => {
            setGlossaryViewOpen(false);
            void openNote(path, opts);
          }}
          onJumpToLine={(line) => editorRef.current?.scrollToLine(line)}
          onOpenProjectSettings={(project) => {
            setEditingSpaceId(project?.id ?? null);
            setEditingTargetFolder(null);
            setSpaceSheetOpen(true);
          }}
          onToggleRepoEgress={(project, repo, nextAllow) =>
            void handleToggleRepoEgress(project, repo, nextAllow)
          }
          onOpenProposal={(proposalId) => {
            setFocusedProposalId(proposalId);
            setProposalsOpen(true);
            void refreshProposals();
          }}
          onOpenSettings={() => setSettingsOpen(true)}
          onProposalCreated={() => void refreshProposals()}
        />
      </Panel>
      </Group>

      <CommandPalette
        open={paletteOpen}
        notes={noteEntries}
        scopes={topScopes}
        onClose={() => setPaletteOpen(false)}
        onSelectPath={(path, opts) => void openNote(path, opts)}
      />

      <ProposalWorkbench
        open={proposalsOpen}
        proposals={proposals}
        pendingCount={pendingProposalsCount}
        loading={loadingProposals}
        initialSelectedId={focusedProposalId}
        onClose={() => {
          setProposalsOpen(false);
          setFocusedProposalId(null);
        }}
        onApprove={handleApproveProposal}
        onReject={handleRejectProposal}
        onOpenNote={(path) => void openNote(path)}
      />

      <SettingsModal
        open={settingsOpen}
        sectionRequest={settingsSectionReq}
        appVersion={appVersion}
        vaultName={vaultName}
        vaultRoot={vaultRoot}
        vaultId={vaultId}
        recentVaults={recentVaults}
        entries={entries}
        projects={projects}
        vaultSettings={vaultSettings}
        prefs={prefs}
        recordingStatus={recordingStatus}
        updaterState={updaterState}
        pendingUpdate={pendingUpdate}
        updateProgress={updateProgress}
        updateError={updateError}
        onCheckForUpdate={() => void handleCheckForUpdate({ silent: false })}
        onInstallUpdate={() => void handleInstallUpdate()}
        onClose={() => setSettingsOpen(false)}
        onUpdatePrefs={(patch) => setPrefs((prev) => ({ ...prev, ...patch }))}
        onUpdateVaultSettings={handleUpdateVaultSettings}
        onSwitchVault={handleSwitchVault}
        onPickOtherVault={handlePickOtherVault}
        onRefreshProjects={refreshProjects}
        onRefreshCaptureState={refreshCaptureState}
        onSleepRan={() => void refreshProposals()}
      />

      <SpaceSettingsSheet
        open={spaceSheetOpen}
        space={editingSpace}
        targetFolder={editingTargetFolder}
        onClose={() => setSpaceSheetOpen(false)}
        onSaveSpaceMeta={handleSaveSpaceMeta}
        onBindRepo={handleBindRepo}
        onUnbindRepo={handleUnbindRepo}
        onSetEmbeddedCodeDir={handleSetEmbeddedCodeDir}
      />

      <FileActionDialog
        dialog={fileDialog}
        vaultName={vaultName}
        entries={entries}
        busy={fileDialogBusy}
        error={fileDialogError}
        onClose={() => {
          if (!fileDialogBusy) setFileDialog(null);
        }}
        onSubmitCreate={(kind, dir, name) => void handleSubmitCreate(kind, dir, name)}
        onSubmitMove={(entry, targetDir) => void handleSubmitMove(entry, targetDir)}
        onConfirmTrash={(entry) => void handleConfirmTrash(entry)}
      />

      {pendingSwitch && (
        <div
          className="knote-modal-backdrop"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget && !pendingSwitchBusy) {
              setPendingSwitch(null);
            }
          }}
        >
          <div
            className="knote-file-dialog"
            role="alertdialog"
            aria-modal="true"
            data-testid="unsaved-switch-dialog"
          >
            <div className="knote-file-dialog-header">
              <div className="knote-file-dialog-title">
                <AlertTriangle size={15} strokeWidth={2} style={{ color: 'var(--semantic-orange)' }} />
                <span>
                  {pendingSwitch.reason === 'embedded'
                    ? '未保存的本地代码修改'
                    : '文件存在未解决的冲突'}
                </span>
              </div>
              <button
                type="button"
                className="knote-btn knote-btn-icon"
                aria-label="取消"
                disabled={pendingSwitchBusy}
                onClick={() => setPendingSwitch(null)}
              >
                <X size={14} />
              </button>
            </div>
            <p className="knote-file-dialog-desc">
              {pendingSwitch.reason === 'embedded'
                ? `「${pendingSwitch.label}」位于本地代码仓，自动保存已关闭。切换前如何处理未保存修改？`
                : `「${pendingSwitch.label}」已在磁盘外部变更，自动保存已暂停。切换前请决定放弃本地未保存更改或留在本页重载。`}
            </p>
            <div className="knote-file-dialog-footer">
              <button
                type="button"
                className="knote-btn knote-btn-surface"
                data-testid="unsaved-cancel-switch-btn"
                disabled={pendingSwitchBusy}
                onClick={() => setPendingSwitch(null)}
              >
                取消
              </button>
              <button
                type="button"
                className="knote-btn knote-btn-danger"
                data-testid="unsaved-discard-switch-btn"
                disabled={pendingSwitchBusy}
                onClick={() => void handlePendingSwitchDiscard()}
              >
                放弃修改
              </button>
              {pendingSwitch.reason === 'embedded' && (
                <button
                  type="button"
                  className="knote-btn knote-btn-primary"
                  data-testid="unsaved-save-switch-btn"
                  disabled={pendingSwitchBusy}
                  onClick={() => void handlePendingSwitchSave()}
                >
                  {pendingSwitchBusy ? '保存中…' : '保存并切换'}
                </button>
              )}
            </div>
          </div>
        </div>
      )}

      <CaptureModal
        open={captureOpen}
        initialTab={captureInitialTab}
        projects={projects}
        defaultProjectId={
          activeProject && activeProject.dir_status !== 'missing'
            ? activeProject.vault_dir
            : null
        }
        currentDir={captureCurrentDir}
        inboxDir={vaultSettings.inbox_dir}
        vaultDirs={vaultDirOptions}
        recordingState={recordingState}
        recordingStatus={recordingStatus}
        jobs={captureJobs}
        onClose={() => setCaptureOpen(false)}
        onImported={handleTranscriptImported}
        onRecordingStarted={(session) => {
          setRecordingSession(session);
          setRecordingState('recording');
          setRecElapsedSec(0);
        }}
        onStopRecording={handleStopRecording}
        onRefreshCaptureState={refreshCaptureState}
        onOpenNote={(path) => {
          setGlossaryViewOpen(false);
          void openNote(path);
        }}
      />

      <RecordingPill
        state={recordingState}
        session={recordingSession}
        elapsedSec={recElapsedSec}
        micDb={recMicDb}
        sysDb={recSysDb}
        stopping={stoppingRec}
        onStop={() => void handleStopRecording()}
      />
    </div>
  );
}
