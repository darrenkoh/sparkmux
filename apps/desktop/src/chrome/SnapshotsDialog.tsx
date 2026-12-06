import { useCallback, useEffect, useState } from "react";

import {
  clearAutosaveSnapshots,
  deleteWorkspaceSnapshot,
  restoreWorkspaceSnapshot,
  saveWorkspaceSnapshot,
  workspaceSnapshots,
} from "../api";
import Modal from "../dialogs/Modal";
import type { RestoreReport, SnapshotSummary, WorkspaceSnapshotsResponse } from "../types";

function formatAge(epochMs: number): string {
  if (!epochMs) return "unknown time";
  const diffSec = Math.max(0, Math.floor((Date.now() - epochMs) / 1000));
  if (diffSec < 60) return `${diffSec}s ago`;
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin}m ago`;
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return `${diffHr}h ago`;
  const d = new Date(epochMs);
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function plural(n: number, singular: string, pluralWord = `${singular}s`): string {
  return `${n} ${n === 1 ? singular : pluralWord}`;
}

export default function SnapshotsDialog({
  hasLiveSessions,
  onRestored,
  onToast,
  onClose,
}: {
  hasLiveSessions: boolean;
  onRestored: (report: RestoreReport) => void;
  onToast: (msg: string) => void;
  onClose: () => void;
}) {
  const [data, setData] = useState<WorkspaceSnapshotsResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [label, setLabel] = useState("");
  const [resumePrograms, setResumePrograms] = useState(true);
  const [restoreScrollback, setRestoreScrollback] = useState(true);
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await workspaceSnapshots();
      setData(res);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function handleSave() {
    setBusyId("__save__");
    setError(null);
    try {
      const saved = await saveWorkspaceSnapshot(label || "manual", true);
      if (!saved) {
        onToast("No live sessions to snapshot.");
      } else {
        setLabel("");
        onToast(`Saved snapshot (${saved.session_count}s / ${saved.window_count}w)`);
        await load();
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  }

  async function handleRestore(snap: SnapshotSummary) {
    setBusyId(snap.id);
    setError(null);
    try {
      const report = await restoreWorkspaceSnapshot({
        snapshot_id: snap.id,
        resume_programs: resumePrograms,
        restore_scrollback: restoreScrollback,
        force: true,
        dry_run: false,
      });
      onRestored(report);
      onClose();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  }

  async function handleDelete(snap: SnapshotSummary) {
    setBusyId(`del:${snap.id}`);
    setError(null);
    try {
      await deleteWorkspaceSnapshot(snap.id);
      await load();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  }

  async function handleClearAutosaves() {
    setBusyId("__clear_auto__");
    setError(null);
    try {
      const removed = await clearAutosaveSnapshots();
      onToast(
        removed > 0
          ? `Cleared ${plural(removed, "autosave")}.`
          : "No autosaves to clear.",
      );
      await load();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  }

  const snapCount = data?.snapshots.length ?? 0;
  const autosaveCount =
    data?.snapshots.filter((s) => s.label === "autosave").length ?? 0;

  return (
    <Modal title="Workspace Snapshots" className="snapshots-modal" onClose={onClose}>
      <div className="snapshots-status-row">
        <span className={`snapshots-pill ${data?.auto_restore ? "on" : "off"}`}>
          <span className="snapshots-pill-dot" />
          {data
            ? `Auto-restore ${data.auto_restore ? "ON" : "OFF"}${
                data.autosave_interval_secs > 0
                  ? ` · Autosave ${data.autosave_interval_secs}s`
                  : ""
              }`
            : "Checking status…"}
        </span>
        <span className="snapshots-sub">Survives tmux restarts &amp; reboots</span>
      </div>

      <div className="snapshots-section">
        <div className="snapshots-section-label">Create Snapshot</div>
        <div className="snapshots-save-row">
          <input
            type="text"
            value={label}
            placeholder="Optional label (e.g. before-reboot)"
            onChange={(e) => setLabel(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && hasLiveSessions && !busyId) {
                e.preventDefault();
                void handleSave();
              }
            }}
          />
          <button
            type="button"
            className="primary snapshots-save-btn"
            disabled={!hasLiveSessions || busyId !== null}
            onClick={() => void handleSave()}
          >
            {busyId === "__save__" ? "Saving…" : "Save Now"}
          </button>
        </div>
      </div>

      {error && <div className="snapshots-error">{error}</div>}

      <div className="snapshots-section snapshots-section-list">
        <div className="snapshots-section-head">
          <div className="snapshots-section-label">
            Saved Snapshots{!loading ? ` (${snapCount})` : ""}
          </div>
          <div className="snapshots-section-head-end">
            <span className="snapshots-section-note">Restores missing sessions only</span>
            {autosaveCount > 0 && (
              <button
                type="button"
                className="snapshots-clear-btn"
                disabled={busyId !== null}
                onClick={() => void handleClearAutosaves()}
              >
                {busyId === "__clear_auto__" ? "Clearing…" : "Clear Autosaves"}
              </button>
            )}
          </div>
        </div>

        <div className="snapshots-opts">
          <label className="snapshots-check">
            <input
              type="checkbox"
              checked={resumePrograms}
              onChange={(e) => setResumePrograms(e.target.checked)}
            />
            <span>Resume AI agents &amp; trusted commands</span>
          </label>
          <label className="snapshots-check">
            <input
              type="checkbox"
              checked={restoreScrollback}
              onChange={(e) => setRestoreScrollback(e.target.checked)}
            />
            <span>Replay shell scrollback</span>
          </label>
        </div>

        <div className="snapshots-list">
          {loading && <div className="snapshots-empty">Loading snapshots…</div>}
          {!loading && snapCount === 0 && (
            <div className="snapshots-empty">
              No saved snapshots yet. Snapshots save automatically while sessions are running and on Quit.
            </div>
          )}
          {!loading &&
            data?.snapshots.map((snap) => {
              const expanded = expandedId === snap.id;
              const stats = [
                plural(snap.session_count, "session"),
                plural(snap.window_count, "tab"),
                plural(snap.pane_count, "pane"),
              ];
              if (snap.agent_count > 0) stats.push(plural(snap.agent_count, "agent"));
              if (snap.scrollback_count > 0) stats.push(`${snap.scrollback_count} scrollback`);
              return (
                <div key={snap.id} className={`snapshot-card ${expanded ? "expanded" : ""}`}>
                  <div className="snapshot-card-head">
                    <button
                      type="button"
                      className="snapshot-card-info"
                      aria-expanded={expanded}
                      onClick={() => setExpandedId(expanded ? null : snap.id)}
                      title={new Date(snap.created_epoch_ms).toLocaleString()}
                    >
                      <span className="snapshot-chevron" aria-hidden="true">
                        {expanded ? "▾" : "▸"}
                      </span>
                      <span className="snapshot-card-text">
                        <span className="snapshot-card-title">
                          <span className="snapshot-label">{snap.label || "snapshot"}</span>
                          <span className="snapshot-age">{formatAge(snap.created_epoch_ms)}</span>
                        </span>
                        <span className="snapshot-meta">{stats.join(" · ")}</span>
                      </span>
                    </button>
                    <div className="snapshot-card-actions">
                      <button
                        type="button"
                        className="primary snapshot-restore-btn"
                        disabled={busyId !== null}
                        onClick={() => void handleRestore(snap)}
                      >
                        {busyId === snap.id ? "Restoring…" : "Restore"}
                      </button>
                      <button
                        type="button"
                        className="ghost snapshot-del-btn"
                        disabled={busyId !== null}
                        title="Delete snapshot"
                        aria-label={`Delete ${snap.label || "snapshot"}`}
                        onClick={() => void handleDelete(snap)}
                      >
                        ×
                      </button>
                    </div>
                  </div>
                  {expanded && (
                    <div className="snapshot-sessions">
                      {snap.sessions.map((s) => (
                        <div key={s.name} className="snapshot-sess-row">
                          <span className="snapshot-sess-name">{s.name}</span>
                          <span className="snapshot-sess-meta">
                            {plural(s.window_count, "tab")} · {plural(s.pane_count, "pane")}
                            {s.agents.length > 0 ? ` · ${s.agents.join(", ")}` : ""}
                          </span>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              );
            })}
        </div>
      </div>

      <div className="snapshots-footer">
        <div className="snapshots-cli-hint">
          CLI: <code>sparkmux save</code> · <code>restore</code> · <code>autostart install</code>
        </div>
        <button type="button" onClick={onClose}>
          Close
        </button>
      </div>
    </Modal>
  );
}
