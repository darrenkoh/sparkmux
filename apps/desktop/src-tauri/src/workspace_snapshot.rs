//! Workspace snapshot persistence and restoration ("Survives Server Restart / Reboot").
//!
//! Captures sessions, windows (tabs), split-pane layouts (`LayoutNode`), working
//! directories, read-only AI agent session resume commands (`claude`, `grok`,
//! `agy`, `droid`), verified OSC 7577 reports, allowlisted commands, and bounded
//! scrollback tails for non-agent shell panes.
//!
//! All reads into external CLI directories are strictly read-only and enforce the
//! SSH jail (`ssh_bind::ssh_foreground`).

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sparkmux_core::{
    command_basename, default_snapshots_dir, is_trusted_osc7577, load_or_create_osc7577_token,
    parse_window_layout, Config, LayoutNode, Osc7577Report, SessionSpawn, Snapshot, SplitDir,
    TmuxClient, OSC7577_ENV_TOKEN, SOCKET_NAME,
};

use crate::artifacts::{self, TranscriptRoots};
use crate::ssh_bind;

pub const SNAPSHOT_SCHEMA_VERSION: u32 = 1;
const MAX_SCROLLBACK_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaneResume {
    Agent {
        cli: String,
        session_id: String,
        argv: Vec<String>,
    },
    Osc7577 {
        argv: Vec<String>,
        reported_at: u64,
    },
    Allowlisted {
        command: String,
        argv: Vec<String>,
    },
}

impl PaneResume {
    pub fn argv(&self) -> &[String] {
        match self {
            PaneResume::Agent { argv, .. }
            | PaneResume::Osc7577 { argv, .. }
            | PaneResume::Allowlisted { argv, .. } => argv,
        }
    }

    pub fn display_label(&self) -> String {
        match self {
            PaneResume::Agent {
                cli, session_id, ..
            } => format!("{cli} --resume {session_id}"),
            PaneResume::Osc7577 { argv, .. } | PaneResume::Allowlisted { argv, .. } => {
                argv.join(" ")
            }
        }
    }

