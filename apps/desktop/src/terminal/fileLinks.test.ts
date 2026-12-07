import assert from "node:assert/strict";
import test from "node:test";
import type { IBufferCell, IBufferLine, ILink, Terminal } from "@xterm/xterm";

import {
  createFileLinkProvider,
  findFilePathCandidates,
  isFileUri,
  isSshCommand,
} from "./fileLinks.ts";

function fakeTerminal(rows: Array<{ text: string; isWrapped?: boolean }>, cols = 80): Terminal {
  const lines: IBufferLine[] = rows.map((row) => {
    const padded = row.text.padEnd(cols, " ");
    return {
      isWrapped: Boolean(row.isWrapped),
      length: cols,
      translateToString: (trimRight?: boolean) =>
        trimRight ? row.text.replace(/\s+$/, "") : padded,
      getCell: (x: number, cell?: IBufferCell) => {
        const ch = x < row.text.length ? row.text[x] : "";
        const target = (cell ?? {}) as { _ch?: string; _w?: number; getChars?: () => string; getWidth?: () => number };
        target._ch = ch;
        target._w = 1;
        target.getChars = () => target._ch ?? "";
        target.getWidth = () => target._w ?? 1;
        return target as IBufferCell;
      },
    } as unknown as IBufferLine;
  });

  const nullCell = {
    _ch: "",
    _w: 1,
    getChars() {
      return this._ch;
    },
    getWidth() {
      return this._w;
    },
  };

  return {
    cols,
    buffer: {
      active: {
        getLine: (y: number) => lines[y],
        getNullCell: () => nullCell,
      },
    },
  } as unknown as Terminal;
}

test("findFilePathCandidates extracts tilde, absolute, relative, quoted, and file URI paths", () => {
  const line =
    'Updated ~/Documents/file.md, "/Users/darren/My Notes.md", src/App.tsx:42:10, and file:///tmp/out.txt.';
  const cands = findFilePathCandidates(line).map((c) => ({
    text: c.text,
    slice: line.slice(c.start, c.end),
  }));
  assert.deepEqual(cands, [
    { text: "~/Documents/file.md", slice: "~/Documents/file.md" },
    { text: "/Users/darren/My Notes.md", slice: "/Users/darren/My Notes.md" },
    { text: "src/App.tsx:42:10", slice: "src/App.tsx:42:10" },
    { text: "file:///tmp/out.txt", slice: "file:///tmp/out.txt" },
  ]);
});

test("findFilePathCandidates handles CLI wrappers, backticks, line anchors, and ignores http URLs", () => {
  const line =
    "Read(`~/Documents/spec.md`) See https://example.com/foo/bar.md and docs/guide.md#L10-L20 or src/main.rs(12,4) on 2026/12/07.";
  const texts = findFilePathCandidates(line).map((c) => c.text);
  assert.deepEqual(texts, [
    "~/Documents/spec.md",
    "docs/guide.md#L10-L20",
    "src/main.rs(12,4)",
  ]);
});

test("findFilePathCandidates handles bare filenames and skips // comments", () => {
  const line = "// check Cargo.toml and ./README.md (not //comment/here)";
  const texts = findFilePathCandidates(line).map((c) => c.text);
  assert.deepEqual(texts, ["Cargo.toml", "./README.md"]);
});

test("isSshCommand and isFileUri match expected inputs", () => {
  assert.equal(isSshCommand("ssh"), true);
  assert.equal(isSshCommand("/usr/bin/ssh prod-box"), true);
  assert.equal(isSshCommand("SSH.EXE host"), true);
  assert.equal(isSshCommand("zsh"), false);
  assert.equal(isSshCommand("claude"), false);
  assert.equal(isFileUri("file:///Users/test/a.md"), true);
  assert.equal(isFileUri("FILE:///tmp/x"), true);
  assert.equal(isFileUri("https://example.com"), false);
});

test("createFileLinkProvider resolves existing paths, maps wrapped ranges, caches, and opens on single click", async () => {
  const term = fakeTerminal(
    [
      { text: "See ~/Documents/", isWrapped: false },
      { text: "file.md and missing.md", isWrapped: true },
    ],
    16,
  );

  let resolveCalls = 0;
  const opened: Array<{ path: string; cwd: string }> = [];

  const provider = createFileLinkProvider(
    term,
    () => ({ cwd: "/Users/tester/repo", command: "claude" }),
    async (paths) => {
      resolveCalls += 1;
      return paths.map((p) =>
        p === "~/Documents/file.md" ? "/Users/tester/Documents/file.md" : null,
      );
    },
    (path, cwd) => {
      opened.push({ path, cwd });
    },
  );

  const links = await new Promise<ILink[] | undefined>((resolve) => {
    provider.provideLinks(2, resolve);
  });

  assert.equal(resolveCalls, 1);
  assert.ok(links && links.length === 1);
  assert.equal(links[0].text, "~/Documents/file.md");
  assert.deepEqual(links[0].range, {
    start: { x: 5, y: 1 },
    end: { x: 7, y: 2 },
  });

  links[0].activate({} as MouseEvent, links[0].text);
  assert.deepEqual(opened, [
    { path: "/Users/tester/Documents/file.md", cwd: "/Users/tester/repo" },
  ]);

  // Second hover hits cache and does not re-query backend.
  const cachedLinks = await new Promise<ILink[] | undefined>((resolve) => {
    provider.provideLinks(1, resolve);
  });
  assert.equal(resolveCalls, 1);
  assert.equal(cachedLinks?.length, 1);
});

test("createFileLinkProvider disables local file linking on SSH panes", async () => {
  const term = fakeTerminal([{ text: "~/Documents/file.md" }], 40);
  let called = false;
  const provider = createFileLinkProvider(
    term,
    () => ({ cwd: "/Users/tester", command: "ssh remote-host" }),
    async () => {
      called = true;
      return ["/Users/tester/Documents/file.md"];
    },
    () => {},
  );

  const links = await new Promise<ILink[] | undefined>((resolve) => {
    provider.provideLinks(1, resolve);
  });
  assert.equal(links, undefined);
  assert.equal(called, false);
});
