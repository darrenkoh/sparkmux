import type { IBufferLine, ILink, ILinkProvider, Terminal } from "@xterm/xterm";

export interface FilePathCandidate {
  start: number;
  end: number;
  text: string;
}

export interface TerminalFileContext {
  cwd: string;
  command: string;
}

export type ResolvePathsFn = (
  paths: string[],
  cwd: string,
) => Promise<(string | null)[]>;

export type OpenFilePathFn = (path: string, cwd: string) => void;

const NON_FILE_URL_RE = /\b(?:https?|ftp|wss?|mailto):\/\/[^\s"'`<>()[\]{}]+/gi;
const FILE_URI_RE = /file:\/\/[^\s"'`<>()[\]{}]+/gi;
const QUOTED_PATH_RE = /(["'`])((?:file:\/\/|~\/|\/|\.\.?\/)[^"'`\r\n]{1,512})\1/g;
const TOKEN_SPLIT_RE = /[\s"'`<>[\]{}|│┃║;]+/g;
const NUMERIC_SLASH_RE = /^\d+(?:\/\d+)+$/;
const BARE_FILENAME_RE =
  /^[A-Za-z0-9._-]+\.[A-Za-z0-9]{1,12}(?::\d+(?::\d+)?|#L\d+(?:C\d+)?(?:-L?\d+(?:C\d+)?)?|\(\d+(?:,\s*\d+)?\))?$/;
const PAREN_LOCATION_RE = /\(\d+(?:,\s*\d+)?\)$/;

const CACHE_TTL_MS = 3000;
const CACHE_MAX_ENTRIES = 256;
const MAX_WRAP_LINES = 10;
const MAX_WRAP_CHARS = 2048;

/** Match `ssh_bind::ssh_foreground` so SSH panes never bind or open local host files. */
export function isSshCommand(command: string): boolean {
  const first = command.trim().split(/\s+/)[0] ?? "";
  if (!first) return false;
  const base = first.split(/[\\/]/).pop()?.toLowerCase() ?? "";
  return base === "ssh" || base === "ssh.exe";
}

export function isFileUri(uri: string): boolean {
  return /^file:\/\//i.test(uri.trim());
}

/**
 * Extract candidate file paths from a logical (unwrapped) terminal line.
 * Candidates are verified against the filesystem before becoming clickable links.
 */
export function findFilePathCandidates(line: string): FilePathCandidate[] {
  if (!line || line.trim().length === 0) return [];

  const forbidden: Array<{ start: number; end: number }> = [];
  NON_FILE_URL_RE.lastIndex = 0;
  let urlMatch: RegExpExecArray | null;
  while ((urlMatch = NON_FILE_URL_RE.exec(line)) !== null) {
    forbidden.push({
      start: urlMatch.index,
      end: urlMatch.index + urlMatch[0].length,
    });
  }

  const overlapsForbidden = (start: number, end: number) =>
    forbidden.some((span) => start < span.end && end > span.start);

  const rawCandidates: FilePathCandidate[] = [];

  // 1. Quoted/backticked paths (supports spaces inside quotes, e.g. "~/Documents/My Notes.md").
  QUOTED_PATH_RE.lastIndex = 0;
  let qMatch: RegExpExecArray | null;
  while ((qMatch = QUOTED_PATH_RE.exec(line)) !== null) {
    const inner = qMatch[2];
    const start = qMatch.index + 1;
    const end = start + inner.length;
    if (!overlapsForbidden(start, end) && looksLikePath(inner)) {
      rawCandidates.push({ start, end, text: inner });
    }
  }

  // 2. Unquoted file:// URIs.
  FILE_URI_RE.lastIndex = 0;
  let fMatch: RegExpExecArray | null;
  while ((fMatch = FILE_URI_RE.exec(line)) !== null) {
    const trimmed = trimCandidateSpan(line, fMatch.index, fMatch.index + fMatch[0].length);
    if (trimmed && !overlapsForbidden(trimmed.start, trimmed.end)) {
      rawCandidates.push(trimmed);
    }
  }

  // 3. Unquoted path tokens.
  let pos = 0;
  TOKEN_SPLIT_RE.lastIndex = 0;
  while (pos < line.length) {
    TOKEN_SPLIT_RE.lastIndex = pos;
    const sep = TOKEN_SPLIT_RE.exec(line);
    const tokenEnd = sep ? sep.index : line.length;
    if (tokenEnd > pos) {
      collectTokenCandidates(line, pos, tokenEnd, overlapsForbidden, rawCandidates);
    }
    if (!sep) break;
    pos = sep.index + sep[0].length;
  }

  // Sort by start ascending, then longer match first, and keep non-overlapping spans.
  rawCandidates.sort((a, b) => a.start - b.start || b.end - a.end);
  const result: FilePathCandidate[] = [];
  let cursor = -1;
  for (const cand of rawCandidates) {
    if (cand.start < cursor) continue;
    result.push(cand);
    cursor = cand.end;
  }
  return result;
}

function collectTokenCandidates(
  line: string,
  tokenStart: number,
  tokenEnd: number,
  overlapsForbidden: (start: number, end: number) => boolean,
  out: FilePathCandidate[],
): void {
  const token = line.slice(tokenStart, tokenEnd);
  if (token.includes("://")) return;

  // Split comma-separated lists like `a/b.ts,c/d.ts`, but keep `(12,4)` line/col suffixes intact.
  const segments = splitOutsideParens(line, tokenStart, tokenEnd, ",");
  for (const seg of segments) {
    const segText = line.slice(seg.start, seg.end);
    const candidateStarts = [seg.start];
    // Handle tool call wrappers and flags like `Read(~/Documents/file.md)` or `--file=~/foo.md`.
    const openParen = segText.indexOf("(");
    if (openParen >= 0 && openParen + 1 < segText.length) {
      candidateStarts.push(seg.start + openParen + 1);
    }
    const eq = segText.indexOf("=");
    if (eq >= 0 && eq + 1 < segText.length) {
      candidateStarts.push(seg.start + eq + 1);
    }

    for (const startIdx of candidateStarts) {
      const span = trimCandidateSpan(line, startIdx, seg.end);
      if (!span) continue;
      if (overlapsForbidden(span.start, span.end)) continue;
      if (!looksLikePath(span.text)) continue;
      out.push(span);
    }
  }
}

function splitOutsideParens(
  line: string,
  start: number,
  end: number,
  delimiter: string,
): Array<{ start: number; end: number }> {
  const out: Array<{ start: number; end: number }> = [];
  let depth = 0;
  let segStart = start;
  for (let i = start; i < end; i += 1) {
    const ch = line[i];
    if (ch === "(") depth += 1;
    else if (ch === ")" && depth > 0) depth -= 1;
    else if (ch === delimiter && depth === 0) {
      if (i > segStart) out.push({ start: segStart, end: i });
      segStart = i + 1;
    }
  }
  if (end > segStart) out.push({ start: segStart, end });
  return out;
}

function trimCandidateSpan(
  line: string,
  rawStart: number,
  rawEnd: number,
): FilePathCandidate | null {
  let start = rawStart;
  let end = rawEnd;

  while (start < end && "([{<'\"`".includes(line[start])) {
    start += 1;
  }

  while (end > start) {
    const ch = line[end - 1];
    if (".,;!?:'\"`>]}".includes(ch)) {
      end -= 1;
      continue;
    }
    if (ch === ")") {
      const slice = line.slice(start, end);
      if (PAREN_LOCATION_RE.test(slice)) break;
      const opens = countChar(slice, "(");
      const closes = countChar(slice, ")");
      if (closes > opens) {
        end -= 1;
        continue;
      }
    }
    break;
  }

  if (end <= start) return null;
  return { start, end, text: line.slice(start, end) };
}

function countChar(s: string, target: string): number {
  let count = 0;
  for (let i = 0; i < s.length; i += 1) {
    if (s[i] === target) count += 1;
  }
  return count;
}

function looksLikePath(text: string): boolean {
  if (!text || text.length > 512) return false;
  if (isFileUri(text)) return text.length > 7;
  if (text.includes("://")) return false;
  if (text === "~") return false;
  if (text.startsWith("~/")) return text.length > 2;
  if (text.startsWith("./") || text.startsWith("../")) return text.length > 2;
  if (text.startsWith("/")) {
    if (text.length < 2 || text.startsWith("//")) return false;
    return true;
  }
  if (text.includes("/")) {
    if (NUMERIC_SLASH_RE.test(text)) return false;
    // Skip trailing-slash-only fragments or lone leading punctuation.
    const withoutTrail = text.endsWith("/") ? text.slice(0, -1) : text;
    if (!withoutTrail || withoutTrail.startsWith("-")) return false;
    return true;
  }
  return BARE_FILENAME_RE.test(text);
}

/**
 * Create an xterm.js link provider that highlights and opens existing local file paths
 * on plain single click. Disabled on SSH panes.
 */
export function createFileLinkProvider(
  terminal: Terminal,
  getContext: () => TerminalFileContext,
  resolvePaths: ResolvePathsFn,
  onOpen: OpenFilePathFn,
): ILinkProvider {
  const cache = new Map<string, { resolved: string | null; at: number }>();
  let requestSeq = 0;

  const getCached = (key: string, now: number): string | null | undefined => {
    const entry = cache.get(key);
    if (!entry) return undefined;
    if (now - entry.at > CACHE_TTL_MS) {
      cache.delete(key);
      return undefined;
    }
    return entry.resolved;
  };

  const setCached = (key: string, resolved: string | null, now: number) => {
    if (cache.size >= CACHE_MAX_ENTRIES) {
      const oldest = cache.keys().next().value;
      if (oldest !== undefined) cache.delete(oldest);
    }
    cache.set(key, { resolved, at: now });
  };

  const buildLinks = (
    startLineIndex: number,
    candidates: FilePathCandidate[],
    resolvedList: (string | null)[],
    cwd: string,
  ): ILink[] => {
    const links: ILink[] = [];
    for (let i = 0; i < candidates.length; i += 1) {
      const resolved = resolvedList[i];
      if (!resolved) continue;
      const cand = candidates[i];
      const range = mapSpanToRange(terminal, startLineIndex, cand.start, cand.end);
      if (!range) continue;
      links.push({
        range,
        text: cand.text,
        decorations: {
          pointerCursor: true,
          underline: true,
        },
        activate: () => {
          onOpen(resolved, cwd);
        },
      });
    }
    return links;
  };

  return {
    provideLinks(bufferLineNumber: number, callback: (links: ILink[] | undefined) => void): void {
      const seq = ++requestSeq;
      const ctx = getContext();
      if (isSshCommand(ctx.command)) {
        callback(undefined);
        return;
      }

      const [lines, startLineIndex] = getWrappedLineStrings(bufferLineNumber - 1, terminal);
      if (lines.length === 0) {
        callback(undefined);
        return;
      }
      const logicalLine = lines.join("");
      const candidates = findFilePathCandidates(logicalLine);
      if (candidates.length === 0) {
        callback(undefined);
        return;
      }

      const now = Date.now();
      const resolvedList: (string | null | undefined)[] = new Array(candidates.length);
      const missingIndices: number[] = [];
      const missingPaths: string[] = [];

      for (let i = 0; i < candidates.length; i += 1) {
        const key = `${ctx.cwd}\0${candidates[i].text}`;
        const cached = getCached(key, now);
        if (cached !== undefined) {
          resolvedList[i] = cached;
        } else {
          missingIndices.push(i);
          missingPaths.push(candidates[i].text);
        }
      }

      if (missingIndices.length === 0) {
        const links = buildLinks(
          startLineIndex,
          candidates,
          resolvedList as (string | null)[],
          ctx.cwd,
        );
        callback(links.length > 0 ? links : undefined);
        return;
      }

      void resolvePaths(missingPaths, ctx.cwd)
        .then((fetched) => {
          const fetchedAt = Date.now();
          for (let j = 0; j < missingIndices.length; j += 1) {
            const idx = missingIndices[j];
            const resolved = fetched[j] ?? null;
            resolvedList[idx] = resolved;
            setCached(`${ctx.cwd}\0${candidates[idx].text}`, resolved, fetchedAt);
          }
          if (seq !== requestSeq) return;
          const links = buildLinks(
            startLineIndex,
            candidates,
            resolvedList as (string | null)[],
            ctx.cwd,
          );
          callback(links.length > 0 ? links : undefined);
        })
        .catch(() => {
          if (seq !== requestSeq) return;
          callback(undefined);
        });
    },
  };
}

function getWrappedLineStrings(
  lineIndex: number,
  terminal: Terminal,
): [string[], number] {
  const buf = terminal.buffer.active;
  let line: IBufferLine | undefined = buf.getLine(lineIndex);
  if (!line) return [[], lineIndex];

  let topIdx = lineIndex;
  let bottomIdx = lineIndex;
  const lines: string[] = [];
  const currentContent = line.translateToString(true);

  if (line.isWrapped) {
    let length = 0;
    let steps = 0;
    while (
      steps < MAX_WRAP_LINES &&
      length < MAX_WRAP_CHARS &&
      (line = buf.getLine(topIdx - 1))
    ) {
      topIdx -= 1;
      steps += 1;
      const content = line.translateToString(true);
      length += content.length;
      lines.push(content);
      if (!line.isWrapped) break;
    }
    lines.reverse();
  }

  lines.push(currentContent);

  let length = 0;
  let steps = 0;
  while (
    steps < MAX_WRAP_LINES &&
    length < MAX_WRAP_CHARS &&
    (line = buf.getLine(bottomIdx + 1)) &&
    line.isWrapped
  ) {
    bottomIdx += 1;
    steps += 1;
    const content = line.translateToString(true);
    length += content.length;
    lines.push(content);
  }

  return [lines, topIdx];
}

function mapSpanToRange(
  terminal: Terminal,
  startLineIndex: number,
  startOffset: number,
  endOffset: number,
): ILink["range"] | null {
  const [startY, startX] = mapStringIndex(terminal, startLineIndex, 0, startOffset);
  if (startY === -1 || startX === -1) return null;
  let [endY, endX] = mapStringIndex(terminal, startY, startX, endOffset - startOffset);
  if (endY === -1 || endX === -1) return null;

  if (endX === 0 && endY > startY) {
    endY -= 1;
    endX = terminal.buffer.active.getLine(endY)?.length ?? terminal.cols;
  }

  return {
    start: { x: startX + 1, y: startY + 1 },
    end: { x: endX, y: endY + 1 },
  };
}

/**
 * Map a string offset from concatenated `translateToString(true)` wrapped rows
 * back to 0-based `[lineIndex, columnIndex]`, accounting for wide characters.
 */
function mapStringIndex(
  terminal: Terminal,
  lineIndex: number,
  colIndex: number,
  stringIndex: number,
): [number, number] {
  const buf = terminal.buffer.active;
  const cell = buf.getNullCell();
  let start = colIndex;
  while (stringIndex > 0) {
    const line = buf.getLine(lineIndex);
    if (!line) return [-1, -1];
    for (let i = start; i < line.length; i += 1) {
      line.getCell(i, cell);
      const chars = cell.getChars();
      const width = cell.getWidth();
      if (width) {
        stringIndex -= chars.length || 1;
        if (i === line.length - 1 && chars === "") {
          const next = buf.getLine(lineIndex + 1);
          if (next && next.isWrapped) {
            next.getCell(0, cell);
            if (cell.getWidth() === 2) {
              stringIndex += 1;
            }
          }
        }
      }
      if (stringIndex < 0) {
        return [lineIndex, i];
      }
    }
    lineIndex += 1;
    start = 0;
  }
  return [lineIndex, start];
}