    pub fn is_agent(&self) -> bool {
        matches!(self, PaneResume::Agent { .. })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedPane {
    pub original_pane_id: String,
    pub index: u32,
    pub active: bool,
    pub cwd: String,
    pub command: String,
    pub title: String,
    pub width: u16,
    pub height: u16,
    #[serde(default)]
    pub is_ssh: bool,
    #[serde(default)]
    pub resume: Option<PaneResume>,
    #[serde(default)]
    pub scrollback_file: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedWindow {
    pub index: u32,
    pub name: String,
    pub active: bool,
    pub layout: String,
    #[serde(default)]
    pub layout_tree: Option<LayoutNode>,
    pub panes: Vec<SavedPane>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedSession {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub active_window_index: Option<u32>,
    pub windows: Vec<SavedWindow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    pub version: u32,
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    pub created_epoch_ms: u64,
    pub socket_name: String,
    #[serde(default)]
    pub active_session: Option<String>,
    pub sessions: Vec<SavedSession>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotSessionSummary {
    pub name: String,
    pub window_count: usize,
    pub pane_count: usize,
    pub agents: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotSummary {
    pub id: String,
    pub label: Option<String>,
    pub created_epoch_ms: u64,
    pub socket_name: String,
    pub active_session: Option<String>,
    pub session_count: usize,
    pub window_count: usize,
    pub pane_count: usize,
    pub agent_count: usize,
    pub scrollback_count: usize,
    pub sessions: Vec<SnapshotSessionSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreOptions {
    #[serde(default)]
    pub snapshot_id: Option<String>,
    #[serde(default = "default_true")]
    pub resume_programs: bool,
    #[serde(default = "default_true")]
    pub restore_scrollback: bool,
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub dry_run: bool,
}

fn default_true() -> bool {
    true
}

impl Default for RestoreOptions {
    fn default() -> Self {
        Self {
            snapshot_id: None,
            resume_programs: true,
            restore_scrollback: true,
            force: false,
            dry_run: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreReport {
    pub snapshot_id: String,
    pub sessions_restored: usize,
    pub sessions_skipped: usize,
    pub windows_restored: usize,
    pub panes_restored: usize,
    pub agents_resumed: usize,
    pub commands_resumed: usize,
    pub scrollbacks_replayed: usize,
    pub active_session: Option<String>,
    pub warnings: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct CaptureOptions {
    pub label: Option<String>,
    pub include_scrollback: bool,
    pub active_session: Option<String>,
}

impl WorkspaceSnapshot {
    pub fn summarize(&self) -> SnapshotSummary {
        let mut window_count = 0usize;
        let mut pane_count = 0usize;
        let mut agent_count = 0usize;
        let mut scrollback_count = 0usize;
        let mut sessions = Vec::with_capacity(self.sessions.len());

        for sess in &self.sessions {
            let mut s_panes = 0usize;
            let mut s_agents = Vec::new();
            window_count += sess.windows.len();
            for win in &sess.windows {
                pane_count += win.panes.len();
                s_panes += win.panes.len();
                for pane in &win.panes {
                    if let Some(PaneResume::Agent { cli, .. }) = &pane.resume {
                        agent_count += 1;
                        s_agents.push(cli.clone());
                    }
                    if pane.scrollback_file.is_some() {
                        scrollback_count += 1;
                    }
                }
            }
            sessions.push(SnapshotSessionSummary {
                name: sess.name.clone(),
                window_count: sess.windows.len(),
                pane_count: s_panes,
                agents: s_agents,
            });
        }

        SnapshotSummary {
            id: self.id.clone(),
            label: self.label.clone(),
            created_epoch_ms: self.created_epoch_ms,
            socket_name: self.socket_name.clone(),
            active_session: self.active_session.clone(),
            session_count: self.sessions.len(),
            window_count,
            pane_count,
            agent_count,
            scrollback_count,
            sessions,
        }
    }

    /// Deterministic structural fingerprint used by autosave to skip no-op disk writes.
    pub fn fingerprint(&self) -> String {
        let mut out = String::new();
        out.push_str(&self.socket_name);
        out.push('|');
        if let Some(a) = &self.active_session {
            out.push_str(a);
        }
        for s in &self.sessions {
            out.push_str("\nS:");
            out.push_str(&s.name);
            out.push('|');
            if let Some(idx) = s.active_window_index {
                out.push_str(&idx.to_string());
            }
            for w in &s.windows {
                out.push_str("\nW:");
                out.push_str(&w.index.to_string());
                out.push('|');
                out.push_str(&w.name);
                out.push('|');
                out.push_str(if w.active { "1" } else { "0" });
                out.push('|');
                out.push_str(&w.layout);
                for p in &w.panes {
                    out.push_str("\nP:");
                    out.push_str(&p.original_pane_id);
                    out.push('|');
                    out.push_str(&p.cwd);
                    out.push('|');
                    out.push_str(&p.command);
                    out.push('|');
                    out.push_str(if p.active { "1" } else { "0" });
                    if let Some(r) = &p.resume {
                        out.push('|');
                        out.push_str(&r.display_label());
                    }
                }
            }
        }
        out
    }
}

pub fn snapshots_dir() -> Result<PathBuf, String> {
    default_snapshots_dir().ok_or_else(|| "could not resolve Sparkmux snapshots directory".into())
}

pub fn osc7577_token_for_dir(base_dir: &Path) -> Option<String> {
    load_or_create_osc7577_token(base_dir).ok()
}

pub fn default_osc7577_token() -> Option<String> {
    let dir = snapshots_dir().ok()?;
    let parent = dir.parent().unwrap_or(&dir);
    osc7577_token_for_dir(parent)
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn generate_snapshot_id(epoch_ms: u64, label: Option<&str>) -> String {
    let secs = epoch_ms / 1000;
    let ms = epoch_ms % 1000;
    let suffix = label
        .map(sanitize_slug)
        .filter(|s| !s.is_empty())
        .map(|s| format!("-{s}"))
        .unwrap_or_default();
    format!("snap-{secs}-{ms:03}{suffix}")
}

/// Deterministic ID for the single rolling autosave slot per socket.
pub fn autosave_snapshot_id(socket_name: &str) -> String {
    if socket_name.is_empty() || socket_name == SOCKET_NAME {
        "autosave".to_string()
    } else {
        let slug = sanitize_slug(socket_name);
        if slug.is_empty() {
            "autosave".to_string()
        } else {
            format!("autosave-{slug}")
        }
    }
}

fn sanitize_slug(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if matches!(ch, '-' | '_' | ' ') && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 24 {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

pub fn safe_snapshot_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !id.contains("..")
        && !id.starts_with('.')
}

/// Captured workspace snapshot paired with staged `(filename, ansi_content)` scrollback tails.
pub type CapturedWorkspace = (WorkspaceSnapshot, Vec<(String, String)>);

/// Capture the current tmux workspace into a `WorkspaceSnapshot` plus staged scrollback files.
/// Returns `Ok(None)` if the tmux server is down or has zero sessions (never saves an empty workspace).
pub fn capture_workspace(
    client: &TmuxClient,
    config: &Config,
    opts: &CaptureOptions,
    osc7577_reports: &HashMap<String, Osc7577Report>,
    roots: &TranscriptRoots,
) -> Result<Option<CapturedWorkspace>, String> {
    let snap = match client.snapshot() {
        Ok(s) => s,
        Err(sparkmux_core::Error::ServerDown(_)) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if snap.sessions.is_empty() {
        return Ok(None);
    }
    Ok(Some(build_workspace_snapshot(
        client,
        &snap,
        config,
        opts,
        osc7577_reports,
        roots,
    )))
}

fn build_workspace_snapshot(
    client: &TmuxClient,
    snap: &Snapshot,
    config: &Config,
    opts: &CaptureOptions,
    osc7577_reports: &HashMap<String, Osc7577Report>,
    roots: &TranscriptRoots,
) -> (WorkspaceSnapshot, Vec<(String, String)>) {
    let created_epoch_ms = now_epoch_ms();
    let socket_name = client
        .socket_name()
        .map(ToString::to_string)
        .or_else(|| config.socket_name.clone())
        .unwrap_or_else(|| SOCKET_NAME.to_string());
    let id = if opts.label.as_deref() == Some("autosave") {
        autosave_snapshot_id(&socket_name)
    } else {
        generate_snapshot_id(created_epoch_ms, opts.label.as_deref())
    };

    let mut scrollbacks: Vec<(String, String)> = Vec::new();
    let mut pane_seq: usize = 0;

    let active_session = opts
        .active_session
        .clone()
        .filter(|name| snap.sessions.iter().any(|s| s.name == *name))
        .or_else(|| {
            snap.sessions
                .iter()
                .find(|s| s.attached)
                .map(|s| s.name.clone())
        })
        .or_else(|| config.last_session.clone())
        .filter(|name| snap.sessions.iter().any(|s| s.name == *name))
        .or_else(|| snap.sessions.first().map(|s| s.name.clone()));

    let mut sessions = Vec::with_capacity(snap.sessions.len());
    for sess in &snap.sessions {
        let active_window_index = sess.windows.iter().find(|w| w.active).map(|w| w.index);
        let mut windows = Vec::with_capacity(sess.windows.len());

        for win in &sess.windows {
            let layout_tree = parse_window_layout(&win.layout).ok();
            let mut panes = Vec::with_capacity(win.panes.len());

            for pane in &win.panes {
                pane_seq += 1;
                let cwd = pane.path.to_string_lossy().into_owned();
                let is_ssh = ssh_bind::ssh_foreground(&pane.command);
                let resume = resolve_pane_resume(
                    pane,
                    &cwd,
                    is_ssh,
                    config,
                    osc7577_reports.get(&pane.id),
                    roots,
                );

                let scrollback_file = if opts.include_scrollback
                    && config.scrollback_lines > 0
                    && resume.is_none()
                    && !pane.alternate
                {
                    match client.capture_pane_scrollback_sync(&pane.id, config.scrollback_lines) {
                        Ok(raw) => {
                            let trimmed = trim_scrollback_tail(&raw);
                            if trimmed.is_empty() {
                                None
                            } else {
                                let filename = format!("{id}_p{pane_seq}.ansi");
                                scrollbacks.push((filename.clone(), trimmed));
                                Some(filename)
                            }
                        }
                        Err(_) => None,
                    }
                } else {
                    None
                };

                panes.push(SavedPane {
                    original_pane_id: pane.id.clone(),
                    index: pane.index,
                    active: pane.active,
                    cwd,
                    command: pane.command.clone(),
                    title: pane.title.clone(),
                    width: pane.width,
                    height: pane.height,
                    is_ssh,
                    resume,
                    scrollback_file,
                });
            }

            windows.push(SavedWindow {
                index: win.index,
                name: win.name.clone(),
                active: win.active,
                layout: win.layout.clone(),
                layout_tree,
                panes,
            });
        }

        sessions.push(SavedSession {
            name: sess.name.clone(),
            path: sess.path.to_string_lossy().into_owned(),
            active_window_index,
            windows,
        });
    }

    let ws = WorkspaceSnapshot {
        version: SNAPSHOT_SCHEMA_VERSION,
        id,
        label: opts.label.clone(),
        created_epoch_ms,
        socket_name,
        active_session,
        sessions,
    };
    (ws, scrollbacks)
}

fn resolve_pane_resume(
    pane: &sparkmux_core::Pane,
    cwd: &str,
    is_ssh: bool,
    config: &Config,
    osc_report: Option<&Osc7577Report>,
    roots: &TranscriptRoots,
) -> Option<PaneResume> {
    // 1. Explicit, cryptographically verified & trusted OSC 7577 report.
    if config.osc7577_enabled {
        if let Some(report) = osc_report.filter(|r| !r.clear && !r.argv.is_empty()) {
            if is_trusted_osc7577(
                &report.argv,
                &config.osc7577_trust,
                &config.resume_allowlist,
            ) {
                return Some(PaneResume::Osc7577 {
                    argv: report.argv.clone(),
                    reported_at: report.time,
                });
            }
        }
    }

    // 2. Supported local AI coding agents (100% read-only; SSH panes are strictly jailed).
    if config.resume_agents && !is_ssh {
        if let Some(resolved) =
            artifacts::resolve_pane_agent_session(&pane.command, cwd, &pane.title, pane.pid, roots)
        {
            return Some(PaneResume::Agent {
                cli: resolved.cli,
                session_id: resolved.session_id,
                argv: resolved.argv,
            });
        }
    }

    // 3. Optional user-configured allowlist of command basenames (e.g. `ssh`, `nvim`, `vim`).
    if !config.resume_allowlist.is_empty() && pane.pid > 0 {
        let base = command_basename(&pane.command);
        if config
            .resume_allowlist
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(base))
        {
            if let Some(argv) = process_argv_for_pane(pane.pid, base) {
                return Some(PaneResume::Allowlisted {
                    command: base.to_string(),
                    argv,
                });
            }
        }
    }

    None
}

/// Inspect child processes of `pane_pid` (read-only) to retrieve argv for an allowlisted command.
fn process_argv_for_pane(pane_pid: u32, expected_base: &str) -> Option<Vec<String>> {
    let family = artifacts::pane_family(pane_pid);
    for (pid, depth) in family {
        if depth == 0 && expected_base != "ssh" {
            // Usually depth 0 is the login shell; skip unless it directly matches.
            let Some(argv) = read_pid_argv(pid) else {
                continue;
            };
            if argv
                .first()
                .is_some_and(|p| command_basename(p).eq_ignore_ascii_case(expected_base))
            {
                return Some(argv);
            }
            continue;
        }
        let Some(argv) = read_pid_argv(pid) else {
            continue;
        };
        if argv
            .first()
            .is_some_and(|p| command_basename(p).eq_ignore_ascii_case(expected_base))
        {
            return Some(argv);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn read_pid_argv(pid: u32) -> Option<Vec<String>> {
    let bytes = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let parts: Vec<String> = bytes
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts)
    }
}

#[cfg(not(target_os = "linux"))]
fn read_pid_argv(pid: u32) -> Option<Vec<String>> {
    let out = std::process::Command::new("ps")
        .args(["-ww", "-o", "args=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if line.is_empty() {
        return None;
    }
    split_shell_like(&line)
}

#[cfg(not(target_os = "linux"))]
fn split_shell_like(input: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && !in_single {
            escaped = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            continue;
        }
        if ch.is_whitespace() && !in_single && !in_double {
            if !current.is_empty() {
                args.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }
    if !current.is_empty() {
        args.push(current);
    }
    if args.is_empty() {
        None
    } else {
        Some(args)
    }
}

fn trim_scrollback_tail(raw: &str) -> String {
    let mut lines: Vec<&str> = raw.lines().collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return String::new();
    }
    let mut joined = lines.join("\n");
    joined.push('\n');
    if joined.len() > MAX_SCROLLBACK_BYTES {
        let mut start = joined.len() - MAX_SCROLLBACK_BYTES;
        while !joined.is_char_boundary(start) {
            start += 1;
        }
        if let Some(nl) = joined[start..].find('\n') {
            start += nl + 1;
        }
        joined = joined[start..].to_string();
    }
    joined
}

/// When a rolling autosave runs without re-capturing scrollback, preserve scrollback
/// file references from the prior rolling autosave for matching panes so scrollback
/// survives between 5-minute scrollback checkpoints.
pub fn carry_forward_autosave_scrollbacks(ws: &mut WorkspaceSnapshot, dir: &Path) {
    let Ok(prev) = load_snapshot(dir, &ws.id) else {
        return;
    };
    let mut prev_sb: HashMap<(String, String), String> = HashMap::new();
    for s in &prev.sessions {
        for w in &s.windows {
            for p in &w.panes {
                if let Some(f) = &p.scrollback_file {
                    if dir.join("scrollback").join(f).is_file() {
                        prev_sb.insert((s.name.clone(), p.original_pane_id.clone()), f.clone());
                    }
                }
            }
        }
    }
    if prev_sb.is_empty() {
        return;
    }
    for s in &mut ws.sessions {
        for w in &mut s.windows {
            for p in &mut w.panes {
                if p.scrollback_file.is_none() && p.resume.is_none() {
                    if let Some(f) = prev_sb.get(&(s.name.clone(), p.original_pane_id.clone())) {
                        p.scrollback_file = Some(f.clone());
                    }
                }
            }
        }
    }
}

/// Atomically persist `snapshot` and its scrollback files into `dir`, updating `latest.json`
/// and pruning older snapshots beyond `max_snapshots`.
pub fn write_snapshot(
    dir: &Path,
    snapshot: &WorkspaceSnapshot,
    scrollbacks: &[(String, String)],
    max_snapshots: usize,
) -> Result<PathBuf, String> {
    if !safe_snapshot_id(&snapshot.id) {
        return Err(format!("invalid snapshot id: {}", snapshot.id));
    }
    ensure_private_dir(dir)?;
    let sb_dir = dir.join("scrollback");
    if !scrollbacks.is_empty() {
        ensure_private_dir(&sb_dir)?;
        for (filename, content) in scrollbacks {
            if !safe_snapshot_id(filename) {
                continue;
            }
            write_file_atomic_private(&sb_dir.join(filename), content.as_bytes())?;
        }
    }

    let json = serde_json::to_vec_pretty(snapshot).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.json", snapshot.id));
    write_file_atomic_private(&path, &json)?;
    write_file_atomic_private(&dir.join("latest.json"), &json)?;

    // Enforce a single rolling autosave per socket (cleans up any legacy snap-*-autosave files too).
    if snapshot.label.as_deref() == Some("autosave") {
        for existing in load_all_snapshots(dir, Some(&snapshot.socket_name)) {
            if existing.label.as_deref() == Some("autosave") && existing.id != snapshot.id {
                let _ = fs::remove_file(dir.join(format!("{}.json", existing.id)));
            }
        }
    }

    let _ = prune_snapshots(dir, max_snapshots.max(1));
    Ok(path)
}

/// Delete all `autosave` snapshots for `socket_filter`, refreshing `latest.json` and GCing scrollbacks.
pub fn clear_autosave_snapshots(dir: &Path, socket_filter: Option<&str>) -> Result<usize, String> {
    let all = load_all_snapshots(dir, socket_filter);
    let mut removed = 0usize;
    for snap in all {
        if snap.label.as_deref() == Some("autosave") {
            let path = dir.join(format!("{}.json", snap.id));
            if path.exists() {
                fs::remove_file(&path).map_err(|e| e.to_string())?;
                removed += 1;
            }
        }
    }
    let mut remaining = load_all_snapshots(dir, None);
    remaining.sort_by(|a, b| {
        b.created_epoch_ms
            .cmp(&a.created_epoch_ms)
            .then_with(|| b.id.cmp(&a.id))
    });
    let latest_path = dir.join("latest.json");
    if let Some(newest) = remaining.first() {
        if let Ok(json) = serde_json::to_vec_pretty(newest) {
            let _ = write_file_atomic_private(&latest_path, &json);
        }
    } else if latest_path.exists() {
        let _ = fs::remove_file(&latest_path);
    }
    gc_orphan_scrollbacks(dir, &remaining);
    Ok(removed)
}

/// List saved snapshots in `dir`, newest first.
pub fn list_snapshots(dir: &Path, socket_filter: Option<&str>) -> Vec<SnapshotSummary> {
    let mut items = load_all_snapshots(dir, socket_filter);
    items.sort_by(|a, b| {
        b.created_epoch_ms
            .cmp(&a.created_epoch_ms)
            .then_with(|| b.id.cmp(&a.id))
    });
    items.into_iter().map(|s| s.summarize()).collect()
}

pub fn load_snapshot(dir: &Path, id: &str) -> Result<WorkspaceSnapshot, String> {
    if !safe_snapshot_id(id) {
        return Err(format!("invalid snapshot id: {id}"));
    }
    let path = dir.join(format!("{id}.json"));
    let text = fs::read_to_string(&path)
        .map_err(|e| format!("could not read snapshot {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("invalid snapshot {}: {e}", path.display()))
}

pub fn load_latest_snapshot(dir: &Path, socket_name: Option<&str>) -> Option<WorkspaceSnapshot> {
    let latest_path = dir.join("latest.json");
    if let Ok(text) = fs::read_to_string(&latest_path) {
        if let Ok(snap) = serde_json::from_str::<WorkspaceSnapshot>(&text) {
            if !snap.sessions.is_empty() && socket_name.is_none_or(|sock| snap.socket_name == sock)
            {
                return Some(snap);
            }
        }
    }
    let mut all = load_all_snapshots(dir, socket_name);
    all.sort_by(|a, b| {
        b.created_epoch_ms
            .cmp(&a.created_epoch_ms)
            .then_with(|| b.id.cmp(&a.id))
    });
    all.into_iter().find(|s| !s.sessions.is_empty())
}

pub fn delete_snapshot(dir: &Path, id: &str) -> Result<(), String> {
    if !safe_snapshot_id(id) {
        return Err(format!("invalid snapshot id: {id}"));
    }
    let path = dir.join(format!("{id}.json"));
    if path.exists() {
        fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    // Refresh latest.json to the next newest snapshot if the deleted one was latest.
    let mut remaining = load_all_snapshots(dir, None);
    remaining.sort_by(|a, b| {
        b.created_epoch_ms
            .cmp(&a.created_epoch_ms)
            .then_with(|| b.id.cmp(&a.id))
    });
    let latest_path = dir.join("latest.json");
    if let Some(newest) = remaining.first() {
        if let Ok(json) = serde_json::to_vec_pretty(newest) {
            let _ = write_file_atomic_private(&latest_path, &json);
        }
    } else if latest_path.exists() {
        let _ = fs::remove_file(&latest_path);
    }
    gc_orphan_scrollbacks(dir, &remaining);
    Ok(())
}

pub fn prune_snapshots(dir: &Path, keep: usize) -> Result<usize, String> {
    let keep = keep.max(1);
    let mut all = load_all_snapshots(dir, None);
    all.sort_by(|a, b| {
        b.created_epoch_ms
            .cmp(&a.created_epoch_ms)
            .then_with(|| b.id.cmp(&a.id))
    });
    let mut removed = 0usize;
    if all.len() > keep {
        for old in all.drain(keep..) {
            let path = dir.join(format!("{}.json", old.id));
            if fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    gc_orphan_scrollbacks(dir, &all);
    Ok(removed)
}

fn load_all_snapshots(dir: &Path, socket_filter: Option<&str>) -> Vec<WorkspaceSnapshot> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name == "latest.json" || !name.ends_with(".json") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(snap) = serde_json::from_str::<WorkspaceSnapshot>(&text) else {
            continue;
        };
        if socket_filter.is_some_and(|sock| snap.socket_name != sock) {
            continue;
        }
        out.push(snap);
    }
    out
}

fn gc_orphan_scrollbacks(dir: &Path, retained: &[WorkspaceSnapshot]) {
    let sb_dir = dir.join("scrollback");
    let Ok(entries) = fs::read_dir(&sb_dir) else {
        return;
    };
    let mut referenced = HashSet::new();
    for snap in retained {
        for sess in &snap.sessions {
            for win in &sess.windows {
                for pane in &win.panes {
                    if let Some(f) = &pane.scrollback_file {
                        referenced.insert(f.as_str());
                    }
                }
            }
        }
    }
    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
            if !referenced.contains(name) {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

/// Restore a saved `WorkspaceSnapshot` onto `client`.
pub fn restore_workspace(
    client: &TmuxClient,
    dir: &Path,
    snapshot: &WorkspaceSnapshot,
    spawn: &SessionSpawn,
    config: &Config,
    opts: &RestoreOptions,
) -> Result<RestoreReport, String> {
    let mut report = RestoreReport {
        snapshot_id: snapshot.id.clone(),
        sessions_restored: 0,
        sessions_skipped: 0,
        windows_restored: 0,
        panes_restored: 0,
        agents_resumed: 0,
        commands_resumed: 0,
        scrollbacks_replayed: 0,
        active_session: snapshot.active_session.clone(),
        warnings: Vec::new(),
        summary: String::new(),
    };

    let existing_sessions: HashSet<String> = match client.snapshot() {
        Ok(live) => live.sessions.into_iter().map(|s| s.name).collect(),
        Err(sparkmux_core::Error::ServerDown(_)) => HashSet::new(),
        Err(e) => return Err(e.to_string()),
    };

    if !existing_sessions.is_empty() && !opts.force && !opts.dry_run {
        report.sessions_skipped = snapshot.sessions.len();
        report.summary =
            "tmux server already has live sessions (use force restore to merge missing sessions)"
                .into();
        return Ok(report);
    }

    let mut effective_spawn = spawn.clone();
    if config.osc7577_enabled {
        let token_parent = dir.parent().unwrap_or(dir);
        if let Some(token) = osc7577_token_for_dir(token_parent) {
            effective_spawn.env.retain(|(k, _)| k != OSC7577_ENV_TOKEN);
            effective_spawn
                .env
                .push((OSC7577_ENV_TOKEN.to_string(), token));
        }
    }

    let fallback_home = effective_spawn.cwd.clone();

    for sess in &snapshot.sessions {
        if existing_sessions.contains(&sess.name) {
            report.sessions_skipped += 1;
            continue;
        }
        if sess.windows.is_empty() {
            report.sessions_skipped += 1;
            continue;
        }

        let mut windows_sorted = sess.windows.clone();
        windows_sorted.sort_by_key(|w| w.index);

        let mut created_session = false;
        let mut active_window_id: Option<String> = None;

        for (win_pos, win) in windows_sorted.iter().enumerate() {
            if win.panes.is_empty() {
                continue;
            }
            let first_pane = first_pane_for_window(win);
            let first_cwd = resolve_existing_cwd(&first_pane.cwd, &fallback_home, &mut report);
            let first_launch =
                build_pane_launch_command(first_pane, dir, config, opts, &mut report);

            if opts.dry_run {
                if !created_session {
                    report.sessions_restored += 1;
                    created_session = true;
                }
                report.windows_restored += 1;
                report.panes_restored += win.panes.len();
                for pane in win.panes.iter().skip(1) {
                    let _ = build_pane_launch_command(pane, dir, config, opts, &mut report);
                }
                continue;
            }

            let win_name = if win.name.trim().is_empty() {
                "shell"
            } else {
                win.name.as_str()
            };

            let (win_id, root_pane_id) = if win_pos == 0 || !created_session {
                match client.new_session_in(
                    &sess.name,
                    &first_cwd,
                    &effective_spawn,
                    Some(win_name),
                    first_launch.as_deref(),
                ) {
                    Ok(pair) => {
                        created_session = true;
                        report.sessions_restored += 1;
                        pair
                    }
                    Err(e) => {
                        report
                            .warnings
                            .push(format!("session {:?}: {e}", sess.name));
                        break;
                    }
                }
            } else {
                match client.new_window_in(
                    &sess.name,
                    win_name,
                    &first_cwd,
                    first_launch.as_deref(),
                ) {
                    Ok(pair) => pair,
                    Err(e) => {
                        report
                            .warnings
                            .push(format!("window {:?} in {:?}: {e}", win.name, sess.name));
                        continue;
                    }
                }
            };

            // Preserve custom/agent tab names across initial shell startup.
            if win_name != "shell" {
                let _ = client.set_window_option(&win_id, "automatic-rename", "off");
            }

            report.windows_restored += 1;
            report.panes_restored += 1;

            if win.active || sess.active_window_index == Some(win.index) {
                active_window_id = Some(win_id.clone());
            }

            // Reconstruct additional panes & split hierarchy.
            let mut created_panes: HashMap<String, String> = HashMap::new();
            created_panes.insert(first_pane.original_pane_id.clone(), root_pane_id.clone());

            if win.panes.len() > 1 {
                if let Some(tree) = &win.layout_tree {
                    let pane_by_num: HashMap<u32, &SavedPane> = win
                        .panes
                        .iter()
                        .filter_map(|p| parse_pane_num(&p.original_pane_id).map(|n| (n, p)))
                        .collect();
                    reconstruct_layout_node(
                        client,
                        tree,
                        &root_pane_id,
                        &pane_by_num,
                        dir,
                        &fallback_home,
                        config,
                        opts,
                        &mut created_panes,
                        &mut report,
                    );
                } else {
                    // Fallback: linear splits when layout_tree is unavailable.
                    let mut anchor = root_pane_id.clone();
                    for pane in &win.panes {
                        if pane.original_pane_id == first_pane.original_pane_id {
                            continue;
                        }
                        let cwd = resolve_existing_cwd(&pane.cwd, &fallback_home, &mut report);
                        let cmd = build_pane_launch_command(pane, dir, config, opts, &mut report);
                        match client.split_window_in(&anchor, false, &cwd, cmd.as_deref()) {
                            Ok(new_id) => {
                                report.panes_restored += 1;
                                created_panes.insert(pane.original_pane_id.clone(), new_id.clone());
                                anchor = new_id;
                            }
                            Err(e) => report.warnings.push(format!("split pane: {e}")),
                        }
                    }
                }

                // Best-effort proportional pane sizing.
                for pane in &win.panes {
                    if let Some(actual_id) = created_panes.get(&pane.original_pane_id) {
                        let _ = client.resize_pane(actual_id, Some(pane.width), Some(pane.height));
                    }
                }
            }

            // Focus saved active pane in this window.
            if let Some(active_saved) = win.panes.iter().find(|p| p.active) {
                if let Some(actual_id) = created_panes.get(&active_saved.original_pane_id) {
                    let _ = client.select_pane(actual_id);
                }
            }
        }

        if let Some(win_id) = active_window_id {
            let _ = client.select_window(&win_id);
        }
    }

    if !opts.dry_run && report.sessions_restored > 0 && config.osc7577_enabled {
        let token_parent = dir.parent().unwrap_or(dir);
        if let Some(token) = osc7577_token_for_dir(token_parent) {
            let _ = client.set_environment(OSC7577_ENV_TOKEN, &token);
        }
    }

    report.summary = format_restore_summary(&report, opts.dry_run);
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn reconstruct_layout_node(
    client: &TmuxClient,
    node: &LayoutNode,
    anchor_pane: &str,
    pane_by_num: &HashMap<u32, &SavedPane>,
    dir: &Path,
    fallback_home: &Path,
    config: &Config,
    opts: &RestoreOptions,
    created: &mut HashMap<String, String>,
    report: &mut RestoreReport,
) {
    match node {
        LayoutNode::Pane { .. } => {}
        LayoutNode::Split {
            dir: split_dir,
            children,
            ..
        } => {
            if children.is_empty() {
                return;
            }
            let vertical = *split_dir == SplitDir::TopBottom;
            let mut child_anchors: Vec<String> = Vec::with_capacity(children.len());
            child_anchors.push(anchor_pane.to_string());

            for child in children.iter().skip(1) {
                let target_anchor = child_anchors
                    .last()
                    .map(String::as_str)
                    .unwrap_or(anchor_pane);
                let leaf_num = first_leaf_pane_num(child);
                let saved = leaf_num.and_then(|n| pane_by_num.get(&n).copied());
                let (cwd, cmd, orig_id) = if let Some(p) = saved {
                    let cwd = resolve_existing_cwd(&p.cwd, fallback_home, report);
                    let cmd = build_pane_launch_command(p, dir, config, opts, report);
                    (cwd, cmd, Some(p.original_pane_id.clone()))
                } else {
                    (fallback_home.to_path_buf(), None, None)
                };
                match client.split_window_in(target_anchor, vertical, &cwd, cmd.as_deref()) {
                    Ok(new_id) => {
                        report.panes_restored += 1;
                        if let Some(orig) = orig_id {
                            created.insert(orig, new_id.clone());
                        }
                        child_anchors.push(new_id);
                    }
                    Err(e) => {
                        report.warnings.push(format!("layout split failed: {e}"));
                        child_anchors.push(target_anchor.to_string());
                    }
                }
            }

            for (child, child_anchor) in children.iter().zip(child_anchors.iter()) {
                reconstruct_layout_node(
                    client,
                    child,
                    child_anchor,
                    pane_by_num,
                    dir,
                    fallback_home,
                    config,
                    opts,
                    created,
                    report,
                );
            }
        }
    }
}

fn first_leaf_pane_num(node: &LayoutNode) -> Option<u32> {
    match node {
        LayoutNode::Pane { pane_id, .. } => Some(*pane_id),
        LayoutNode::Split { children, .. } => children.first().and_then(first_leaf_pane_num),
    }
}

fn first_pane_for_window(win: &SavedWindow) -> &SavedPane {
    if let Some(tree) = &win.layout_tree {
        if let Some(num) = first_leaf_pane_num(tree) {
            if let Some(found) = win
                .panes
                .iter()
                .find(|p| parse_pane_num(&p.original_pane_id) == Some(num))
            {
                return found;
            }
        }
    }
    win.panes
        .iter()
        .min_by_key(|p| p.index)
        .unwrap_or(&win.panes[0])
}

fn parse_pane_num(pane_id: &str) -> Option<u32> {
    pane_id.strip_prefix('%').unwrap_or(pane_id).parse().ok()
}

fn resolve_existing_cwd(raw: &str, fallback: &Path, report: &mut RestoreReport) -> PathBuf {
    let trimmed = raw.trim();
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        if p.is_dir() {
            return p;
        }
        report.warnings.push(format!(
            "cwd missing ({trimmed}); fell back to {}",
            fallback.display()
        ));
    }
    fallback.to_path_buf()
}

pub fn build_pane_launch_command(
    pane: &SavedPane,
    snapshot_dir: &Path,
    config: &Config,
    opts: &RestoreOptions,
    report: &mut RestoreReport,
) -> Option<String> {
    if opts.resume_programs {
        if let Some(resume) = &pane.resume {
            let allowed = match resume {
                PaneResume::Agent { .. } => config.resume_agents,
                PaneResume::Osc7577 { argv, .. } => {
                    config.osc7577_enabled
                        && is_trusted_osc7577(argv, &config.osc7577_trust, &config.resume_allowlist)
                }
                PaneResume::Allowlisted { argv, .. } => {
                    is_trusted_osc7577(argv, &[], &config.resume_allowlist)
                }
            };
            if allowed && !resume.argv().is_empty() {
                if resume.is_agent() {
                    report.agents_resumed += 1;
                } else {
                    report.commands_resumed += 1;
                }
                return Some(format_resume_wrapper(
                    &resume.display_label(),
                    resume.argv(),
                ));
            }
        }
    }

    if opts.restore_scrollback {
        if let Some(filename) = pane.scrollback_file.as_deref() {
            if safe_snapshot_id(filename) {
                let path = snapshot_dir.join("scrollback").join(filename);
                if path.is_file() {
                    report.scrollbacks_replayed += 1;
                    return Some(format_scrollback_wrapper(&path));
                }
            }
        }
    }

    None
}

/// Build a safe POSIX `sh` wrapper that runs `argv` inside the user's login shell environment
/// (so `~/.local/bin`, nvm, cargo, Homebrew are on `PATH`) and drops into an interactive login
/// shell when the resumed program exits — so the tmux pane never closes unexpectedly.
pub fn format_resume_wrapper(label: &str, argv: &[String]) -> String {
    let quoted_label = shell_quote(label);
    let quoted_args = argv
        .iter()
        .map(|a| shell_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "case \"${{SHELL##*/}}\" in \
         zsh|bash|sh|dash|ksh) \"$SHELL\" -lc 'printf \"\\033[2m[sparkmux] resuming %s\\033[0m\\r\\n\" \"$1\"; shift; \"$@\"' _ {quoted_label} {quoted_args} ;; \
         *) printf '\\033[2m[sparkmux] resuming %s\\033[0m\\r\\n' {quoted_label}; {quoted_args} ;; \
         esac; exec \"${{SHELL:-/bin/sh}}\" -l"
    )
}

/// Replay captured ANSI scrollback into the pane PTY without polluting shell history, then
/// `exec` the user's login shell.
pub fn format_scrollback_wrapper(scrollback_path: &Path) -> String {
    let quoted = shell_quote(&scrollback_path.display().to_string());
    format!(
        "cat -- {quoted} 2>/dev/null; printf '\\r\\n\\033[2m[sparkmux] restored session\\033[0m\\r\\n'; exec \"${{SHELL:-/bin/sh}}\" -l"
    )
}

pub fn shell_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn format_restore_summary(r: &RestoreReport, dry_run: bool) -> String {
    let verb = if dry_run { "Would restore" } else { "Restored" };
    let mut parts = vec![format!(
        "{verb} {} {}, {} {}",
        r.sessions_restored,
        if r.sessions_restored == 1 {
            "session"
        } else {
            "sessions"
        },
        r.windows_restored,
        if r.windows_restored == 1 {
            "tab"
        } else {
            "tabs"
        },
    )];
    let mut details = Vec::new();
    if r.agents_resumed > 0 {
        details.push(format!(
            "{} {} resumed",
            r.agents_resumed,
            if r.agents_resumed == 1 {
                "agent"
            } else {
                "agents"
            }
        ));
    }
    if r.commands_resumed > 0 {
        details.push(format!(
            "{} {} resumed",
            r.commands_resumed,
            if r.commands_resumed == 1 {
                "command"
            } else {
                "commands"
            }
        ));
    }
    if r.scrollbacks_replayed > 0 {
        details.push(format!(
            "{} scrollback {}",
            r.scrollbacks_replayed,
            if r.scrollbacks_replayed == 1 {
                "pane"
            } else {
                "panes"
            }
        ));
    }
    if !details.is_empty() {
        parts.push(format!("({})", details.join(", ")));
    }
    parts.join(" ")
}

fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("create dir {}: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn write_file_atomic_private(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    {
        #[cfg(unix)]
        let mut f = {
            use std::os::unix::fs::OpenOptionsExt;
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(|e| format!("write {}: {e}", tmp.display()))?
        };
        #[cfg(not(unix))]
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        f.write_all(data)
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        f.sync_all()
            .map_err(|e| format!("sync {}: {e}", tmp.display()))?;
    }
    fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sparkmux-ws-test-{name}-{}-{}",
            std::process::id(),
            now_epoch_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn shell_quote_handles_single_quotes_and_spaces() {
        assert_eq!(shell_quote("plain"), "'plain'");
        assert_eq!(shell_quote("it's a path"), "'it'\\''s a path'");
    }

    #[test]
    fn snapshot_write_list_prune_and_gc_scrollback() {
        let dir = temp_dir("prune");
        let make_snap = |ts: u64, id: &str, sb: &str| WorkspaceSnapshot {
            version: SNAPSHOT_SCHEMA_VERSION,
            id: id.into(),
            label: Some("auto".into()),
            created_epoch_ms: ts,
            socket_name: "sparkmux".into(),
            active_session: Some("work".into()),
            sessions: vec![SavedSession {
                name: "work".into(),
                path: "/tmp".into(),
                active_window_index: Some(0),
                windows: vec![SavedWindow {
                    index: 0,
                    name: "claude".into(),
                    active: true,
                    layout: "bb62,80x24,0,0,0".into(),
                    layout_tree: None,
                    panes: vec![SavedPane {
                        original_pane_id: "%0".into(),
                        index: 0,
                        active: true,
                        cwd: "/tmp".into(),
                        command: "zsh".into(),
                        title: "".into(),
                        width: 80,
                        height: 24,
                        is_ssh: false,
                        resume: None,
                        scrollback_file: Some(sb.into()),
                    }],
                }],
            }],
        };

        let s1 = make_snap(1000, "snap-1", "sb1.ansi");
        let s2 = make_snap(2000, "snap-2", "sb2.ansi");
        let s3 = make_snap(3000, "snap-3", "sb3.ansi");
        write_snapshot(&dir, &s1, &[("sb1.ansi".into(), "one\n".into())], 2).unwrap();
        write_snapshot(&dir, &s2, &[("sb2.ansi".into(), "two\n".into())], 2).unwrap();
        write_snapshot(&dir, &s3, &[("sb3.ansi".into(), "three\n".into())], 2).unwrap();

        let listed = list_snapshots(&dir, Some("sparkmux"));
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, "snap-3");
        assert_eq!(listed[1].id, "snap-2");

        // Orphan scrollback for pruned snap-1 should be removed.
        assert!(!dir.join("scrollback/sb1.ansi").exists());
        assert!(dir.join("scrollback/sb2.ansi").exists());
        assert!(dir.join("scrollback/sb3.ansi").exists());

        // Latest should point to snap-3.
        let latest = load_latest_snapshot(&dir, Some("sparkmux")).unwrap();
        assert_eq!(latest.id, "snap-3");

        // Deleting snap-3 promotes snap-2 to latest.
        delete_snapshot(&dir, "snap-3").unwrap();
        let latest_after = load_latest_snapshot(&dir, Some("sparkmux")).unwrap();
        assert_eq!(latest_after.id, "snap-2");
        assert!(!dir.join("scrollback/sb3.ansi").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rolling_autosave_replaces_in_place_and_clear_keeps_manual() {
        let dir = temp_dir("rolling-autosave");
        let make = |ts: u64, id: &str, label: &str| WorkspaceSnapshot {
            version: SNAPSHOT_SCHEMA_VERSION,
            id: id.into(),
            label: Some(label.into()),
            created_epoch_ms: ts,
            socket_name: "sparkmux".into(),
            active_session: Some("work".into()),
            sessions: vec![SavedSession {
                name: "work".into(),
                path: "/tmp".into(),
                active_window_index: Some(0),
                windows: vec![SavedWindow {
                    index: 0,
                    name: "shell".into(),
                    active: true,
                    layout: String::new(),
                    layout_tree: None,
                    panes: vec![SavedPane {
                        original_pane_id: "%0".into(),
                        index: 0,
                        active: true,
                        cwd: "/tmp".into(),
                        command: "zsh".into(),
                        title: String::new(),
                        width: 80,
                        height: 24,
                        is_ssh: false,
                        resume: None,
                        scrollback_file: None,
                    }],
                }],
            }],
        };

        // Seed two legacy timestamped autosaves + one manual snapshot.
        write_snapshot(&dir, &make(1000, "snap-1-autosave", "autosave"), &[], 5).unwrap();
        write_snapshot(&dir, &make(2000, "snap-2-manual", "manual"), &[], 5).unwrap();
        write_snapshot(&dir, &make(3000, "autosave", "autosave"), &[], 5).unwrap();

        let listed = list_snapshots(&dir, Some("sparkmux"));
        assert_eq!(listed.len(), 2, "legacy autosave should be collapsed");
        assert_eq!(listed[0].id, "autosave");
        assert_eq!(listed[1].id, "snap-2-manual");

        // Writing another rolling autosave updates in place (count stays 2).
        write_snapshot(&dir, &make(4000, "autosave", "autosave"), &[], 5).unwrap();
        assert_eq!(list_snapshots(&dir, Some("sparkmux")).len(), 2);

        // Clearing autosaves removes only autosave and promotes manual to latest.
        let cleared = clear_autosave_snapshots(&dir, Some("sparkmux")).unwrap();
        assert_eq!(cleared, 1);
        let remaining = list_snapshots(&dir, Some("sparkmux"));
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "snap-2-manual");
        assert_eq!(
            load_latest_snapshot(&dir, Some("sparkmux")).unwrap().id,
            "snap-2-manual"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_command_respects_config_and_trust_rules() {
        let dir = temp_dir("trust");
        let mut cfg = Config::default();
        let opts = RestoreOptions::default();
        let mut report = RestoreReport {
            snapshot_id: "s".into(),
            sessions_restored: 0,
            sessions_skipped: 0,
            windows_restored: 0,
            panes_restored: 0,
            agents_resumed: 0,
            commands_resumed: 0,
            scrollbacks_replayed: 0,
            active_session: None,
            warnings: Vec::new(),
            summary: String::new(),
        };

        let claude_pane = SavedPane {
            original_pane_id: "%0".into(),
            index: 0,
            active: true,
            cwd: "/tmp".into(),
            command: "claude".into(),
            title: "Claude Code".into(),
            width: 80,
            height: 24,
            is_ssh: false,
            resume: Some(PaneResume::Agent {
                cli: "claude".into(),
                session_id: "sess-123".into(),
                argv: vec!["claude".into(), "--resume".into(), "sess-123".into()],
            }),
            scrollback_file: None,
        };
        let cmd = build_pane_launch_command(&claude_pane, &dir, &cfg, &opts, &mut report)
            .expect("claude agent should resume by default");
        assert!(cmd.contains("'claude' '--resume' 'sess-123'"));
        assert_eq!(report.agents_resumed, 1);

        let untrusted_osc = SavedPane {
            resume: Some(PaneResume::Osc7577 {
                argv: vec!["nvim".into(), "-S".into(), "/tmp/s.vim".into()],
                reported_at: 100,
            }),
            ..claude_pane.clone()
        };
        assert!(
            build_pane_launch_command(&untrusted_osc, &dir, &cfg, &opts, &mut report).is_none()
        );

        cfg.osc7577_trust = vec!["nvim".into()];
        let trusted_cmd = build_pane_launch_command(&untrusted_osc, &dir, &cfg, &opts, &mut report)
            .expect("trusted osc7577 should resume");
        assert!(trusted_cmd.contains("'nvim' '-S' '/tmp/s.vim'"));
        assert_eq!(report.commands_resumed, 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_tmux_save_kill_and_restore_roundtrip() {
        let sock = format!("sparkmux-restore-test-{}", std::process::id());
        let Ok(client) = TmuxClient::new_owned(None, Some(sock.clone()), None) else {
            return;
        };
        if client.version().map(|v| !v.is_supported()).unwrap_or(true) {
            return;
        }
        let _ = client.kill_server();

        let dir = temp_dir("live-roundtrip");
        let work_a = dir.join("proj-a");
        let work_b = dir.join("proj-b");
        fs::create_dir_all(&work_a).unwrap();
        fs::create_dir_all(&work_b).unwrap();

        let spawn = sparkmux_core::gui_spawn_env();
        let (_, pane0) = client
            .new_session_in("alpha", &work_a, &spawn, Some("editor"), None)
            .expect("create alpha");
        let _ = client
            .split_window_in(&pane0, false, &work_b, None)
            .expect("split alpha");
        let _ = client
            .new_window_in("alpha", "logs", &work_b, None)
            .expect("second window");
        let _ = client
            .new_session_in("beta", &work_b, &spawn, Some("shell"), None)
            .expect("create beta");

        // Write recognizable output to pane0 so scrollback capture has real content.
        let _ = client.send_keys_literal(&pane0, "echo SPARKMUX_SURVIVE_MARKER", true);
        std::thread::sleep(Duration::from_millis(350));

        let cfg = Config {
            socket_name: Some(sock.clone()),
            ..Config::default()
        };
        let roots = TranscriptRoots::default();
        let osc = HashMap::new();
        let capture_opts = CaptureOptions {
            label: Some("test".into()),
            include_scrollback: true,
            active_session: Some("beta".into()),
        };

        let (saved, scrollbacks) = capture_workspace(&client, &cfg, &capture_opts, &osc, &roots)
            .expect("capture ok")
            .expect("non-empty workspace");
        assert_eq!(saved.sessions.len(), 2);
        write_snapshot(&dir, &saved, &scrollbacks, 5).expect("write snapshot");

        // Simulate full server crash / reboot by killing the tmux server completely!
        client.kill_server().expect("kill server");
        std::thread::sleep(Duration::from_millis(150));
        assert!(
            client
                .snapshot()
                .map(|s| s.sessions.is_empty())
                .unwrap_or(true),
            "server should be down after kill"
        );

        // Restore from disk onto the dead server.
        let loaded = load_latest_snapshot(&dir, Some(&sock)).expect("load latest");
        let report = restore_workspace(
            &client,
            &dir,
            &loaded,
            &spawn,
            &cfg,
            &RestoreOptions::default(),
        )
        .expect("restore ok");
        assert_eq!(report.sessions_restored, 2);
        assert_eq!(report.windows_restored, 3);
        assert_eq!(report.panes_restored, 4);
        assert!(report.scrollbacks_replayed >= 1);

        std::thread::sleep(Duration::from_millis(350));
        let restored = client.snapshot().expect("snapshot after restore");
        let names: HashSet<&str> = restored.sessions.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains("alpha"));
        assert!(names.contains("beta"));
        let alpha = restored
            .sessions
            .iter()
            .find(|s| s.name == "alpha")
            .unwrap();
        assert_eq!(alpha.windows.len(), 2);
        let editor = alpha.windows.iter().find(|w| w.name == "editor").unwrap();
        assert_eq!(editor.panes.len(), 2);

        // Verify scrollback marker survived the kill-server + restore!
        let restored_text = client
            .capture_pane_scrollback_sync(&editor.panes[0].id, 200)
            .unwrap_or_default();
        assert!(
            restored_text.contains("SPARKMUX_SURVIVE_MARKER"),
            "expected restored scrollback to contain marker, got: {restored_text:?}"
        );

        let _ = client.kill_server();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ssh_pane_never_resolves_local_agent_session_for_resume() {
        let dir = temp_dir("ssh-jail");
        let roots = TranscriptRoots {
            claude_projects: dir.join("claude/projects"),
            ..TranscriptRoots::default()
        };
        let pane = sparkmux_core::Pane {
            id: "%1".into(),
            index: 0,
            command: "ssh".into(),
            path: dir.clone(),
            pid: std::process::id(),
            active: true,
            width: 80,
            height: 24,
            title: "Claude Code".into(),
            alternate: false,
            mouse: false,
            mouse_drag: false,
            mouse_any: false,
            mouse_sgr: false,
        };
        let cfg = Config::default();
        assert!(
            resolve_pane_resume(&pane, &dir.display().to_string(), true, &cfg, None, &roots)
                .is_none(),
            "ssh foreground panes must never bind local agent sessions"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn nested_split_layout_and_missing_cwd_restore_cleanly() {
        let sock = format!("sparkmux-nested-test-{}", std::process::id());
        let Ok(client) = TmuxClient::new_owned(None, Some(sock.clone()), None) else {
            return;
        };
        if client.version().map(|v| !v.is_supported()).unwrap_or(true) {
            return;
        }
        let _ = client.kill_server();

        let dir = temp_dir("nested");
        let tree = LayoutNode::Split {
            w: 160,
            h: 48,
            x: 0,
            y: 0,
            dir: SplitDir::LeftRight,
            children: vec![
                LayoutNode::Pane {
                    w: 80,
                    h: 48,
                    x: 0,
                    y: 0,
                    pane_id: 1,
                },
                LayoutNode::Split {
                    w: 79,
                    h: 48,
                    x: 81,
                    y: 0,
                    dir: SplitDir::TopBottom,
                    children: vec![
                        LayoutNode::Pane {
                            w: 79,
                            h: 24,
                            x: 81,
                            y: 0,
                            pane_id: 2,
                        },
                        LayoutNode::Pane {
                            w: 79,
                            h: 23,
                            x: 81,
                            y: 25,
                            pane_id: 3,
                        },
                    ],
                },
            ],
        };
        let missing_cwd = dir.join("deleted-after-reboot");
        let ws = WorkspaceSnapshot {
            version: SNAPSHOT_SCHEMA_VERSION,
            id: "snap-nested".into(),
            label: Some("nested".into()),
            created_epoch_ms: now_epoch_ms(),
            socket_name: sock.clone(),
            active_session: Some("grid".into()),
            sessions: vec![SavedSession {
                name: "grid".into(),
                path: dir.display().to_string(),
                active_window_index: Some(0),
                windows: vec![SavedWindow {
                    index: 0,
                    name: "triple".into(),
                    active: true,
                    layout: String::new(),
                    layout_tree: Some(tree),
                    panes: vec![
                        SavedPane {
                            original_pane_id: "%1".into(),
                            index: 0,
                            active: false,
                            cwd: dir.display().to_string(),
                            command: "zsh".into(),
                            title: String::new(),
                            width: 80,
                            height: 48,
                            is_ssh: false,
                            resume: None,
                            scrollback_file: None,
                        },
                        SavedPane {
                            original_pane_id: "%2".into(),
                            index: 1,
                            active: true,
                            cwd: missing_cwd.display().to_string(),
                            command: "zsh".into(),
                            title: String::new(),
                            width: 79,
                            height: 24,
                            is_ssh: false,
                            resume: None,
                            scrollback_file: None,
                        },
                        SavedPane {
                            original_pane_id: "%3".into(),
                            index: 2,
                            active: false,
                            cwd: dir.display().to_string(),
                            command: "zsh".into(),
                            title: String::new(),
                            width: 79,
                            height: 23,
                            is_ssh: false,
                            resume: None,
                            scrollback_file: None,
                        },
                    ],
                }],
            }],
        };

        let spawn = sparkmux_core::gui_spawn_env();
        let cfg = Config {
            socket_name: Some(sock.clone()),
            ..Config::default()
        };
        let report =
            restore_workspace(&client, &dir, &ws, &spawn, &cfg, &RestoreOptions::default())
                .expect("restore nested");
        assert_eq!(report.sessions_restored, 1);
        assert_eq!(report.windows_restored, 1);
        assert_eq!(report.panes_restored, 3);
        assert!(
            report.warnings.iter().any(|w| w.contains("cwd missing")),
            "expected warning for missing cwd fallback"
        );
        let snap = client.snapshot().expect("snapshot after nested restore");
        assert_eq!(snap.sessions[0].windows[0].panes.len(), 3);

        let _ = client.kill_server();
        let _ = fs::remove_dir_all(&dir);
    }
}
