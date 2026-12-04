export interface AnsiSpan {
  text: string;
  fg?: string;
  bg?: string;
  bold?: boolean;
  dim?: boolean;
  italic?: boolean;
  underline?: boolean;
}

export interface BufferCellLike {
  getChars(): string;
  getWidth(): number;
  getFgColorMode(): number;
  getFgColor(): number;
  getBgColorMode(): number;
  getBgColor(): number;
  isBold(): number;
  isDim(): number;
  isItalic(): number;
  isUnderline(): number;
  isInverse(): number;
  isInvisible(): number;
}

export interface BufferLineLike {
  length: number;
  getCell(x: number): BufferCellLike | undefined;
}

const DEFAULT_FG = "#e6e8ee";
const DEFAULT_BG = "#141414";

const PALETTE_16 = [
  "#1c1f26",
  "#f87171",
  "#4ade80",
  "#fbbf24",
  "#60a5fa",
  "#c084fc",
  "#22d3ee",
  "#e6e8ee",
  "#6b7280",
  "#fca5a5",
  "#86efac",
  "#fde68a",
  "#93c5fd",
  "#d8b4fe",
  "#67e8f9",
  "#f9fafb",
] as const;

// Color modes used by xterm.js: 0 = default, 16777216 (0x1000000) = P16, 33554432 (0x2000000) = P256, 50331648 (0x3000000) = RGB.
const MODE_P16 = 0x01000000;
const MODE_P256 = 0x02000000;
const MODE_RGB = 0x03000000;

export function ansi256ToHex(idx: number): string {
  const n = Math.max(0, Math.min(255, Math.trunc(idx)));
  if (n < 16) return PALETTE_16[n];
  if (n >= 232) {
    const v = 8 + (n - 232) * 10;
    return rgbHex(v, v, v);
  }
  const c = n - 16;
  const r = Math.floor(c / 36);
  const g = Math.floor((c % 36) / 6);
  const b = c % 6;
  const map = (v: number) => (v === 0 ? 0 : 55 + v * 40);
  return rgbHex(map(r), map(g), map(b));
}

function rgbHex(r: number, g: number, b: number): string {
  const hex = (n: number) => Math.max(0, Math.min(255, n)).toString(16).padStart(2, "0");
  return `#${hex(r)}${hex(g)}${hex(b)}`;
}

function resolveColor(mode: number, value: number): string | undefined {
  if (mode === 0) return undefined;
  if (mode === MODE_P16 || mode === MODE_P256) {
    return ansi256ToHex(value & 0xff);
  }
  if (mode === MODE_RGB) {
    return rgbHex((value >> 16) & 0xff, (value >> 8) & 0xff, value & 0xff);
  }
  // Fallback for alternative xterm internal flag encodings (1/2/3).
  if (mode === 1 || mode === 2) return ansi256ToHex(value & 0xff);
  if (mode === 3) return rgbHex((value >> 16) & 0xff, (value >> 8) & 0xff, value & 0xff);
  return undefined;
}

export function extractAnsiLine(line: BufferLineLike): AnsiSpan[] {
  const len = line.length;
  if (len <= 0) return [];

  let lastMeaningful = -1;
  for (let x = len - 1; x >= 0; x -= 1) {
    const cell = line.getCell(x);
    if (!cell) continue;
    const width = cell.getWidth();
    if (width === 0) continue;
    const ch = cell.getChars();
    const hasText = ch.length > 0 && ch !== " ";
    const hasBg = cell.getBgColorMode() !== 0 || cell.isInverse() !== 0;
    const hasUnderline = cell.isUnderline() !== 0;
    if (hasText || hasBg || hasUnderline) {
      lastMeaningful = x;
      break;
    }
  }

  if (lastMeaningful < 0) return [];

  const spans: AnsiSpan[] = [];
  let currentKey = "";
  let currentSpan: AnsiSpan | null = null;

  for (let x = 0; x <= lastMeaningful; x += 1) {
    const cell = line.getCell(x);
    if (!cell || cell.getWidth() === 0) continue;

    const invisible = cell.isInvisible() !== 0;
    const rawChars = cell.getChars();
    const text = invisible ? " " : rawChars === "" ? " " : rawChars;

    let fg = resolveColor(cell.getFgColorMode(), cell.getFgColor());
    let bg = resolveColor(cell.getBgColorMode(), cell.getBgColor());
    if (cell.isInverse() !== 0) {
      const nextFg = bg ?? DEFAULT_BG;
      const nextBg = fg ?? DEFAULT_FG;
      fg = nextFg;
      bg = nextBg;
    }
    const bold = cell.isBold() !== 0;
    const dim = cell.isDim() !== 0;
    const italic = cell.isItalic() !== 0;
    const underline = cell.isUnderline() !== 0;

    const key = `${fg ?? ""}|${bg ?? ""}|${bold ? 1 : 0}${dim ? 1 : 0}${italic ? 1 : 0}${underline ? 1 : 0}`;
    if (currentSpan && key === currentKey) {
      currentSpan.text += text;
    } else {
      if (currentSpan) spans.push(currentSpan);
      currentKey = key;
      currentSpan = {
        text,
        ...(fg ? { fg } : {}),
        ...(bg ? { bg } : {}),
        ...(bold ? { bold: true } : {}),
        ...(dim ? { dim: true } : {}),
        ...(italic ? { italic: true } : {}),
        ...(underline ? { underline: true } : {}),
      };
    }
  }

  if (currentSpan) spans.push(currentSpan);
  return spans;
}
