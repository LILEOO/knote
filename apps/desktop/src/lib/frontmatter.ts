import { parseDocument } from 'yaml';

export interface ParsedFrontmatterResult {
  hasFrontmatter: boolean;
  valid: boolean;
  raw: string;
  body: string;
  data: Record<string, unknown>;
  error: string | null;
  endOffset: number;
}

export const FRONTMATTER_RE = /^(?:\uFEFF)?---(?:\r?\n)([\s\S]*?)(?:\r?\n)---(?:\r?\n|$)/;

export function parseFrontmatterDraft(draft: string): ParsedFrontmatterResult {
  const normalized = draft.replace(/\r\n/g, '\n');
  const match = FRONTMATTER_RE.exec(normalized);
  if (!match) {
    return {
      hasFrontmatter: false,
      valid: true,
      raw: '',
      body: normalized,
      data: {},
      error: null,
      endOffset: 0,
    };
  }
  const raw = match[1];
  const endOffset = match[0].length;
  const body = normalized.slice(endOffset);
  if (!raw.trim()) {
    return { hasFrontmatter: true, valid: true, raw, body, data: {}, error: null, endOffset };
  }
  try {
    const doc = parseDocument(raw);
    if (doc.errors.length > 0) {
      return {
        hasFrontmatter: true,
        valid: false,
        raw,
        body,
        data: {},
        error: doc.errors[0].message,
        endOffset,
      };
    }
    const val = doc.toJS();
    if (val === null || typeof val !== 'object' || Array.isArray(val)) {
      return {
        hasFrontmatter: true,
        valid: false,
        raw,
        body,
        data: {},
        error: 'Frontmatter 必须是 YAML 键值对对象',
        endOffset,
      };
    }
    return {
      hasFrontmatter: true,
      valid: true,
      raw,
      body,
      data: val as Record<string, unknown>,
      error: null,
      endOffset,
    };
  } catch (err) {
    return {
      hasFrontmatter: true,
      valid: false,
      raw,
      body,
      data: {},
      error: err instanceof Error ? err.message : String(err),
      endOffset,
    };
  }
}
