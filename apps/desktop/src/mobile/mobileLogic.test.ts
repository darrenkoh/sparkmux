import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  ansi256ToHex,
  extractAnsiLine,
  type BufferCellLike,
  type BufferLineLike,
} from "./ansiLines.ts";
import { parseUnifiedDiff, relativeTimeShort } from "./diffParser.ts";
import {
  buildComposerMessage,
  canSendComposer,
  extractClipboardImages,
  formatFileSize,
  isSupportedImageFile,
  MAX_DIRECT_UPLOAD_BYTES,
  needsClientNormalization,
  scaledDimensions,
} from "./imageAttach.ts";
import {
  buildMobileAgents,
  chatReplyBlockId,
  chatUserBlockId,
  chronologicalTurns,
  defaultWorkspaceTab,
  formatChatTurnSummary,
  isChatBlockExpanded,
  latestReplyBlockId,
  otherWaitingCount,
  resolveInitialTarget,
} from "./mobileModel.ts";
import {
  parseViewQueryParam,
  readRemoteViewMode,
  REMOTE_VIEW_MODE_KEY,
  shouldUseMobileApp,
  writeRemoteViewMode,
  type ViewModeStorage,
} from "./mobileRouting.ts";
import type { Snapshot } from "../types.ts";

function memoryStorage(): ViewModeStorage {
  const map = new Map<string, string>();
  return {
    getItem: (k) => map.get(k) ?? null,
    setItem: (k, v) => {
      map.set(k, v);
    },
    removeItem: (k) => {
      map.delete(k);
    },
  };
}

test("shouldUseMobileApp routes phone browsers to mobile app and keeps Tauri desktop", () => {
  const base = {
    isTauri: false,
    search: "",
    coarsePointer: false,
    userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)",
    width: 1440,
    preference: "auto" as const,
  };

  assert.equal(shouldUseMobileApp({ ...base, isTauri: true, coarsePointer: true, width: 440 }), false);
  assert.equal(
    shouldUseMobileApp({
      ...base,
      coarsePointer: true,
      userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X)",
      width: 440,
    }),
    true,
  );
  // Mac desktop trackpad stays desktop
  assert.equal(shouldUseMobileApp(base), false);
  // Narrow mobile viewport routes to mobile
  assert.equal(shouldUseMobileApp({ ...base, width: 440 }), true);
  // Query param overrides preference and UA
  assert.equal(shouldUseMobileApp({ ...base, search: "?view=mobile", preference: "desktop" }), true);
  assert.equal(
    shouldUseMobileApp({
      ...base,
      search: "?view=desktop",
      coarsePointer: true,
      userAgent: "iPhone",
      preference: "mobile",
    }),
    false,
  );
  // Stored preference overrides auto
  assert.equal(shouldUseMobileApp({ ...base, preference: "mobile" }), true);
  assert.equal(
    shouldUseMobileApp({ ...base, coarsePointer: true, userAgent: "iPhone", preference: "desktop" }),
    false,
  );
});

test("remote view preference storage and query parsing round-trip cleanly", () => {
  const storage = memoryStorage();
  assert.equal(readRemoteViewMode(storage), "auto");
  writeRemoteViewMode(storage, "desktop");
  assert.equal(storage.getItem(REMOTE_VIEW_MODE_KEY), "desktop");
  assert.equal(readRemoteViewMode(storage), "desktop");
  writeRemoteViewMode(storage, "auto");
  assert.equal(readRemoteViewMode(storage), "auto");

  assert.equal(parseViewQueryParam("?view=mobile"), "mobile");
  assert.equal(parseViewQueryParam("?foo=1&view=DESKTOP"), "desktop");
  assert.equal(parseViewQueryParam("?view=invalid"), null);
});

test("defaultWorkspaceTab starts AI CLIs on chat and shells on term", () => {
  assert.equal(defaultWorkspaceTab("claude"), "chat");
  assert.equal(defaultWorkspaceTab("grok --model grok-4"), "chat");
  assert.equal(defaultWorkspaceTab("agy"), "chat");
  assert.equal(defaultWorkspaceTab("droid"), "chat");
  assert.equal(defaultWorkspaceTab("zsh"), "term");
  assert.equal(defaultWorkspaceTab("nvim"), "term");
});

