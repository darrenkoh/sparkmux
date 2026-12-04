import { useEffect, useRef, useState } from "react";

import { pasteIntoPane, splitPane, uploadImage } from "../api";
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
import {
  buildComposerMessage,
  canSendComposer,
  extractClipboardImages,
  formatFileSize,
  isSupportedImageFile,
  MAX_IMAGE_ATTACHMENTS,
  prepareImageForUpload,
  type AttachedImageItem,
} from "./imageAttach";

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
  const [attachments, setAttachments] = useState<AttachedImageItem[]>([]);
  const [dragOver, setDragOver] = useState(false);
  const [keysOpen, setKeysOpen] = useState(defaultKeysOpen);
  const [ctrlPhase, setCtrlPhase] = useState<ModifierPhase>("idle");
  const [optPhase, setOptPhase] = useState<ModifierPhase>("idle");
  const areaRef = useRef<HTMLTextAreaElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const filesRef = useRef<Map<string, File>>(new Map());
  const previewUrlsRef = useRef<Set<string>>(new Set());
  const nextAttachIdRef = useRef(1);
  const lastCtrlTap = useRef(0);
  const lastOptTap = useRef(0);
  const scrub = useRef({ active: false, x: 0, y: 0, rx: 0, ry: 0, moved: false });

  useEffect(() => {
    const urls = previewUrlsRef.current;
    const files = filesRef.current;
    return () => {
      for (const url of urls) URL.revokeObjectURL(url);
      urls.clear();
      files.clear();
    };
  }, []);

  const ctrlOn = ctrlPhase !== "idle";
  const optOn = optPhase !== "idle";
  const uploadingCount = attachments.filter((item) => item.status === "uploading").length;
  const canSend = Boolean(paneId) && canSendComposer(draft, attachments);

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

  async function uploadAttachment(id: string, file: File) {
    setAttachments((prev) =>
      prev.map((item) =>
        item.id === id ? { ...item, status: "uploading", error: undefined } : item,
      ),
    );
    try {
      const prepared = await prepareImageForUpload(file);
      const saved = await uploadImage(prepared);
      setAttachments((prev) =>
        prev.map((item) =>
          item.id === id
            ? {
                ...item,
                status: "ready",
                path: saved.path,
                quotedPath: saved.quoted_path,
                bytes: saved.bytes,
                error: undefined,
              }
            : item,
        ),
      );
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setAttachments((prev) =>
        prev.map((item) =>
          item.id === id ? { ...item, status: "error", error: msg } : item,
        ),
      );
      onShowToast?.(msg);
    }
  }

  function addImageFiles(rawFiles: File[]) {
    if (!paneId || rawFiles.length === 0) return;
    const supported = rawFiles.filter((file) => isSupportedImageFile(file));
    if (supported.length === 0) {
      onShowToast?.("Only image files can be attached.");
      return;
    }
    if (supported.length < rawFiles.length) {
      onShowToast?.("Skipped non-image files.");
    }
    const available = Math.max(0, MAX_IMAGE_ATTACHMENTS - attachments.length);
    if (available === 0) {
      onShowToast?.(`Up to ${MAX_IMAGE_ATTACHMENTS} images per message.`);
      return;
    }
    const accepted = supported.slice(0, available);
    if (accepted.length < supported.length) {
      onShowToast?.(`Up to ${MAX_IMAGE_ATTACHMENTS} images per message.`);
    }

    const nextItems: AttachedImageItem[] = [];
    const queued: Array<{ id: string; file: File }> = [];
    for (const file of accepted) {
      const id = `img-${nextAttachIdRef.current++}`;
      const previewUrl = URL.createObjectURL(file);
      previewUrlsRef.current.add(previewUrl);
      filesRef.current.set(id, file);
      nextItems.push({
        id,
        name: file.name || "image",
        previewUrl,
        status: "uploading",
        bytes: file.size,
      });
      queued.push({ id, file });
    }
    setAttachments((prev) => [...prev, ...nextItems]);
    for (const entry of queued) {
      void uploadAttachment(entry.id, entry.file);
    }
  }

  function removeAttachment(id: string) {
    filesRef.current.delete(id);
    setAttachments((prev) => {
      const target = prev.find((item) => item.id === id);
      if (target) {
        URL.revokeObjectURL(target.previewUrl);
        previewUrlsRef.current.delete(target.previewUrl);
      }
      return prev.filter((item) => item.id !== id);
    });
  }

  function clearAttachments() {
    for (const item of attachments) {
      URL.revokeObjectURL(item.previewUrl);
      previewUrlsRef.current.delete(item.previewUrl);
      filesRef.current.delete(item.id);
    }
    setAttachments([]);
  }

  function retryAttachment(id: string) {
    const file = filesRef.current.get(id);
    if (!file) return;
    void uploadAttachment(id, file);
  }

  function handleFileChange(event: React.ChangeEvent<HTMLInputElement>) {
    const picked = event.target.files ? Array.from(event.target.files) : [];
    event.target.value = "";
    if (picked.length > 0) addImageFiles(picked);
  }

  function handlePaste(event: React.ClipboardEvent<HTMLTextAreaElement>) {
    const images = extractClipboardImages(event.clipboardData?.items);
    if (images.length === 0) return;
    event.preventDefault();
    addImageFiles(images);
  }

  function handleDraftChange(nextValue: string, el: HTMLTextAreaElement) {
    if (
      (ctrlOn || optOn) &&
      draft === "" &&
      attachments.length === 0 &&
      nextValue.length === 1 &&
      paneId
    ) {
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
    if ((ctrlOn || optOn) && attachments.length === 0 && trimmed.length === 1) {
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
    if (!canSendComposer(draft, attachments)) return;
    const quotedPaths = attachments
      .filter((item) => item.status === "ready" && item.quotedPath)
      .map((item) => item.quotedPath as string);
    const payload = buildComposerMessage(draft, quotedPaths);
    if (!payload) return;
    sendBytes(paneId, composerBytes(payload));
    releaseLatches();
    setDraft("");
    clearAttachments();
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

  const placeholder =
    attachments.length > 0
      ? "Add a message for the attached image…"
      : paneCommand
        ? `Message or command (${paneCommand})…`
        : "Message or command…";

  return (
    <section
      className={`m-composer${dragOver ? " drag-over" : ""}`}
      aria-label="Message and terminal input"
      onDragOver={(event) => {
        if (event.dataTransfer?.types && Array.from(event.dataTransfer.types).includes("Files")) {
          event.preventDefault();
          if (!dragOver) setDragOver(true);
        }
      }}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
          setDragOver(false);
        }
      }}
      onDrop={(event) => {
        event.preventDefault();
        setDragOver(false);
        const dropped = event.dataTransfer?.files ? Array.from(event.dataTransfer.files) : [];
        if (dropped.length > 0) addImageFiles(dropped);
      }}
    >
      <input
        ref={fileInputRef}
        type="file"
        accept="image/*"
        multiple
        className="m-composer-file-input"
        aria-hidden="true"
        tabIndex={-1}
        onChange={handleFileChange}
      />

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

      {attachments.length > 0 && (
        <div className="m-attach-strip" role="list" aria-label="Attached images">
          {attachments.map((item) => (
            <div
              key={item.id}
              role="listitem"
              className={`m-attach-chip ${item.status}`}
              title={item.error || `${item.name}${item.bytes ? ` (${formatFileSize(item.bytes)})` : ""}`}
            >
              <img src={item.previewUrl} alt={item.name} className="m-attach-thumb" />
              {item.status === "uploading" && (
                <div className="m-attach-overlay" aria-label="Uploading image">
                  <span className="m-attach-spinner" />
                </div>
              )}
              {item.status === "error" && (
                <button
                  type="button"
                  className="m-attach-overlay retry"
                  aria-label={`Retry uploading ${item.name}`}
                  onClick={() => retryAttachment(item.id)}
                >
                  ↻
                </button>
              )}
              {item.status === "ready" && item.bytes !== undefined && (
                <span className="m-attach-size">{formatFileSize(item.bytes)}</span>
              )}
              <button
                type="button"
                className="m-attach-remove"
                aria-label={`Remove ${item.name}`}
                onClick={() => removeAttachment(item.id)}
              >
                ×
              </button>
            </div>
          ))}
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
        <button
          type="button"
          className={`m-attach-btn${attachments.length > 0 ? " has-items" : ""}`}
          aria-label="Attach image"
          disabled={!paneId}
          onClick={() => {
            if (!paneId) return;
            fileInputRef.current?.click();
          }}
        >
          <svg
            width="18"
            height="18"
            viewBox="0 0 20 20"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.6"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <rect x="2.5" y="3.5" width="15" height="13" rx="2.5" />
            <circle cx="7.25" cy="8" r="1.4" />
            <path d="M17.5 13l-4.2-4.2a1 1 0 0 0-1.4 0L6.5 14.2" />
          </svg>
          {attachments.length > 0 && <span className="m-attach-count">{attachments.length}</span>}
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
          onPaste={handlePaste}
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
          disabled={!canSend}
          aria-label={uploadingCount > 0 ? "Uploading image" : "Send"}
          onPointerDown={keepFocus}
          onPointerUp={(event) => {
            if (event.button !== 0) return;
            sendDraft();
          }}
        >
          {uploadingCount > 0 ? "…" : "Send"}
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
