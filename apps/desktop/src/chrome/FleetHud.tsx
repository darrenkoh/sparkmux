import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  fleetCollisionDiff,
  fleetRelayBrief,
  fleetSnapshot,
  fleetWorktreeAdopt,
  fleetWorktreeList,
  fleetWorktreePrune,
  fleetWorktreeSpawn,
  paneWrite,
  type CollisionDiffResponse,
  type FileCollision,
  type FleetAgentRow,
  type FleetPaneInput,
  type FleetSnapshot,
  type WorktreeInfo,
} from "../api";
import type { Snapshot } from "../types";
import { formatDuration, formatNum, formatUsd } from "./analyticsFormat";
import {
  agentCacheSavingsUsd,
  agentEstimatedUsd,
  agentStateTone,
  burnCacheRatio,
  burnSegments,
  cliGlyph,
  collisionDiffKey,
  encodeInlineReplyBytes,
  encodeInterruptBytes,
  fleetCacheRatio,
  fleetPanesFromSnapshot,
  fleetSnapshotSignature,
  fleetTotalCacheSavingsUsd,
  fleetTotalUsd,
} from "./fleetModel";
import { shortModelName } from "./miniStatModel";

export type FleetTab = "radar" | "deck" | "dispatch" | "burn";

export interface FleetHudProps {
  snapshot: Snapshot;
  activeSession: string | null;
  activeCwd: string;
  initialFleet?: FleetSnapshot | null;
  onClose: () => void;
  onPopOut?: () => void;
  isStandaloneWindow?: boolean;
  onSelectPane?: (session: string, windowId: string, paneId: string) => void;
  onRefreshTree?: () => void;
  onToast?: (msg: string) => void;
}

const CLI_CHOICES: { id: string; label: string; glyph: string; tone: string }[] = [
  { id: "claude", label: "Claude Code", glyph: "✳", tone: "cli-claude" },
  { id: "grok", label: "Grok Build", glyph: "/", tone: "cli-grok" },
  { id: "agy", label: "Antigravity CLI", glyph: "✦", tone: "cli-agy" },
  { id: "droid", label: "Factory Droid", glyph: "●", tone: "cli-droid" },
];

