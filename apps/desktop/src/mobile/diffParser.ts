export type DiffLineKind = "meta" | "hunk" | "add" | "del" | "ctx";

export interface ParsedDiffLine {
  kind: DiffLineKind;
  text: string;
  oldLine: number | null;
  newLine: number | null;
  hunkIndex: number;
}

export interface ParsedDiff {
  lines: ParsedDiffLine[];
  hunkLineIndices: number[];
  added: number;
  removed: number;
}

const HUNK_HEADER = /^@@\s+-(\d+)(?:,\d+)?\s+\+(\d+)(?:,\d+)?\s+@@/;

export function parseUnifiedDiff(raw: string): ParsedDiff {
  if (!raw) return { lines: [], hunkLineIndices: [], added: 0, removed: 0 };

  const rawLines = raw.split(/\r?\n/);
  if (rawLines.length > 0 && rawLines[rawLines.length - 1] === "") {
    rawLines.pop();
  }

  const lines: ParsedDiffLine[] = [];
  const hunkLineIndices: number[] = [];
  let oldNum = 0;
  let newNum = 0;
  let inHunk = false;
  let hunkIndex = -1;
  let added = 0;
  let removed = 0;

  for (const text of rawLines) {
    const hunkMatch = HUNK_HEADER.exec(text);
    if (hunkMatch) {
      oldNum = Number(hunkMatch[1]);
      newNum = Number(hunkMatch[2]);
      inHunk = true;
      hunkIndex += 1;
      hunkLineIndices.push(lines.length);
      lines.push({ kind: "hunk", text, oldLine: null, newLine: null, hunkIndex });
      continue;
    }

    if (!inHunk) {
      lines.push({ kind: "meta", text, oldLine: null, newLine: null, hunkIndex: -1 });
      continue;
    }

    if (text.startsWith("+")) {
      added += 1;
      lines.push({ kind: "add", text: text.slice(1), oldLine: null, newLine: newNum, hunkIndex });
      newNum += 1;
    } else if (text.startsWith("-")) {
      removed += 1;
      lines.push({ kind: "del", text: text.slice(1), oldLine: oldNum, newLine: null, hunkIndex });
      oldNum += 1;
    } else if (text.startsWith("\\")) {
      lines.push({ kind: "meta", text, oldLine: null, newLine: null, hunkIndex });
    } else {
      const ctxText = text.startsWith(" ") ? text.slice(1) : text;
      lines.push({ kind: "ctx", text: ctxText, oldLine: oldNum, newLine: newNum, hunkIndex });
      oldNum += 1;
      newNum += 1;
    }
  }

  return { lines, hunkLineIndices, added, removed };
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

export function relativeTimeShort(unixSec: number, nowSec = Math.floor(Date.now() / 1000)): string {
  if (!Number.isFinite(unixSec) || unixSec <= 0) return "";
  const delta = Math.max(0, Math.floor(nowSec - unixSec));
  if (delta < 60) return "now";
  if (delta < 3600) return `${Math.floor(delta / 60)}m`;
  if (delta < 86400) return `${Math.floor(delta / 3600)}h`;
  if (delta < 86400 * 14) return `${Math.floor(delta / 86400)}d`;
  const d = new Date(unixSec * 1000);
  return `${MONTHS[d.getUTCMonth()]} ${d.getUTCDate()}`;
}
