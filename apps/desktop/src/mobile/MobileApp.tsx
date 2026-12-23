import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  agentBoard,
  controlConnect,
  fleetSnapshot,
  killPane,
  killSession,
  killWindow,
  listenServerStopped,
  listenTreeDirty,
  newSession,
  newWindow,
  paneWrite,
  snapshot,
  tmuxStatus,
  type FleetSnapshot,
} from "../api";
import { boardPanesFromSnapshot } from "../chrome/agentBoard";
import { fleetPanesFromSnapshot } from "../chrome/fleetModel";
import { appShellHeight } from "../ios/posture";
import { useDevicePosture } from "../ios/useDevicePosture";
import {
  getConnectionHealth,
  subscribeConnectionHealth,
  type ConnectionHealth,
} from "../transport";
import type { Snapshot, TmuxStatus } from "../types";
import MobileChatView from "./MobileChatView";
import MobileGitView from "./MobileGitView";
import MobileHomeScreen from "./MobileHomeScreen";
import MobileStatsView from "./MobileStatsView";
import MobileTerminalView from "./MobileTerminalView";
import {
  buildMobileAgents,
  defaultWorkspaceTab,
  findTargetInSnapshot,
  otherWaitingCount,
  resolveInitialTarget,
  type MobileRoute,
  type PaneTarget,
  type WorkspaceTab,
} from "./mobileModel";
import { writeRemoteViewMode } from "./mobileRouting";
import "./mobile.css";

const LAST_PANE_KEY = "sparkmux.mobileLastPaneId";

function readSavedPaneId(): string | null {
  try {
    return window.localStorage.getItem(LAST_PANE_KEY);
  } catch {
    return null;
  }
}

function savePaneId(paneId: string | null) {
  try {
    if (paneId) window.localStorage.setItem(LAST_PANE_KEY, paneId);
    else window.localStorage.removeItem(LAST_PANE_KEY);
  } catch {
    /* ignore */
  }
}