const SAMPLE_SNAP: Snapshot = {
  sessions: [
    {
      id: "$1",
      name: "work",
      attached: true,
      created_epoch: 100,
      activity_epoch: 200,
      path: "/repo",
      windows: [
        {
          id: "@1",
          index: 0,
          name: "claude",
          active: true,
          layout: "",
          bell: false,
          activity: true,
          activity_epoch: 200,
          unread: false,
          pending_ask: "Allow edit? (y/n)",
          finished: false,
          attention_label: "needs_user",
          panes: [
            {
              id: "%1",
              index: 0,
              command: "claude",
              path: "/repo",
              pid: 10,
              active: true,
              width: 160,
              height: 48,
              title: "Claude",
              alternate: false,
              mouse: false,
              mouse_drag: false,
              mouse_any: false,
              mouse_sgr: false,
            },
          ],
        },
        {
          id: "@2",
          index: 1,
          name: "shell",
          active: false,
          layout: "",
          bell: false,
          activity: false,
          activity_epoch: 150,
          unread: false,
          pending_ask: "",
          finished: false,
          attention_label: "running",
          panes: [
            {
              id: "%2",
              index: 0,
              command: "zsh",
              path: "/repo",
              pid: 11,
              active: true,
              width: 160,
              height: 48,
              title: "zsh",
              alternate: false,
              mouse: false,
              mouse_drag: false,
              mouse_any: false,
              mouse_sgr: false,
            },
          ],
        },
      ],
    },
  ],
};

test("buildMobileAgents sorts waiting first and resolveInitialTarget picks saved or waiting pane", () => {
  const agents = buildMobileAgents(SAMPLE_SNAP, [
    {
      session: "work",
      window_id: "@2",
      window_name: "shell",
      pane_id: "%2",
      state: "Running",
      model: "",
      detail: "building",
    },
    {
      session: "work",
      window_id: "@1",
      window_name: "claude",
      pane_id: "%1",
      state: "Waiting on you",
      model: "claude-sonnet-4-5",
      detail: "edit file",
    },
  ]);

  assert.equal(agents.length, 2);
  assert.equal(agents[0].paneId, "%1");
  assert.equal(agents[0].waiting, true);
  assert.equal(otherWaitingCount(agents, "%2"), 1);
  assert.equal(otherWaitingCount(agents, "%1"), 0);

  assert.deepEqual(resolveInitialTarget(SAMPLE_SNAP, agents, "%2"), {
    sessionName: "work",
    windowId: "@2",
    paneId: "%2",
  });
  assert.deepEqual(resolveInitialTarget(SAMPLE_SNAP, agents, "%missing"), {
    sessionName: "work",
    windowId: "@1",
    paneId: "%1",
  });
});

test("chronologicalTurns puts oldest turn first and formatChatTurnSummary counts tools and thoughts", () => {
  const entries = [
    { id: "1", offset: 1, kind: "user", label: "You", body: "First prompt" },
    { id: "2", offset: 2, kind: "reasoning", label: "Think", body: "hmm" },
    { id: "3", offset: 3, kind: "tool", label: "Tool", body: "read" },
    { id: "4", offset: 4, kind: "tool", label: "Tool", body: "edit" },
    { id: "5", offset: 5, kind: "assistant", label: "Reply", body: "First reply" },
    { id: "6", offset: 6, kind: "user", label: "You", body: "Second prompt" },
  ];
  const turns = chronologicalTurns(entries);
  assert.equal(turns.length, 2);
  assert.equal(turns[0].user?.body, "First prompt");
  assert.equal(turns[1].user?.body, "Second prompt");
  assert.equal(turns[1].pending, true);

  assert.equal(
    formatChatTurnSummary([entries[1], entries[2], entries[3]]),
    "2 tools · 1 thought",
  );
});

