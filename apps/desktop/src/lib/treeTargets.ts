export interface TreeTargetNode {
  path: string;
  name: string;
  kind: 'dir' | 'file';
  children?: TreeTargetNode[];
}

export function normRelKey(s: string): string {
  return s
    .replace(/\\/g, '/')
    .split('/')
    .filter((seg) => seg.length > 0 && seg !== '.')
    .map((seg) => seg.normalize('NFC').toLowerCase())
    .join('/');
}

export function parentDirOf(relPath: string): string {
  const normalized = relPath.replace(/\\/g, '/').replace(/^\/+|\/+$/g, '');
  const idx = normalized.lastIndexOf('/');
  return idx === -1 ? '' : normalized.slice(0, idx);
}

export function hasParentDir(relPath: string): boolean {
  return parentDirOf(relPath).length > 0;
}

export function canDropIntoDir(
  sourcePath: string | null,
  targetDir: string,
): boolean {
  if (!sourcePath) return false;
  const normSrc = normRelKey(sourcePath);
  const normTarget = normRelKey(targetDir);
  const normSrcParent = normRelKey(parentDirOf(sourcePath));
  if (!normSrc) return false;
  if (normTarget === normSrc) return false;
  if (normTarget && normTarget.startsWith(`${normSrc}/`)) return false;
  if (normTarget === normSrcParent) return false;
  return true;
}

export function collectVisibleDirs(entries: readonly TreeTargetNode[]): string[] {
  const out: string[] = [];
  const walk = (list: readonly TreeTargetNode[]) => {
    for (const entry of list) {
      if (entry.kind !== 'dir') continue;
      if (entry.name === '.agent-kb' || normRelKey(entry.path) === '.agent-kb') {
        continue;
      }
      out.push(entry.path);
      if (entry.children && entry.children.length > 0) {
        walk(entry.children);
      }
    }
  };
  walk(entries);
  return out;
}

export function collectCreateTargetDirs(
  entries: readonly TreeTargetNode[],
): string[] {
  return ['', ...collectVisibleDirs(entries)];
}

export function collectMoveTargetDirs(
  entries: readonly TreeTargetNode[],
  sourcePath: string,
): string[] {
  return collectCreateTargetDirs(entries).filter((dir) =>
    canDropIntoDir(sourcePath, dir),
  );
}
