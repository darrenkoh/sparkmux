import { useState } from "react";

import type { FleetSnapshot } from "../api";
import type { ConnectionHealth } from "../transport";
import { formatUsd } from "../chrome/analyticsFormat";
import { fleetCacheRatio, fleetTotalUsd } from "../chrome/fleetModel";
import { shortModelName } from "../chrome/miniStatModel";
import { extractQuickOptions, quickOptionBytes, type QuickOption } from "../ios/quickReplyLogic";
import type { Session } from "../types";
import type { HomeFilter, MobileAgentItem, PaneTarget } from "./mobileModel";

export interface MobileHomeScreenProps {
  agents: MobileAgentItem[];
  sessions: Session[];
  activeTarget: PaneTarget | null;
  health: ConnectionHealth;
  fleet?: FleetSnapshot | null;
  onSelectTarget: (target: PaneTarget) => void;
  onSendBytes: (paneId: string, bytes: number[]) => void;
  onNewSession: (name: string) => Promise<void>;
  onNewTab: (sessionName: string) => Promise<void>;
  onCloseWindow: (sessionName: string, windowId: string) => Promise<void>;
  onCloseSession: (sessionName: string) => Promise<void>;
  onRefresh: () => void;
  onSwitchToDesktop: () => void;
  onShowToast: (msg: string) => void;
}

function dotClass(agent: MobileAgentItem): string {
  if (agent.waiting) return "waiting";
  const s = agent.state.trim().toLowerCase();
  if (s.includes("fail")) return "failed";
  if (s.includes("run")) return "running";
  return "";
}