test("chat blocks expand only the latest assistant reply by default and honor toggles", () => {
  const entries = [
    { id: "1", offset: 1, kind: "user", label: "You", body: "Prompt 1" },
    { id: "2", offset: 2, kind: "assistant", label: "Reply", body: "Reply 1" },
    { id: "3", offset: 3, kind: "user", label: "You", body: "Prompt 2" },
    { id: "4", offset: 4, kind: "assistant", label: "Reply", body: "Reply 2" },
  ];
  const turns = chronologicalTurns(entries);
  const latest = latestReplyBlockId(turns);
  const u0 = chatUserBlockId(turns[0].id);
  const r0 = chatReplyBlockId(turns[0].id);
  const u1 = chatUserBlockId(turns[1].id);
  const r1 = chatReplyBlockId(turns[1].id);

  assert.equal(latest, r1);
  assert.equal(isChatBlockExpanded(u0, latest, {}), false);
  assert.equal(isChatBlockExpanded(r0, latest, {}), false);
  assert.equal(isChatBlockExpanded(u1, latest, {}), false);
  assert.equal(isChatBlockExpanded(r1, latest, {}), true);

  // Tapping an older block expands it; tapping the latest reply collapses it.
  const overrides = { [r0]: true, [u1]: true, [r1]: false };
  assert.equal(isChatBlockExpanded(r0, latest, overrides), true);
  assert.equal(isChatBlockExpanded(u1, latest, overrides), true);
  assert.equal(isChatBlockExpanded(r1, latest, overrides), false);
});

function makeCell(
  ch: string,
  opts?: {
    fgMode?: number;
    fg?: number;
    bgMode?: number;
    bg?: number;
    bold?: boolean;
    inverse?: boolean;
  },
): BufferCellLike {
  return {
    getChars: () => ch,
    getWidth: () => 1,
    getFgColorMode: () => opts?.fgMode ?? 0,
    getFgColor: () => opts?.fg ?? 0,
    getBgColorMode: () => opts?.bgMode ?? 0,
    getBgColor: () => opts?.bg ?? 0,
    isBold: () => (opts?.bold ? 1 : 0),
    isDim: () => 0,
    isItalic: () => 0,
    isUnderline: () => 0,
    isInverse: () => (opts?.inverse ? 1 : 0),
    isInvisible: () => 0,
  };
}

test("extractAnsiLine merges spans with identical styles and resolves 16/256/RGB colors", () => {
  const cells: BufferCellLike[] = [
    makeCell("O", { fgMode: 0x01000000, fg: 2, bold: true }),
    makeCell("K", { fgMode: 0x01000000, fg: 2, bold: true }),
    makeCell(" "),
    makeCell("X", { fgMode: 0x03000000, fg: 0x123456 }),
    makeCell(" "),
    makeCell(" "),
  ];
  const line: BufferLineLike = {
    length: cells.length,
    getCell: (x) => cells[x],
  };

  const spans = extractAnsiLine(line);
  assert.equal(spans.length, 3);
  assert.deepEqual(spans[0], { text: "OK", fg: "#4ade80", bold: true });
  assert.deepEqual(spans[1], { text: " " });
  assert.deepEqual(spans[2], { text: "X", fg: "#123456" });

  assert.equal(ansi256ToHex(196), "#ff0000");
  assert.equal(ansi256ToHex(232), "#080808");
});

test("parseUnifiedDiff tracks hunk line numbers, counts, and hunk indices", () => {
  const sample = [
    "diff --git a/a.ts b/a.ts",
    "--- a/a.ts",
    "+++ b/a.ts",
    "@@ -10,4 +10,4 @@ function demo() {",
    " const a = 1;",
    "-const b = 2;",
    "+const b = 3;",
    "+const c = 4;",
    " return a + b;",
  ].join("\n");

  const parsed = parseUnifiedDiff(sample);
  assert.equal(parsed.added, 2);
  assert.equal(parsed.removed, 1);
  assert.deepEqual(parsed.hunkLineIndices, [3]);
  assert.equal(parsed.lines[4].kind, "ctx");
  assert.equal(parsed.lines[4].oldLine, 10);
  assert.equal(parsed.lines[4].newLine, 10);
  assert.equal(parsed.lines[5].kind, "del");
  assert.equal(parsed.lines[5].oldLine, 11);
  assert.equal(parsed.lines[5].newLine, null);
  assert.equal(parsed.lines[6].kind, "add");
  assert.equal(parsed.lines[6].newLine, 11);
  assert.equal(parsed.lines[7].newLine, 12);

  assert.equal(relativeTimeShort(1000, 1030), "now");
  assert.equal(relativeTimeShort(1000, 1300), "5m");
  assert.equal(relativeTimeShort(1000, 8200), "2h");
  assert.equal(relativeTimeShort(1000, 1000 + 86400 * 3), "3d");
});

