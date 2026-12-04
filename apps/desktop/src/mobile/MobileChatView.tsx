import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import { paneArtifacts, type ArtifactFeed } from "../api";
import { MarkdownContent } from "../chrome/MarkdownContent";
import {
  emptyOutputText,
  turnIntermediateSteps,
  type ArtifactEntry,
  type ArtifactTurn,
} from "../chrome/artifactModel";
import MobileComposerBar from "./MobileComposerBar";
import {
  chatReplyBlockId,
  chatUserBlockId,
  chronologicalTurns,
  formatChatTurnSummary,
  isChatBlockExpanded,
  latestReplyBlockId,
} from "./mobileModel";

export interface MobileChatViewProps {
  paneId: string;
  command: string;
  cwd: string;
  title: string;
  pid: number;
  pendingAsk: string;
  detail: string;
  attention: string | null | undefined;
  agentState?: string | null;
  onSendBytes: (paneId: string, bytes: number[]) => void;
  onSwitchToTerminal: () => void;
  onShowToast: (msg: string) => void;
}

const MAX_COLLAPSED_LINES = 5;

function stepKindClass(kind: string): string {
  if (kind === "reasoning" || kind === "tool" || kind === "tool_result") return kind;
  return "";
}

function stepLabel(step: ArtifactEntry): string {
  if (step.label) return step.label;
  if (step.kind === "reasoning") return "Thinking";
  if (step.kind === "tool") return "Tool";
  if (step.kind === "tool_result") return "Result";
  return step.kind;
}

function ignoreBlockTap(event: React.MouseEvent): boolean {
  const target = event.target;
  if (target instanceof HTMLElement && target.closest("a, button")) {
    return true;
  }
  const sel = window.getSelection?.();
  if (sel && sel.toString().length > 0) return true;
  return false;
}

