import { useRef, useState } from "react";

import { pasteIntoPane, splitPane } from "../api";
import {
  composerBytes,
  extractQuickOptions,
  quickOptionBytes,
  quickReplyVisible,
  type QuickOption,
} from "../ios/quickReplyLogic";
import {
  arrowBytes,
  consumeModifierPhase,
  encodeCtrlLetter,
  escBytes,
  nextModifierPhase,
  shiftTabBytes,
  tabBytes,
  textBytes,
  TMUX_CTRL,
  touchTrackpadSteps,
  trackpadMotionBytes,
  type ArrowDir,
  type ModifierPhase,
} from "../ios/touchKeys";

export interface MobileComposerBarProps {
  paneId: string | null;
  paneCommand: string;
  pendingAsk: string;
  detail: string;
  attention: string | null | undefined;
  agentState?: string | null;
  applicationCursor?: boolean;
  bracketedPaste?: boolean;
  sendBytes: (paneId: string, bytes: number[]) => void;
  defaultKeysOpen?: boolean;
  showSplitActions?: boolean;
  onFind?: () => void;
  onShowToast?: (msg: string) => void;
}

const DOUBLE_TAP_MS = 320;

export default function MobileComposerBar({
  paneId,
  paneCommand,
  pendingAsk,
  detail,
  attention,
  agentState,
  applicationCursor = false,
  bracketedPaste = false,
  sendBytes,
  defaultKeysOpen = false,
  showSplitActions = false,
  onFind,
  onShowToast,
}: MobileComposerBarProps) {
  const [draft, setDraft] = useState("");
  const [keysOpen, setKeysOpen] = useState(defaultKeysOpen);
  const [ctrlPhase, setCtrlPhase] = useState<ModifierPhase>("idle");
  const [optPhase, setOptPhase] = useState<ModifierPhase>("idle");
  const areaRef = useRef<HTMLTextAreaElement>(null);
  const lastCtrlTap = useRef(0);
  const lastOptTap = useRef(0);
  const scrub = useRef({ active: false, x: 0, y: 0, rx: 0, ry: 0, moved: false });

  const ctrlOn = ctrlPhase !== "idle";
  const optOn = optPhase !== "idle";

  const showChoices = quickReplyVisible({
    composerOpen: false,
    attention,
    pendingAsk,
    agentState,
  });
  const question = (pendingAsk || (showChoices ? detail : "")).trim();
  const options = showChoices ? extractQuickOptions(question) : [];

  function releaseLatches() {
    setCtrlPhase((phase) => consumeModifierPhase(phase));
    setOptPhase((phase) => consumeModifierPhase(phase));
  }

  function sendRaw(bytes: number[]) {
    if (!paneId || bytes.length === 0) return;
    sendBytes(paneId, bytes);
    releaseLatches();
  }

  function sendArrow(dir: ArrowDir) {
    if (!paneId || scrub.current.moved) return;
    sendRaw(arrowBytes(dir, applicationCursor));
  }

  function tapModifier(
    phase: ModifierPhase,
    setPhase: (next: ModifierPhase) => void,
    lastTap: React.MutableRefObject<number>,
  ) {
    const now = performance.now();
    const doubleTap = phase === "latched" && now - lastTap.current < DOUBLE_TAP_MS;
    lastTap.current = now;
    setPhase(nextModifierPhase(phase, doubleTap));
  }

  function grow(el: HTMLTextAreaElement) {
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 112)}px`;
  }

  function handleDraftChange(nextValue: string, el: HTMLTextAreaElement) {
    if ((ctrlOn || optOn) && draft === "" && nextValue.length === 1 && paneId) {
      if (ctrlOn) {
        const code = encodeCtrlLetter(nextValue);
        if (code !== null) {
          sendRaw(optOn ? [0x1b, code] : [code]);
          setDraft("");
          el.style.height = "auto";
          return;
        }
      }
      if (optOn) {
        sendRaw(textBytes(nextValue, true));
        setDraft("");
        el.style.height = "auto";
        return;
      }
    }
    setDraft(nextValue);
    grow(el);
  }

  function sendDraft() {
    if (!paneId) return;
    const trimmed = draft.trim();
    if (trimmed.length === 0) return;
    if ((ctrlOn || optOn) && trimmed.length === 1) {
      if (ctrlOn) {
        const code = encodeCtrlLetter(trimmed);
        if (code !== null) {
          sendRaw(optOn ? [0x1b, code] : [code]);
          setDraft("");
          if (areaRef.current) areaRef.current.style.height = "auto";
          return;
        }
      }
      if (optOn) {
        sendRaw(textBytes(trimmed, true));
        setDraft("");
        if (areaRef.current) areaRef.current.style.height = "auto";
        return;
      }
    }
    sendBytes(paneId, composerBytes(draft));
    releaseLatches();
    setDraft("");
    const el = areaRef.current;
    if (el) {
      el.style.height = "auto";
      el.blur();
    }
  }

  function sendOption(option: QuickOption) {
    if (!paneId) return;
    sendBytes(paneId, quickOptionBytes(option));
    onShowToast?.(`Sent "${option.label}"`);
  }

  function keepFocus(event: React.PointerEvent) {
    event.preventDefault();
  }

  function onTrackDown(event: React.PointerEvent<HTMLDivElement>) {
    scrub.current = {
      active: true,
      x: event.clientX,
      y: event.clientY,
      rx: 0,
      ry: 0,
      moved: false,
    };
  }

  function onTrackMove(event: React.PointerEvent<HTMLDivElement>) {
    if (!scrub.current.active || !paneId) return;
    const dx = event.clientX - scrub.current.x;
    const dy = event.clientY - scrub.current.y;
    if (!scrub.current.moved && Math.hypot(dx, dy) < 10) return;
    if (!scrub.current.moved) event.currentTarget.setPointerCapture(event.pointerId);
    scrub.current.moved = true;
    const step = touchTrackpadSteps(dx, dy, scrub.current.rx, scrub.current.ry);
    scrub.current.rx = step.residualX;
    scrub.current.ry = step.residualY;
    scrub.current.x = event.clientX;
    scrub.current.y = event.clientY;
    const bytes = trackpadMotionBytes(step.horizontal, step.vertical, applicationCursor, optOn);
    if (bytes.length) sendRaw(bytes);
  }

  function onTrackUp() {
    scrub.current.active = false;
  }

  const modifierClass = (phase: ModifierPhase) =>
    phase === "locked" ? "locked" : phase === "latched" ? "latched" : "";

  const placeholder = paneCommand ? `Message or command (${paneCommand})…` : "Message or command…";

  return (
    <section className="m-composer" aria-label="Message and terminal input">
      {showChoices && (question || options.length > 0) && (
        <div className="m-composer-choices" aria-label="Quick choices">
          {question && <p className="m-composer-ask">{question}</p>}
          {options.length > 0 && (
            <div className="m-composer-pills">
              {options.map((option) => (
                <button key={option.label} type="button" onClick={() => sendOption(option)}>
                  {option.label}
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      <div className="m-composer-row">
        <button
          type="button"
          className={`m-keys-toggle${keysOpen ? " open" : ""}${ctrlOn || optOn ? " armed" : ""}`}
          aria-expanded={keysOpen}
          aria-label="Toggle terminal keys"
          onPointerDown={keepFocus}
          onPointerUp={(event) => {
            if (event.button !== 0) return;
            setKeysOpen((open) => !open);
          }}
        >
          ⌘
        </button>
        <textarea
          ref={areaRef}
          rows={1}
          value={draft}
          placeholder={placeholder}
          aria-label="Message agent or type command"
          autoCorrect="on"
          autoCapitalize="sentences"
          spellCheck
          enterKeyHint="send"
          onChange={(event) => handleDraftChange(event.target.value, event.target)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.shiftKey) {
              event.preventDefault();
              sendDraft();
            }
          }}
        />
        <button
          type="button"
          className="m-composer-send"
          disabled={!paneId || draft.trim().length === 0}
          onPointerDown={keepFocus}
          onPointerUp={(event) => {
            if (event.button !== 0) return;
            sendDraft();
          }}
        >
          Send
        </button>
      </div>

      {keysOpen && (
        <div className="m-key-drawer" role="toolbar" aria-label="Terminal keys">
          <div className="m-key-strip">
            <button type="button" onPointerDown={keepFocus} onPointerUp={() => sendRaw(escBytes())}>
              esc
            </button>
            <button
              type="button"
              className={modifierClass(ctrlPhase)}
              aria-pressed={ctrlOn}
              onPointerDown={keepFocus}
              onPointerUp={() => tapModifier(ctrlPhase, setCtrlPhase, lastCtrlTap)}
            >
              ctrl{ctrlPhase === "locked" ? " ●" : ""}
            </button>
            <button
              type="button"
              className={modifierClass(optPhase)}
              aria-pressed={optOn}
              onPointerDown={keepFocus}
              onPointerUp={() => tapModifier(optPhase, setOptPhase, lastOptTap)}
            >
              opt{optPhase === "locked" ? " ●" : ""}
            </button>
            <button type="button" onPointerDown={keepFocus} onPointerUp={() => sendRaw(tabBytes())}>
              tab
            </button>
            <button
              type="button"
              onPointerDown={keepFocus}
              onPointerUp={() => sendRaw([...TMUX_CTRL.interrupt])}
            >
              ^C
            </button>
            <div
              className="m-key-arrows"
              role="group"
              aria-label="Arrow keys and scrub pad"
              onPointerDown={onTrackDown}
              onPointerMove={onTrackMove}
              onPointerUp={onTrackUp}
              onPointerCancel={onTrackUp}
            >
              <button type="button" aria-label="Left" onClick={() => sendArrow("D")}>
                ←
              </button>
              <button type="button" aria-label="Down" onClick={() => sendArrow("B")}>
                ↓
              </button>
              <button type="button" aria-label="Up" onClick={() => sendArrow("A")}>
                ↑
              </button>
              <button type="button" aria-label="Right" onClick={() => sendArrow("C")}>
                →
              </button>
            </div>
          </div>
          <div className="m-key-utils">
            <button type="button" onPointerDown={keepFocus} onPointerUp={() => sendRaw(shiftTabBytes())}>
              Shift-Tab
            </button>
            <button
              type="button"
              onPointerDown={keepFocus}
              onPointerUp={() => sendRaw([...TMUX_CTRL.eof])}
            >
              ^D
            </button>
            <button
              type="button"
              onPointerDown={keepFocus}
              onPointerUp={() => sendRaw([...TMUX_CTRL.clear])}
            >
              ^L
            </button>
            <button
              type="button"
              onPointerDown={keepFocus}
              onPointerUp={() => {
                if (!paneId) return;
                void pasteIntoPane(paneId, bracketedPaste).catch((err) =>
                  onShowToast?.(String(err)),
                );
              }}
            >
              Paste
            </button>
            {showSplitActions && (
              <>
                <button
                  type="button"
                  onPointerDown={keepFocus}
                  onPointerUp={() => {
                    if (!paneId) return;
                    void splitPane(paneId, false).catch((err) => onShowToast?.(String(err)));
                  }}
                >
                  Split ⬌
                </button>
                <button
                  type="button"
                  onPointerDown={keepFocus}
                  onPointerUp={() => {
                    if (!paneId) return;
                    void splitPane(paneId, true).catch((err) => onShowToast?.(String(err)));
                  }}
                >
                  Split ⬍
                </button>
              </>
            )}
            {onFind && (
              <button type="button" onPointerDown={keepFocus} onPointerUp={() => onFind()}>
                Find
              </button>
            )}
            <button
              type="button"
              onPointerDown={keepFocus}
              onPointerUp={() => {
                areaRef.current?.blur();
                (document.activeElement as HTMLElement | null)?.blur();
              }}
            >
              Hide ⌨
            </button>
          </div>
        </div>
      )}
    </section>
  );
}
