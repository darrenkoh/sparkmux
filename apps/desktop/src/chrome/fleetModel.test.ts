import assert from "node:assert/strict";
import { describe, it } from "node:test";

import type { FleetSnapshot } from "../api";
import {
  burnCacheRatio,
  burnSegments,
  cliGlyph,
  collisionDiffKey,
  encodeInlineReplyBytes,
  encodeInterruptBytes,
  fleetCacheRatio,
  fleetSnapshotSignature,
  fleetStatusBadge,
  fleetTotalUsd,
} from "./fleetModel.ts";

function makeSnap(partial?: Partial<FleetSnapshot>): FleetSnapshot {
  return {
    agents: [],
    repos: [],
    collisions: [],
    active_race_count: 0,
    merge_hotspot_count: 0,
    waiting_count: 0,
    ssh_jailed_count: 0,
    total_input_tokens: 0,
    total_output_tokens: 0,
    total_cache_read_tokens: 0,
    total_cache_write_tokens: 0,
    total_reasoning_tokens: 0,
    total_subagents: 0,
    generated_at_ms: 0,
    ...partial,
  };
}

describe("fleetModel", () => {
  it("computes status badge priority (active race > hotspot > waiting > healthy)", () => {
    assert.equal(fleetStatusBadge(null).tone, "none");
    assert.deepEqual(
      fleetStatusBadge(makeSnap({ active_race_count: 1, merge_hotspot_count: 2 })).tone,
      "danger",
    );
    assert.equal(
      fleetStatusBadge(makeSnap({ active_race_count: 1, merge_hotspot_count: 2 })).text,
      "⚠ 3",
    );
    assert.equal(fleetStatusBadge(makeSnap({ merge_hotspot_count: 1 })).text, "▲ 1");
    assert.equal(fleetStatusBadge(makeSnap({ waiting_count: 2 })).tone, "warn");
  });

  it("computes cache ratios, token segments, and USD totals", () => {
    const snap = makeSnap({
      total_input_tokens: 20_000,
      total_cache_read_tokens: 80_000,
      agents: [
        {
          session: "work",
          window_id: "@1",
          window_name: "claude",
          pane_id: "%1",
          cli: "claude",
          model: "claude-sonnet-4-6",
          state: "Running",
          detail: "",
          pending_ask: "",
          cwd: "/repo",
          repo_id: "/repo/.git",
          repo_name: "repo",
          worktree_path: "/repo",
          branch: "main",
          is_worktree: false,
          touched_files: [],
          burn: {
            input_tokens: 20_000,
            output_tokens: 5_000,
            cache_read_tokens: 80_000,
            cache_write_tokens: 0,
            reasoning_tokens: 5_000,
            subagent_count: 1,
            lines_added: 40,
            lines_removed: 5,
            turn_count: 3,
            total_turn_duration_ms: 4200,
            active_model: "claude-sonnet-4-6",
          },
        },
      ],
    });
    assert.equal(fleetCacheRatio(snap), 80);
    assert.equal(burnCacheRatio(snap.agents[0].burn), 80);
    const segs = burnSegments(snap.agents[0].burn);
    assert.ok(Math.abs(segs.cachePct + segs.inputPct + segs.reasoningPct + segs.outputPct - 100) < 0.01);
    assert.ok(fleetTotalUsd(snap) > 0);
  });

  it("encodes inline replies and Ctrl-C interrupt bytes", () => {
    assert.deepEqual(encodeInlineReplyBytes("y", true), [0x79, 0x0d]);
    assert.deepEqual(encodeInlineReplyBytes("ok", false), [0x6f, 0x6b]);
    assert.deepEqual(encodeInterruptBytes(), [0x03]);
    assert.equal(cliGlyph("antigravity").glyph, "✦");
    assert.equal(cliGlyph("grok").cls, "cli-grok");
  });

  it("produces stable snapshot signatures and collision diff keys across polls", () => {
    const a = makeSnap({ generated_at_ms: 1000, waiting_count: 1 });
    const b = makeSnap({ generated_at_ms: 9999, waiting_count: 1 });
    assert.equal(fleetSnapshotSignature(a), fleetSnapshotSignature(b));
    const c = makeSnap({ generated_at_ms: 9999, waiting_count: 2 });
    assert.notEqual(fleetSnapshotSignature(a), fleetSnapshotSignature(c));

    const col = {
      id: "repo::auth.rs",
      repo_id: "repo",
      repo_name: "repo",
      path: "auth.rs",
      severity: "active_race" as const,
      same_checkout: true,
      overlap_summary: "Same working tree",
      participants: [
        {
          session: "work",
          window_id: "@1",
          window_name: "claude",
          pane_id: "%1",
          cli: "claude",
          model: "claude-opus-4-6",
          worktree_path: "/repo",
          branch: "main",
          lines_added: 10,
          lines_removed: 2,
          hunk_ranges: [[10, 20] as [number, number]],
        },
      ],
    };
    const key1 = collisionDiffKey(col);
    const key2 = collisionDiffKey({ ...col, overlap_summary: "Same working tree" });
    assert.equal(key1, key2);
    const key3 = collisionDiffKey({
      ...col,
      participants: [{ ...col.participants[0], lines_added: 15 }],
    });
    assert.notEqual(key1, key3);
  });
});
