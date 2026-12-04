import type { ArtifactEntry } from "../api.ts";
import type { AgentBoardRow } from "../chrome/agentBoard.ts";
import {
  groupArtifactTurns,
  type ArtifactTurn,
} from "../chrome/artifactModel.ts";
import { agentAttentionRank } from "../ios/posture.ts";
import { commandHasTranscript } from "../terminal/localScrollback.ts";
import type { Pane, Session, Snapshot, Window as TmuxWindow } from "../types.ts";

export type MobileRoute = "home" | "workspace";
export type WorkspaceTab = "chat" | "term" | "git" | "stats";
export type HomeFilter = "all" | "waiting" | "sessions";

export interface PaneTarget {
  sessionName: string;
  windowId: string;
  paneId: string;
}

export interface MobileAgentItem {
  session: string;
  windowId: string;
  windowName: string;
  paneId: string;
  command: string;
  state: string;
  model: string;
  detail: string;
  pendingAsk: string;
  waiting: boolean;
  attentionRank: number;
}

export function isAgentCommand(command: string): boolean {
  return commandHasTranscript(command);
}

/** AI CLI panes open on Chat Feed; shells and interactive TUIs open on Live Terminal. */
export function defaultWorkspaceTab(command: string): WorkspaceTab {
  return isAgentCommand(command) ? "chat" : "term";
}

export function buildMobileAgents(snap: Snapshot, rows: AgentBoardRow[]): MobileAgentItem[] {
  const paneLookup = new Map<string, { win: TmuxWindow; pane: Pane }>();
  for (const session of snap.sessions) {
    for (const win of session.windows) {
      for (const pane of win.panes) {
        paneLookup.set(`${session.name}\0${pane.id}`, { win, pane });
      }
    }
  }

  const items: MobileAgentItem[] = rows.map((row) => {
    const match = paneLookup.get(`${row.session}\0${row.pane_id}`);
    const win =
      match?.win ??
      snap.sessions
        .find((s) => s.name === row.session)
        ?.windows.find((w) => w.id === row.window_id);
    const pendingAsk = win?.pending_ask ?? "";
    const rank = agentAttentionRank(row.state);
    const waiting =
      rank === 0 || win?.attention_label === "needs_user" || pendingAsk.trim().length > 0;
    return {
      session: row.session,
      windowId: row.window_id,
      windowName: row.window_name,
      paneId: row.pane_id,
      command: match?.pane.command ?? "",
      state: row.state,
      model: row.model,
      detail: row.detail,
      pendingAsk,
      waiting,
      attentionRank: waiting ? 0 : rank,
    };
  });

  items.sort(
    (a, b) =>
      a.attentionRank - b.attentionRank ||
      a.session.localeCompare(b.session) ||
      a.windowName.localeCompare(b.windowName) ||
      a.paneId.localeCompare(b.paneId),
  );
  return items;
}

export function otherWaitingCount(
  agents: MobileAgentItem[],
  activePaneId: string | null,
): number {
  let count = 0;
  for (const agent of agents) {
    if (agent.waiting && agent.paneId !== activePaneId) count += 1;
  }
  return count;
}

export function findTargetInSnapshot(
  snap: Snapshot,
  target: PaneTarget | null,
): { session: Session; win: TmuxWindow; pane: Pane } | null {
  if (!target) return null;
  const session = snap.sessions.find((s) => s.name === target.sessionName);
  if (!session) return null;
  const win = session.windows.find((w) => w.id === target.windowId);
  if (!win) return null;
  const pane =
    win.panes.find((p) => p.id === target.paneId) ??
    win.panes.find((p) => p.active) ??
    win.panes[0];
  if (!pane) return null;
  return { session, win, pane };
}

export function findPaneTargetById(snap: Snapshot, paneId: string | null): PaneTarget | null {
  if (!paneId) return null;
  for (const session of snap.sessions) {
    for (const win of session.windows) {
      for (const pane of win.panes) {
        if (pane.id === paneId) {
          return { sessionName: session.name, windowId: win.id, paneId: pane.id };
        }
      }
    }
  }
  return null;
}

export function resolveInitialTarget(
  snap: Snapshot,
  agents: MobileAgentItem[],
  savedPaneId: string | null,
): PaneTarget | null {
  const saved = findPaneTargetById(snap, savedPaneId);
  if (saved) return saved;

  const waiting = agents.find((agent) => agent.waiting);
  if (waiting) {
    const resolved = findPaneTargetById(snap, waiting.paneId);
    if (resolved) return resolved;
  }

  const preferredSession = snap.sessions.find((s) => s.attached) ?? snap.sessions[0];
  if (!preferredSession) return null;
  const win = preferredSession.windows.find((w) => w.active) ?? preferredSession.windows[0];
  if (!win) return null;
  const pane = win.panes.find((p) => p.active) ?? win.panes[0];
  if (!pane) return null;
  return { sessionName: preferredSession.name, windowId: win.id, paneId: pane.id };
}

export function formatChatTurnSummary(steps: ArtifactEntry[]): string {
  let tools = 0;
  let thoughts = 0;
  for (const step of steps) {
    if (step.kind === "reasoning") thoughts += 1;
    else if (step.kind === "tool") tools += 1;
  }
  if (tools === 0 && thoughts === 0 && steps.length > 0) {
    return `${steps.length} ${steps.length === 1 ? "step" : "steps"}`;
  }
  const parts: string[] = [];
  if (tools > 0) parts.push(`${tools} ${tools === 1 ? "tool" : "tools"}`);
  if (thoughts > 0) parts.push(`${thoughts} ${thoughts === 1 ? "thought" : "thoughts"}`);
  return parts.join(" · ");
}

/** Natural chat order: oldest turn at top, active/latest turn at bottom. */
export function chronologicalTurns(entries: ArtifactEntry[]): ArtifactTurn[] {
  return groupArtifactTurns(entries).reverse();
}

export function chatUserBlockId(turnId: string): string {
  return `${turnId}:user`;
}

export function chatReplyBlockId(turnId: string): string {
  return `${turnId}:reply`;
}

/** Block id of the newest assistant reply (starts expanded by default). */
export function latestReplyBlockId(turns: ArtifactTurn[]): string | null {
  for (let i = turns.length - 1; i >= 0; i -= 1) {
    if (turns[i].reply) return chatReplyBlockId(turns[i].id);
  }
  return null;
}

/** Latest assistant reply starts expanded; older replies and all user prompts start collapsed. */
export function isChatBlockExpanded(
  blockId: string,
  latestReplyId: string | null,
  overrides: Readonly<Record<string, boolean>>,
): boolean {
  if (Object.prototype.hasOwnProperty.call(overrides, blockId)) {
    return Boolean(overrides[blockId]);
  }
  return latestReplyId !== null && blockId === latestReplyId;
}
