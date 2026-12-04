import { useEffect, useMemo, useRef, useState } from "react";

import {
  changeGraph,
  fileDiff,
  gitCommitDetail,
  gitCommitDiff,
  gitHistory,
  searchChangedFiles,
  type ChangeGraphRepo,
  type ChangeGraphResponse,
  type GitCommitDetail,
  type GitCommitItem,
} from "../api";
import { parseUnifiedDiff, relativeTimeShort } from "./diffParser";

export interface MobileGitViewProps {
  command: string;
  cwd: string;
  title: string;
  pid: number;
}

type GitSubTab = "changes" | "history";

type DiffSource =
  | { kind: "worktree"; repoId: string; path: string }
  | { kind: "commit"; repoId: string; commitHash: string; shortHash: string; path: string };

function splitFilePath(fullPath: string): { base: string; dir: string } {
  const idx = Math.max(fullPath.lastIndexOf("/"), fullPath.lastIndexOf("\\"));
  if (idx < 0) return { base: fullPath, dir: "" };
  return { base: fullPath.slice(idx + 1), dir: fullPath.slice(0, idx) };
}

export default function MobileGitView({ command, cwd, title, pid }: MobileGitViewProps) {
  const [subTab, setSubTab] = useState<GitSubTab>("changes");
  const [graph, setGraph] = useState<ChangeGraphResponse | null>(null);
  const [loadingGraph, setLoadingGraph] = useState(true);
  const [graphError, setGraphError] = useState<string | null>(null);
  const [selectedRepoId, setSelectedRepoId] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [searchScope, setSearchScope] = useState<"diff" | "full">("diff");
  const [contentMatches, setContentMatches] = useState<Map<string, number> | null>(null);
  const [searching, setSearching] = useState(false);

  const [diffSource, setDiffSource] = useState<DiffSource | null>(null);
  const [diffRaw, setDiffRaw] = useState<string>("");
  const [diffBinary, setDiffBinary] = useState(false);
  const [diffLoading, setDiffLoading] = useState(false);
  const [diffError, setDiffError] = useState<string | null>(null);
  const [diffWrap, setDiffWrap] = useState(true);
  const [hunkIndex, setHunkIndex] = useState(0);

  const [commits, setCommits] = useState<GitCommitItem[]>([]);
  const [loadingHistory, setLoadingHistory] = useState(false);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [selectedCommit, setSelectedCommit] = useState<GitCommitDetail | null>(null);

  const hunkRefs = useRef<Map<number, HTMLDivElement | null>>(new Map());
  const paramsRef = useRef({ command, cwd, title, pid });
  paramsRef.current = { command, cwd, title, pid };

  function loadChanges() {
    setLoadingGraph(true);
    setGraphError(null);
    const { command: c, cwd: d, title: t, pid: p } = paramsRef.current;
    void changeGraph(c, d, t, p)
      .then((res) => {
        setGraph(res);
        setGraphError(res.error ?? null);
      })
      .catch((err) => {
        setGraphError(String(err));
      })
      .finally(() => setLoadingGraph(false));
  }

  useEffect(() => {
    setDiffSource(null);
    setSelectedCommit(null);
    setSelectedRepoId(null);
    loadChanges();
  }, [cwd, pid]);

  const repos: ChangeGraphRepo[] = graph?.repos ?? [];
  const activeRepoId =
    selectedRepoId ?? repos.find((r) => r.primary)?.id ?? repos[0]?.id ?? "primary";

  const allFiles = useMemo(() => {
    const out: Array<{
      key: string;
      repoId: string;
      repoName: string;
      path: string;
      status: string;
      agentEdited: boolean;
      added: number;
      removed: number;
    }> = [];
    for (const repo of repos) {
      if (selectedRepoId && repo.id !== selectedRepoId) continue;
      for (const f of repo.files) {
        out.push({
          key: `${repo.id}::${f.path}`,
          repoId: repo.id,
          repoName: repo.name,
          path: f.path,
          status: f.status,
          agentEdited: f.agent_edited,
          added: f.lines_added,
          removed: f.lines_removed,
        });
      }
    }
    return out;
  }, [repos, selectedRepoId]);

  useEffect(() => {
    const q = query.trim();
    if (!q || allFiles.length === 0) {
      setContentMatches(null);
      setSearching(false);
      return;
    }
    setSearching(true);
    const timer = window.setTimeout(() => {
      const targets = allFiles.map((f) => ({ repo_id: f.repoId, path: f.path }));
      void searchChangedFiles(targets, q, searchScope, cwd)
        .then((hits) => {
          const map = new Map<string, number>();
          for (const h of hits) map.set(`${h.repo_id}::${h.path}`, h.match_count);
          setContentMatches(map);
        })
        .catch(() => setContentMatches(null))
        .finally(() => setSearching(false));
    }, 240);
    return () => window.clearTimeout(timer);
  }, [query, searchScope, allFiles, cwd]);

  const filteredFiles = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return allFiles;
    return allFiles.filter((f) => {
      if (f.path.toLowerCase().includes(q)) return true;
      return (contentMatches?.get(f.key) ?? 0) > 0;
    });
  }, [allFiles, query, contentMatches]);

  useEffect(() => {
    if (subTab !== "history" || !cwd) return;
    setLoadingHistory(true);
    setHistoryError(null);
    void gitHistory(activeRepoId, cwd, null, 35)
      .then((res) => setCommits(res.commits))
      .catch((err) => setHistoryError(String(err)))
      .finally(() => setLoadingHistory(false));
  }, [subTab, activeRepoId, cwd]);

  function openWorktreeDiff(repoId: string, path: string) {
    setDiffSource({ kind: "worktree", repoId, path });
    setDiffLoading(true);
    setDiffError(null);
    setHunkIndex(0);
    void fileDiff(repoId, path, cwd)
      .then((res) => {
        setDiffRaw(res.diff);
        setDiffBinary(res.is_binary);
      })
      .catch((err) => setDiffError(String(err)))
      .finally(() => setDiffLoading(false));
  }

  function openCommit(commit: GitCommitItem) {
    setLoadingHistory(true);
    setHistoryError(null);
    void gitCommitDetail(activeRepoId, cwd, commit.hash)
      .then((detail) => setSelectedCommit(detail))
      .catch((err) => setHistoryError(String(err)))
      .finally(() => setLoadingHistory(false));
  }

  function openCommitFileDiff(commit: GitCommitDetail, path: string) {
    setDiffSource({
      kind: "commit",
      repoId: activeRepoId,
      commitHash: commit.hash,
      shortHash: commit.short_hash,
      path,
    });
    setDiffLoading(true);
    setDiffError(null);
    setHunkIndex(0);
    void gitCommitDiff(activeRepoId, cwd, commit.hash, path)
      .then((res) => {
        setDiffRaw(res.diff);
        setDiffBinary(res.is_binary);
      })
      .catch((err) => setDiffError(String(err)))
      .finally(() => setDiffLoading(false));
  }

  const parsedDiff = useMemo(() => parseUnifiedDiff(diffRaw), [diffRaw]);

  function jumpHunk(delta: number) {
    const count = parsedDiff.hunkLineIndices.length;
    if (count === 0) return;
    const next = (hunkIndex + delta + count) % count;
    setHunkIndex(next);
    const lineIdx = parsedDiff.hunkLineIndices[next];
    hunkRefs.current.get(lineIdx)?.scrollIntoView({ block: "start", behavior: "smooth" });
  }

  if (diffSource) {
    const { base } = splitFilePath(diffSource.path);
    const hunkCount = parsedDiff.hunkLineIndices.length;
    return (
      <div className="m-git-wrap">
        <div className="m-diff-bar">
          <button
            type="button"
            className="m-mini-btn"
            onClick={() => setDiffSource(null)}
          >
            ‹ Back
          </button>
          <span className="m-diff-title" title={diffSource.path}>
            {diffSource.kind === "commit" ? `${diffSource.shortHash} · ` : ""}
            {base}
          </span>
          <span className="m-file-counts">
            <span className="m-add">+{parsedDiff.added}</span>
            <span className="m-del">-{parsedDiff.removed}</span>
          </span>
          <button
            type="button"
            className={`m-mini-btn${diffWrap ? " active" : ""}`}
            onClick={() => setDiffWrap((v) => !v)}
          >
            {diffWrap ? "Wrap" : "Raw"}
          </button>
          {hunkCount > 0 && (
            <>
              <button
                type="button"
                className="m-mini-btn"
                aria-label="Previous hunk"
                onClick={() => jumpHunk(-1)}
              >
                ▲
              </button>
              <button
                type="button"
                className="m-mini-btn"
                aria-label="Next hunk"
                onClick={() => jumpHunk(1)}
              >
                ▼
              </button>
            </>
          )}
        </div>

        <div className={`m-diff-scroll${diffWrap ? " wrap" : " raw"}`}>
          {diffLoading ? (
            <div className="m-empty">
              <p>Loading diff…</p>
            </div>
          ) : diffError ? (
            <div className="m-empty">
              <p>{diffError}</p>
            </div>
          ) : diffBinary ? (
            <div className="m-empty">
              <p>Binary file — diff preview unavailable.</p>
            </div>
          ) : parsedDiff.lines.length === 0 ? (
            <div className="m-empty">
              <p>No diff lines to display.</p>
            </div>
          ) : (
            <div className="m-diff-table">
              {parsedDiff.lines.map((line, idx) => {
                if (line.kind === "hunk") {
                  return (
                    <div
                      key={idx}
                      ref={(el) => {
                        if (el) hunkRefs.current.set(idx, el);
                        else hunkRefs.current.delete(idx);
                      }}
                      className="m-diff-line hunk"
                    >
                      {line.text}
                    </div>
                  );
                }
                if (line.kind === "meta") {
                  return (
                    <div key={idx} className="m-diff-line meta">
                      {line.text}
                    </div>
                  );
                }
                const sig = line.kind === "add" ? "+" : line.kind === "del" ? "-" : " ";
                return (
                  <div key={idx} className={`m-diff-line ${line.kind}`}>
                    <span className="m-diff-ln">{line.oldLine ?? ""}</span>
                    <span className="m-diff-ln">{line.newLine ?? ""}</span>
                    <span className="m-diff-sig">{sig}</span>
                    <span className="m-diff-code">{line.text || " "}</span>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
    );
  }

  return (
    <div className="m-git-wrap">
      <div className="m-git-head">
        <div className="m-git-subtabs">
          <button
            type="button"
            className={`m-seg-btn${subTab === "changes" ? " active" : ""}`}
            onClick={() => {
              setSelectedCommit(null);
              setSubTab("changes");
            }}
          >
            Changes ({allFiles.length})
          </button>
          <button
            type="button"
            className={`m-seg-btn${subTab === "history" ? " active" : ""}`}
            onClick={() => setSubTab("history")}
          >
            History
          </button>
          <button
            type="button"
            className="m-icon-pill"
            aria-label="Refresh git view"
            onClick={() => {
              if (subTab === "changes") loadChanges();
              else if (cwd) {
                setLoadingHistory(true);
                void gitHistory(activeRepoId, cwd, null, 35)
                  .then((res) => setCommits(res.commits))
                  .finally(() => setLoadingHistory(false));
              }
            }}
          >
            ↻
          </button>
        </div>

        {repos.length > 1 && (
          <div className="m-git-repo-row">
            {subTab === "changes" && (
              <button
                type="button"
                className={`m-mini-btn${selectedRepoId === null ? " active" : ""}`}
                onClick={() => setSelectedRepoId(null)}
              >
                All ({repos.length})
              </button>
            )}
            {repos.map((r) => (
              <button
                key={r.id}
                type="button"
                className={`m-mini-btn${activeRepoId === r.id && (subTab === "history" || selectedRepoId === r.id) ? " active" : ""}`}
                onClick={() => setSelectedRepoId(r.id)}
              >
                {r.name} ({r.files.length})
              </button>
            ))}
          </div>
        )}

        {subTab === "changes" && (
          <div className="m-git-search-row">
            <input
              type="search"
              value={query}
              placeholder={searchScope === "diff" ? "Search path or diff…" : "Search path or full file…"}
              aria-label="Search changed files"
              onChange={(e) => setQuery(e.target.value)}
            />
            <button
              type="button"
              className={`m-mini-btn${searchScope === "full" ? " active" : ""}`}
              onClick={() => setSearchScope((s) => (s === "diff" ? "full" : "diff"))}
            >
              {searching ? "…" : searchScope === "diff" ? "Diff" : "Full"}
            </button>
          </div>
        )}
      </div>

      <div className="m-scroll">
        {subTab === "changes" ? (
          loadingGraph && !graph ? (
            <div className="m-empty">
              <p>Loading changed files…</p>
            </div>
          ) : graphError ? (
            <div className="m-empty">
              <p>{graphError}</p>
            </div>
          ) : filteredFiles.length === 0 ? (
            <div className="m-empty">
              <p>{query.trim() ? "No matching changed files." : "Working tree is clean."}</p>
            </div>
          ) : (
            filteredFiles.map((file) => {
              const { base, dir } = splitFilePath(file.path);
              const badge = file.status ? file.status[0].toUpperCase() : "M";
              return (
                <button
                  key={file.key}
                  type="button"
                  className="m-file-row"
                  onClick={() => openWorktreeDiff(file.repoId, file.path)}
                >
                  <span className={`m-file-status ${badge}`}>{badge}</span>
                  <div className="m-file-info">
                    <div className="m-file-name">
                      <span>{base}</span>
                      {file.agentEdited && <span title="Edited by agent">⚡</span>}
                    </div>
                    {(dir || repos.length > 1) && (
                      <div className="m-file-dir">
                        {repos.length > 1 ? `${file.repoName} · ` : ""}
                        {dir || "."}
                      </div>
                    )}
                  </div>
                  <span className="m-file-counts">
                    {file.added > 0 && <span className="m-add">+{file.added}</span>}
                    {file.removed > 0 && <span className="m-del">-{file.removed}</span>}
                  </span>
                </button>
              );
            })
          )
        ) : selectedCommit ? (
          <div>
            <div className="m-diff-bar">
              <button
                type="button"
                className="m-mini-btn"
                onClick={() => setSelectedCommit(null)}
              >
                ‹ Commits
              </button>
              <span className="m-diff-title">
                {selectedCommit.short_hash} · {selectedCommit.summary}
              </span>
            </div>
            {selectedCommit.files.map((file) => {
              const { base, dir } = splitFilePath(file.path);
              const badge = file.status ? file.status[0].toUpperCase() : "M";
              return (
                <button
                  key={file.path}
                  type="button"
                  className="m-file-row"
                  onClick={() => openCommitFileDiff(selectedCommit, file.path)}
                >
                  <span className={`m-file-status ${badge}`}>{badge}</span>
                  <div className="m-file-info">
                    <div className="m-file-name">
                      <span>{base}</span>
                    </div>
                    {dir && <div className="m-file-dir">{dir}</div>}
                  </div>
                  <span className="m-file-counts">
                    {file.added > 0 && <span className="m-add">+{file.added}</span>}
                    {file.removed > 0 && <span className="m-del">-{file.removed}</span>}
                  </span>
                </button>
              );
            })}
          </div>
        ) : loadingHistory && commits.length === 0 ? (
          <div className="m-empty">
            <p>Loading commit history…</p>
          </div>
        ) : historyError ? (
          <div className="m-empty">
            <p>{historyError}</p>
          </div>
        ) : commits.length === 0 ? (
          <div className="m-empty">
            <p>No commits found.</p>
          </div>
        ) : (
          commits.map((commit) => (
            <button
              key={commit.hash}
              type="button"
              className="m-commit-row"
              onClick={() => openCommit(commit)}
            >
              <div className="m-commit-summary">{commit.summary}</div>
              <div className="m-commit-meta">
                <span>{commit.short_hash}</span>
                <span>·</span>
                <span>{commit.author_name}</span>
                <span>·</span>
                <span>{relativeTimeShort(commit.timestamp)}</span>
                <span style={{ marginLeft: "auto" }}>
                  <span className="m-add">+{commit.insertions}</span>{" "}
                  <span className="m-del">-{commit.deletions}</span>
                </span>
              </div>
            </button>
          ))
        )}
      </div>
    </div>
  );
}