function CollapsibleMessage({
  variant,
  expanded,
  onToggle,
  header,
  contentKey,
  children,
}: {
  variant: "user" | "assistant";
  expanded: boolean;
  onToggle: () => void;
  header?: React.ReactNode;
  contentKey: string;
  children: React.ReactNode;
}) {
  const bodyRef = useRef<HTMLDivElement>(null);
  const [overflows, setOverflows] = useState(false);

  useLayoutEffect(() => {
    const el = bodyRef.current;
    if (!el) return;
    const measure = () => {
      const style = window.getComputedStyle(el);
      const lineH = parseFloat(style.lineHeight) || 22;
      const limit = Math.ceil(lineH * MAX_COLLAPSED_LINES) + 2;
      setOverflows(el.scrollHeight > limit);
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [contentKey, expanded]);

  const clamped = !expanded && overflows;
  const className =
    variant === "user"
      ? `m-chat-user${overflows ? " is-collapsible" : ""}${clamped ? " is-collapsed" : ""}`
      : `m-chat-assistant${overflows ? " is-collapsible" : ""}${clamped ? " is-collapsed" : ""}`;

  return (
    <article
      className={className}
      aria-expanded={overflows ? expanded : undefined}
      onClick={(event) => {
        if (!overflows || ignoreBlockTap(event)) return;
        onToggle();
      }}
    >
      {header}
      <div
        ref={bodyRef}
        className={`m-chat-block-body${variant === "user" ? " user" : " assistant"}${clamped ? " clamped" : ""}`}
      >
        {children}
      </div>
      {overflows && (
        <div className="m-chat-toggle-hint" aria-hidden="true">
          {expanded ? "Tap to collapse ▴" : "Tap to expand ▾"}
        </div>
      )}
    </article>
  );
}

export default function MobileChatView({
  paneId,
  command,
  cwd,
  title,
  pid,
  pendingAsk,
  detail,
  attention,
  agentState,
  onSendBytes,
  onSwitchToTerminal,
  onShowToast,
}: MobileChatViewProps) {
  const [feed, setFeed] = useState<ArtifactFeed | null>(null);
  const [expandedTurns, setExpandedTurns] = useState<Set<string>>(() => new Set());
  const [blockOverrides, setBlockOverrides] = useState<Record<string, boolean>>({});
  const [followBottom, setFollowBottom] = useState(true);
  const scrollRef = useRef<HTMLDivElement>(null);
  const paramsRef = useRef({ command, cwd, title, pid });
  paramsRef.current = { command, cwd, title, pid };

  useEffect(() => {
    setFeed(null);
    setBlockOverrides({});
    setExpandedTurns(new Set());
    setFollowBottom(true);
    let cancelled = false;
    const tick = () => {
      const { command: c, cwd: d, title: t, pid: p } = paramsRef.current;
      void paneArtifacts(c, d, t, p)
        .then((next) => {
          if (cancelled) return;
          setFeed((prev) => {
            if (
              prev &&
              prev.cli === next.cli &&
              prev.transcript_path === next.transcript_path &&
              prev.file_len === next.file_len &&
              prev.entries.length === next.entries.length &&
              prev.error === next.error
            ) {
              const prevLast = prev.entries[prev.entries.length - 1];
              const nextLast = next.entries[next.entries.length - 1];
              if (
                prevLast?.id === nextLast?.id &&
                prevLast?.body === nextLast?.body &&
                prevLast?.label === nextLast?.label
              ) {
                return prev;
              }
            }
            return next;
          });
        })
        .catch(() => {
          if (cancelled) return;
          setFeed(
            (prev) =>
              prev ?? {
                cli: null,
                transcript_path: null,
                file_len: 0,
                entries: [],
                error: "Could not read transcript.",
              },
          );
        });
    };
    tick();
    const id = window.setInterval(tick, 1000);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [paneId, command, cwd, pid]);

  const rawEntries = feed?.entries ?? [];
  const turns = useMemo(() => chronologicalTurns(rawEntries), [rawEntries]);
  const latestReplyId = useMemo(() => latestReplyBlockId(turns), [turns]);
  const emptyMsg = emptyOutputText(feed, rawEntries.length, 0);

  const tailSig = useMemo(() => {
    const last = rawEntries[rawEntries.length - 1];
    return `${turns.length}:${last?.id ?? ""}:${last?.body.length ?? 0}`;
  }, [turns.length, rawEntries]);

  useLayoutEffect(() => {
    if (!followBottom) return;
    const el = scrollRef.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
  }, [followBottom, tailSig, paneId]);

  function onScroll() {
    const el = scrollRef.current;
    if (!el) return;
    const nearBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 64;
    setFollowBottom(nearBottom);
  }

  function jumpToBottom() {
    const el = scrollRef.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
    setFollowBottom(true);
  }

  function toggleTurnSteps(turnId: string) {
    setExpandedTurns((prev) => {
      const next = new Set(prev);
      if (next.has(turnId)) next.delete(turnId);
      else next.add(turnId);
      return next;
    });
  }

  function toggleBlock(blockId: string, currentlyExpanded: boolean) {
    setBlockOverrides((prev) => ({ ...prev, [blockId]: !currentlyExpanded }));
  }

  return (
    <div className="m-chat-wrap">
      <div className="m-chat-scroll" ref={scrollRef} onScroll={onScroll}>
        {emptyMsg ? (
          <div className="m-empty">
            <p>{emptyMsg}</p>
            <button type="button" className="m-btn primary" onClick={onSwitchToTerminal}>
              Open Live Terminal
            </button>
          </div>
        ) : (
          turns.map((turn: ArtifactTurn) => {
            const steps = turnIntermediateSteps(turn);
            const open = expandedTurns.has(turn.id);
            const summary = formatChatTurnSummary(steps);
            const latestStep = steps[steps.length - 1];
            const userId = chatUserBlockId(turn.id);
            const replyId = chatReplyBlockId(turn.id);
            const userExpanded = isChatBlockExpanded(userId, latestReplyId, blockOverrides);
            const replyExpanded = isChatBlockExpanded(replyId, latestReplyId, blockOverrides);

            return (
              <div key={turn.id} className="m-chat-turn">
                {turn.user && turn.user.body.trim() && (
                  <CollapsibleMessage
                    variant="user"
                    expanded={userExpanded}
                    onToggle={() => toggleBlock(userId, userExpanded)}
                    contentKey={`${userId}:${turn.user.body.length}`}
                  >
                    {turn.user.body.trim()}
                  </CollapsibleMessage>
                )}

                {(steps.length > 0 || turn.pending) && (
                  <>
                    <button
                      type="button"
                      className={`m-chat-steps-toggle${turn.pending ? " working" : ""}`}
                      aria-expanded={open}
                      onClick={() => toggleTurnSteps(turn.id)}
                    >
                      <span>
                        {turn.pending
                          ? latestStep
                            ? `Working · ${stepLabel(latestStep)}`
                            : "Working…"
                          : summary || "Steps"}
                      </span>
                      <span>{open ? "▾" : "▸"}</span>
                    </button>

                    {open && steps.length > 0 && (
                      <div className="m-chat-steps-list">
                        {steps.map((step) => (
                          <div key={step.id} className="m-chat-step">
                            <div className={`m-chat-step-head ${stepKindClass(step.kind)}`}>
                              <span>{stepLabel(step)}</span>
                              {step.model && <span>{step.model}</span>}
                            </div>
                            <div className="m-chat-step-body">
                              <MarkdownContent content={step.body} kind={step.kind} />
                            </div>
                          </div>
                        ))}
                      </div>
                    )}
                  </>
                )}

                {turn.reply && (
                  <CollapsibleMessage
                    variant="assistant"
                    expanded={replyExpanded}
                    onToggle={() => toggleBlock(replyId, replyExpanded)}
                    contentKey={`${replyId}:${turn.reply.body.length}`}
                    header={
                      <div className="m-chat-assistant-meta">
                        <span>{feed?.cli ? feed.cli.toUpperCase() : "ASSISTANT"}</span>
                        {turn.reply.model && <span>{turn.reply.model}</span>}
                      </div>
                    }
                  >
                    <MarkdownContent content={turn.reply.body} kind="assistant" />
                  </CollapsibleMessage>
                )}
              </div>
            );
          })
        )}
      </div>

      {!followBottom && (
        <button type="button" className="m-jump-live" onClick={jumpToBottom}>
          ↓ Latest
        </button>
      )}

      <MobileComposerBar
        paneId={paneId}
        paneCommand={command}
        pendingAsk={pendingAsk}
        detail={detail}
        attention={attention}
        agentState={agentState}
        sendBytes={onSendBytes}
        onShowToast={onShowToast}
      />
    </div>
  );
}
