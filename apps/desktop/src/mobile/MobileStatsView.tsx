import { useEffect, useMemo, useRef, useState } from "react";

import { tabAnalytics, type AnalyticsEvent, type TabAnalyticsResponse } from "../api";
import {
  estimateCostSavings,
  formatDuration,
  formatMs,
  formatNum,
  formatSessionUsd,
  formatUsd,
} from "../chrome/analyticsFormat";
import { aggregateMiniStats } from "../chrome/miniStatModel";

export interface MobileStatsViewProps {
  sessionName: string;
  windowId: string;
  windowName: string;
  command: string;
  cwd: string;
  title: string;
  pid: number;
}

type ScopeMode = "current" | "lifetime";
type EventFilter = "all" | "tool" | "reply" | "error";

function eventPreview(ev: AnalyticsEvent): string {
  const parts: string[] = [];
  if (ev.n) parts.push(ev.n);
  if (ev.a) parts.push(ev.a);
  if (ev.b && ev.b !== ev.a) parts.push(ev.b);
  return parts.join(" · ");
}

export default function MobileStatsView({
  sessionName,
  windowId,
  command,
  cwd,
  title,
  pid,
}: MobileStatsViewProps) {
  const [data, setData] = useState<TabAnalyticsResponse | null>(null);
  const [scope, setScope] = useState<ScopeMode>("current");
  const [eventFilter, setEventFilter] = useState<EventFilter>("all");
  const [eventCap, setEventCap] = useState(40);
  const [error, setError] = useState<string | null>(null);

  const paramsRef = useRef({ sessionName, windowId, command, cwd, title, pid });
  paramsRef.current = { sessionName, windowId, command, cwd, title, pid };

  useEffect(() => {
    setData(null);
    setError(null);
    let cancelled = false;
    const tick = () => {
      const p = paramsRef.current;
      void tabAnalytics(p.sessionName, p.windowId, p.command, p.cwd, p.title, p.pid)
        .then((res) => {
          if (cancelled) return;
          setData(res);
          setError(null);
        })
        .catch((err) => {
          if (!cancelled) setError(String(err));
        });
    };
    tick();
    const id = window.setInterval(tick, 2000);
    return () => {
      cancelled = true;
      window.clearInterval(id);
    };
  }, [sessionName, windowId, pid]);

  const activeStats =
    scope === "lifetime" && data?.lifetime_stats ? data.lifetime_stats : data?.stats;

  const summary = useMemo(
    () => aggregateMiniStats(activeStats, data?.cli, Date.now()),
    [activeStats, data?.cli],
  );

  const savings = useMemo(
    () =>
      activeStats
        ? estimateCostSavings(
            activeStats.models,
            activeStats.active_model,
            activeStats.total_cache_read_tokens,
          )
        : 0,
    [activeStats],
  );

  const contextUsed = activeStats?.context_tokens_used ?? 0;
  const contextMax = activeStats?.context_window_tokens ?? 200_000;
  const contextPct =
    contextMax > 0 ? Math.min(100, Math.max(0, (contextUsed / contextMax) * 100)) : 0;

  const topTools = useMemo(() => {
    const tools = [...(activeStats?.tools ?? [])];
    tools.sort((a, b) => b.calls - a.calls);
    return tools.slice(0, 8);
  }, [activeStats?.tools]);
  const maxToolCalls = Math.max(1, topTools[0]?.calls ?? 1);

  const filteredEvents = useMemo(() => {
    const list = [...(activeStats?.recent_events ?? [])].reverse();
    return list.filter((ev) => {
      if (eventFilter === "all") return true;
      if (eventFilter === "tool") return ev.k === "tool" || ev.k === "tool_result";
      if (eventFilter === "reply") return ev.k === "reply" || ev.k === "user";
      return Boolean(ev.err);
    });
  }, [activeStats?.recent_events, eventFilter]);

  const shownEvents = filteredEvents.slice(0, eventCap);

  if (error && !data) {
    return (
      <div className="m-empty">
        <p>{error}</p>
      </div>
    );
  }

  if (!data) {
    return (
      <div className="m-empty">
        <p>Loading telemetry…</p>
      </div>
    );
  }

  return (
    <div className="m-scroll">
      <div className="m-stats-body">
        <div style={{ display: "flex", gap: 6 }}>
          <button
            type="button"
            className={`m-seg-btn${scope === "current" ? " active" : ""}`}
            onClick={() => setScope("current")}
          >
            Current Task
          </button>
          <button
            type="button"
            className={`m-seg-btn${scope === "lifetime" ? " active" : ""}`}
            onClick={() => setScope("lifetime")}
          >
            Tab Total
          </button>
        </div>

        <section className="m-stats-card">
          <div className="m-stats-hero">
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span
                className={`m-state-dot ${summary.agent.isLive ? "running" : ""}`}
                aria-hidden="true"
              />
              <strong style={{ fontSize: 15 }}>{summary.agent.cliBadge}</strong>
              {summary.agent.activeModel && (
                <span className="m-model-pill">{summary.agent.activeModel}</span>
              )}
            </div>
            <span style={{ fontSize: 12, color: "#94a3b8" }}>
              {data.enabled ? "Recording" : "Standby"}
            </span>
          </div>
          <div style={{ display: "flex", gap: 16, fontSize: 12.5, color: "#94a3b8" }}>
            <span>
              Turns: <strong style={{ color: "#e7ecf3" }}>{summary.agent.turnCount}</strong>
            </span>
            <span>
              Avg Turn:{" "}
              <strong style={{ color: "#e7ecf3" }}>
                {formatDuration(summary.agent.avgTurnMs)}
              </strong>
            </span>
            <span>
              TTFT:{" "}
              <strong style={{ color: "#e7ecf3" }}>{formatMs(summary.agent.ttftMs)}</strong>
            </span>
          </div>
        </section>

        <div className="m-kpi-grid">
          <div className="m-kpi-tile">
            <span className="m-kpi-label">Session Cost</span>
            <span className="m-kpi-value">{formatSessionUsd(summary.estimatedCostUsd)}</span>
            <span className="m-kpi-sub">
              {savings > 0 ? `Saved ${formatUsd(savings)} cached` : "Estimated / recorded"}
            </span>
          </div>
          <div className="m-kpi-tile">
            <span className="m-kpi-label">Total Tokens</span>
            <span className="m-kpi-value">{formatNum(summary.totalTokens)}</span>
            <span className="m-kpi-sub">
              In {formatNum(summary.inputTokens)} · Out {formatNum(summary.outputTokens)}
            </span>
          </div>
          <div className="m-kpi-tile">
            <span className="m-kpi-label">Context</span>
            <span className="m-kpi-value">{contextPct.toFixed(0)}%</span>
            <div className="m-bar-track" style={{ marginTop: 2 }}>
              <div
                style={{
                  width: `${contextPct}%`,
                  background: contextPct > 85 ? "#f87171" : "#38bdf8",
                }}
              />
            </div>
            <span className="m-kpi-sub">
              {formatNum(contextUsed)} / {formatNum(contextMax)}
            </span>
          </div>
          <div className="m-kpi-tile">
            <span className="m-kpi-label">Code & Tools</span>
            <span className="m-kpi-value">
              <span className="m-add">+{summary.linesAdded}</span>{" "}
              <span className="m-del">-{summary.linesRemoved}</span>
            </span>
            <span className="m-kpi-sub">
              {summary.toolCalls} tools · {summary.toolErrors} errors
            </span>
          </div>
        </div>

        <section className="m-stats-card">
          <span className="m-kpi-label">Channel Mix ({summary.totalEvents} events)</span>
          <div className="m-bar-track">
            {summary.channels.map((ch) => (
              <div
                key={ch.key}
                style={{ width: `${ch.pct}%`, background: ch.color }}
                title={`${ch.label}: ${ch.count}`}
              />
            ))}
          </div>
          <div style={{ display: "flex", flexWrap: "wrap", gap: 12, fontSize: 12 }}>
            {summary.channels.map((ch) => (
              <span key={ch.key} style={{ color: ch.color }}>
                {ch.label} <strong>{ch.count}</strong>
              </span>
            ))}
          </div>
        </section>

        {topTools.length > 0 && (
          <section className="m-stats-card">
            <span className="m-kpi-label">Top Tools</span>
            {topTools.map((tool) => (
              <div key={tool.name} className="m-tool-row">
                <div className="m-tool-meta">
                  <strong style={{ color: "#e7ecf3" }}>{tool.name}</strong>
                  <span style={{ color: "#94a3b8" }}>
                    {tool.calls}× · {formatMs(Math.round(tool.avg_duration_ms))}
                    {tool.errors > 0 && (
                      <span className="m-del"> · {tool.errors} err</span>
                    )}
                  </span>
                </div>
                <div className="m-bar-track" style={{ height: 5 }}>
                  <div
                    style={{
                      width: `${(tool.calls / maxToolCalls) * 100}%`,
                      background: tool.errors > 0 ? "#f59e0b" : "#2dd4bf",
                    }}
                  />
                </div>
              </div>
            ))}
          </section>
        )}

        {summary.subagents.rows.length > 0 && (
          <section className="m-stats-card">
            <span className="m-kpi-label">Subagents ({summary.subagents.totalCount})</span>
            {summary.subagents.rows.map((sub) => (
              <div
                key={sub.id || sub.name}
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  fontSize: 12.5,
                  gap: 8,
                }}
              >
                <span style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                  <span className={`m-state-dot ${sub.isLive ? "running" : ""}`} />
                  <strong style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                    {sub.name}
                  </strong>
                </span>
                <span style={{ color: "#94a3b8", flexShrink: 0 }}>
                  {formatNum(sub.totalTokens)} tok · {sub.toolCalls}t
                </span>
              </div>
            ))}
          </section>
        )}

        <section className="m-stats-card">
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
            <span className="m-kpi-label">Recent Events ({filteredEvents.length})</span>
            <div style={{ display: "flex", gap: 4 }}>
              {(["all", "tool", "reply", "error"] as const).map((kind) => (
                <button
                  key={kind}
                  type="button"
                  className={`m-mini-btn${eventFilter === kind ? " active" : ""}`}
                  onClick={() => setEventFilter(kind)}
                >
                  {kind}
                </button>
              ))}
            </div>
          </div>
          {shownEvents.length === 0 ? (
            <p style={{ margin: 0, fontSize: 13, color: "#64748b" }}>No events in this filter.</p>
          ) : (
            <div>
              {shownEvents.map((ev, idx) => {
                const detail = ev.b || ev.a || "";
                return (
                  <details key={`${ev.t}-${idx}`} className="m-event-item">
                    <summary>
                      <span style={{ color: "#64748b", fontSize: 11, flexShrink: 0 }}>
                        {new Date(ev.t).toLocaleTimeString([], {
                          hour: "2-digit",
                          minute: "2-digit",
                          second: "2-digit",
                        })}
                      </span>
                      <span
                        style={{
                          color: ev.err ? "#f87171" : "#38bdf8",
                          fontSize: 11,
                          fontWeight: 700,
                          textTransform: "uppercase",
                          flexShrink: 0,
                        }}
                      >
                        {ev.k}
                      </span>
                      <span
                        style={{
                          flex: 1,
                          minWidth: 0,
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {eventPreview(ev) || "—"}
                      </span>
                    </summary>
                    {detail && <pre>{detail}</pre>}
                  </details>
                );
              })}
              {filteredEvents.length > shownEvents.length && (
                <button
                  type="button"
                  className="m-term-earlier"
                  style={{ marginTop: 8, marginBottom: 0 }}
                  onClick={() => setEventCap((c) => c + 40)}
                >
                  Show more ({filteredEvents.length - shownEvents.length} remaining)
                </button>
              )}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