export default function MobileApp() {
  const postureInfo = useDevicePosture();
  const [status, setStatus] = useState<TmuxStatus | null>(null);
  const [snap, setSnap] = useState<Snapshot>({ sessions: [] });
  const [boardRows, setBoardRows] = useState<Awaited<ReturnType<typeof agentBoard>>>([]);
  const [fleetSnap, setFleetSnap] = useState<FleetSnapshot | null>(null);
  const [booted, setBooted] = useState(false);
  const [bootError, setBootError] = useState<string | null>(null);
  const [health, setHealth] = useState<ConnectionHealth>(() => getConnectionHealth());

  const [route, setRoute] = useState<MobileRoute>("home");
  const [target, setTarget] = useState<PaneTarget | null>(null);
  const [tabByPane, setTabByPane] = useState<Record<string, WorkspaceTab>>({});
  const [paneSheetOpen, setPaneSheetOpen] = useState(false);
  const [toast, setToast] = useState<string | null>(null);

  const toastTimer = useRef<number | undefined>(undefined);
  const connectedSessionRef = useRef<string | null>(null);
  const targetRef = useRef(target);
  targetRef.current = target;
  const bootedRef = useRef(booted);
  bootedRef.current = booted;

  const showToast = useCallback((msg: string) => {
    setToast(msg);
    if (toastTimer.current) window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 2600);
  }, []);

  useEffect(() => {
    return subscribeConnectionHealth(setHealth);
  }, []);

  const refreshState = useCallback(async () => {
    try {
      const [st, nextSnap] = await Promise.all([tmuxStatus(), snapshot()]);
      setStatus(st);
      setSnap(nextSnap);
      setBootError(st.error ?? null);

      const panes = boardPanesFromSnapshot(nextSnap);
      const fleetPanes = fleetPanesFromSnapshot(nextSnap);
      const [rows, nextFleet] = await Promise.all([
        panes.length > 0 ? agentBoard(panes).catch(() => []) : Promise.resolve([]),
        fleetPanes.length > 0 ? fleetSnapshot(fleetPanes).catch(() => null) : Promise.resolve(null),
      ]);
      setBoardRows(rows);
      setFleetSnap(nextFleet);

      const builtAgents = buildMobileAgents(nextSnap, rows);
      const curTarget = targetRef.current;
      const curResolved = findTargetInSnapshot(nextSnap, curTarget);

      if (!bootedRef.current) {
        const initial = resolveInitialTarget(nextSnap, builtAgents, readSavedPaneId());
        if (initial) {
          setTarget(initial);
          savePaneId(initial.paneId);
          setRoute("workspace");
        } else {
          setRoute("home");
        }
        setBooted(true);
      } else if (curTarget && !curResolved) {
        const fallback = resolveInitialTarget(nextSnap, builtAgents, null);
        setTarget(fallback);
        savePaneId(fallback?.paneId ?? null);
        if (!fallback) setRoute("home");
      }
    } catch (err) {
      setBootError(String(err));
      setBooted(true);
    }
  }, []);

  useEffect(() => {
    void refreshState();

    let unlistenDirty: (() => void) | undefined;
    let unlistenStopped: (() => void) | undefined;
    void listenTreeDirty(() => {
      void refreshState();
    }).then((fn) => {
      unlistenDirty = fn;
    });
    void listenServerStopped(() => {
      setSnap({ sessions: [] });
      setBoardRows([]);
      setTarget(null);
      setRoute("home");
    }).then((fn) => {
      unlistenStopped = fn;
    });

    const pollId = window.setInterval(() => {
      if (document.visibilityState === "hidden") return;
      void refreshState();
    }, 2500);

    return () => {
      unlistenDirty?.();
      unlistenStopped?.();
      window.clearInterval(pollId);
    };
  }, [refreshState]);

  const agents = useMemo(() => buildMobileAgents(snap, boardRows), [snap, boardRows]);
  const resolved = useMemo(() => findTargetInSnapshot(snap, target), [snap, target]);
  const activePane = resolved?.pane ?? null;
  const activeWin = resolved?.win ?? null;
  const activeSession = resolved?.session ?? null;

  const activeAgent = useMemo(
    () => (activePane ? agents.find((a) => a.paneId === activePane.id) ?? null : null),
    [agents, activePane],
  );

  const activeTab: WorkspaceTab = activePane
    ? tabByPane[activePane.id] ?? defaultWorkspaceTab(activePane.command)
    : "chat";

  function setActiveTab(next: WorkspaceTab) {
    if (!activePane) return;
    setTabByPane((prev) => ({ ...prev, [activePane.id]: next }));
  }

  // Connect control-mode stream for the active session when viewing the live Terminal.
  useEffect(() => {
    if (route !== "workspace" || activeTab !== "term" || !activeSession || !activePane) return;
    if (connectedSessionRef.current === activeSession.name) return;
    connectedSessionRef.current = activeSession.name;
    const cols = Math.max(80, activePane.width || 80);
    const rows = Math.max(24, activePane.height || 24);
    void controlConnect(activeSession.name, cols, rows).catch((err) => {
      connectedSessionRef.current = null;
      showToast(String(err));
    });
  }, [route, activeTab, activeSession, activePane, showToast]);

  function openTarget(next: PaneTarget) {
    setTarget(next);
    savePaneId(next.paneId);
    setPaneSheetOpen(false);
    setRoute("workspace");
  }

  function sendBytes(paneId: string, bytes: number[]) {
    void paneWrite(paneId, bytes).catch((err) => showToast(String(err)));
  }

  async function handleNewSession(name: string) {
    await newSession(name);
    const nextSnap = await snapshot();
    setSnap(nextSnap);
    const created = nextSnap.sessions.find((s) => s.name === name);
    const win = created?.windows[0];
    const pane = win?.panes[0];
    if (created && win && pane) {
      openTarget({ sessionName: created.name, windowId: win.id, paneId: pane.id });
    }
    showToast(`Created "${name}"`);
    void refreshState();
  }

  async function handleNewTab(sessionName: string) {
    await newWindow(sessionName, "shell");
    const nextSnap = await snapshot();
    setSnap(nextSnap);
    const sess = nextSnap.sessions.find((s) => s.name === sessionName);
    const lastWin = sess?.windows[sess.windows.length - 1];
    const pane = lastWin?.panes[0];
    if (sess && lastWin && pane) {
      openTarget({ sessionName: sess.name, windowId: lastWin.id, paneId: pane.id });
    }
    void refreshState();
  }

  async function handleCloseWindow(sessionName: string, windowId: string) {
    await killWindow(windowId);
    if (target?.sessionName === sessionName && target.windowId === windowId) {
      setTarget(null);
      savePaneId(null);
    }
    await refreshState();
  }

  async function handleCloseSession(sessionName: string) {
    await killSession(sessionName);
    if (target?.sessionName === sessionName) {
      setTarget(null);
      savePaneId(null);
    }
    await refreshState();
  }

  function switchToDesktop() {
    writeRemoteViewMode(window.localStorage, "desktop");
    window.location.reload();
  }

  const backBadgeCount = otherWaitingCount(agents, activePane?.id ?? null);
  const hideTabBar = postureInfo.keyboardInsetBottom > 0;

  return (
    <div className="m-app" style={{ height: appShellHeight(postureInfo) }}>
      {health.state === "unauthorized" ? (
        <div className="m-conn-banner error">
          Unauthorized — rescan the pairing QR code from desktop Sparkmux.
        </div>
      ) : health.state === "reconnecting" ? (
        <div className="m-conn-banner">Reconnecting to Sparkmux…</div>
      ) : null}

      {route === "home" || !resolved || !activePane || !activeWin || !activeSession ? (
        <MobileHomeScreen
          agents={agents}
          sessions={snap.sessions}
          activeTarget={target}
          health={health}
          fleet={fleetSnap}
          onSelectTarget={openTarget}
          onSendBytes={sendBytes}
          onNewSession={handleNewSession}
          onNewTab={handleNewTab}
          onCloseWindow={handleCloseWindow}
          onCloseSession={handleCloseSession}
          onRefresh={() => void refreshState()}
          onSwitchToDesktop={switchToDesktop}
          onShowToast={showToast}
        />
      ) : (
        <>
          <header className="m-topbar">
            <button
              type="button"
              className="m-topbar-back"
              aria-label="Back to Agents and Sessions"
              onClick={() => setRoute("home")}
            >
              <span>‹ Back</span>
              {backBadgeCount > 0 && <span className="m-topbar-badge">{backBadgeCount}</span>}
            </button>

            {activeWin.panes.length > 1 ? (
              <button
                type="button"
                className="m-topbar-title-btn"
                onClick={() => setPaneSheetOpen(true)}
                aria-label="Switch pane"
              >
                <span className="m-topbar-session">
                  {activeSession.name} › {activeWin.name || activeWin.id} ({activeWin.panes.length}p) ▾
                </span>
                <span className="m-topbar-sub">
                  {activePane.command || "shell"}
                  {activeAgent?.model ? ` · ${activeAgent.model}` : ""}
                </span>
              </button>
            ) : (
              <div className="m-topbar-title">
                <span className="m-topbar-session">
                  {activeSession.name} › {activeWin.name || activeWin.id}
                </span>
                <span className="m-topbar-sub">
                  {activePane.command || "shell"}
                  {activeAgent?.model ? ` · ${activeAgent.model}` : ""}
                </span>
              </div>
            )}

            <div className="m-topbar-spacer" aria-hidden="true" />
          </header>

          <main className="m-stage">
            {bootError && (
              <div className="m-conn-banner error">{bootError}</div>
            )}

            {activeTab === "chat" && (
              <MobileChatView
                paneId={activePane.id}
                command={activePane.command}
                cwd={activePane.path}
                title={activePane.title}
                pid={activePane.pid}
                pendingAsk={activeWin.pending_ask ?? ""}
                detail={activeAgent?.detail ?? ""}
                attention={activeWin.attention_label}
                agentState={activeAgent?.state}
                onSendBytes={sendBytes}
                onSwitchToTerminal={() => setActiveTab("term")}
                onShowToast={showToast}
              />
            )}

            {activeTab === "term" && (
              <MobileTerminalView
                paneId={activePane.id}
                command={activePane.command}
                tmuxCols={activePane.width}
                tmuxRows={activePane.height}
                pendingAsk={activeWin.pending_ask ?? ""}
                detail={activeAgent?.detail ?? ""}
                attention={activeWin.attention_label}
                agentState={activeAgent?.state}
                isHeadless={Boolean(status?.is_headless)}
                onSendBytes={sendBytes}
                onShowToast={showToast}
              />
            )}

            {activeTab === "git" && (
              <MobileGitView
                command={activePane.command}
                cwd={activePane.path}
                title={activePane.title}
                pid={activePane.pid}
              />
            )}

            {activeTab === "stats" && (
              <MobileStatsView
                sessionName={activeSession.name}
                windowId={activeWin.id}
                windowName={activeWin.name}
                command={activePane.command}
                cwd={activePane.path}
                title={activePane.title}
                pid={activePane.pid}
              />
            )}
          </main>

          {!hideTabBar && (
            <nav className="m-tabbar" role="tablist" aria-label="Workspace sections">
              <button
                type="button"
                role="tab"
                aria-selected={activeTab === "chat"}
                className={`m-tab-btn${activeTab === "chat" ? " active" : ""}`}
                onClick={() => setActiveTab("chat")}
              >
                <span className="m-tab-icon" aria-hidden="true">
                  <svg
                    width="16"
                    height="16"
                    viewBox="0 0 16 16"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.5"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <path d="M3 3.5h10a1.5 1.5 0 0 1 1.5 1.5v5.5A1.5 1.5 0 0 1 13 12H6.5L3 14v-2A1.5 1.5 0 0 1 1.5 10.5V5A1.5 1.5 0 0 1 3 3.5Z" />
                  </svg>
                </span>
                <span>Chat</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={activeTab === "term"}
                className={`m-tab-btn${activeTab === "term" ? " active" : ""}`}
                onClick={() => setActiveTab("term")}
              >
                <span aria-hidden="true">⌘</span>
                <span>Term</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={activeTab === "git"}
                className={`m-tab-btn${activeTab === "git" ? " active" : ""}`}
                onClick={() => setActiveTab("git")}
              >
                <span aria-hidden="true">⬡</span>
                <span>Git</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={activeTab === "stats"}
                className={`m-tab-btn${activeTab === "stats" ? " active" : ""}`}
                onClick={() => setActiveTab("stats")}
              >
                <span className="m-tab-icon" aria-hidden="true">
                  <svg
                    width="16"
                    height="16"
                    viewBox="0 0 16 16"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.6"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <path d="M2.5 13.5h11" />
                    <path d="M4.5 11V8" />
                    <path d="M8 11V3.5" />
                    <path d="M11.5 11V6" />
                  </svg>
                </span>
                <span>Stats</span>
              </button>
            </nav>
          )}

          {paneSheetOpen && activeWin.panes.length > 1 && (
            <div className="m-sheet-backdrop" onClick={() => setPaneSheetOpen(false)}>
              <div className="m-sheet" onClick={(e) => e.stopPropagation()}>
                <h2>
                  {activeSession.name} › {activeWin.name || activeWin.id}
                </h2>
                <div className="m-card-stack">
                  {activeWin.panes.map((p) => (
                    <button
                      key={p.id}
                      type="button"
                      className={`m-btn${p.id === activePane.id ? " primary" : ""}`}
                      style={{ textAlign: "left", display: "flex", justifyContent: "space-between" }}
                      onClick={() =>
                        openTarget({
                          sessionName: activeSession.name,
                          windowId: activeWin.id,
                          paneId: p.id,
                        })
                      }
                    >
                      <span>
                        {p.id} · {p.command || "shell"}
                      </span>
                      <span>
                        {p.width}×{p.height}
                      </span>
                    </button>
                  ))}
                </div>
                <div className="m-sheet-actions">
                  <button
                    type="button"
                    className="m-btn danger"
                    onClick={() => {
                      setPaneSheetOpen(false);
                      void killPane(activePane.id)
                        .then(() => refreshState())
                        .catch((err) => showToast(String(err)));
                    }}
                  >
                    Close Pane
                  </button>
                  <button type="button" className="m-btn" onClick={() => setPaneSheetOpen(false)}>
                    Done
                  </button>
                </div>
              </div>
            </div>
          )}
        </>
      )}

      {toast && <div className="m-toast">{toast}</div>}
    </div>
  );
}
