import { useCallback, useEffect, useState } from "react";

import {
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

  return (
    <Modal title="Workspace Snapshots" className="snapshots-modal" onClose={onClose}>
      <p className="snapshots-sub">
        Survives tmux server restarts and machine reboots.{" "}
        {data
          ? `Auto-restore is ${data.auto_restore ? "ON" : "OFF"}${
              data.autosave_interval_secs > 0
                ? ` · autosave every ${data.autosave_interval_secs}s`
                : ""
            }.`
          : null}
      </p>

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
          className="primary"
          disabled={!hasLiveSessions || busyId !== null}
          onClick={() => void handleSave()}
        >
          {busyId === "__save__" ? "Saving…" : "Save Now"}
        </button>
      </div>

      <div className="snapshots-opts">
        <label>
          <input
            type="checkbox"
            checked={resumePrograms}
            onChange={(e) => setResumePrograms(e.target.checked)}
          />
          Resume AI agents &amp; trusted commands
        </label>
        <label>
          <input
            type="checkbox"
            checked={restoreScrollback}
            onChange={(e) => setRestoreScrollback(e.target.checked)}
          />
          Replay shell scrollback
        </label>
      </div>

      {error && <div className="snapshots-error">{error}</div>}

      <div className="snapshots-list">
        {loading && <div className="snapshots-empty">Loading snapshots…</div>}
        {!loading && (!data || data.snapshots.length === 0) && (
          <div className="snapshots-empty">
            No saved snapshots yet. Snapshots save automatically while sessions are running and on Quit.
          </div>
        )}
        {!loading &&
          data?.snapshots.map((snap) => {
            const expanded = expandedId === snap.id;
            return (
              <div key={snap.id} className="snapshot-card">
                <div className="snapshot-card-head">
                  <button
                    type="button"
                    className="snapshot-card-info"
                    onClick={() => setExpandedId(expanded ? null : snap.id)}
                    title={new Date(snap.created_epoch_ms).toLocaleString()}
                  >
                    <div className="snapshot-card-title">
                      <span className="snapshot-label">{snap.label || "snapshot"}</span>
                      <span className="snapshot-age">{formatAge(snap.created_epoch_ms)}</span>
                    </div>
                    <div className="snapshot-meta">
                      {snap.session_count}s · {snap.window_count}w · {snap.pane_count}p
                      {snap.agent_count > 0 ? ` · ${snap.agent_count} agents` : ""}
                      {snap.scrollback_count > 0 ? ` · ${snap.scrollback_count} scrollback` : ""}
                    </div>
                  </button>
                  <div className="snapshot-card-actions">
                    <button
                      type="button"
                      className="primary"
                      disabled={busyId !== null}
                      onClick={() => void handleRestore(snap)}
                    >
                      {busyId === snap.id ? "Restoring…" : "Restore"}
                    </button>
                    <button
                      type="button"
                      className="ghost"
                      disabled={busyId !== null}
                      title="Delete snapshot"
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
                          {s.window_count}w / {s.pane_count}p
                          {s.agents.length > 0 ? ` (${s.agents.join(", ")})` : ""}
                        </span>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            );
          })}
      </div>

      <p className="hint">
        Restore recreates missing sessions without clobbering already-running sessions. CLI:{" "}
        <code>sparkmux save</code>, <code>sparkmux restore</code>, <code>sparkmux autostart install</code>.
      </p>

      <div className="modal-actions">
        <button type="button" onClick={onClose}>
          Close
        </button>
      </div>
    </Modal>
  );
}