export default function FleetHud({
  snapshot,
  activeSession,
  activeCwd,
  initialFleet,
  onClose,
  onPopOut,
  isStandaloneWindow = false,
  onSelectPane,
  onRefreshTree,
  onToast,
}: FleetHudProps) {
  const [tab, setTab] = useState<FleetTab>("radar");
  const [fleet, setFleet] = useState<FleetSnapshot | null>(initialFleet ?? null);
  const [loading, setLoading] = useState(!initialFleet);
  const [error, setError] = useState<string | null>(null);
  const [localToast, setLocalToast] = useState<string | null>(null);

  // Collision Radar state
  const [selectedCollisionId, setSelectedCollisionId] = useState<string | null>(null);
  const [collisionDiff, setCollisionDiff] = useState<CollisionDiffResponse | null>(null);
  const [diffLoading, setDiffLoading] = useState(false);

  // Fleet Deck inline triage + Cross-Agent Relay state
  const [replyDrafts, setReplyDrafts] = useState<Record<string, string>>({});
  const [relaySource, setRelaySource] = useState<FleetAgentRow | null>(null);
  const [relayTargetPane, setRelayTargetPane] = useState<string>("");
  const [relayTemplate, setRelayTemplate] = useState<"review" | "tests" | "continue">("review");
  const [relayBriefText, setRelayBriefText] = useState<string>("");
  const [relayLoading, setRelayLoading] = useState(false);

  // Worktree Dispatch & Race Judge state
  const [selectedRepoCwd, setSelectedRepoCwd] = useState<string>(activeCwd);
  const [selectedClis, setSelectedClis] = useState<string[]>(["claude", "grok"]);
  const [branchPrefix, setBranchPrefix] = useState<string>("feat/fleet-task");
  const [seedPrompt, setSeedPrompt] = useState<string>("");
  const [dispatchBusy, setDispatchBusy] = useState(false);
  const [worktrees, setWorktrees] = useState<WorktreeInfo[]>([]);
  const [wtLoading, setWtLoading] = useState(false);
  const [commitUncommitted, setCommitUncommitted] = useState(true);
  const [pruneOnAdopt, setPruneOnAdopt] = useState(true);
  const [adoptBusy, setAdoptBusy] = useState<string | null>(null);

  const notify = useCallback(
    (msg: string) => {
      if (onToast) {
        onToast(msg);
      } else {
        setLocalToast(msg);
        window.setTimeout(() => setLocalToast((cur) => (cur === msg ? null : cur)), 3200);
      }
    },
    [onToast],
  );

  const panes = useMemo(() => fleetPanesFromSnapshot(snapshot), [snapshot]);
  const panesRef = useRef<FleetPaneInput[]>(panes);
  panesRef.current = panes;

  const paneInputByIdRef = useRef<Map<string, FleetPaneInput>>(new Map());
  paneInputByIdRef.current = useMemo(() => {
    const map = new Map<string, FleetPaneInput>();
    for (const p of panes) map.set(p.pane_id, p);
    return map;
  }, [panes]);

  const selectedRepoCwdRef = useRef(selectedRepoCwd);
  selectedRepoCwdRef.current = selectedRepoCwd;
  const lastFleetSigRef = useRef<string>(
    initialFleet ? fleetSnapshotSignature(initialFleet) : "",
  );
  const fleetInFlightRef = useRef(false);

  const refreshFleet = useCallback(async () => {
    if (fleetInFlightRef.current) return;
    fleetInFlightRef.current = true;
    try {
      const next = await fleetSnapshot(panesRef.current);
      const sig = fleetSnapshotSignature(next);
      if (sig !== lastFleetSigRef.current) {
        lastFleetSigRef.current = sig;
        setFleet(next);
      }
      setError(null);
      if (next.collisions.length > 0) {
        setSelectedCollisionId((cur) =>
          cur && next.collisions.some((c) => c.id === cur) ? cur : next.collisions[0].id,
        );
      } else {
        setSelectedCollisionId(null);
      }
      if (!selectedRepoCwdRef.current && next.repos.length > 0) {
        setSelectedRepoCwd(next.repos[0].primary_path);
      }
    } catch (err) {
      setError(String(err));
    } finally {
      fleetInFlightRef.current = false;
      setLoading(false);
    }
  }, []);

  // Re-poll when pane count/IDs actually change, plus a calm steady 2.5s interval.
  const paneIdsKey = useMemo(
    () => panes.map((p) => `${p.pane_id}:${p.command}:${p.cwd}`).join("|"),
    [panes],
  );

  useEffect(() => {
    void refreshFleet();
  }, [paneIdsKey, refreshFleet]);

  useEffect(() => {
    const id = window.setInterval(() => {
      if (document.visibilityState === "hidden") return;
      void refreshFleet();
    }, 2500);
    return () => window.clearInterval(id);
  }, [refreshFleet]);

  // Escape closes overlay
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !isStandaloneWindow) {
        if (relaySource) {
          setRelaySource(null);
        } else {
          onClose();
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [isStandaloneWindow, onClose, relaySource]);

  const activeCollision: FileCollision | null = useMemo(() => {
    if (!fleet || fleet.collisions.length === 0) return null;
    return fleet.collisions.find((c) => c.id === selectedCollisionId) ?? fleet.collisions[0];
  }, [fleet, selectedCollisionId]);

  const activeCollisionRef = useRef<FileCollision | null>(activeCollision);
  activeCollisionRef.current = activeCollision;
  const activeCollisionKey = useMemo(() => collisionDiffKey(activeCollision), [activeCollision]);
  const lastDiffPathRef = useRef<string | null>(null);

  // Load side-by-side hunk diff ONLY when the collision key actually changes,
  // keeping existing diff visible in-place when refreshing the same file (zero flicker).
  useEffect(() => {
    const col = activeCollisionRef.current;
    if (!col || !activeCollisionKey || tab !== "radar") {
      lastDiffPathRef.current = null;
      setCollisionDiff(null);
      setDiffLoading(false);
      return;
    }
    let cancelled = false;
    const switchingFile = lastDiffPathRef.current !== col.path;
    if (switchingFile) {
      setDiffLoading(true);
    }
    void fleetCollisionDiff(
      col.path,
      col.severity,
      col.participants.map((p) => ({
        pane_id: p.pane_id,
        cli: p.cli,
        branch: p.branch,
        worktree_path: p.worktree_path,
      })),
    )
      .then((res) => {
        if (!cancelled) {
          lastDiffPathRef.current = col.path;
          setCollisionDiff(res);
        }
      })
      .catch(() => {
        if (!cancelled && switchingFile) {
          setCollisionDiff(null);
        }
      })
      .finally(() => {
        if (!cancelled) setDiffLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [activeCollisionKey, tab]);

  // Load worktree list when on Dispatch tab (keyed by primitive path string, no flicker)
  const firstRepoPath = fleet?.repos[0]?.primary_path ?? "";
  const effectiveRepoCwd = selectedRepoCwd.trim() || firstRepoPath || activeCwd;

  const refreshWorktrees = useCallback(async () => {
    if (!effectiveRepoCwd.trim()) {
      setWorktrees([]);
      return;
    }
    setWtLoading(true);
    try {
      const list = await fleetWorktreeList(effectiveRepoCwd);
      setWorktrees(list);
    } catch {
      setWorktrees([]);
    } finally {
      setWtLoading(false);
    }
  }, [effectiveRepoCwd]);

  useEffect(() => {
    if (tab === "dispatch") {
      void refreshWorktrees();
    }
  }, [tab, refreshWorktrees]);

  // Load Relay brief preview ONLY when the chosen source pane ID or playbook template changes.
  // Never re-runs on background snapshot polls, so user edits never flicker or get overwritten.
  const relaySourcePaneId = relaySource?.pane_id ?? null;
  const [relayRefreshNonce, setRelayRefreshNonce] = useState(0);

  useEffect(() => {
    if (!relaySourcePaneId) return;
    const pane = paneInputByIdRef.current.get(relaySourcePaneId);
    if (!pane) return;
    let cancelled = false;
    setRelayLoading(true);
    void fleetRelayBrief(pane, relayTemplate)
      .then((res) => {
        if (!cancelled) setRelayBriefText(res.brief_text);
      })
      .catch((err) => {
        if (!cancelled) setRelayBriefText(`Failed to build brief: ${String(err)}`);
      })
      .finally(() => {
        if (!cancelled) setRelayLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [relaySourcePaneId, relayTemplate, relayRefreshNonce]);

  const sendInlineReply = async (agent: FleetAgentRow, text: string) => {
    const cleaned = text.trim();
    if (!cleaned) return;
    try {
      await paneWrite(agent.pane_id, encodeInlineReplyBytes(cleaned, true));
      setReplyDrafts((prev) => ({ ...prev, [agent.pane_id]: "" }));
      notify(`Sent "${cleaned}" to ${agent.window_name} (${agent.pane_id})`);
      window.setTimeout(() => void refreshFleet(), 800);
    } catch (err) {
      notify(`Reply failed: ${String(err)}`);
    }
  };

  const pausePane = async (paneId: string, label: string) => {
    try {
      await paneWrite(paneId, encodeInterruptBytes());
      notify(`Sent Ctrl-C pause to ${label} (${paneId})`);
    } catch (err) {
      notify(`Pause failed: ${String(err)}`);
    }
  };

  const forkParticipantToWorktree = async (
    session: string,
    repoCwd: string,
    cli: string,
    filePath: string,
  ) => {
    const fileStem = filePath.split("/").pop()?.replace(/[^a-zA-Z0-9_-]/g, "-") || "isolate";
    try {
      const report = await fleetWorktreeSpawn({
        session: session || activeSession || snapshot.sessions[0]?.name || "main",
        repo_cwd: repoCwd,
        branch_prefix: `isolate/${cli}-${fileStem}`,
        clis: [cli === "antigravity" ? "agy" : cli === "factory" ? "droid" : cli],
      });
      notify(`Spawned isolated worktree tab "${report.window_name}" (${report.spawned[0]?.branch ?? ""})`);
      onRefreshTree?.();
      void refreshFleet();
    } catch (err) {
      notify(`Worktree fork failed: ${String(err)}`);
    }
  };

  const handleDispatch = async () => {
    const targetSession = activeSession || snapshot.sessions[0]?.name;
    if (!targetSession) {
      notify("No active tmux session found.");
      return;
    }
    if (!effectiveRepoCwd.trim()) {
      notify("Select a git repository directory first.");
      return;
    }
    if (selectedClis.length === 0) {
      notify("Select at least one coding agent CLI.");
      return;
    }
    setDispatchBusy(true);
    try {
      const report = await fleetWorktreeSpawn({
        session: targetSession,
        repo_cwd: effectiveRepoCwd,
        branch_prefix: branchPrefix.trim() || "feat/fleet-task",
        clis: selectedClis,
        seed_prompt: seedPrompt.trim(),
      });
      notify(
        report.is_race
          ? `Launched Parallel Race (${report.spawned.length} tiled panes) in "${report.window_name}"`
          : `Spawned isolated worktree tab "${report.window_name}"`,
      );
      onRefreshTree?.();
      void refreshWorktrees();
      void refreshFleet();
      const first = report.spawned[0];
      if (first && onSelectPane) {
        onSelectPane(report.session, first.window_id, first.pane_id);
      }
    } catch (err) {
      notify(`Dispatch failed: ${String(err)}`);
    } finally {
      setDispatchBusy(false);
    }
  };

  const handleAdopt = async (winner: WorktreeInfo) => {
    const primaryWt = worktrees.find((w) => w.is_main);
    const targetCwd = primaryWt?.path || effectiveRepoCwd;
    const losers = worktrees.filter((w) => !w.is_main && w.path !== winner.path);
    const loserPanes = (fleet?.agents ?? [])
      .filter((a) => losers.some((l) => l.path === a.worktree_path))
      .map((a) => a.pane_id);

    setAdoptBusy(winner.path);
    try {
      const report = await fleetWorktreeAdopt({
        target_cwd: targetCwd,
        winner_worktree: winner.path,
        winner_branch: winner.branch,
        commit_uncommitted: commitUncommitted,
        prune_winner: pruneOnAdopt,
        loser_worktrees: pruneOnAdopt ? losers.map((l) => l.path) : [],
        loser_branches: pruneOnAdopt ? losers.map((l) => l.branch) : [],
        loser_pane_ids: pruneOnAdopt ? loserPanes : [],
      });
      notify(report.summary);
      onRefreshTree?.();
      void refreshWorktrees();
      void refreshFleet();
    } catch (err) {
      notify(String(err));
    } finally {
      setAdoptBusy(null);
    }
  };

  const handlePrune = async (wt: WorktreeInfo) => {
    const wtPanes = (fleet?.agents ?? [])
      .filter((a) => a.worktree_path === wt.path)
      .map((a) => a.pane_id);
    setAdoptBusy(wt.path);
    try {
      const msg = await fleetWorktreePrune({
        repo_cwd: effectiveRepoCwd,
        worktree_path: wt.path,
        branch: wt.branch,
        pane_ids: wtPanes,
        force: true,
      });
      notify(msg);
      onRefreshTree?.();
      void refreshWorktrees();
      void refreshFleet();
    } catch (err) {
      notify(String(err));
    } finally {
      setAdoptBusy(null);
    }
  };

  const openRelayFor = (agent: FleetAgentRow) => {
    setRelaySource(agent);
    const other = (fleet?.agents ?? []).find((a) => a.pane_id !== agent.pane_id);
    setRelayTargetPane(other?.pane_id ?? "");
    setRelayTemplate("review");
  };

  const sendRelayBrief = async () => {
    if (!relayTargetPane || !relayBriefText.trim()) {
      notify("Choose a target agent pane first.");
      return;
    }
    try {
      await paneWrite(relayTargetPane, encodeInlineReplyBytes(relayBriefText.trim(), true));
      const tgt = fleet?.agents.find((a) => a.pane_id === relayTargetPane);
      notify(`Relayed structured brief to ${tgt?.window_name ?? relayTargetPane} (${relayTargetPane})`);
      setRelaySource(null);
    } catch (err) {
      notify(`Relay failed: ${String(err)}`);
    }
  };

  const totalUsd = fleet ? fleetTotalUsd(fleet) : 0;
  const totalSavings = fleet ? fleetTotalCacheSavingsUsd(fleet) : 0;
  const cacheRatio = fleet ? fleetCacheRatio(fleet) : 0;
  const totalCollisions = fleet ? fleet.collisions.length : 0;

  return (
    <div
      className={`fleet-overlay${isStandaloneWindow ? " standalone" : ""}`}
      role="dialog"
      aria-label="SparkMux Fleet Mission Control"
    >
      <header className="fleet-header">
        <div className="fleet-brand">
          <span className="fleet-icon" aria-hidden="true">❖</span>
          <div>
            <div className="fleet-title">SparkMux Fleet</div>
            <div className="fleet-subtitle">
              Multi-Agent Mission Control · Collision Radar · Worktree Dispatch
            </div>
          </div>
        </div>

        <nav className="fleet-tabs" role="tablist" aria-label="Fleet views">
          <button
            type="button"
            role="tab"
            aria-selected={tab === "radar"}
            className={`fleet-tab${tab === "radar" ? " active" : ""}`}
            onClick={() => setTab("radar")}
          >
            <span>⚠ Collision Radar</span>
            {totalCollisions > 0 && (
              <span
                className={`fleet-tab-pill ${fleet && fleet.active_race_count > 0 ? "danger" : "warn"}`}
              >
                {totalCollisions}
              </span>
            )}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "deck"}
            className={`fleet-tab${tab === "deck" ? " active" : ""}`}
            onClick={() => setTab("deck")}
          >
            <span>❖ Fleet Deck</span>
            <span className="fleet-tab-pill accent">{fleet?.agents.length ?? 0}</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "dispatch"}
            className={`fleet-tab${tab === "dispatch" ? " active" : ""}`}
            onClick={() => setTab("dispatch")}
          >
            <span>⚡ Worktree &amp; Race</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "burn"}
            className={`fleet-tab${tab === "burn" ? " active" : ""}`}
            onClick={() => setTab("burn")}
          >
            <span>◈ Fleet Burn</span>
          </button>
        </nav>

        <div className="fleet-actions">
          <button
            type="button"
            className="fleet-hdr-btn"
            title="Refresh Fleet snapshot"
            onClick={() => {
              void refreshFleet();
              if (tab === "dispatch") void refreshWorktrees();
            }}
          >
            ↻ Refresh
          </button>
          {!isStandaloneWindow && onPopOut && (
            <button
              type="button"
              className="fleet-hdr-btn"
              title="Open Fleet in a standalone monitor window"
              onClick={onPopOut}
            >
              ⧉ Pop Out
            </button>
          )}
          <button
            type="button"
            className="fleet-hdr-btn close"
            aria-label="Close Fleet"
            onClick={onClose}
          >
            ✕
          </button>
        </div>
      </header>

      {/* Telemetry Ribbon */}
      <div className="fleet-ribbon">
        <div className="fleet-ribbon-left">
          <span className="fleet-metric accent">
            AGENTS <b>{fleet?.agents.length ?? 0}</b>
          </span>
          <span className={`fleet-metric${(fleet?.waiting_count ?? 0) > 0 ? " warn" : ""}`}>
            WAITING <b>{fleet?.waiting_count ?? 0}</b>
          </span>
          <span
            className={`fleet-metric${
              (fleet?.active_race_count ?? 0) > 0
                ? " danger"
                : (fleet?.merge_hotspot_count ?? 0) > 0
                  ? " warn"
                  : " ok"
            }`}
          >
            COLLISIONS{" "}
            <b>
              {fleet
                ? `${fleet.active_race_count} race${fleet.active_race_count === 1 ? "" : "s"} · ${fleet.merge_hotspot_count} hotspot${fleet.merge_hotspot_count === 1 ? "" : "s"}`
                : "—"}
            </b>
          </span>
          <span className="fleet-metric ok">
            FLEET CACHE <b>{cacheRatio.toFixed(1)}%</b>
          </span>
          <span className="fleet-metric">
            EST. SPEND <b>{formatUsd(totalUsd)}</b>
          </span>
        </div>
        <div className="fleet-ribbon-right">
          {fleet && fleet.repos.length > 0 && (
            <span>
              {fleet.repos.length} repo{fleet.repos.length === 1 ? "" : "s"}
            </span>
          )}
          {fleet && fleet.ssh_jailed_count > 0 && (
            <span className="fleet-jail-pill">
              🔒 {fleet.ssh_jailed_count} SSH pane{fleet.ssh_jailed_count === 1 ? "" : "s"} jailed
            </span>
          )}
        </div>
      </div>

      {error && <div className="fleet-error-banner">{error}</div>}
      {localToast && <div className="fleet-toast-inline">{localToast}</div>}

      <div className="fleet-body">
        {loading && !fleet ? (
          <div className="fleet-empty">Scanning active agents and git worktrees…</div>
        ) : (
          <>
            {/* TAB 1: COLLISION RADAR */}
            {tab === "radar" && (
              <div className="fleet-radar-grid">
                <div className="fleet-panel">
                  <div className="fleet-panel-head">
                    <span>Repo &amp; Worktree Collision Matrix</span>
                    <span className="fleet-tag-cyan">via git-common-dir</span>
                  </div>
                  <div className="fleet-panel-body">
                    {/* Live Repo Topology Summary */}
                    {fleet && fleet.repos.length > 0 && (
                      <div className="fleet-topo-list">
                        {fleet.repos.map((repo) => (
                          <div key={repo.id} className="fleet-topo-repo">
                            <div className="fleet-topo-repo-head">
                              <strong>{repo.name}</strong>
                              <span className="fleet-mono-muted">
                                {repo.worktrees.length} checkout{repo.worktrees.length === 1 ? "" : "s"} · {repo.pane_ids.length} agent{repo.pane_ids.length === 1 ? "" : "s"}
                              </span>
                            </div>
                            <div className="fleet-topo-wts">
                              {repo.worktrees
                                .filter((wt) => wt.pane_ids.length > 0)
                                .map((wt) => {
                                  const shared = wt.pane_ids.length > 1;
                                  return (
                                    <div
                                      key={wt.path}
                                      className={`fleet-topo-wt${shared ? " shared" : ""}`}
                                    >
                                      <span className="fleet-topo-wt-branch">
                                        {wt.is_main ? "MAIN" : "WT"} · {wt.branch}
                                      </span>
                                      <span className="fleet-topo-wt-panes">
                                        {wt.pane_ids.map((pid) => {
                                          const ag = fleet.agents.find((a) => a.pane_id === pid);
                                          const g = cliGlyph(ag?.cli ?? "");
                                          return (
                                            <button
                                              key={pid}
                                              type="button"
                                              className={`fleet-mini-pane ${g.cls}`}
                                              onClick={() =>
                                                ag &&
                                                onSelectPane?.(ag.session, ag.window_id, ag.pane_id)
                                              }
                                            >
                                              {g.glyph} {pid} {ag?.window_name ?? ""}
                                            </button>
                                          );
                                        })}
                                      </span>
                                    </div>
                                  );
                                })}
                            </div>
                          </div>
                        ))}
                      </div>
                    )}

                    {/* Collisions List */}
                    {!fleet || fleet.collisions.length === 0 ? (
                      <div className="fleet-clean-radar">
                        <div className="fleet-clean-icon">✓</div>
                        <strong>Zero File Collisions Detected</strong>
                        <p>
                          {fleet && fleet.agents.length > 0
                            ? `All ${fleet.agents.length} active agent${fleet.agents.length === 1 ? "" : "s"} are editing non-overlapping files.`
                            : "Start Claude Code, Grok Build, Antigravity CLI, or Factory Droid in two or more tabs to monitor live file overlaps."}
                        </p>
                      </div>
                    ) : (
                      <div className="fleet-collision-list">
                        {fleet.collisions.map((col) => {
                          const isSelected = activeCollision?.id === col.id;
                          const isRace = col.severity === "active_race";
                          return (
                            <button
                              key={col.id}
                              type="button"
                              className={`fleet-col-item ${isRace ? "race" : "hotspot"}${isSelected ? " selected" : ""}`}
                              onClick={() => setSelectedCollisionId(col.id)}
                            >
                              <div className="fleet-col-top">
                                <span className="fleet-col-path">{col.path}</span>
                                <span className={`fleet-sev-pill ${isRace ? "race" : "hotspot"}`}>
                                  {isRace ? "● Active Race" : "▲ Merge Hotspot"}
                                </span>
                              </div>
                              <div className="fleet-col-agents">
                                {col.participants.map((p) => {
                                  const g = cliGlyph(p.cli);
                                  return (
                                    <span key={p.pane_id} className="fleet-agent-chip">
                                      <span className={g.cls}>{g.glyph}</span>
                                      {p.pane_id} {p.window_name} ({p.branch})
                                    </span>
                                  );
                                })}
                              </div>
                              <div className="fleet-col-meta">{col.overlap_summary}</div>
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>
                </div>

                {/* Right: Collision Hunk Inspector */}
                <div className="fleet-panel">
                  <div className="fleet-panel-head">
                    <span>
                      {activeCollision
                        ? `Inspector · ${activeCollision.path}`
                        : "Collision Hunk Inspector"}
                    </span>
                    {activeCollision && (
                      <span
                        className={
                          activeCollision.same_checkout ? "fleet-tag-danger" : "fleet-tag-warn"
                        }
                      >
                        {activeCollision.same_checkout ? "CLOBBER RISK" : "CROSS-WORKTREE"}
                      </span>
                    )}
                  </div>
                  <div className="fleet-panel-body">
                    {!activeCollision ? (
                      <div className="fleet-empty-sub">
                        Select any colliding file on the left to inspect overlapping hunks side-by-side and isolate racing agents.
                      </div>
                    ) : (
                      <>
                        <p className="fleet-insp-desc">
                          {activeCollision.same_checkout
                            ? `Multiple agents share the same working directory and are both modifying ${activeCollision.path}. Fork one agent into an isolated git worktree to prevent clobbering.`
                            : `Agents in separate worktrees of ${activeCollision.repo_name} both modified ${activeCollision.path}. Review the hunks below before merging.`}
                        </p>

                        <div className="fleet-insp-actions">
                          {activeCollision.participants[1] && activeCollision.same_checkout && (
                            <button
                              type="button"
                              className="fleet-btn primary"
                              onClick={() => {
                                const p = activeCollision.participants[1];
                                void forkParticipantToWorktree(
                                  p.session,
                                  p.worktree_path,
                                  p.cli,
                                  activeCollision.path,
                                );
                              }}
                            >
                              ⚡ Fork {activeCollision.participants[1].pane_id} into Worktree
                            </button>
                          )}
                          {activeCollision.participants[1] && (
                            <button
                              type="button"
                              className="fleet-btn danger"
                              onClick={() => {
                                const p = activeCollision.participants[1];
                                void pausePane(p.pane_id, p.window_name);
                              }}
                            >
                              ⏸ Pause {activeCollision.participants[1].pane_id}
                            </button>
                          )}
                          {activeCollision.participants[0] && onSelectPane && (
                            <button
                              type="button"
                              className="fleet-btn"
                              onClick={() => {
                                const p = activeCollision.participants[0];
                                onSelectPane(p.session, p.window_id, p.pane_id);
                              }}
                            >
                              ↗ Jump to {activeCollision.participants[0].pane_id}
                            </button>
                          )}
                        </div>

                        {diffLoading && !collisionDiff ? (
                          <div className="fleet-empty-sub">Loading diff hunks…</div>
                        ) : collisionDiff && collisionDiff.sides.length > 0 ? (
                          <div className="fleet-diff-sides">
                            {collisionDiff.sides.map((side) => (
                              <div key={side.pane_id} className="fleet-diff-box">
                                <div className="fleet-diff-box-head">
                                  <span>
                                    {side.pane_id} · {side.cli} ({side.branch})
                                  </span>
                                  <span>
                                    {side.hunk_ranges.length > 0
                                      ? side.hunk_ranges.map(([a, b]) => `L${a}-${b}`).join(", ")
                                      : "Working tree"}
                                  </span>
                                </div>
                                <pre className="fleet-diff-pre">
                                  {side.diff.trim()
                                    ? side.diff
                                    : "(Untracked or uncommitted transcript edit — no git HEAD diff yet)"}
                                </pre>
                              </div>
                            ))}
                          </div>
                        ) : (
                          <div className="fleet-empty-sub">No git diff output available for this file yet.</div>
                        )}
                      </>
                    )}
                  </div>
                </div>
              </div>
            )}

            {/* TAB 2: FLEET DECK (INLINE TRIAGE + CROSS-AGENT RELAY) */}
            {tab === "deck" && (
              <div className="fleet-deck-wrap">
                {!fleet || fleet.agents.length === 0 ? (
                  <div className="fleet-empty">
                    No active coding agents detected on <code>-L sparkmux</code>. Launch Claude Code, Grok Build, Antigravity CLI, or Factory Droid in any tab, or use <strong>Worktree &amp; Race</strong> to spawn one.
                  </div>
                ) : (
                  <div className="fleet-deck-grid">
                    {fleet.agents.map((ag) => {
                      const glyph = cliGlyph(ag.cli);
                      const tone = agentStateTone(ag.state);
                      const estUsd = agentEstimatedUsd(ag);
                      const cRatio = burnCacheRatio(ag.burn);
                      const hasRace = ag.touched_files.some(
                        (f) => f.collision_severity === "active_race",
                      );
                      return (
                        <article
                          key={`${ag.session}:${ag.pane_id}`}
                          className={`fleet-agent-card tone-${tone}${hasRace ? " has-race" : ""}`}
                        >
                          <div className="fleet-ac-head">
                            <div className="fleet-ac-id">
                              <span className={`fleet-cli-badge ${glyph.cls}`}>{glyph.glyph}</span>
                              <div>
                                <div className="fleet-ac-name">
                                  {glyph.label}
                                  {ag.model && (
                                    <span className="fleet-ac-model">
                                      {" "}
                                      · {shortModelName(ag.model)}
                                    </span>
                                  )}
                                </div>
                                <div className="fleet-ac-where">
                                  {ag.session} · {ag.window_name} · {ag.pane_id}
                                  {ag.branch ? ` · ${ag.is_worktree ? "wt:" : ""}${ag.branch}` : ""}
                                </div>
                              </div>
                            </div>
                            <span className={`fleet-state-pill tone-${tone}`}>{ag.state}</span>
                          </div>

                          <div className="fleet-ac-detail">
                            {ag.pending_ask || ag.detail || ag.cwd}
                          </div>

                          {ag.touched_files.length > 0 && (
                            <div className="fleet-ac-files">
                              {ag.touched_files.slice(0, 6).map((f) => (
                                <span
                                  key={f.path}
                                  className={`fleet-file-pill${
                                    f.collision_severity === "active_race"
                                      ? " hot"
                                      : f.collision_severity === "merge_hotspot"
                                        ? " warm"
                                        : ""
                                  }`}
                                  title={`${f.path} (+${f.lines_added}/-${f.lines_removed})`}
                                >
                                  {f.collision_severity === "active_race"
                                    ? "● "
                                    : f.collision_severity === "merge_hotspot"
                                      ? "▲ "
                                      : ""}
                                  {f.path.split("/").pop()}
                                  {f.lines_added + f.lines_removed > 0
                                    ? ` (+${f.lines_added}/-${f.lines_removed})`
                                    : ""}
                                </span>
                              ))}
                            </div>
                          )}

                          {/* Inline Reply via safe send-keys -H */}
                          <div className="fleet-inline-reply">
                            <input
                              type="text"
                              value={replyDrafts[ag.pane_id] ?? ""}
                              placeholder={
                                tone === "waiting"
                                  ? "Reply inline via send-keys -H…"
                                  : "Nudge or send instruction…"
                              }
                              onChange={(e) =>
                                setReplyDrafts((prev) => ({
                                  ...prev,
                                  [ag.pane_id]: e.target.value,
                                }))
                              }
                              onKeyDown={(e) => {
                                if (e.key === "Enter") {
                                  void sendInlineReply(ag, replyDrafts[ag.pane_id] ?? "");
                                }
                              }}
                            />
                            {tone === "waiting" && (
                              <button
                                type="button"
                                className="fleet-btn ok"
                                onClick={() => void sendInlineReply(ag, "y")}
                              >
                                ✓ Approve
                              </button>
                            )}
                            <button
                              type="button"
                              className="fleet-btn"
                              onClick={() => void sendInlineReply(ag, replyDrafts[ag.pane_id] ?? "")}
                            >
                              Send
                            </button>
                          </div>

                          <div className="fleet-ac-foot">
                            <span className="fleet-mono-muted">
                              {estUsd > 0 ? `${formatUsd(estUsd)} · ${cRatio}% cache` : "Live session"}
                              {ag.burn.subagent_count > 0
                                ? ` · ${ag.burn.subagent_count} sub`
                                : ""}
                            </span>
                            <div className="fleet-ac-btns">
                              <button
                                type="button"
                                className="fleet-btn sm primary"
                                onClick={() => openRelayFor(ag)}
                              >
                                ⇄ Relay
                              </button>
                              {onSelectPane && (
                                <button
                                  type="button"
                                  className="fleet-btn sm"
                                  onClick={() =>
                                    onSelectPane(ag.session, ag.window_id, ag.pane_id)
                                  }
                                >
                                  ↗ Jump
                                </button>
                              )}
                            </div>
                          </div>
                        </article>
                      );
                    })}
                  </div>
                )}

                {/* Cross-Agent Relay Drawer */}
                {relaySource && (
                  <div className="fleet-relay-drawer">
                    <div className="fleet-relay-head">
                      <strong>
                        ⇄ Cross-Agent Relay · {relaySource.pane_id} {relaySource.window_name} → Target Agent
                      </strong>
                      <div style={{ display: "flex", gap: "6px" }}>
                        <button
                          type="button"
                          className="fleet-btn sm"
                          disabled={relayLoading}
                          onClick={() => setRelayRefreshNonce((n) => n + 1)}
                        >
                          ↻ Regenerate
                        </button>
                        <button
                          type="button"
                          className="fleet-btn sm"
                          onClick={() => setRelaySource(null)}
                        >
                          ✕
                        </button>
                      </div>
                    </div>
                    <div className="fleet-relay-grid">
                      <div className="fleet-relay-controls">
                        <label className="fleet-field">
                          <span>Target Agent Pane</span>
                          <select
                            value={relayTargetPane}
                            onChange={(e) => setRelayTargetPane(e.target.value)}
                          >
                            <option value="">Select target pane…</option>
                            {(fleet?.agents ?? [])
                              .filter((a) => a.pane_id !== relaySource.pane_id)
                              .map((a) => (
                                <option key={a.pane_id} value={a.pane_id}>
                                  {a.pane_id} {a.window_name} ({a.cli} · {a.branch ?? a.session})
                                </option>
                              ))}
                          </select>
                        </label>
                        <label className="fleet-field">
                          <span>Handoff Playbook</span>
                          <select
                            value={relayTemplate}
                            onChange={(e) =>
                              setRelayTemplate(e.target.value as "review" | "tests" | "continue")
                            }
                          >
                            <option value="review">Adversarial Code &amp; Security Review</option>
                            <option value="tests">Write Regression &amp; Edge-Case Tests</option>
                            <option value="continue">Continue Implementation From Diff</option>
                          </select>
                        </label>
                        <button
                          type="button"
                          className="fleet-btn primary"
                          disabled={!relayTargetPane || relayLoading}
                          onClick={() => void sendRelayBrief()}
                        >
                          ⚡ Inject Read-Only Brief via send-keys -H
                        </button>
                      </div>
                      <div className="fleet-field">
                        <span>Generated Brief Preview (editable, 0 writes to CLI dirs)</span>
                        <textarea
                          rows={7}
                          value={relayLoading ? "Generating read-only brief…" : relayBriefText}
                          onChange={(e) => setRelayBriefText(e.target.value)}
                        />
                      </div>
                    </div>
                  </div>
                )}
              </div>
            )}

            {/* TAB 3: WORKTREE DISPATCH & PARALLEL MODEL RACE */}
            {tab === "dispatch" && (
              <div className="fleet-dispatch-grid">
                <div className="fleet-panel">
                  <div className="fleet-panel-head">
                    <span>Worktree Spawner &amp; Parallel Race</span>
                    <span className="fleet-tag-ok">git worktree add</span>
                  </div>
                  <div className="fleet-panel-body">
                    <label className="fleet-field">
                      <span>Repository Path</span>
                      <input
                        type="text"
                        value={effectiveRepoCwd}
                        placeholder="/path/to/git/repo"
                        onChange={(e) => setSelectedRepoCwd(e.target.value)}
                      />
                    </label>

                    <div className="fleet-field">
                      <span>
                        Select 1 CLI (Isolated Worktree) or 2+ CLIs (Tiled Parallel Race)
                      </span>
                      <div className="fleet-cli-picker">
                        {CLI_CHOICES.map((choice) => {
                          const checked = selectedClis.includes(choice.id);
                          return (
                            <button
                              key={choice.id}
                              type="button"
                              aria-pressed={checked}
                              className={`fleet-cli-opt${checked ? " checked" : ""}`}
                              onClick={() =>
                                setSelectedClis((prev) =>
                                  prev.includes(choice.id)
                                    ? prev.filter((id) => id !== choice.id)
                                    : [...prev, choice.id],
                                )
                              }
                            >
                              <span className={choice.tone}>{choice.glyph}</span>
                              <span>{choice.label}</span>
                            </button>
                          );
                        })}
                      </div>
                    </div>

                    <label className="fleet-field">
                      <span>Branch Prefix (auto-appends CLI slug for races)</span>
                      <input
                        type="text"
                        value={branchPrefix}
                        placeholder="feat/rate-limiter"
                        onChange={(e) => setBranchPrefix(e.target.value)}
                      />
                    </label>

                    <label className="fleet-field">
                      <span>Optional Seed Prompt</span>
                      <textarea
                        rows={3}
                        value={seedPrompt}
                        placeholder="Describe the task to race or run in isolation…"
                        onChange={(e) => setSeedPrompt(e.target.value)}
                      />
                    </label>

                    <button
                      type="button"
                      className="fleet-btn primary full"
                      disabled={dispatchBusy || selectedClis.length === 0}
                      onClick={() => void handleDispatch()}
                    >
                      {dispatchBusy
                        ? "Creating worktrees & spawning panes…"
                        : selectedClis.length > 1
                          ? `🚀 Launch Parallel Race (${selectedClis.length} Tiled Panes)`
                          : "🚀 Spawn Isolated Worktree Tab"}
                    </button>
                  </div>
                </div>

                {/* Right: Live Worktrees & Race Judge */}
                <div className="fleet-panel">
                  <div className="fleet-panel-head">
                    <span>Active Worktrees &amp; Race Judge</span>
                    <span className="fleet-mono-muted">
                      {worktrees.length} checkout{worktrees.length === 1 ? "" : "s"}
                    </span>
                  </div>
                  <div className="fleet-panel-body">
                    <div className="fleet-judge-opts">
                      <label className="fleet-checkbox">
                        <input
                          type="checkbox"
                          checked={commitUncommitted}
                          onChange={(e) => setCommitUncommitted(e.target.checked)}
                        />
                        <span>Auto-commit uncommitted winner edits</span>
                      </label>
                      <label className="fleet-checkbox">
                        <input
                          type="checkbox"
                          checked={pruneOnAdopt}
                          onChange={(e) => setPruneOnAdopt(e.target.checked)}
                        />
                        <span>Prune losing worktrees &amp; close panes</span>
                      </label>
                    </div>

                    {wtLoading && worktrees.length === 0 ? (
                      <div className="fleet-empty-sub">Inspecting git worktrees…</div>
                    ) : worktrees.length === 0 ? (
                      <div className="fleet-empty-sub">
                        No git worktrees detected at <code>{effectiveRepoCwd || "(none)"}</code>.
                      </div>
                    ) : (
                      <div className="fleet-wt-list">
                        {worktrees.map((wt) => {
                          const matchedAgent = (fleet?.agents ?? []).find(
                            (a) => a.worktree_path === wt.path,
                          );
                          const estUsd = matchedAgent ? agentEstimatedUsd(matchedAgent) : 0;
                          const cachePct = matchedAgent ? burnCacheRatio(matchedAgent.burn) : 0;
                          const wallMs = matchedAgent?.burn.total_turn_duration_ms ?? 0;
                          return (
                            <div
                              key={wt.path}
                              className={`fleet-wt-card${wt.is_main ? " is-main" : ""}`}
                            >
                              <div className="fleet-wt-top">
                                <div>
                                  <strong>{wt.branch}</strong>
                                  <span className="fleet-wt-sha"> {wt.head_sha}</span>
                                </div>
                                <span className={`fleet-sev-pill ${wt.is_main ? "accent" : "ok"}`}>
                                  {wt.is_main ? "PRIMARY" : "WORKTREE"}
                                </span>
                              </div>
                              <div className="fleet-wt-path">{wt.path}</div>
                              <div className="fleet-wt-metrics">
                                <span>
                                  Diff{" "}
                                  <b>
                                    +{wt.lines_added} / -{wt.lines_removed}
                                  </b>
                                </span>
                                <span>
                                  Dirty <b>{wt.dirty_count}</b>
                                </span>
                                {!wt.is_main && (
                                  <span>
                                    Ahead <b>{wt.ahead_commits}</b>
                                  </span>
                                )}
                                {matchedAgent && (
                                  <span>
                                    {cliGlyph(matchedAgent.cli).glyph} {formatUsd(estUsd)} ·{" "}
                                    {cachePct}% cache
                                    {wallMs > 0 ? ` · ${formatDuration(wallMs)}` : ""}
                                  </span>
                                )}
                              </div>
                              {!wt.is_main && (
                                <div className="fleet-wt-actions">
                                  <button
                                    type="button"
                                    className="fleet-btn ok sm"
                                    disabled={adoptBusy !== null}
                                    onClick={() => void handleAdopt(wt)}
                                  >
                                    {adoptBusy === wt.path
                                      ? "Adopting…"
                                      : "✓ Adopt Winner into Primary"}
                                  </button>
                                  <button
                                    type="button"
                                    className="fleet-btn danger sm"
                                    disabled={adoptBusy !== null}
                                    onClick={() => void handlePrune(wt)}
                                  >
                                    Prune
                                  </button>
                                </div>
                              )}
                            </div>
                          );
                        })}
                      </div>
                    )}
                  </div>
                </div>
              </div>
            )}

            {/* TAB 4: FLEET BURN ROLLUP */}
            {tab === "burn" && (
              <div className="fleet-burn-wrap">
                <div className="fleet-burn-summary">
                  <div className="fleet-burn-kpi">
                    <span>FLEET EST. SPEND</span>
                    <b>{formatUsd(totalUsd)}</b>
                  </div>
                  <div className="fleet-burn-kpi ok">
                    <span>CACHE SAVINGS</span>
                    <b>{formatUsd(totalSavings)}</b>
                  </div>
                  <div className="fleet-burn-kpi accent">
                    <span>FLEET CACHE HIT</span>
                    <b>{cacheRatio.toFixed(1)}%</b>
                  </div>
                  <div className="fleet-burn-kpi">
                    <span>TOTAL TOKENS</span>
                    <b>
                      {formatNum(
                        (fleet?.total_input_tokens ?? 0) +
                          (fleet?.total_output_tokens ?? 0) +
                          (fleet?.total_cache_read_tokens ?? 0) +
                          (fleet?.total_reasoning_tokens ?? 0),
                      )}
                    </b>
                  </div>
                  <div className="fleet-burn-kpi">
                    <span>ACTIVE SUBAGENTS</span>
                    <b>{fleet?.total_subagents ?? 0}</b>
                  </div>
                </div>

                <div className="fleet-burn-legend">
                  <span>
                    <i className="leg-dot cache" /> Cache Read
                  </span>
                  <span>
                    <i className="leg-dot input" /> Uncached Input
                  </span>
                  <span>
                    <i className="leg-dot reason" /> Reasoning
                  </span>
                  <span>
                    <i className="leg-dot output" /> Output
                  </span>
                </div>

                {!fleet || fleet.agents.length === 0 ? (
                  <div className="fleet-empty">No active agent telemetry on this socket yet.</div>
                ) : (
                  <div className="fleet-burn-rows">
                    {fleet.agents.map((ag) => {
                      const segs = burnSegments(ag.burn);
                      const usd = agentEstimatedUsd(ag);
                      const saved = agentCacheSavingsUsd(ag);
                      const glyph = cliGlyph(ag.cli);
                      return (
                        <div key={`${ag.session}:${ag.pane_id}`} className="fleet-burn-row">
                          <div className="fleet-burn-row-top">
                            <span>
                              <strong className={glyph.cls}>{glyph.glyph}</strong>{" "}
                              <strong>
                                {ag.pane_id} {ag.window_name}
                              </strong>
                              <span className="fleet-mono-muted">
                                {" "}
                                · {shortModelName(ag.model || ag.cli)}
                                {ag.burn.subagent_count > 0
                                  ? ` · ${ag.burn.subagent_count} subagents`
                                  : ""}
                              </span>
                            </span>
                            <span className="fleet-mono">
                              <b>{formatUsd(usd)}</b>
                              {saved > 0 && (
                                <span className="fleet-tag-ok"> (saved {formatUsd(saved)})</span>
                              )}
                            </span>
                          </div>
                          <div className="fleet-bar-track" aria-hidden="true">
                            <div className="seg-cache" style={{ width: `${segs.cachePct}%` }} />
                            <div className="seg-input" style={{ width: `${segs.inputPct}%` }} />
                            <div
                              className="seg-reason"
                              style={{ width: `${segs.reasoningPct}%` }}
                            />
                            <div className="seg-output" style={{ width: `${segs.outputPct}%` }} />
                          </div>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}
