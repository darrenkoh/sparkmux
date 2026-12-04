import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { Terminal } from "@xterm/xterm";

import { bindPaneOutput, paneUnsubscribe, windowResize } from "../api";
import { filterLocalScrollback } from "../terminal/localScrollback";
import { applyPaneSeed } from "../terminal/paneSeed";
import MobileComposerBar from "./MobileComposerBar";
import { extractAnsiLine, type AnsiSpan } from "./ansiLines";

export interface MobileTerminalViewProps {
  paneId: string;
  command: string;
  tmuxCols: number;
  tmuxRows: number;
  pendingAsk: string;
  detail: string;
  attention: string | null | undefined;
  agentState?: string | null;
  isHeadless?: boolean;
  onSendBytes: (paneId: string, bytes: number[]) => void;
  onShowToast: (msg: string) => void;
}

interface RenderedLine {
  absIndex: number;
  spans: AnsiSpan[];
  plain: string;
}

const WRAP_KEY = "sparkmux.mobileTermWrap";
const FONT_KEY = "sparkmux.mobileTermFont";
const INITIAL_WINDOW = 500;

function loadWrap(): boolean {
  try {
    return window.localStorage.getItem(WRAP_KEY) !== "0";
  } catch {
    return true;
  }
}

function loadFont(): number {
  try {
    const raw = Number(window.localStorage.getItem(FONT_KEY));
    if (Number.isFinite(raw) && raw >= 11 && raw <= 18) return raw;
  } catch {
    /* ignore */
  }
  return 13;
}

const TermLine = memo(function TermLine({
  spans,
  highlight,
}: {
  spans: AnsiSpan[];
  highlight: "" | "match" | "current";
}) {
  const cls =
    highlight === "current"
      ? "m-term-line match-current"
      : highlight === "match"
        ? "m-term-line match"
        : "m-term-line";
  if (spans.length === 0) {
    return <div className={cls}>{"\u00a0"}</div>;
  }
  return (
    <div className={cls}>
      {spans.map((span, idx) => {
        const hasStyle =
          span.fg || span.bg || span.bold || span.dim || span.italic || span.underline;
        if (!hasStyle) return <span key={idx}>{span.text}</span>;
        return (
          <span
            key={idx}
            style={{
              color: span.fg,
              backgroundColor: span.bg,
              fontWeight: span.bold ? 700 : undefined,
              opacity: span.dim ? 0.65 : undefined,
              fontStyle: span.italic ? "italic" : undefined,
              textDecoration: span.underline ? "underline" : undefined,
            }}
          >
            {span.text}
          </span>
        );
      })}
    </div>
  );
});

