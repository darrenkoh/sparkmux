//! SparkMux Fleet: read-only multi-agent correlator, live file-collision radar,
//! cross-agent relay brief builder, and socket-wide telemetry rollup.
//!
//! Strictly adheres to SparkMux product rules:
//! - Never writes into `~/.claude`, `~/.grok`, `~/.gemini`, or `~/.factory`.
//! - Strictly skips `ssh` panes (`attention::command_is_ssh`) so remote sessions
//!   never read local git repositories or local transcripts.
//! - Runs only bounded, read-only git commands (`rev-parse`, `worktree list`,
//!   `status`, `diff`) with a hard timeout.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::path::{Component, Path};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::analytics::{self, stats::TabAnalyticsStats};
use crate::artifacts::{self, default_roots, ArtifactEntry, ArtifactFeed, TranscriptRoots};
use crate::attention::{self, BoardFields};
use crate::board_api;

const GIT_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_DIFF_BYTES: usize = 64 * 1024;
const MAX_TOUCHED_FILES: usize = 40;

#[derive(Debug, Clone, Deserialize)]
pub struct FleetPaneInput {
    pub session: String,
    pub window_id: String,
    pub window_name: String,
    pub pane_id: String,
    pub command: String,
    pub cwd: String,
    pub title: String,
    pub pid: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FleetBurn {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub subagent_count: usize,
    pub lines_added: u64,
    pub lines_removed: u64,
    pub turn_count: u64,
    pub total_turn_duration_ms: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cost_ledger: String,
    pub active_model: String,
}

impl FleetBurn {
    fn from_stats(stats: &TabAnalyticsStats) -> Self {
        Self {
            input_tokens: stats.total_input_tokens,
            output_tokens: stats.total_output_tokens,
            cache_read_tokens: stats.total_cache_read_tokens,
            cache_write_tokens: stats.total_cache_write_tokens,
            reasoning_tokens: stats.total_reasoning_tokens,
            subagent_count: stats.subagents.len(),
            lines_added: stats.lines_added,
            lines_removed: stats.lines_removed,
            turn_count: stats.turn_count,
            total_turn_duration_ms: stats.total_turn_duration_ms,
            cost_ledger: stats.cost_ledger.clone(),
            active_model: stats.active_model.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FleetTouchedFile {
    pub path: String,
    pub status: String,
    pub lines_added: u64,
    pub lines_removed: u64,
    pub agent_edited: bool,
    pub collision_severity: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FleetAgentRow {
    pub session: String,
    pub window_id: String,
    pub window_name: String,
    pub pane_id: String,
    pub cli: String,
    pub model: String,
    pub state: String,
    pub detail: String,
    pub pending_ask: String,
    pub cwd: String,
    pub repo_id: Option<String>,
    pub repo_name: Option<String>,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub is_worktree: bool,
    pub touched_files: Vec<FleetTouchedFile>,
    pub burn: FleetBurn,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FleetWorktreeNode {
    pub path: String,
    pub branch: String,
    pub is_main: bool,
    pub pane_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FleetRepoGroup {
    pub id: String,
    pub name: String,
    pub common_dir: String,
    pub primary_path: String,
    pub worktrees: Vec<FleetWorktreeNode>,
    pub pane_ids: Vec<String>,
    pub collision_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CollisionParticipant {
    pub session: String,
    pub window_id: String,
    pub window_name: String,
    pub pane_id: String,
    pub cli: String,
    pub model: String,
    pub worktree_path: String,
    pub branch: String,
    pub lines_added: u64,
    pub lines_removed: u64,
    pub hunk_ranges: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileCollision {
    pub id: String,
    pub repo_id: String,
    pub repo_name: String,
    pub path: String,
    /// `"active_race"` (same checkout) or `"merge_hotspot"` (sibling worktrees)
    pub severity: String,
    pub same_checkout: bool,
    pub participants: Vec<CollisionParticipant>,
    pub overlap_summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FleetSnapshot {
    pub agents: Vec<FleetAgentRow>,
    pub repos: Vec<FleetRepoGroup>,
    pub collisions: Vec<FileCollision>,
    pub active_race_count: usize,
    pub merge_hotspot_count: usize,
    pub waiting_count: usize,
    pub ssh_jailed_count: usize,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cache_read_tokens: u64,
    pub total_cache_write_tokens: u64,
    pub total_reasoning_tokens: u64,
    pub total_subagents: usize,
    pub generated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CollisionDiffSide {
    pub pane_id: String,
    pub cli: String,
    pub branch: String,
    pub worktree_path: String,
    pub hunk_ranges: Vec<(u32, u32)>,
    pub diff: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CollisionDiffResponse {
    pub path: String,
    pub severity: String,
    pub sides: Vec<CollisionDiffSide>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CollisionDiffTarget {
    pub pane_id: String,
    pub cli: String,
    pub branch: String,
    pub worktree_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelayBriefResponse {
    pub source_pane_id: String,
    pub source_cli: String,
    pub branch: String,
    pub worktree_path: String,
    pub touched_files: Vec<String>,
    pub brief_text: String,
}

#[derive(Debug, Clone)]
struct GitCheckoutInfo {
    common_dir: String,
    top_level: String,
    repo_name: String,
    branch: String,
    is_worktree: bool,
    dirty_files: BTreeMap<String, DirtyEntry>,
}

#[derive(Debug, Clone)]
struct DirtyEntry {
    status: String,
    lines_added: u64,
    lines_removed: u64,
}

#[tauri::command]
pub async fn fleet_snapshot(panes: Vec<FleetPaneInput>) -> Result<FleetSnapshot, String> {
    tokio::task::spawn_blocking(move || build_fleet_snapshot(&panes, &default_roots(), true))
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn fleet_collision_diff(
    path: String,
    severity: String,
    targets: Vec<CollisionDiffTarget>,
) -> Result<CollisionDiffResponse, String> {
    tokio::task::spawn_blocking(move || build_collision_diff(&path, &severity, &targets))
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn fleet_relay_brief(
    pane: FleetPaneInput,
    template: String,
) -> Result<RelayBriefResponse, String> {
    tokio::task::spawn_blocking(move || build_relay_brief(&pane, &template, &default_roots()))
        .await
        .map_err(|err| err.to_string())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(crate) fn run_git_readonly(cwd: &Path, args: &[&str]) -> Option<String> {
    if !git_readonly_allowed(args) {
        return None;
    }
    let mut cmd = Command::new("git");
    cmd.env("GIT_OPTIONAL_LOCKS", "0")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut stdout)
            .take(MAX_DIFF_BYTES as u64 + 1)
            .read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().unwrap_or_default();
                if !status.success() {
                    return None;
                }
                return Some(String::from_utf8_lossy(&bytes).into_owned());
            }
            Ok(None) => {
                if start.elapsed() >= GIT_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(12));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}

fn git_readonly_allowed(args: &[&str]) -> bool {
    match args.first().copied() {
        Some("rev-parse") | Some("status") | Some("diff") | Some("worktree") => {
            if args.first().copied() == Some("worktree") {
                return args.get(1).copied() == Some("list");
            }
            true
        }
        _ => false,
    }
}

fn inspect_checkout(cwd_str: &str) -> Option<GitCheckoutInfo> {
    let cwd = Path::new(cwd_str);
    if cwd_str.trim().is_empty() || !cwd.exists() {
        return None;
    }
    let top_raw = run_git_readonly(cwd, &["rev-parse", "--show-toplevel"])?;
    let top_level = canonical_str(top_raw.trim());
    let common_raw = run_git_readonly(
        Path::new(&top_level),
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .or_else(|| run_git_readonly(Path::new(&top_level), &["rev-parse", "--git-common-dir"]))?;
    let common_path = {
        let trimmed = common_raw.trim();
        let p = Path::new(trimmed);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            Path::new(&top_level).join(p)
        }
    };
    let common_dir = canonical_str(&common_path.to_string_lossy());

    let git_dir_raw = run_git_readonly(
        Path::new(&top_level),
        &["rev-parse", "--path-format=absolute", "--git-dir"],
    )
    .or_else(|| run_git_readonly(Path::new(&top_level), &["rev-parse", "--git-dir"]))
    .unwrap_or_default();
    let git_dir_path = {
        let trimmed = git_dir_raw.trim();
        let p = Path::new(trimmed);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            Path::new(&top_level).join(p)
        }
    };
    let git_dir = canonical_str(&git_dir_path.to_string_lossy());
    let is_worktree = git_dir != common_dir;

    let branch = run_git_readonly(
        Path::new(&top_level),
        &["rev-parse", "--abbrev-ref", "HEAD"],
    )
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| "HEAD".to_string());

    let repo_name = Path::new(&common_dir)
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .or_else(|| {
            Path::new(&top_level)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "repo".to_string());

    let dirty_files = collect_dirty_files(Path::new(&top_level));

    Some(GitCheckoutInfo {
        common_dir,
        top_level,
        repo_name,
        branch,
        is_worktree,
        dirty_files,
    })
}

fn canonical_str(raw: &str) -> String {
    std::fs::canonicalize(raw)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| raw.to_string())
}

fn collect_dirty_files(top: &Path) -> BTreeMap<String, DirtyEntry> {
    let mut map = BTreeMap::new();
    if let Some(status_out) = run_git_readonly(top, &["status", "--porcelain=v1", "-uall"]) {
        for line in status_out.lines() {
            if line.len() < 4 {
                continue;
            }
            let code = &line[0..2];
            let mut raw_path = line[3..].trim();
            if let Some((_, rhs)) = raw_path.split_once(" -> ") {
                raw_path = rhs.trim();
            }
            let rel = normalize_rel_path(raw_path.trim_matches('"'));
            if rel.is_empty() {
                continue;
            }
            let status = match code {
                "??" => "untracked",
                c if c.contains('D') => "deleted",
                c if c.contains('A') => "added",
                c if c.contains('R') => "renamed",
                _ => "modified",
            };
            map.insert(
                rel,
                DirtyEntry {
                    status: status.to_string(),
                    lines_added: 0,
                    lines_removed: 0,
                },
            );
        }
    }

    if let Some(numstat) = run_git_readonly(top, &["diff", "--numstat", "HEAD"]) {
        apply_numstat(&mut map, &numstat);
    } else {
        if let Some(numstat) = run_git_readonly(top, &["diff", "--numstat"]) {
            apply_numstat(&mut map, &numstat);
        }
        if let Some(numstat) = run_git_readonly(top, &["diff", "--numstat", "--cached"]) {
            apply_numstat(&mut map, &numstat);
        }
    }
    map
}

fn apply_numstat(map: &mut BTreeMap<String, DirtyEntry>, output: &str) {
    for line in output.lines() {
        let mut parts = line.split('\t');
        let Some(add_s) = parts.next() else { continue };
        let Some(del_s) = parts.next() else { continue };
        let Some(path_s) = parts.next() else { continue };
        let rel = normalize_rel_path(path_s.trim());
        if rel.is_empty() {
            continue;
        }
        let added = add_s.trim().parse::<u64>().unwrap_or(0);
        let removed = del_s.trim().parse::<u64>().unwrap_or(0);
        let entry = map.entry(rel).or_insert_with(|| DirtyEntry {
            status: "modified".to_string(),
            lines_added: 0,
            lines_removed: 0,
        });
        entry.lines_added = entry.lines_added.max(added);
        entry.lines_removed = entry.lines_removed.max(removed);
    }
}

fn normalize_rel_path(raw: &str) -> String {
    let mut parts = Vec::new();
    for comp in Path::new(raw).components() {
        match comp {
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::ParentDir => {
                parts.pop();
            }
            _ => {}
        }
    }
    parts.join("/")
}

fn relativize_to_repo(raw: &str, top_level: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    if trimmed.is_empty() {
        return None;
    }
    let candidate = Path::new(trimmed);
    let top = Path::new(top_level);
    if candidate.is_absolute() {
        if let Ok(rel) = candidate.strip_prefix(top) {
            let norm = normalize_rel_path(&rel.to_string_lossy());
            return (!norm.is_empty()).then_some(norm);
        }
        if let Ok(canon) = std::fs::canonicalize(candidate) {
            if let Ok(rel) = canon.strip_prefix(top) {
                let norm = normalize_rel_path(&rel.to_string_lossy());
                return (!norm.is_empty()).then_some(norm);
            }
        }
        None
    } else {
        let norm = normalize_rel_path(trimmed);
        (!norm.is_empty()).then_some(norm)
    }
}

/// Extract file paths edited by an agent from its read-only transcript entries.
fn extract_transcript_edits(entries: &[ArtifactEntry], top_level: &str) -> BTreeSet<String> {
    let mut edited = BTreeSet::new();
    for entry in entries {
        if entry.kind != "tool" {
            continue;
        }
        let lower_label = entry.label.to_ascii_lowercase();
        let is_edit_tool = lower_label.contains("edit")
            || lower_label.contains("write")
            || lower_label.contains("patch")
            || lower_label.contains("replace")
            || lower_label.contains("create_file")
            || lower_label.contains("str_replace")
            || lower_label.contains("apply_patch");
        if !is_edit_tool {
            continue;
        }
        if let Ok(json) = serde_json::from_str::<Value>(&entry.body) {
            collect_paths_from_json(&json, top_level, &mut edited);
            continue;
        }
        for line in entry.body.lines().take(24) {
            let trimmed = line.trim();
            for key in [
                "file_path",
                "path",
                "target_file",
                "TargetFile",
                "Path",
                "filename",
            ] {
                if let Some(rest) = trimmed.strip_prefix(key) {
                    let val = rest.trim_start_matches([':', '=', ' ']).trim();
                    if let Some(rel) = relativize_to_repo(val, top_level) {
                        edited.insert(rel);
                    }
                }
            }
        }
    }
    edited
}

fn collect_paths_from_json(value: &Value, top_level: &str, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let kl = k.to_ascii_lowercase();
                if matches!(
                    kl.as_str(),
                    "path" | "file_path" | "filepath" | "target_file" | "targetfile" | "filename"
                ) {
                    if let Some(s) = v.as_str() {
                        if let Some(rel) = relativize_to_repo(s, top_level) {
                            out.insert(rel);
                        }
                    }
                } else {
                    collect_paths_from_json(v, top_level, out);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_paths_from_json(item, top_level, out);
            }
        }
        _ => {}
    }
}

/// Parse unified-0 diff hunk headers (`@@ -a,b +c,d @@`) into 1-indexed `(start, end)` spans.
pub(crate) fn parse_hunk_ranges(diff_text: &str) -> Vec<(u32, u32)> {
    let mut ranges = Vec::new();
    for line in diff_text.lines() {
        let Some(rest) = line.strip_prefix("@@ ") else {
            continue;
        };
        let Some(header) = rest.split(" @@").next() else {
            continue;
        };
        let Some(plus_part) = header.split_whitespace().find(|s| s.starts_with('+')) else {
            continue;
        };
        let spec = &plus_part[1..];
        let (start_s, count_s) = match spec.split_once(',') {
            Some((a, b)) => (a, Some(b)),
            None => (spec, None),
        };
        let Ok(start) = start_s.parse::<u32>() else {
            continue;
        };
        let count = count_s
            .and_then(|c| c.parse::<u32>().ok())
            .unwrap_or(1)
            .max(1);
        let end = start.saturating_add(count.saturating_sub(1));
        ranges.push((start, end));
    }
    ranges
}

pub(crate) fn ranges_overlap(a: &[(u32, u32)], b: &[(u32, u32)]) -> Option<(u32, u32)> {
    for &(a0, a1) in a {
        for &(b0, b1) in b {
            // Treat edits within 5 lines of each other as a conflict zone.
            let lo = a0.max(b0);
            let hi = a1.min(b1);
            if a0 <= b1.saturating_add(5) && b0 <= a1.saturating_add(5) {
                return Some((lo.min(hi), lo.max(hi)));
            }
        }
    }
    None
}

fn file_hunk_ranges(top_level: &str, rel_path: &str) -> Vec<(u32, u32)> {
    let top = Path::new(top_level);
    let diff = run_git_readonly(top, &["diff", "--unified=0", "HEAD", "--", rel_path])
        .or_else(|| run_git_readonly(top, &["diff", "--unified=0", "--", rel_path]))
        .unwrap_or_default();
    parse_hunk_ranges(&diff)
}

fn list_repo_worktrees(primary_top: &str, common_dir: &str) -> Vec<FleetWorktreeNode> {
    let mut nodes = Vec::new();
    let Some(raw) = run_git_readonly(Path::new(primary_top), &["worktree", "list", "--porcelain"])
    else {
        return nodes;
    };
    let mut cur_path: Option<String> = None;
    let mut cur_branch = String::new();
    let flush = |nodes: &mut Vec<FleetWorktreeNode>,
                 cur_path: &mut Option<String>,
                 cur_branch: &mut String| {
        if let Some(path) = cur_path.take() {
            let canon = canonical_str(&path);
            let branch = if cur_branch.is_empty() {
                "HEAD".to_string()
            } else {
                cur_branch.clone()
            };
            let is_main = Path::new(&canon).join(".git").is_dir()
                || canonical_str(&Path::new(&canon).join(".git").to_string_lossy()) == common_dir;
            nodes.push(FleetWorktreeNode {
                path: canon,
                branch,
                is_main,
                pane_ids: Vec::new(),
            });
            cur_branch.clear();
        }
    };
    for line in raw.lines() {
        if line.trim().is_empty() {
            flush(&mut nodes, &mut cur_path, &mut cur_branch);
        } else if let Some(rest) = line.strip_prefix("worktree ") {
            flush(&mut nodes, &mut cur_path, &mut cur_branch);
            cur_path = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("branch ") {
            let b = rest.trim();
            cur_branch = b.strip_prefix("refs/heads/").unwrap_or(b).to_string();
        } else if line.trim() == "detached" && cur_branch.is_empty() {
            cur_branch = "detached".to_string();
        }
    }
    flush(&mut nodes, &mut cur_path, &mut cur_branch);
    if !nodes.is_empty() && !nodes.iter().any(|n| n.is_main) {
        nodes[0].is_main = true;
    }
    nodes
}

pub(crate) fn build_fleet_snapshot(
    panes: &[FleetPaneInput],
    roots: &TranscriptRoots,
    include_cached_analytics: bool,
) -> FleetSnapshot {
    let mut ssh_jailed_count = 0usize;
    let mut checkout_cache: HashMap<String, Option<GitCheckoutInfo>> = HashMap::new();
    let mut agents: Vec<FleetAgentRow> = Vec::new();
    let mut repo_map: BTreeMap<String, FleetRepoGroup> = BTreeMap::new();
    // (common_dir, rel_path) -> Vec<agent_index>
    let mut file_owners: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();

    for pane in panes {
        if attention::command_is_ssh(&pane.command) {
            ssh_jailed_count += 1;
            continue;
        }
        let feed: ArtifactFeed =
            artifacts::load_artifacts(&pane.command, &pane.cwd, &pane.title, pane.pid, roots);
        let (_token, label) = attention::label_from_feed(&feed);
        let ask = attention::pending_question(&feed.entries);
        let assistant = attention::last_assistant_line(&feed.entries);
        let model_opt = board_api::model_hint(&feed.entries);

        let board_row = attention::board_row(&BoardFields {
            session: &pane.session,
            window_id: &pane.window_id,
            window_name: &pane.window_name,
            pane_id: &pane.pane_id,
            command: &pane.command,
            title: &pane.title,
            label,
            model: model_opt.as_deref(),
            ask: ask.as_deref(),
            assistant: assistant.as_deref(),
            cli: feed.cli.as_deref(),
        });

        let Some(row) = board_row else {
            continue;
        };

        let checkout = checkout_cache
            .entry(pane.cwd.clone())
            .or_insert_with(|| inspect_checkout(&pane.cwd))
            .clone();

        let cli = feed
            .cli
            .clone()
            .unwrap_or_else(|| infer_cli_from_command(&pane.command, &pane.title));

        let burn = if include_cached_analytics {
            analytics::cached_stats_for_pane(
                &pane.session,
                &pane.window_id,
                feed.transcript_path.as_deref(),
            )
            .map(|s| FleetBurn::from_stats(&s))
            .unwrap_or_default()
        } else {
            FleetBurn::default()
        };

        let mut touched_files = Vec::new();
        let (repo_id, repo_name, worktree_path, branch, is_worktree) = if let Some(ref git) =
            checkout
        {
            let transcript_edits = extract_transcript_edits(&feed.entries, &git.top_level);
            let mut seen = BTreeSet::new();

            for (path, dirty) in &git.dirty_files {
                seen.insert(path.clone());
                let agent_edited = transcript_edits.contains(path);
                touched_files.push(FleetTouchedFile {
                    path: path.clone(),
                    status: dirty.status.clone(),
                    lines_added: dirty.lines_added,
                    lines_removed: dirty.lines_removed,
                    agent_edited,
                    collision_severity: None,
                });
            }
            for path in &transcript_edits {
                if !seen.contains(path) {
                    touched_files.push(FleetTouchedFile {
                        path: path.clone(),
                        status: "edited".to_string(),
                        lines_added: 0,
                        lines_removed: 0,
                        agent_edited: true,
                        collision_severity: None,
                    });
                }
            }
            touched_files.sort_by(|a, b| {
                b.agent_edited
                    .cmp(&a.agent_edited)
                    .then_with(|| {
                        (b.lines_added + b.lines_removed).cmp(&(a.lines_added + a.lines_removed))
                    })
                    .then_with(|| a.path.cmp(&b.path))
            });
            touched_files.truncate(MAX_TOUCHED_FILES);

            let group = repo_map.entry(git.common_dir.clone()).or_insert_with(|| {
                let worktrees = list_repo_worktrees(&git.top_level, &git.common_dir);
                let primary_path = worktrees
                    .iter()
                    .find(|w| w.is_main)
                    .map(|w| w.path.clone())
                    .unwrap_or_else(|| git.top_level.clone());
                FleetRepoGroup {
                    id: git.common_dir.clone(),
                    name: git.repo_name.clone(),
                    common_dir: git.common_dir.clone(),
                    primary_path,
                    worktrees,
                    pane_ids: Vec::new(),
                    collision_count: 0,
                }
            });
            group.pane_ids.push(pane.pane_id.clone());
            if let Some(wt) = group.worktrees.iter_mut().find(|w| w.path == git.top_level) {
                wt.pane_ids.push(pane.pane_id.clone());
            } else {
                group.worktrees.push(FleetWorktreeNode {
                    path: git.top_level.clone(),
                    branch: git.branch.clone(),
                    is_main: !git.is_worktree,
                    pane_ids: vec![pane.pane_id.clone()],
                });
            }

            (
                Some(git.common_dir.clone()),
                Some(git.repo_name.clone()),
                Some(git.top_level.clone()),
                Some(git.branch.clone()),
                git.is_worktree,
            )
        } else {
            (None, None, None, None, false)
        };

        let agent_idx = agents.len();
        if let Some(ref rid) = repo_id {
            for tf in &touched_files {
                file_owners
                    .entry((rid.clone(), tf.path.clone()))
                    .or_default()
                    .push(agent_idx);
            }
        }

        let model = if !row.model.is_empty() {
            row.model
        } else {
            burn.active_model.clone()
        };

        agents.push(FleetAgentRow {
            session: pane.session.clone(),
            window_id: pane.window_id.clone(),
            window_name: pane.window_name.clone(),
            pane_id: pane.pane_id.clone(),
            cli,
            model,
            state: row.state,
            detail: row.detail,
            pending_ask: ask.unwrap_or_default(),
            cwd: pane.cwd.clone(),
            repo_id,
            repo_name,
            worktree_path,
            branch,
            is_worktree,
            touched_files,
            burn,
        });
    }

    // Detect collisions across all agents sharing a repo + relative file path.
    let mut collisions: Vec<FileCollision> = Vec::new();
    let mut hunk_cache: HashMap<(String, String), Vec<(u32, u32)>> = HashMap::new();

    for ((repo_id, rel_path), owner_indices) in file_owners {
        if owner_indices.len() < 2 {
            continue;
        }
        // Check whether any two owners share the exact same checkout path.
        let mut checkout_counts: HashMap<&str, usize> = HashMap::new();
        for &idx in &owner_indices {
            if let Some(wt) = agents[idx].worktree_path.as_deref() {
                *checkout_counts.entry(wt).or_default() += 1;
            }
        }
        let same_checkout = checkout_counts.values().any(|&c| c >= 2);
        let severity = if same_checkout {
            "active_race".to_string()
        } else {
            "merge_hotspot".to_string()
        };

        let mut participants = Vec::new();
        for &idx in &owner_indices {
            let ag = &agents[idx];
            let wt = ag.worktree_path.clone().unwrap_or_default();
            let br = ag.branch.clone().unwrap_or_else(|| "HEAD".to_string());
            let (added, removed) = ag
                .touched_files
                .iter()
                .find(|f| f.path == rel_path)
                .map(|f| (f.lines_added, f.lines_removed))
                .unwrap_or((0, 0));
            let ranges = hunk_cache
                .entry((wt.clone(), rel_path.clone()))
                .or_insert_with(|| file_hunk_ranges(&wt, &rel_path))
                .clone();

            participants.push(CollisionParticipant {
                session: ag.session.clone(),
                window_id: ag.window_id.clone(),
                window_name: ag.window_name.clone(),
                pane_id: ag.pane_id.clone(),
                cli: ag.cli.clone(),
                model: ag.model.clone(),
                worktree_path: wt,
                branch: br,
                lines_added: added,
                lines_removed: removed,
                hunk_ranges: ranges,
            });
        }

        // Tag each participating agent's touched_file with the collision severity.
        for &idx in &owner_indices {
            if let Some(tf) = agents[idx]
                .touched_files
                .iter_mut()
                .find(|f| f.path == rel_path)
            {
                tf.collision_severity = Some(severity.clone());
            }
        }

        let overlap_summary = summarize_overlap(&participants, same_checkout);
        let repo_name = repo_map
            .get(&repo_id)
            .map(|r| r.name.clone())
            .unwrap_or_else(|| "repo".to_string());
        if let Some(group) = repo_map.get_mut(&repo_id) {
            group.collision_count += 1;
        }

        collisions.push(FileCollision {
            id: format!("{repo_id}::{rel_path}"),
            repo_id,
            repo_name,
            path: rel_path,
            severity,
            same_checkout,
            participants,
            overlap_summary,
        });
    }

    // Active races first, then merge hotspots, then path order.
    collisions.sort_by(|a, b| {
        b.same_checkout
            .cmp(&a.same_checkout)
            .then_with(|| a.path.cmp(&b.path))
    });

    let active_race_count = collisions.iter().filter(|c| c.same_checkout).count();
    let merge_hotspot_count = collisions.len().saturating_sub(active_race_count);
    let waiting_count = agents
        .iter()
        .filter(|a| a.state == "Waiting on you")
        .count();

    let mut total_input_tokens = 0u64;
    let mut total_output_tokens = 0u64;
    let mut total_cache_read_tokens = 0u64;
    let mut total_cache_write_tokens = 0u64;
    let mut total_reasoning_tokens = 0u64;
    let mut total_subagents = 0usize;
    for a in &agents {
        total_input_tokens = total_input_tokens.saturating_add(a.burn.input_tokens);
        total_output_tokens = total_output_tokens.saturating_add(a.burn.output_tokens);
        total_cache_read_tokens = total_cache_read_tokens.saturating_add(a.burn.cache_read_tokens);
        total_cache_write_tokens =
            total_cache_write_tokens.saturating_add(a.burn.cache_write_tokens);
        total_reasoning_tokens = total_reasoning_tokens.saturating_add(a.burn.reasoning_tokens);
        total_subagents = total_subagents.saturating_add(a.burn.subagent_count);
    }

    FleetSnapshot {
        agents,
        repos: repo_map.into_values().collect(),
        collisions,
        active_race_count,
        merge_hotspot_count,
        waiting_count,
        ssh_jailed_count,
        total_input_tokens,
        total_output_tokens,
        total_cache_read_tokens,
        total_cache_write_tokens,
        total_reasoning_tokens,
        total_subagents,
        generated_at_ms: now_ms(),
    }
}

fn summarize_overlap(participants: &[CollisionParticipant], same_checkout: bool) -> String {
    let mut overlapping: Option<(u32, u32)> = None;
    'outer: for i in 0..participants.len() {
        for j in (i + 1)..participants.len() {
            if let Some(span) =
                ranges_overlap(&participants[i].hunk_ranges, &participants[j].hunk_ranges)
            {
                overlapping = Some(span);
                break 'outer;
            }
        }
    }
    let scope = if same_checkout {
        "Same working tree"
    } else {
        "Sibling worktrees"
    };
    match overlapping {
        Some((lo, hi)) if lo == hi => format!("{scope} · Overlapping edits around L{lo}"),
        Some((lo, hi)) => format!("{scope} · Overlapping hunk L{lo}–L{hi}"),
        None => {
            if let Some(&(lo, hi)) = participants
                .iter()
                .flat_map(|p| p.hunk_ranges.iter())
                .next()
            {
                format!("{scope} · Both modified (near L{lo}–L{hi})")
            } else {
                format!("{scope} · {} agents touching file", participants.len())
            }
        }
    }
}

fn infer_cli_from_command(command: &str, title: &str) -> String {
    let lower = format!("{} {}", command, title).to_ascii_lowercase();
    if lower.contains("claude") {
        "claude".into()
    } else if lower.contains("grok") {
        "grok".into()
    } else if lower.contains("agy") || lower.contains("antigravity") {
        "antigravity".into()
    } else if lower.contains("droid") || lower.contains("factory") {
        "factory".into()
    } else {
        command.trim().to_string()
    }
}

pub(crate) fn build_collision_diff(
    path: &str,
    severity: &str,
    targets: &[CollisionDiffTarget],
) -> CollisionDiffResponse {
    let rel = normalize_rel_path(path);
    let mut sides = Vec::new();
    for target in targets {
        let top = Path::new(&target.worktree_path);
        let diff = if !rel.is_empty() && top.exists() {
            run_git_readonly(top, &["diff", "--unified=3", "HEAD", "--", &rel])
                .filter(|s| !s.trim().is_empty())
                .or_else(|| run_git_readonly(top, &["diff", "--unified=3", "--", &rel]))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let hunk_ranges = parse_hunk_ranges(&diff);
        sides.push(CollisionDiffSide {
            pane_id: target.pane_id.clone(),
            cli: target.cli.clone(),
            branch: target.branch.clone(),
            worktree_path: target.worktree_path.clone(),
            hunk_ranges,
            diff,
        });
    }
    CollisionDiffResponse {
        path: rel,
        severity: severity.to_string(),
        sides,
    }
}

pub(crate) fn build_relay_brief(
    pane: &FleetPaneInput,
    template: &str,
    roots: &TranscriptRoots,
) -> RelayBriefResponse {
    let (cli, summary) = if attention::command_is_ssh(&pane.command) {
        ("ssh".to_string(), String::new())
    } else {
        let feed =
            artifacts::load_artifacts(&pane.command, &pane.cwd, &pane.title, pane.pid, roots);
        let cli = feed
            .cli
            .clone()
            .unwrap_or_else(|| infer_cli_from_command(&pane.command, &pane.title));
        let last = attention::last_assistant_line(&feed.entries).unwrap_or_default();
        (cli, last)
    };

    let checkout = if attention::command_is_ssh(&pane.command) {
        None
    } else {
        inspect_checkout(&pane.cwd)
    };

    let branch = checkout
        .as_ref()
        .map(|g| g.branch.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let worktree_path = checkout
        .as_ref()
        .map(|g| g.top_level.clone())
        .unwrap_or_else(|| pane.cwd.clone());

    let mut touched_lines = Vec::new();
    let mut touched_files = Vec::new();
    let mut total_add = 0u64;
    let mut total_del = 0u64;
    if let Some(ref git) = checkout {
        for (path, dirty) in git.dirty_files.iter().take(15) {
            total_add += dirty.lines_added;
            total_del += dirty.lines_removed;
            touched_files.push(path.clone());
            touched_lines.push(format!(
                "  - {} (+{} / -{}, {})",
                path, dirty.lines_added, dirty.lines_removed, dirty.status
            ));
        }
    }

    let directive = match template.trim().to_ascii_lowercase().as_str() {
        "tests" => "Write targeted unit and edge-case regression tests covering the changes below, and run the test suite to verify.",
        "continue" => "Continue the implementation cleanly from this checkpoint, verify all invariants, and report what changed.",
        _ => "Perform an adversarial code & concurrency review of the changes below. Flag any bugs, race conditions, regressions, or missing error handling.",
    };

    let mut brief = format!(
        "[SparkMux Fleet Relay from {} {} (branch: {}, path: {})]\nGoal: {}\n",
        pane.pane_id, cli, branch, worktree_path, directive
    );
    if !touched_lines.is_empty() {
        brief.push_str(&format!(
            "\nTouched files (+{} / -{}):\n{}\n",
            total_add,
            total_del,
            touched_lines.join("\n")
        ));
    }
    if !summary.is_empty() {
        brief.push_str(&format!("\nLast agent conclusion:\n  \"{}\"\n", summary));
    }

    RelayBriefResponse {
        source_pane_id: pane.pane_id.clone(),
        source_cli: cli,
        branch,
        worktree_path,
        touched_files,
        brief_text: brief,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(label: &str) -> PathBuf {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "sparkmux-fleet-test-{}-{}-{}",
            label,
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_repo(dir: &Path) {
        git(dir, &["init"]);
        git(dir, &["config", "user.email", "test@sparkmux.dev"]);
        git(dir, &["config", "user.name", "SparkMux Test"]);
        fs::write(
            dir.join("auth.rs"),
            "fn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\n",
        )
        .unwrap();
        fs::write(dir.join("api.ts"), "export const v = 1;\n").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-m", "initial"]);
    }

    fn empty_roots(base: &Path) -> TranscriptRoots {
        TranscriptRoots {
            grok_sessions: base.join("grok_sessions"),
            grok_active_sessions: base.join("grok_active.json"),
            claude_projects: base.join("claude_projects"),
            agy_root: base.join("agy_root"),
            factory_sessions: base.join("factory_sessions"),
        }
    }

    #[test]
    fn parses_hunk_ranges_and_detects_overlap() {
        let diff = "@@ -10,2 +10,5 @@ fn foo\n+a\n@@ -40 +42,3 @@ fn bar\n+b\n";
        let ranges = parse_hunk_ranges(diff);
        assert_eq!(ranges, vec![(10, 14), (42, 44)]);
        assert_eq!(ranges_overlap(&ranges, &[(12, 18)]), Some((12, 14)));
        assert_eq!(ranges_overlap(&ranges, &[(100, 105)]), None);
    }

    #[test]
    fn detects_active_race_merge_hotspot_and_ssh_jail() {
        let base = temp_dir("collisions");
        let main_repo = base.join("repo");
        fs::create_dir_all(&main_repo).unwrap();
        init_repo(&main_repo);

        // Create a sibling worktree
        let wt_dir = base.join("wt-jwt");
        git(
            &main_repo,
            &[
                "worktree",
                "add",
                "-b",
                "feat/jwt",
                wt_dir.to_str().unwrap(),
                "HEAD",
            ],
        );

        // Modify auth.rs in main_repo (shared by 2 agents -> active_race)
        fs::write(
            main_repo.join("auth.rs"),
            "fn a() { /* main edit */ }\nfn b() {}\nfn c() {}\nfn d() {}\n",
        )
        .unwrap();
        // Modify api.ts in BOTH main_repo and wt_dir (-> merge_hotspot + race)
        fs::write(main_repo.join("api.ts"), "export const v = 2;\n").unwrap();
        fs::write(wt_dir.join("api.ts"), "export const v = 3;\n").unwrap();

        let roots = empty_roots(&base);
        let panes = vec![
            FleetPaneInput {
                session: "work".into(),
                window_id: "@1".into(),
                window_name: "claude".into(),
                pane_id: "%1".into(),
                command: "claude".into(),
                cwd: main_repo.to_string_lossy().into_owned(),
                title: "claude".into(),
                pid: 1001,
            },
            FleetPaneInput {
                session: "work".into(),
                window_id: "@2".into(),
                window_name: "droid".into(),
                pane_id: "%2".into(),
                command: "droid".into(),
                cwd: main_repo.to_string_lossy().into_owned(),
                title: "droid".into(),
                pid: 1002,
            },
            FleetPaneInput {
                session: "work".into(),
                window_id: "@3".into(),
                window_name: "grok".into(),
                pane_id: "%3".into(),
                command: "grok".into(),
                cwd: wt_dir.to_string_lossy().into_owned(),
                title: "grok".into(),
                pid: 1003,
            },
            FleetPaneInput {
                session: "remote".into(),
                window_id: "@4".into(),
                window_name: "prod".into(),
                pane_id: "%4".into(),
                command: "ssh".into(),
                cwd: main_repo.to_string_lossy().into_owned(),
                title: "ssh prod".into(),
                pid: 1004,
            },
        ];

        let snap = build_fleet_snapshot(&panes, &roots, false);
        assert_eq!(snap.ssh_jailed_count, 1);
        assert_eq!(snap.agents.len(), 3);
        assert_eq!(snap.repos.len(), 1);
        assert!(snap.active_race_count >= 1);

        let auth_col = snap
            .collisions
            .iter()
            .find(|c| c.path == "auth.rs")
            .expect("auth.rs collision");
        assert_eq!(auth_col.severity, "active_race");
        assert!(auth_col.same_checkout);
        assert_eq!(auth_col.participants.len(), 2);

        // Test merge_hotspot specifically when only 1 agent is in main and 1 in wt
        let two_wt_panes = vec![panes[0].clone(), panes[2].clone()];
        let snap2 = build_fleet_snapshot(&two_wt_panes, &roots, false);
        let api_col = snap2
            .collisions
            .iter()
            .find(|c| c.path == "api.ts")
            .expect("api.ts cross-worktree hotspot");
        assert_eq!(api_col.severity, "merge_hotspot");
        assert!(!api_col.same_checkout);
        assert_eq!(snap2.merge_hotspot_count, 1);
        assert_eq!(snap2.active_race_count, 0);

        // Relay brief generation
        let brief = build_relay_brief(&panes[0], "review", &roots);
        assert!(brief.brief_text.contains("SparkMux Fleet Relay"));
        assert!(brief.brief_text.contains("auth.rs"));
        assert!(brief.brief_text.contains("adversarial code"));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn readonly_git_guard_blocks_mutations() {
        assert!(git_readonly_allowed(&["rev-parse", "--show-toplevel"]));
        assert!(git_readonly_allowed(&["worktree", "list", "--porcelain"]));
        assert!(!git_readonly_allowed(&["worktree", "add", "foo"]));
        assert!(!git_readonly_allowed(&["commit", "-m", "nope"]));
        assert!(!git_readonly_allowed(&["reset", "--hard"]));
    }
}