test("dedicated mobile app never activates resize-force by default and routes from main.tsx", () => {
  const mainTsx = readFileSync(new URL("../main.tsx", import.meta.url), "utf8");
  assert.match(mainTsx, /shouldUseMobileApp/);
  assert.match(mainTsx, /<MobileApp \/>/);

  const mobileApp = readFileSync(new URL("./MobileApp.tsx", import.meta.url), "utf8");
  assert.equal(mobileApp.includes("ensureReady"), false);
  assert.equal(mobileApp.includes("windowResize("), false);
});

test("mobile image attachment helpers validate types, scale dimensions, and build payloads", () => {
  assert.equal(isSupportedImageFile({ type: "image/png", name: "shot.png" }), true);
  assert.equal(isSupportedImageFile({ type: "image/heic", name: "IMG_001.HEIC" }), true);
  assert.equal(isSupportedImageFile({ type: "", name: "photo.jpg" }), true);
  assert.equal(isSupportedImageFile({ type: "image/svg+xml", name: "icon.svg" }), false);
  assert.equal(isSupportedImageFile({ type: "application/pdf", name: "doc.pdf" }), false);

  assert.equal(needsClientNormalization({ type: "image/png", size: 1024 }), false);
  assert.equal(needsClientNormalization({ type: "image/jpeg", size: MAX_DIRECT_UPLOAD_BYTES }), false);
  assert.equal(
    needsClientNormalization({ type: "image/jpeg", size: MAX_DIRECT_UPLOAD_BYTES + 1 }),
    true,
  );
  assert.equal(needsClientNormalization({ type: "image/heic", size: 5000 }), true);

  assert.deepEqual(scaledDimensions(1200, 800, 2048), { width: 1200, height: 800 });
  assert.deepEqual(scaledDimensions(4096, 2048, 2048), { width: 2048, height: 1024 });
  assert.deepEqual(scaledDimensions(1500, 3000, 1500), { width: 750, height: 1500 });

  assert.equal(buildComposerMessage("fix this", ["/tmp/a.png"]), "fix this /tmp/a.png");
  assert.equal(buildComposerMessage("fix this  ", ["/tmp/a.png", "'/tmp/my pic.jpg'"]), "fix this /tmp/a.png '/tmp/my pic.jpg'");
  assert.equal(buildComposerMessage("   ", ["/tmp/a.png"]), "/tmp/a.png");
  assert.equal(buildComposerMessage("hello", []), "hello");
  assert.equal(buildComposerMessage("   ", []), "");

  assert.equal(canSendComposer("", []), false);
  assert.equal(canSendComposer("hi", []), true);
  assert.equal(canSendComposer("", [{ status: "ready" }]), true);
  assert.equal(canSendComposer("hi", [{ status: "uploading" }]), false);
  assert.equal(canSendComposer("hi", [{ status: "error" }]), false);
  assert.equal(canSendComposer("", [{ status: "ready" }, { status: "uploading" }]), false);

  const fakeImg = { name: "clip.png", type: "image/png" } as File;
  const fakeTxt = { name: "a.txt", type: "text/plain" } as File;
  const extracted = extractClipboardImages([
    { kind: "string", type: "text/plain", getAsFile: () => null },
    { kind: "file", type: "text/plain", getAsFile: () => fakeTxt },
    { kind: "file", type: "image/png", getAsFile: () => fakeImg },
  ]);
  assert.deepEqual(extracted, [fakeImg]);

  assert.equal(formatFileSize(512), "512 B");
  assert.equal(formatFileSize(2048), "2 KB");
  assert.equal(formatFileSize(2.5 * 1024 * 1024), "2.5 MB");

  const composerSrc = readFileSync(new URL("./MobileComposerBar.tsx", import.meta.url), "utf8");
  assert.match(composerSrc, /accept="image\/\*"/);
  assert.match(composerSrc, /aria-label="Attach image"/);
  assert.match(composerSrc, /onPaste=\{handlePaste\}/);
});