export default function MobileHomeScreen({
  agents,
  sessions,
  activeTarget,
  health,
  fleet,
  onSelectTarget,
  onSendBytes,
  onNewSession,
  onNewTab,
  onCloseWindow,
  onCloseSession,
  onRefresh,
  onSwitchToDesktop,
  onShowToast,
}: MobileHomeScreenProps) {
  const [filter, setFilter] = useState<HomeFilter>("all");
  const [overflowOpen, setOverflowOpen] = useState(false);
  const [sessionMenu, setSessionMenu] = useState<string | null>(null);
  const [newSessionOpen, setNewSessionOpen] = useState(false);
  const [newSessionName, setNewSessionName] = useState("");
  const [confirmClose, setConfirmClose] = useState<
    | { kind: "session"; sessionName: string }
    | { kind: "window"; sessionName: string; windowId: string; windowName: string }
    | null
  >(null);
  const [busy, setBusy] = useState(false);

  const waitingAgents = agents.filter((a) => a.waiting);
  const activeAgents = agents.filter((a) => !a.waiting);

  const resumeInfo = (() => {
    if (!activeTarget) return null;
    const sess = sessions.find((s) => s.name === activeTarget.sessionName);
    const win = sess?.windows.find((w) => w.id === activeTarget.windowId);
    if (!sess || !win) return null;
    return `${sess.name} › ${win.name || win.id}`;
  })();

  function sendQuickOption(agent: MobileAgentItem, option: QuickOption) {
    onSendBytes(agent.paneId, quickOptionBytes(option));
    onShowToast(`Sent "${option.label}" to ${agent.windowName}`);
  }

  async function submitNewSession(event: React.FormEvent) {
    event.preventDefault();
    const trimmed = newSessionName.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    try {
      await onNewSession(trimmed);
      setNewSessionName("");
      setNewSessionOpen(false);
    } catch (err) {
      onShowToast(String(err));
    } finally {
      setBusy(false);
    }
  }

  async function runConfirmClose() {
    if (!confirmClose || busy) return;
    setBusy(true);
    try {
      if (confirmClose.kind === "session") {
        await onCloseSession(confirmClose.sessionName);
      } else {
        await onCloseWindow(confirmClose.sessionName, confirmClose.windowId);
      }
      setConfirmClose(null);
    } catch (err) {
      onShowToast(String(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <header className="m-topbar">
        <div className="m-topbar-brand">
          <span className={`m-conn-dot ${health.state}`} aria-hidden="true" />
          <span>Sparkmux</span>
          {health.state === "connected" && health.rttMs != null && (
            <span className="m-rtt-label">{health.rttMs}ms</span>
          )}
        </div>
        <div className="m-topbar-actions">
          <button
            type="button"
            className="m-icon-pill primary"
            onClick={() => {
              setOverflowOpen(false);
              setNewSessionName("");
              setNewSessionOpen(true);
            }}
          >
            + Session
          </button>
          <button
            type="button"
            className="m-icon-pill"
            aria-label="Menu"
            aria-expanded={overflowOpen}
            onClick={() => setOverflowOpen((v) => !v)}
          >
            ⋯
          </button>
          {overflowOpen && (
            <div className="m-popover" role="menu">
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setOverflowOpen(false);
                  onRefresh();
                }}
              >
                <span>↻ Refresh</span>
              </button>
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setOverflowOpen(false);
                  onSwitchToDesktop();
                }}
              >
                <span>Desktop Shell View</span>
              </button>
            </div>
          )}
        </div>
      </header>

      <nav className="m-home-filters" aria-label="Filter inbox">
        <button
          type="button"
          className={`m-seg-btn${filter === "all" ? " active" : ""}`}
          onClick={() => setFilter("all")}
        >
          All
        </button>
        <button
          type="button"
          className={`m-seg-btn${waitingAgents.length > 0 ? " waiting-hot" : ""}${filter === "waiting" ? " active" : ""}`}
          onClick={() => setFilter("waiting")}
        >
          Waiting ({waitingAgents.length})
        </button>
        <button
          type="button"
          className={`m-seg-btn${filter === "sessions" ? " active" : ""}`}
          onClick={() => setFilter("sessions")}
        >
          Sessions ({sessions.length})
        </button>
      </nav>

      <div className="m-scroll">
        <div className="m-home-body">
          {resumeInfo && activeTarget && (
            <button
              type="button"
              className="m-resume-bar"
              onClick={() => onSelectTarget(activeTarget)}
            >
              <span>Resume: {resumeInfo}</span>
              <strong>Open ›</strong>
            </button>
          )}

          {fleet && (fleet.collisions.length > 0 || fleet.agents.length > 0) && (
            <section className="m-fleet-strip" aria-label="SparkMux Fleet status">
              <div className="m-fleet-metrics">
                <span>
                  ❖ Fleet <b>{fleet.agents.length}</b>
                </span>
                <span>
                  Spend <b>{formatUsd(fleetTotalUsd(fleet))}</b>
                </span>
                <span>
                  Cache <b>{fleetCacheRatio(fleet).toFixed(0)}%</b>
                </span>
              </div>
              {fleet.collisions.slice(0, 3).map((col) => {
                const first = col.participants[0];
                const isRace = col.severity === "active_race";
                return (
                  <button
                    key={col.id}
                    type="button"
                    className={`m-fleet-col ${isRace ? "race" : "hotspot"}`}
                    onClick={() => {
                      if (first) {
                        onSelectTarget({
                          sessionName: first.session,
                          windowId: first.window_id,
                          paneId: first.pane_id,
                        });
                      }
                    }}
                  >
                    <span className="m-fleet-col-badge">
                      {isRace ? "⚠ RACE" : "▲ HOTSPOT"}
                    </span>
                    <span className="m-fleet-col-path">{col.path}</span>
                    <span className="m-fleet-col-meta">{col.overlap_summary}</span>
                  </button>
                );
              })}
            </section>
          )}

          {(filter === "all" || filter === "waiting") && (
            <section aria-label="Needs input">
              <h2 className="m-section-head">
                <span>Needs Input</span>
                <span>{waitingAgents.length}</span>
              </h2>
              {waitingAgents.length === 0 ? (
                <div className="m-empty">
                  <p>No agents are waiting for input.</p>
                </div>
              ) : (
                <div className="m-card-stack">
                  {waitingAgents.map((agent) => {
                    const ask = (agent.pendingAsk || agent.detail).trim();
                    const options = extractQuickOptions(ask);
                    const model = shortModelName(agent.model);
                    return (
                      <article key={`${agent.session}:${agent.paneId}`} className="m-agent-card waiting">
                        <button
                          type="button"
                          className="m-agent-card-tap"
                          onClick={() =>
                            onSelectTarget({
                              sessionName: agent.session,
                              windowId: agent.windowId,
                              paneId: agent.paneId,
                            })
                          }
                        >
                          <div className="m-agent-card-head">
                            <div className="m-agent-title">
                              <span className="m-state-dot waiting" aria-hidden="true" />
                              <span>
                                {agent.session} › {agent.windowName}
                              </span>
                            </div>
                            {model && <span className="m-model-pill">{model}</span>}
                          </div>
                          {ask && <p className="m-agent-ask">{ask}</p>}
                        </button>
                        {options.length > 0 && (
                          <div className="m-chip-row">
                            {options.map((opt) => (
                              <button
                                key={opt.label}
                                type="button"
                                className="m-chip-btn"
                                onClick={() => sendQuickOption(agent, opt)}
                              >
                                {opt.label}
                              </button>
                            ))}
                          </div>
                        )}
                      </article>
                    );
                  })}
                </div>
              )}
            </section>
          )}

          {filter === "all" && activeAgents.length > 0 && (
            <section aria-label="Agents">
              <h2 className="m-section-head">
                <span>Agents</span>
                <span>{activeAgents.length}</span>
              </h2>
              <div className="m-card-stack">
                {activeAgents.map((agent) => {
                  const model = shortModelName(agent.model);
                  return (
                    <article key={`${agent.session}:${agent.paneId}`} className="m-agent-card">
                      <button
                        type="button"
                        className="m-agent-card-tap"
                        onClick={() =>
                          onSelectTarget({
                            sessionName: agent.session,
                            windowId: agent.windowId,
                            paneId: agent.paneId,
                          })
                        }
                      >
                        <div className="m-agent-card-head">
                          <div className="m-agent-title">
                            <span className={`m-state-dot ${dotClass(agent)}`} aria-hidden="true" />
                            <span>
                              {agent.session} › {agent.windowName}
                            </span>
                          </div>
                          <span className="m-model-pill">{model || agent.state}</span>
                        </div>
                        {agent.detail.trim() && <p className="m-agent-detail">{agent.detail}</p>}
                      </button>
                    </article>
                  );
                })}
              </div>
            </section>
          )}

          {(filter === "all" || filter === "sessions") && (
            <section aria-label="Sessions">
              <h2 className="m-section-head">
                <span>Sessions</span>
                <span>{sessions.length}</span>
              </h2>
              {sessions.length === 0 ? (
                <div className="m-empty">
                  <p>No active tmux sessions yet.</p>
                  <button
                    type="button"
                    className="m-btn primary"
                    onClick={() => {
                      setNewSessionName("");
                      setNewSessionOpen(true);
                    }}
                  >
                    + Create Session
                  </button>
                </div>
              ) : (
                <div className="m-card-stack">
                  {sessions.map((session) => (
                    <div key={session.name} className="m-session-card">
                      <div className="m-session-head">
                        <strong>{session.name}</strong>
                        <button
                          type="button"
                          className="m-session-btn"
                          onClick={() =>
                            void onNewTab(session.name).catch((err) => onShowToast(String(err)))
                          }
                        >
                          + Tab
                        </button>
                        <button
                          type="button"
                          className="m-session-btn"
                          aria-label={`Session actions for ${session.name}`}
                          onClick={() =>
                            setSessionMenu((cur) => (cur === session.name ? null : session.name))
                          }
                        >
                          ⋯
                        </button>
                        {sessionMenu === session.name && (
                          <div className="m-popover" role="menu">
                            <button
                              type="button"
                              role="menuitem"
                              className="danger"
                              onClick={() => {
                                setSessionMenu(null);
                                setConfirmClose({ kind: "session", sessionName: session.name });
                              }}
                            >
                              <span>Close Session</span>
                            </button>
                          </div>
                        )}
                      </div>
                      <div className="m-window-list">
                        {session.windows.map((win) => {
                          const targetPane = win.panes.find((p) => p.active) ?? win.panes[0];
                          const isWaiting =
                            win.attention_label === "needs_user" ||
                            win.pending_ask.trim().length > 0;
                          const isFailed = win.attention_label === "failed";
                          return (
                            <div key={win.id} className="m-window-row">
                              <button
                                type="button"
                                className="m-window-open"
                                onClick={() => {
                                  if (!targetPane) return;
                                  onSelectTarget({
                                    sessionName: session.name,
                                    windowId: win.id,
                                    paneId: targetPane.id,
                                  });
                                }}
                              >
                                <span className="m-window-name">
                                  {(isWaiting || isFailed) && (
                                    <span
                                      className={`m-state-dot ${isWaiting ? "waiting" : "failed"}`}
                                      aria-hidden="true"
                                    />
                                  )}
                                  <span>{win.name || win.id}</span>
                                </span>
                                <span className="m-window-meta">
                                  {win.panes.length}p ›
                                </span>
                              </button>
                              <button
                                type="button"
                                className="m-window-close"
                                aria-label={`Close ${win.name || win.id}`}
                                onClick={() =>
                                  setConfirmClose({
                                    kind: "window",
                                    sessionName: session.name,
                                    windowId: win.id,
                                    windowName: win.name || win.id,
                                  })
                                }
                              >
                                ×
                              </button>
                            </div>
                          );
                        })}
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </section>
          )}
        </div>
      </div>

      {newSessionOpen && (
        <div className="m-sheet-backdrop" onClick={() => setNewSessionOpen(false)}>
          <form
            className="m-sheet"
            onClick={(e) => e.stopPropagation()}
            onSubmit={(e) => void submitNewSession(e)}
          >
            <h2>New Session</h2>
            <input
              type="text"
              autoFocus
              value={newSessionName}
              placeholder="Session name (e.g. api-refactor)"
              aria-label="New session name"
              onChange={(e) => setNewSessionName(e.target.value)}
            />
            <div className="m-sheet-actions">
              <button type="button" className="m-btn" onClick={() => setNewSessionOpen(false)}>
                Cancel
              </button>
              <button
                type="submit"
                className="m-btn primary"
                disabled={busy || newSessionName.trim().length === 0}
              >
                {busy ? "Creating…" : "Create"}
              </button>
            </div>
          </form>
        </div>
      )}

      {confirmClose && (
        <div className="m-sheet-backdrop" onClick={() => setConfirmClose(null)}>
          <div className="m-sheet" onClick={(e) => e.stopPropagation()}>
            <h2>
              {confirmClose.kind === "session"
                ? `Close session "${confirmClose.sessionName}"?`
                : `Close tab "${confirmClose.windowName}"?`}
            </h2>
            <p style={{ margin: 0, color: "#94a3b8", fontSize: 13.5 }}>
              {confirmClose.kind === "session"
                ? "This terminates all windows and processes inside the tmux session."
                : "This closes the window and its panes."}
            </p>
            <div className="m-sheet-actions">
              <button type="button" className="m-btn" onClick={() => setConfirmClose(null)}>
                Cancel
              </button>
              <button
                type="button"
                className="m-btn danger"
                disabled={busy}
                onClick={() => void runConfirmClose()}
              >
                {busy ? "Closing…" : "Close"}
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}
