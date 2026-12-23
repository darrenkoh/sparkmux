import type {
  FileCollision,
  FleetAgentRow,
  FleetBurn,
  FleetPaneInput,
  FleetSnapshot,
} from "../api";
import type { Snapshot } from "../types";
import { estimateCost, estimateCostSavings } from "./analyticsFormat.ts";

/** Stable primitive key for a collision's diff inputs so polling does not re-trigger diff loading flicker. */
export function collisionDiffKey(col: FileCollision | null): string {
  if (!col) return "";
  const parts = col.participants
    .map(
      (p) =>
        `${p.pane_id}:${p.branch}:${p.worktree_path}:${p.lines_added}:${p.lines_removed}:${p.hunk_ranges
          .map(([a, b]) => `${a}-${b}`)
          .join(",")}`,
    )
    .join("|");
  return `${col.id}::${col.severity}::${parts}`;
}

/** Stable signature of a FleetSnapshot ignoring `generated_at_ms` so identical polls skip React re-renders. */
export function fleetSnapshotSignature(snap: FleetSnapshot): string {
  const { generated_at_ms: _ts, ...rest } = snap;
  return JSON.stringify(rest);
}

export function fleetPanesFromSnapshot(snap: Snapshot): FleetPaneInput[] {
  const panes: FleetPaneInput[] = [];
  for (const sess of snap.sessions) {
    for (const win of sess.windows) {
      for (const pane of win.panes) {
        panes.push({
          session: sess.name,
          window_id: win.id,
          window_name: win.name,
          pane_id: pane.id,
          command: pane.command,
          cwd: pane.path,
          title: pane.title,
          pid: pane.pid,
        });
      }
    }
  }
  return panes;
}

export function agentEstimatedUsd(agent: FleetAgentRow): number {
  const b = agent.burn;
  return estimateCost(
    agent.model || b.active_model || agent.cli,
    b.input_tokens,
    b.output_tokens + b.reasoning_tokens,
    b.cache_read_tokens,
    b.cache_write_tokens,
  );
}

export function agentCacheSavingsUsd(agent: FleetAgentRow): number {
  const b = agent.burn;
  return estimateCostSavings(
    undefined,
    agent.model || b.active_model || agent.cli,
    b.cache_read_tokens,
  );
}

export function burnCacheRatio(burn: FleetBurn): number {
  const denom = burn.cache_read_tokens + burn.input_tokens;
  if (denom <= 0) return 0;
  return Math.round((burn.cache_read_tokens / denom) * 1000) / 10;
}

export function fleetCacheRatio(snap: FleetSnapshot): number {
  const denom = snap.total_cache_read_tokens + snap.total_input_tokens;
  if (denom <= 0) return 0;
  return Math.round((snap.total_cache_read_tokens / denom) * 1000) / 10;
}

export function fleetTotalUsd(snap: FleetSnapshot): number {
  return snap.agents.reduce((sum, ag) => sum + agentEstimatedUsd(ag), 0);
}

export function fleetTotalCacheSavingsUsd(snap: FleetSnapshot): number {
  return snap.agents.reduce((sum, ag) => sum + agentCacheSavingsUsd(ag), 0);
}

export interface TokenSegments {
  cachePct: number;
  inputPct: number;
  reasoningPct: number;
  outputPct: number;
}

export function burnSegments(burn: FleetBurn): TokenSegments {
  const total =
    burn.cache_read_tokens +
    burn.input_tokens +
    burn.reasoning_tokens +
    burn.output_tokens;
  if (total <= 0) {
    return { cachePct: 0, inputPct: 0, reasoningPct: 0, outputPct: 0 };
  }
  return {
    cachePct: (burn.cache_read_tokens / total) * 100,
    inputPct: (burn.input_tokens / total) * 100,
    reasoningPct: (burn.reasoning_tokens / total) * 100,
    outputPct: (burn.output_tokens / total) * 100,
  };
}

/** Encode a reply string + Enter (CR) into bytes for tmux `send-keys -H` (`paneWrite`). */
export function encodeInlineReplyBytes(text: string, submit = true): number[] {
  const encoded = Array.from(new TextEncoder().encode(text));
  if (submit) encoded.push(0x0d);
  return encoded;
}

/** Encode Ctrl-C (SIGINT / 0x03) to pause a racing agent safely. */
export function encodeInterruptBytes(): number[] {
  return [0x03];
}

export interface FleetStatusBadge {
  text: string;
  tone: "danger" | "warn" | "ok" | "none";
  title: string;
}

export function fleetStatusBadge(snap: FleetSnapshot | null): FleetStatusBadge {
  if (!snap) {
    return { text: "", tone: "none", title: "Open SparkMux Fleet mission control" };
  }
  if (snap.active_race_count > 0) {
    const totalCols = snap.active_race_count + snap.merge_hotspot_count;
    return {
      text: `⚠ ${totalCols}`,
      tone: "danger",
      title: `${snap.active_race_count} active file race${snap.active_race_count === 1 ? "" : "s"} detected across agents`,
    };
  }
  if (snap.merge_hotspot_count > 0) {
    return {
      text: `▲ ${snap.merge_hotspot_count}`,
      tone: "warn",
      title: `${snap.merge_hotspot_count} cross-worktree merge hotspot${snap.merge_hotspot_count === 1 ? "" : "s"}`,
    };
  }
  if (snap.waiting_count > 0) {
    return {
      text: `${snap.waiting_count}`,
      tone: "warn",
      title: `${snap.waiting_count} agent${snap.waiting_count === 1 ? "" : "s"} waiting on you`,
    };
  }
  if (snap.agents.length > 0) {
    return {
      text: `${snap.agents.length}`,
      tone: "ok",
      title: `${snap.agents.length} active agent${snap.agents.length === 1 ? "" : "s"} — no file collisions`,
    };
  }
  return { text: "", tone: "none", title: "Open SparkMux Fleet mission control" };
}

export function cliGlyph(cli: string): { glyph: string; cls: string; label: string } {
  const lower = cli.trim().toLowerCase();
  if (lower.includes("claude")) return { glyph: "✳", cls: "cli-claude", label: "Claude Code" };
  if (lower.includes("grok")) return { glyph: "/", cls: "cli-grok", label: "Grok Build" };
  if (lower.includes("agy") || lower.includes("antigravity")) {
    return { glyph: "✦", cls: "cli-agy", label: "Antigravity" };
  }
  if (lower.includes("droid") || lower.includes("factory")) {
    return { glyph: "●", cls: "cli-droid", label: "Factory Droid" };
  }
  return { glyph: "◈", cls: "cli-other", label: cli || "Agent" };
}

export function agentStateTone(state: string): string {
  const s = state.trim().toLowerCase();
  if (s.includes("wait")) return "waiting";
  if (s.includes("fail")) return "failed";
  if (s.includes("finish")) return "finished";
  if (s.includes("new")) return "new";
  return "running";
}