export default function MobileTerminalView({
  paneId,
  command,
  tmuxCols,
  tmuxRows,
  pendingAsk,
  detail,
  attention,
  agentState,
  onSendBytes,
  onShowToast,
}: MobileTerminalViewProps) {
  const [wrap, setWrap] = useState(loadWrap);
  const [fontPx, setFontPx] = useState(loadFont);
  const [lines, setLines] = useState<RenderedLine[]>([]);
  const [visibleCap, setVisibleCap] = useState(INITIAL_WINDOW);
  const [followBottom, setFollowBottom] = useState(true);
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [findCursor, setFindCursor] = useState(0);
  const [modes, setModes] = useState({ appCursor: false, bracketedPaste: false });

  const hostRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const lineRefs = useRef<Map<number, HTMLDivElement | null>>(new Map());
  const paneSizeRef = useRef({ cols: tmuxCols || 100, rows: tmuxRows || 36 });
  paneSizeRef.current = { cols: Math.max(20, tmuxCols || 100), rows: Math.max(8, tmuxRows || 36) };

  useEffect(() => {
    try {
      window.localStorage.setItem(WRAP_KEY, wrap ? "1" : "0");
    } catch {
      /* ignore */
    }
  }, [wrap]);

  useEffect(() => {
    try {
      window.localStorage.setItem(FONT_KEY, String(fontPx));
    } catch {
      /* ignore */
    }
  }, [fontPx]);

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    setLines([]);
    setVisibleCap(INITIAL_WINDOW);
    setFollowBottom(true);

    const term = new Terminal({
      allowProposedApi: true,
      scrollback: 5000,
      cols: paneSizeRef.current.cols,
      rows: paneSizeRef.current.rows,
      disableStdin: true,
      convertEol: false,
    });
    const unicode11 = new Unicode11Addon();
    term.loadAddon(unicode11);
    term.unicode.activeVersion = "11";
    term.open(host);
    termRef.current = term;

    let unmounted = false;
    let applyingSeed = false;
    let filterRest: Uint8Array<ArrayBufferLike> = new Uint8Array();
    let rafId = 0;

    const flushBuffer = () => {
      rafId = 0;
      if (unmounted || applyingSeed) return;
      const buf = term.buffer.active;
      const total = buf.length;
      let lastNonEmpty = total - 1;
      while (lastNonEmpty > buf.baseY) {
        const line = buf.getLine(lastNonEmpty);
        if (line && line.translateToString(true) !== "") break;
        lastNonEmpty -= 1;
      }
      const next: RenderedLine[] = [];
      for (let i = 0; i <= lastNonEmpty; i += 1) {
        const line = buf.getLine(i);
        if (!line) continue;
        next.push({
          absIndex: i,
          spans: extractAnsiLine(line),
          plain: line.translateToString(true),
        });
      }
      setLines(next);
      setModes({
        appCursor: Boolean(term.modes?.applicationCursorKeysMode),
        bracketedPaste: Boolean(term.modes?.bracketedPasteMode),
      });
    };

    const scheduleFlush = () => {
      if (rafId || unmounted) return;
      rafId = requestAnimationFrame(flushBuffer);
    };

    const renderDisp = term.onRender(() => {
      if (!applyingSeed) scheduleFlush();
    });

    const subState = { seeded: false };
    void bindPaneOutput(paneId, subState, {
      seed: (bytes) => {
        if (unmounted) return;
        subState.seeded = true;
        applyingSeed = true;
        applyPaneSeed(
          term,
          bytes,
          () => {
            applyingSeed = false;
            if (!unmounted) flushBuffer();
          },
          () => {
            applyingSeed = true;
          },
        );
      },
      write: (bytes) => {
        if (unmounted) return;
        const merged = new Uint8Array(filterRest.length + bytes.length);
        merged.set(filterRest, 0);
        merged.set(bytes, filterRest.length);
        const filtered = filterLocalScrollback(merged);
        filterRest = filtered.rest;
        if (filtered.out.length === 0) return;
        term.write(filtered.out, () => {
          if (!unmounted) scheduleFlush();
        });
      },
    });

    return () => {
      unmounted = true;
      if (rafId) cancelAnimationFrame(rafId);
      renderDisp.dispose();
      void paneUnsubscribe(paneId);
      term.dispose();
      termRef.current = null;
    };
  }, [paneId]);

  useEffect(() => {
    const term = termRef.current;
    if (!term) return;
    const cols = Math.max(20, tmuxCols || 100);
    const rows = Math.max(8, tmuxRows || 36);
    if (term.cols !== cols || term.rows !== rows) {
      try {
        term.resize(cols, rows);
      } catch {
        /* ignore */
      }
    }
  }, [tmuxCols, tmuxRows]);

  const displayedLines = useMemo(() => {
    if (lines.length <= visibleCap) return lines;
    return lines.slice(lines.length - visibleCap);
  }, [lines, visibleCap]);

  const hiddenCount = Math.max(0, lines.length - displayedLines.length);

  const matchIndices = useMemo(() => {
    const q = findQuery.trim().toLowerCase();
    if (!q) return [];
    const hits: number[] = [];
    for (let i = 0; i < displayedLines.length; i += 1) {
      if (displayedLines[i].plain.toLowerCase().includes(q)) {
        hits.push(displayedLines[i].absIndex);
      }
    }
    return hits;
  }, [displayedLines, findQuery]);

  const matchSet = useMemo(() => new Set(matchIndices), [matchIndices]);
  const currentMatchAbs =
    matchIndices.length > 0 ? matchIndices[findCursor % matchIndices.length] : -1;

  useEffect(() => {
    setFindCursor(0);
  }, [findQuery]);

  useEffect(() => {
    if (currentMatchAbs < 0) return;
    lineRefs.current.get(currentMatchAbs)?.scrollIntoView({ block: "center" });
  }, [currentMatchAbs]);

  useLayoutEffect(() => {
    if (!followBottom) return;
    const scroller = scrollRef.current;
    if (!scroller) return;
    scroller.scrollTop = scroller.scrollHeight;
  }, [followBottom, displayedLines, paneId]);

  function onScroll() {
    const scroller = scrollRef.current;
    if (!scroller) return;
    const nearBottom = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 48;
    setFollowBottom(nearBottom);
  }

  function jumpToLive() {
    const scroller = scrollRef.current;
    if (!scroller) return;
    scroller.scrollTop = scroller.scrollHeight;
    setFollowBottom(true);
  }

  function fitToPhone() {
    const scroller = scrollRef.current;
    if (!scroller) return;
    const charW = fontPx * 0.6;
    const lineH = fontPx * 1.38;
    const cols = Math.max(32, Math.floor((scroller.clientWidth - 20) / charW));
    const rows = Math.max(12, Math.floor((scroller.clientHeight - 24) / lineH));
    void windowResize(cols, rows, true)
      .then(() => onShowToast(`Resized tmux to ${cols}×${rows}`))
      .catch((err) => onShowToast(String(err)));
  }

  return (
    <div className="m-term-wrap">
      <div className="m-term-toolbar">
        <div className="m-term-toolbar-group">
          <button
            type="button"
            className={`m-mini-btn${wrap ? " active" : ""}`}
            onClick={() => setWrap((w) => !w)}
          >
            {wrap ? "Wrap" : "Raw"}
          </button>
          <button
            type="button"
            className="m-mini-btn"
            aria-label="Decrease font size"
            onClick={() => setFontPx((n) => Math.max(11, n - 1))}
          >
            A-
          </button>
          <span style={{ fontSize: 11.5, color: "#94a3b8", minWidth: 26, textAlign: "center" }}>
            {fontPx}
          </span>
          <button
            type="button"
            className="m-mini-btn"
            aria-label="Increase font size"
            onClick={() => setFontPx((n) => Math.min(18, n + 1))}
          >
            A+
          </button>
        </div>
        <div className="m-term-toolbar-group">
          <button
            type="button"
            className={`m-mini-btn${findOpen ? " active" : ""}`}
            onClick={() => setFindOpen((v) => !v)}
          >
            Find
          </button>
          <button type="button" className="m-mini-btn" onClick={fitToPhone}>
            Fit
          </button>
        </div>
      </div>

      {findOpen && (
        <div className="m-term-find" role="search">
          <input
            type="search"
            autoFocus
            value={findQuery}
            placeholder="Find in terminal…"
            aria-label="Find in terminal"
            onChange={(e) => setFindQuery(e.target.value)}
          />
          <span style={{ fontSize: 12, color: "#94a3b8", whiteSpace: "nowrap" }}>
            {matchIndices.length > 0
              ? `${(findCursor % matchIndices.length) + 1}/${matchIndices.length}`
              : "0"}
          </span>
          <button
            type="button"
            className="m-mini-btn"
            disabled={matchIndices.length === 0}
            onClick={() =>
              setFindCursor((c) => (c - 1 + matchIndices.length) % matchIndices.length)
            }
          >
            ▲
          </button>
          <button
            type="button"
            className="m-mini-btn"
            disabled={matchIndices.length === 0}
            onClick={() => setFindCursor((c) => (c + 1) % matchIndices.length)}
          >
            ▼
          </button>
          <button
            type="button"
            className="m-mini-btn"
            aria-label="Close find"
            onClick={() => {
              setFindOpen(false);
              setFindQuery("");
            }}
          >
            ✕
          </button>
        </div>
      )}

      <div
        ref={scrollRef}
        className={`m-term-scroll${wrap ? " wrap" : " raw"}`}
        onScroll={onScroll}
        style={{ ["--m-term-font" as string]: `${fontPx}px` }}
      >
        {hiddenCount > 0 && (
          <button
            type="button"
            className="m-term-earlier"
            onClick={() => setVisibleCap((c) => c + 500)}
          >
            Show earlier lines ({hiddenCount} more)
          </button>
        )}
        <div className={`m-term-lines${wrap ? " wrap" : " raw"}`}>
          {displayedLines.map((line) => {
            const hl =
              line.absIndex === currentMatchAbs
                ? "current"
                : matchSet.has(line.absIndex)
                  ? "match"
                  : "";
            return (
              <div
                key={line.absIndex}
                ref={(el) => {
                  if (el) lineRefs.current.set(line.absIndex, el);
                  else lineRefs.current.delete(line.absIndex);
                }}
              >
                <TermLine spans={line.spans} highlight={hl} />
              </div>
            );
          })}
        </div>
      </div>

      <div ref={hostRef} className="m-xterm-hidden" aria-hidden="true" />

      {!followBottom && (
        <button type="button" className="m-jump-live" onClick={jumpToLive}>
          ↓ Live
        </button>
      )}

      <MobileComposerBar
        paneId={paneId}
        paneCommand={command}
        pendingAsk={pendingAsk}
        detail={detail}
        attention={attention}
        agentState={agentState}
        applicationCursor={modes.appCursor}
        bracketedPaste={modes.bracketedPaste}
        sendBytes={onSendBytes}
        showSplitActions
        onFind={() => setFindOpen(true)}
        onShowToast={onShowToast}
      />
    </div>
  );
}
