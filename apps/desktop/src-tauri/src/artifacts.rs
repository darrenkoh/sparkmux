//! Read-only view of a Grok Build, Claude Code, Antigravity, or Factory Droid transcript.
//!
//! The pane keeps its own `%output` stream. This module never writes to tmux
//! or to a CLI's files. It only opens a transcript under the user's home
//! directory, and only when the focused pane is Grok, Claude, Antigravity
//! (`agy`), or Factory (`droid`). tmux reports the real executable name, so a
//! `grok` symlink to `grok-1.0.50` shows up as `grok-1.0.50`. Grok's pane title
//! ends in ` - grok`. Factory sessions live under `~/.factory/sessions/`.
//!
//! One project directory holds every console started there. The pane's process
//! picks its own file: Grok lists `session_id`, `pid`, and `cwd` in
//! `~/.grok/active_sessions.json`. Claude Code writes `sessionId`, `pid`, and
//! `cwd` in `~/.claude/sessions/<pid>.json`. Antigravity's active conversation
//! for a workspace is the id in `~/.gemini/antigravity-cli/cache/last_conversations.json`.
//! A title match and an open transcript file are the fallbacks. Several
//! transcripts are never merged into one feed. The editor store under
//! `~/.gemini/antigravity` is not this CLI transcript.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

const MAX_TAIL: u64 = 64 * 1024 * 1024;
/// Antigravity holds the human session's presence lock on a high fd after it
/// opens a conversation database per subagent. A short scan misses that lock
/// and Stats follows whichever child file was written last.
const MAX_OPEN_PATHS: usize = 1024;
const MAX_ENTRIES: usize = 10_000;
const ASSISTANT_CAP: usize = 12_000;
const USER_CAP: usize = 12_000;
const REASON_CAP: usize = 12_000;
const RESULT_CAP: usize = 12_000;
const ARG_CAP: usize = 12_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CliKind {
    Grok,
    Claude,
    Antigravity,
    Factory,
}

impl CliKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Grok => "grok",
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
            Self::Factory => "factory",
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ArtifactEntry {
    pub id: String,
    pub offset: u64,
    pub kind: String,
    pub label: String,
    pub body: String,
    /// Model name copied from the transcript record. Empty when the record has none.
    pub model: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ArtifactFeed {
    pub cli: Option<String>,
    pub transcript_path: Option<String>,
    pub file_len: u64,
    pub entries: Vec<ArtifactEntry>,
    pub error: Option<String>,
}

impl ArtifactFeed {
    fn none() -> Self {
        Self {
            cli: None,
            transcript_path: None,
            file_len: 0,
            entries: Vec::new(),
            error: None,
        }
    }

    fn unmatched(kind: CliKind) -> Self {
        Self {
            cli: Some(kind.as_str().to_string()),
            transcript_path: None,
            file_len: 0,
            entries: Vec::new(),
            error: None,
        }
    }
}

#[derive(Clone, Default)]
pub struct TranscriptRoots {
    pub grok_sessions: PathBuf,
    pub claude_projects: PathBuf,
    /// `~/.grok/active_sessions.json`. One Grok process can list several
    /// sessions, including worktree agents whose cwd is not the pane cwd.
    pub grok_active_sessions: PathBuf,
    /// `~/.gemini/antigravity-cli`. Transcripts live under `brain/<id>/`.
    pub agy_root: PathBuf,
    /// `~/.factory/sessions`. One `<uuid>.jsonl` beside `<uuid>.settings.json`.
    pub factory_sessions: PathBuf,
}

pub(crate) fn default_roots() -> TranscriptRoots {
    match directories::UserDirs::new() {
        Some(dirs) => {
            let home = dirs.home_dir();
            TranscriptRoots {
                grok_sessions: home.join(".grok").join("sessions"),
                claude_projects: home.join(".claude").join("projects"),
                grok_active_sessions: home.join(".grok").join("active_sessions.json"),
                agy_root: home.join(".gemini").join("antigravity-cli"),
                factory_sessions: home.join(".factory").join("sessions"),
            }
        }
        None => TranscriptRoots {
            grok_sessions: PathBuf::new(),
            claude_projects: PathBuf::new(),
            grok_active_sessions: PathBuf::new(),
            agy_root: PathBuf::new(),
            factory_sessions: PathBuf::new(),
        },
    }
}

#[tauri::command]
pub async fn pane_artifacts(
    command: String,
    cwd: String,
    title: String,
    pid: u32,
) -> Result<ArtifactFeed, String> {
    tokio::task::spawn_blocking(move || {
        if crate::ssh_bind::ssh_foreground(&command) {
            let _ = crate::ssh_bind::remote_roots(pid);
        }
        let roots = default_roots();
        load_artifacts(&command, &cwd, &title, pid, &roots)
    })
    .await
    .map_err(|err| err.to_string())
}

fn remote_transcript_roots(remote: crate::ssh_bind::RemoteRoots) -> TranscriptRoots {
    TranscriptRoots {
        grok_sessions: remote.grok_sessions,
        claude_projects: remote.claude_projects,
        grok_active_sessions: remote.grok_active_sessions,
        agy_root: remote.agy_root,
        factory_sessions: remote.factory_sessions,
    }
}

/// Transcript this pane may follow. `None` means the surfaces stay empty.
/// An `ssh` pane never receives the caller's local roots. A non-zero ssh pid
/// fetches its remote store before the gate. Pid 0 does not fetch.
pub(crate) fn resolve_pane_transcript(
    command: &str,
    cwd: &str,
    title: &str,
    pid: u32,
    local: &TranscriptRoots,
) -> Option<(CliKind, PathBuf, TranscriptRoots)> {
    if crate::ssh_bind::ssh_foreground(command) {
        let _ = crate::ssh_bind::remote_roots(pid);
    }
    match crate::ssh_bind::bind_roots(command, pid) {
        crate::ssh_bind::BindRoots::Empty => None,
        crate::ssh_bind::BindRoots::UseCaller => {
            let family = pane_family(pid);
            let kind = detect_cli(command, title, &family)?;
            let path = select_transcript(kind, cwd, title, &family, local)?;
            Some((kind, path, local.clone()))
        }
        crate::ssh_bind::BindRoots::Remote(remote) => {
            let roots = remote_transcript_roots(remote);
            let (kind, path) = select_remote(cwd, title, &roots)?;
            Some((kind, path, roots))
        }
    }
}

fn select_remote(cwd: &str, title: &str, roots: &TranscriptRoots) -> Option<(CliKind, PathBuf)> {
    if let Some(kind) = detect_cli("", title, &[]) {
        let path = select_transcript(kind, cwd, title, &[], roots)?;
        return Some((kind, path));
    }
    let mut best: Option<(CliKind, PathBuf, std::time::SystemTime)> = None;
    for kind in [
        CliKind::Grok,
        CliKind::Claude,
        CliKind::Antigravity,
        CliKind::Factory,
    ] {
        let Some(path) = select_transcript(kind, cwd, title, &[], roots) else {
            continue;
        };
        let modified = std::fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        let replace = best
            .as_ref()
            .is_none_or(|(_, _, previous)| modified >= *previous);
        if replace {
            best = Some((kind, path, modified));
        }
    }
    best.map(|(kind, path, _)| (kind, path))
}

pub fn load_artifacts(
    command: &str,
    cwd: &str,
    title: &str,
    pid: u32,
    roots: &TranscriptRoots,
) -> ArtifactFeed {
    match crate::ssh_bind::bind_roots(command, pid) {
        crate::ssh_bind::BindRoots::Empty => ArtifactFeed::none(),
        crate::ssh_bind::BindRoots::UseCaller => {
            load_for_family(command, cwd, title, &pane_family(pid), roots)
        }
        crate::ssh_bind::BindRoots::Remote(remote) => {
            let remote_roots = TranscriptRoots {
                grok_sessions: remote.grok_sessions,
                claude_projects: remote.claude_projects,
                grok_active_sessions: remote.grok_active_sessions,
                agy_root: remote.agy_root,
                factory_sessions: remote.factory_sessions,
            };
            load_remote(cwd, title, &remote_roots)
        }
    }
}

/// Remote store only. A title that names a CLI selects that CLI. Otherwise
/// the newest transcript under the remote roots for this cwd wins. The local
/// home is not consulted.
fn load_remote(cwd: &str, title: &str, roots: &TranscriptRoots) -> ArtifactFeed {
    let Some((kind, path)) = select_remote(cwd, title, roots) else {
        return ArtifactFeed::none();
    };
    match read_transcript(kind, &path, MAX_TAIL) {
        Ok((file_len, entries)) => ArtifactFeed {
            cli: Some(kind.as_str().to_string()),
            transcript_path: Some(path.to_string_lossy().into_owned()),
            file_len,
            entries,
            error: None,
        },
        Err(_) => ArtifactFeed::none(),
    }
}

fn load_for_family(
    command: &str,
    cwd: &str,
    title: &str,
    family: &[(u32, u8)],
    roots: &TranscriptRoots,
) -> ArtifactFeed {
    // tmux reports the foreground executable's real file name (`grok-1.0.50`),
    // which differs from argv0 (`grok`). The pane title stays a status line
    // ending in ` - grok`, `Claude Code`, or Antigravity while the shell is
    let Some(kind) = detect_cli(command, title, family) else {
        return ArtifactFeed::none();
    };
    let Some(path) = select_transcript(kind, cwd, title, family, roots) else {
        return ArtifactFeed::unmatched(kind);
    };
    match read_transcript(kind, &path, MAX_TAIL) {
        Ok((file_len, entries)) => ArtifactFeed {
            cli: Some(kind.as_str().to_string()),
            transcript_path: Some(path.to_string_lossy().into_owned()),
            file_len,
            entries,
            error: None,
        },
        Err(_) => ArtifactFeed {
            cli: Some(kind.as_str().to_string()),
            transcript_path: Some(path.to_string_lossy().into_owned()),
            file_len: 0,
            entries: Vec::new(),
            error: Some("Could not read the transcript.".into()),
        },
    }
}

/// Read-only agent session discovery for workspace snapshot persistence.
///
/// Never mutates CLI directories and strictly enforces the SSH jail: an `ssh`
/// foreground pane never binds local `~/.claude`, `~/.grok`, `~/.gemini`, or
/// `~/.factory` trees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedAgentSession {
    pub cli: String,
    pub session_id: String,
    pub argv: Vec<String>,
}

pub(crate) fn resolve_pane_agent_session(
    command: &str,
    cwd: &str,
    title: &str,
    pid: u32,
    roots: &TranscriptRoots,
) -> Option<ResolvedAgentSession> {
    if crate::ssh_bind::ssh_foreground(command) {
        return None;
    }
    let family = pane_family(pid);
    let kind = detect_cli(command, title, &family)?;
    let session_id = match kind {
        CliKind::Claude => claude_family_session(&family, cwd, roots)
            .map(|s| s.session_id)
            .or_else(|| {
                select_claude(cwd, title, &family, roots).and_then(|path| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .filter(|id| safe_component(id))
                        .map(ToString::to_string)
                })
            }),
        CliKind::Grok => grok_active_transcript(kind, cwd, title, &family, roots)
            .or_else(|| select_transcript(kind, cwd, title, &family, roots))
            .and_then(|path| {
                path.parent()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .filter(|id| safe_component(id))
                    .map(ToString::to_string)
            }),
        CliKind::Antigravity => {
            let active = agy_active_session_ids(&family, &roots.agy_root);
            if active.len() == 1 {
                active.into_iter().next()
            } else {
                select_agy(cwd, &family, roots).and_then(|path| {
                    // <agy_root>/brain/<id>/.system_generated/logs/transcript.jsonl
                    path.ancestors()
                        .nth(3)
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .filter(|id| safe_component(id))
                        .map(ToString::to_string)
                })
            }
        }
        CliKind::Factory => select_factory(cwd, title, &family, roots).and_then(|path| {
            read_factory_start(&path, 64 * 1024)
                .map(|start| start.id)
                .filter(|id| safe_component(id))
                .or_else(|| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .filter(|id| safe_component(id))
                        .map(ToString::to_string)
                })
        }),
    }?;

    let (cli, bin) = match kind {
        CliKind::Claude => ("claude", "claude"),
        CliKind::Grok => ("grok", "grok"),
        CliKind::Antigravity => ("agy", "agy"),
        CliKind::Factory => ("droid", "droid"),
    };
    Some(ResolvedAgentSession {
        cli: cli.to_string(),
        argv: vec![bin.to_string(), "--resume".to_string(), session_id.clone()],
        session_id,
    })
}

pub(crate) fn cli_kind(value: &str) -> Option<CliKind> {
    let lower_val = value.to_ascii_lowercase();
    if lower_val.contains("/claude/")
        || lower_val.contains("/.claude/")
        || lower_val.contains("\\claude\\")
        || lower_val.contains("\\.claude\\")
        || lower_val.contains("claude-code")
    {
        return Some(CliKind::Claude);
    }
    if lower_val.contains("/.grok/") || lower_val.contains("/grok/") {
        return Some(CliKind::Grok);
    }
    if lower_val.contains("/.gemini/antigravity-cli/") {
        return Some(CliKind::Antigravity);
    }
    if lower_val.contains("/.factory/") || lower_val.contains("\\.factory\\") {
        return Some(CliKind::Factory);
    }
    let base = value.rsplit(['/', '\\']).next().unwrap_or(value).trim();
    let name = base.strip_prefix('-').unwrap_or(base);
    let name = name.strip_suffix(".exe").unwrap_or(name);
    let name = name.to_ascii_lowercase();
    named_cli(&name).or_else(|| titled_cli(&name))
}

fn named_cli(name: &str) -> Option<CliKind> {
    if name == "grok" || name.starts_with("grok ") || versioned_bin(name, "grok") {
        return Some(CliKind::Grok);
    }
    if name == "claude"
        || name.starts_with("claude ")
        || name == "claude-code"
        || name.starts_with("claude-code ")
        || name.starts_with("claude-code-")
        || versioned_bin(name, "claude")
        || versioned_bin(name, "claude-code")
    {
        return Some(CliKind::Claude);
    }
    if name == "agy" || name.starts_with("agy ") || versioned_bin(name, "agy") {
        return Some(CliKind::Antigravity);
    }
    if name == "droid"
        || name.starts_with("droid ")
        || versioned_bin(name, "droid")
        || name == "factory"
        || name.starts_with("factory ")
    {
        return Some(CliKind::Factory);
    }
    None
}

/// `grok-1.0.50` and `grok-1.0.41-macos-aarch64`. The text after `grok-` starts with a digit.
fn versioned_bin(name: &str, cli: &str) -> bool {
    let Some(rest) = name.strip_prefix(cli) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix('-') else {
        return false;
    };
    rest.starts_with(|ch: char| ch.is_ascii_digit())
}

/// Grok sets the pane title to `<status> - grok`. Claude uses `Claude Code` or
/// `✳ Claude Code` (with unicode symbol/spinner prefix), or provider/platform title.
/// Antigravity titles name the product or the `agy` binary. A hyphenated
/// command such as `agy-extra` is not a title match; versioned `agy-1.2`
/// is handled by [`versioned_bin`].
fn titled_cli(name: &str) -> Option<CliKind> {
    let last = name.rsplit(" - ").next().unwrap_or(name).trim();
    let clean_last = last
        .trim_start_matches(|ch: char| !ch.is_alphanumeric() && !ch.is_whitespace())
        .trim();
    let first = name.split(" - ").next().unwrap_or(name).trim();
    let clean_first = first
        .trim_start_matches(|ch: char| !ch.is_alphanumeric() && !ch.is_whitespace())
        .trim();
    match clean_last {
        "grok" => return Some(CliKind::Grok),
        "claude" | "claude code" => return Some(CliKind::Claude),
        "agy" | "antigravity" => return Some(CliKind::Antigravity),
        "droid" | "factory" | "factory droid" => return Some(CliKind::Factory),
        _ => {}
    }
    match clean_first {
        "grok" => return Some(CliKind::Grok),
        "claude" | "claude code" => return Some(CliKind::Claude),
        "agy" | "antigravity" => return Some(CliKind::Antigravity),
        "droid" | "factory" | "factory droid" => return Some(CliKind::Factory),
        _ => {}
    }
    if name.contains("claude code") || name.contains("claude-code") {
        return Some(CliKind::Claude);
    }
    if name.contains("claude") && (name.contains("bedrock") || name.contains("amazon")) {
        return Some(CliKind::Claude);
    }
    if name.contains("antigravity") || name.split_whitespace().any(|part| part == "agy") {
        return Some(CliKind::Antigravity);
    }
    if name.contains("factory droid") || name.split_whitespace().any(|part| part == "droid") {
        return Some(CliKind::Factory);
    }
    let trimmed = name.trim_start();
    if (trimmed.starts_with('✳') || trimmed.starts_with('◐') || trimmed.starts_with('◑'))
        && !trimmed.ends_with(" - grok")
    {
        return Some(CliKind::Claude);
    }
    None
}

fn normalize_cwd(cwd: &str) -> Option<PathBuf> {
    let path = Path::new(cwd.trim());
    if !path.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(_) => return None,
            Component::RootDir => {
                out.clear();
                out.push("/");
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if out.components().count() > 1 {
                    out.pop();
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    if out.is_absolute() {
        Some(out)
    } else {
        None
    }
}

fn safe_component(name: &str) -> bool {
    !name.is_empty() && !name.contains('/') && !name.contains('\\') && name != "." && name != ".."
}

pub(crate) fn encode_grok_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = text.trim_end_matches('/');
    percent_encode(text)
}

fn encode_claude_path(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    let rest = text.trim_end_matches('/').strip_prefix('/')?;
    if rest.is_empty() {
        return None;
    }
    Some(format!("-{}", rest.replace('/', "-")))
}

fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

struct ActiveSession {
    session_id: String,
    pid: u32,
    cwd: String,
    opened_at: String,
}

struct ClaudeActiveSession {
    pid: u32,
    session_id: String,
    cwd: String,
    updated_at: u64,
    started_at: u64,
}

/// The pane pid, then its descendants, each with a depth from the pane.
/// Depth 0 is the pane process itself. A shell's Grok child is depth 1.
pub(crate) fn pane_family(root: u32) -> Vec<(u32, u8)> {
    if root == 0 {
        return Vec::new();
    }
    let mut out = vec![(root, 0u8)];
    let mut frontier = vec![root];
    for depth in 1..=6u8 {
        if frontier.is_empty() || out.len() >= 64 {
            break;
        }
        let mut next = Vec::new();
        for pid in frontier {
            for child in child_pids(pid) {
                if out.len() >= 64 {
                    break;
                }
                if out.iter().any(|(id, _)| *id == child) {
                    continue;
                }
                out.push((child, depth));
                next.push(child);
            }
        }
        frontier = next;
    }
    out
}

pub(crate) fn select_transcript(
    kind: CliKind,
    cwd: &str,
    title: &str,
    family: &[(u32, u8)],
    roots: &TranscriptRoots,
) -> Option<PathBuf> {
    if kind == CliKind::Antigravity {
        return select_agy(cwd, family, roots);
    }
    if kind == CliKind::Claude {
        return select_claude(cwd, title, family, roots);
    }
    if kind == CliKind::Factory {
        return select_factory(cwd, title, family, roots);
    }
    if let Some(path) = grok_active_transcript(kind, cwd, title, family, roots) {
        return Some(path);
    }
    let found = transcripts_for_cwd(kind, cwd, roots);
    if let Some(path) = match_title(kind, &found, title) {
        return Some(path);
    }
    if found.len() == 1 {
        return found.into_iter().next();
    }
    if let Some(path) = open_transcript(kind, family, title, roots) {
        return Some(path);
    }
    None
}

/// The pane's active Claude Code transcript, jailed to `roots.claude_projects`.
///
/// Each interactive Claude Code process writes `~/.claude/sessions/<pid>.json`
/// with its current `sessionId` and `cwd`, updating `sessionId` in place on
/// `/new`, `/clear`, or `/resume`. When a process in `family` owns a session
/// record, that `sessionId` is authoritative: if its `<sessionId>.jsonl` has
/// not been created on disk yet (e.g. right after `/new` or fresh launch),
/// this returns `None` rather than falling back to another tab's transcript.
fn select_claude(
    cwd: &str,
    title: &str,
    family: &[(u32, u8)],
    roots: &TranscriptRoots,
) -> Option<PathBuf> {
    if let Some(session) = claude_family_session(family, cwd, roots) {
        return claude_session_transcript(&session, cwd, roots);
    }
    if let Some(path) = open_transcript(CliKind::Claude, family, title, roots) {
        return Some(path);
    }
    let found = transcripts_for_cwd(CliKind::Claude, cwd, roots);
    if found.is_empty() {
        return None;
    }
    let held = claude_sessions_held_by_others(family, roots);
    let available: Vec<PathBuf> = found
        .into_iter()
        .filter(|path| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .is_none_or(|id| !held.contains(id))
        })
        .collect();
    if family.is_empty() {
        if available.len() == 1 {
            return available.into_iter().next();
        }
        return None;
    }
    claude_active_transcript(&available)
}

/// Factory Droid has no PID session file. An open transcript wins, then a pane
/// title of at least 12 characters, then worker and child sessions drop out,
/// then the newest remaining file.
fn select_factory(
    cwd: &str,
    title: &str,
    family: &[(u32, u8)],
    roots: &TranscriptRoots,
) -> Option<PathBuf> {
    if let Some(path) = open_transcript(CliKind::Factory, family, title, roots) {
        return Some(path);
    }
    let found = transcripts_for_cwd(CliKind::Factory, cwd, roots);
    if found.is_empty() {
        return None;
    }
    if let Some(path) = match_factory_title(&found, title) {
        return Some(path);
    }
    let available = filter_factory_workers(&found);
    claude_active_transcript(&available)
}

struct FactoryStart {
    id: String,
    parent: String,
    worker: bool,
    title: String,
    session_title: String,
    cwd: String,
}

fn read_factory_start(path: &Path, cap: u64) -> Option<FactoryStart> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file.take(cap));
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let value: Value = serde_json::from_str(line.trim_end_matches(['\n', '\r'])).ok()?;
    let obj = value.as_object()?;
    if obj.get("type").and_then(Value::as_str) != Some("session_start") {
        return None;
    }
    let text = |key: &str| {
        obj.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    Some(FactoryStart {
        id: text("id"),
        parent: text("parent"),
        worker: obj.get("decompSessionType").and_then(Value::as_str) == Some("worker"),
        title: text("title"),
        session_title: text("sessionTitle"),
        cwd: text("cwd"),
    })
}

fn match_factory_title(paths: &[PathBuf], title: &str) -> Option<PathBuf> {
    let hay = title.to_ascii_lowercase();
    if hay.trim().is_empty() {
        return None;
    }
    let mut best: Option<(usize, &Path)> = None;
    for path in paths {
        let Some(head) = read_factory_start(path, 16 * 1024) else {
            continue;
        };
        for needle_src in [&head.title, &head.session_title] {
            let needle = needle_src.trim().to_ascii_lowercase();
            let len = needle.chars().count();
            if len < 12 || !hay.contains(&needle) {
                continue;
            }
            let replace = match best {
                None => true,
                Some((prev, _)) => len > prev,
            };
            if replace {
                best = Some((len, path));
            }
        }
    }
    best.map(|(_, path)| path.to_path_buf())
}

/// Drop worker sessions and children whose `parent` is another candidate.
/// If that would leave nothing, keep the unfiltered set.
fn filter_factory_workers(found: &[PathBuf]) -> Vec<PathBuf> {
    let mut ids = HashSet::new();
    let mut heads = Vec::with_capacity(found.len());
    for path in found {
        if let Some(stem) = path.file_stem().and_then(|name| name.to_str()) {
            if !stem.is_empty() {
                ids.insert(stem.to_string());
            }
        }
        let head = read_factory_start(path, 16 * 1024);
        if let Some(head) = &head {
            if !head.id.is_empty() {
                ids.insert(head.id.clone());
            }
        }
        heads.push(head);
    }
    let mut keep = Vec::new();
    for (path, head) in found.iter().zip(heads.iter()) {
        let Some(head) = head else {
            keep.push(path.clone());
            continue;
        };
        let child = !head.parent.is_empty() && head.parent != head.id && ids.contains(&head.parent);
        if head.worker || child {
            continue;
        }
        keep.push(path.clone());
    }
    if keep.is_empty() {
        found.to_vec()
    } else {
        keep
    }
}

/// Top-level `<uuid>.jsonl` files used when Droid had no project cwd.
fn factory_flat_fallback(cwd: &Path, jail: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(jail) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        if out.len() >= 64 {
            break;
        }
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_jsonl = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext == "jsonl");
        if !is_jsonl {
            continue;
        }
        let Some(head) = read_factory_start(&path, 16 * 1024) else {
            continue;
        };
        let Some(file_cwd) = normalize_cwd(&head.cwd) else {
            continue;
        };
        if file_cwd != *cwd {
            continue;
        }
        if let Some(canon) = under_jail(jail, &path) {
            out.push(canon);
        }
    }
    out
}

fn claude_active_transcript(found: &[PathBuf]) -> Option<PathBuf> {
    found
        .iter()
        .max_by_key(|path| std::fs::metadata(path).and_then(|m| m.modified()).ok())
        .cloned()
}

fn claude_sessions_dir(roots: &TranscriptRoots) -> Option<PathBuf> {
    if roots.claude_projects.as_os_str().is_empty() {
        return None;
    }
    Some(roots.claude_projects.parent()?.join("sessions"))
}

fn read_claude_session_file(path: &Path) -> Option<ClaudeActiveSession> {
    let file = File::open(path).ok()?;
    let value: Value = serde_json::from_reader(file.take(64 * 1024)).ok()?;
    let obj = value.as_object()?;
    let session_id = obj.get("sessionId").and_then(Value::as_str)?.trim();
    if !safe_component(session_id) {
        return None;
    }
    let pid = match obj.get("pid").and_then(Value::as_u64) {
        Some(p) if p > 0 && p <= u64::from(u32::MAX) => p as u32,
        None => path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|&p| p > 0)?,
        _ => return None,
    };
    let cwd = obj
        .get("cwd")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let updated_at = obj.get("updatedAt").and_then(Value::as_u64).unwrap_or(0);
    let started_at = obj.get("startedAt").and_then(Value::as_u64).unwrap_or(0);
    Some(ClaudeActiveSession {
        pid,
        session_id: session_id.to_string(),
        cwd,
        updated_at,
        started_at,
    })
}

fn claude_family_session(
    family: &[(u32, u8)],
    pane_cwd: &str,
    roots: &TranscriptRoots,
) -> Option<ClaudeActiveSession> {
    if family.is_empty() {
        return None;
    }
    let sessions_dir = claude_sessions_dir(roots)?;
    let pane_norm = normalize_cwd(pane_cwd);
    let mut best: Option<(u8, bool, u64, ClaudeActiveSession)> = None;
    for (pid, depth) in family {
        if *pid == 0 {
            continue;
        }
        let path = sessions_dir.join(format!("{pid}.json"));
        let Some(session) = read_claude_session_file(&path) else {
            continue;
        };
        if session.pid != *pid {
            continue;
        }
        let same_cwd = pane_norm
            .as_ref()
            .is_some_and(|cwd| normalize_cwd(&session.cwd).as_ref() == Some(cwd));
        let stamp = session.updated_at.max(session.started_at);
        let replace = match &best {
            None => true,
            Some((prev_depth, prev_cwd, prev_stamp, prev_sess)) => {
                *depth < *prev_depth
                    || (*depth == *prev_depth && same_cwd && !*prev_cwd)
                    || (*depth == *prev_depth
                        && same_cwd == *prev_cwd
                        && (stamp, session.session_id.as_str())
                            > (*prev_stamp, prev_sess.session_id.as_str()))
            }
        };
        if replace {
            best = Some((*depth, same_cwd, stamp, session));
        }
    }
    best.map(|(_, _, _, session)| session)
}

fn claude_session_transcript(
    session: &ClaudeActiveSession,
    pane_cwd: &str,
    roots: &TranscriptRoots,
) -> Option<PathBuf> {
    if !safe_component(&session.session_id) || roots.claude_projects.as_os_str().is_empty() {
        return None;
    }
    let file_name = format!("{}.jsonl", session.session_id);
    for raw_cwd in [session.cwd.as_str(), pane_cwd] {
        if let Some(found) =
            claude_transcript_in_cwd_chain(raw_cwd, &file_name, &roots.claude_projects)
        {
            return Some(found);
        }
        if let Ok(canon_cwd) = Path::new(raw_cwd.trim()).canonicalize() {
            if let Some(canon_str) = canon_cwd.to_str() {
                if canon_str != raw_cwd.trim() {
                    if let Some(found) = claude_transcript_in_cwd_chain(
                        canon_str,
                        &file_name,
                        &roots.claude_projects,
                    ) {
                        return Some(found);
                    }
                }
            }
        }
    }
    None
}

fn claude_transcript_in_cwd_chain(cwd: &str, file_name: &str, jail: &Path) -> Option<PathBuf> {
    let mut path = normalize_cwd(cwd)?;
    for _ in 0..8 {
        let name = encode_claude_path(&path)?;
        if safe_component(&name) {
            let candidate = jail.join(&name).join(file_name);
            if let Some(canon) = under_jail(jail, &candidate) {
                return Some(canon);
            }
        }
        if !path.pop() {
            break;
        }
    }
    None
}

fn claude_sessions_held_by_others(
    family: &[(u32, u8)],
    roots: &TranscriptRoots,
) -> HashSet<String> {
    if family.is_empty() {
        return HashSet::new();
    }
    let Some(sessions_dir) = claude_sessions_dir(roots) else {
        return HashSet::new();
    };
    let Ok(entries) = std::fs::read_dir(&sessions_dir) else {
        return HashSet::new();
    };
    let mut held = HashSet::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(session) = read_claude_session_file(&path) else {
            continue;
        };
        if family.iter().any(|(pid, _)| *pid == session.pid) {
            continue;
        }
        if pid_is_alive(session.pid) {
            held.insert(session.session_id);
        }
    }
    held
}

#[cfg(unix)]
fn pid_is_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    unsafe { kill(pid as i32, 0) == 0 }
}

#[cfg(not(unix))]
fn pid_is_alive(_pid: u32) -> bool {
    false
}

/// The workspace's active Antigravity conversation, jailed to the CLI store.
///
/// `last_conversations.json` maps a workspace path to one conversation id.
/// An array value means several conversations share the project; the open
/// transcript is the tie-break, and anything still ambiguous stays unread.
/// A nearer directory wins over a parent, so another workspace cannot leak in.
/// A subagent's conversation database is not a second human session. The
/// presence lock stays on the conversation the person started.
fn select_agy(cwd: &str, family: &[(u32, u8)], roots: &TranscriptRoots) -> Option<PathBuf> {
    let active_ids = agy_active_session_ids(family, &roots.agy_root);
    if !active_ids.is_empty() {
        let mut transcripts = Vec::new();
        for id in &active_ids {
            if let Some(path) = agy_transcript(&roots.agy_root, id) {
                if !transcripts.contains(&path) {
                    transcripts.push(path);
                }
            }
        }
        if transcripts.len() == 1 {
            return transcripts.into_iter().next();
        }
        if transcripts.len() > 1 {
            if let Some(parent) = agy_parent_transcript(&transcripts) {
                return Some(parent);
            }
            return transcripts
                .into_iter()
                .max_by_key(|path| std::fs::metadata(path).and_then(|m| m.modified()).ok());
        }
        // The process has an active session (e.g. after `/new` or fresh launch),
        // but its transcript.jsonl has not been written yet.
        return None;
    }

    let open = opened_transcripts(CliKind::Antigravity, family, &roots.agy_root);
    if open.len() == 1 {
        return open.into_iter().next();
    }
    let found = agy_for_cwd(cwd, roots);
    if !open.is_empty() {
        let hits: Vec<PathBuf> = open
            .iter()
            .filter(|path| found.contains(path))
            .cloned()
            .collect();
        if hits.len() == 1 {
            return hits.into_iter().next();
        }
        let pool = if !hits.is_empty() { hits } else { open };
        return pool
            .into_iter()
            .max_by_key(|path| std::fs::metadata(path).and_then(|m| m.modified()).ok());
    }
    let held = agy_locks_held_by_others(family, &roots.agy_root);
    let available: Vec<PathBuf> = found
        .into_iter()
        .filter(|path| !held.contains(path))
        .collect();
    if available.len() == 1 {
        return available.into_iter().next();
    }
    if available.len() > 1 {
        return available
            .into_iter()
            .max_by_key(|path| std::fs::metadata(path).and_then(|m| m.modified()).ok());
    }
    None
}

/// The conversation that spawned the others in `paths`. Subagent transcripts
/// are newer while they run, so a newest-file pick follows a child and Stats
/// never sees the parent's `invoke_subagent` line.
fn agy_parent_transcript(paths: &[PathBuf]) -> Option<PathBuf> {
    if paths.len() < 2 {
        return None;
    }
    let mut ids = Vec::with_capacity(paths.len());
    for path in paths {
        ids.push(agy_conversation_id(path)?);
    }
    let mut referenced = HashSet::new();
    for (path, id) in paths.iter().zip(ids.iter()) {
        for other in spawned_ids_in(path, &ids, id) {
            referenced.insert(other);
        }
    }
    let mut parents: Vec<PathBuf> = paths
        .iter()
        .zip(ids.iter())
        .filter(|(_, id)| !referenced.contains(*id))
        .map(|(path, _)| path.clone())
        .collect();
    if parents.len() == 1 {
        parents.pop()
    } else {
        None
    }
}

fn agy_conversation_id(path: &Path) -> Option<String> {
    let id = path.parent()?.parent()?.parent()?.file_name()?.to_str()?;
    safe_component(id).then(|| id.to_string())
}

/// Other conversation ids this transcript names in a spawn result.
fn spawned_ids_in(path: &Path, candidates: &[String], self_id: &str) -> Vec<String> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    if file.take(8 * 1024 * 1024).read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    if !text.contains("invoke_subagent") {
        return Vec::new();
    }
    candidates
        .iter()
        .filter(|id| id.as_str() != self_id && spawn_result_names(&text, id))
        .cloned()
        .collect()
}

fn spawn_result_names(text: &str, id: &str) -> bool {
    let bytes = text.as_bytes();
    let needle = b"conversationId";
    let want = id.as_bytes();
    if want.is_empty() {
        return false;
    }
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let start = i + needle.len();
            let end = (start + 96).min(bytes.len());
            if bytes[start..end]
                .windows(want.len())
                .any(|window| window == want)
            {
                return true;
            }
            i = start;
        } else {
            i += 1;
        }
    }
    false
}

/// Session IDs actively held open by `family` via `presence/<id>.lock` or
/// `conversations/<id>.db`. Unlike `brain/<id>` directory watchers (which remain
/// open across `/new`), `agy` closes the previous `.lock` and `.db` and opens
/// the new session's `.lock` when switching or starting `/new`.
/// Subagent conversations keep a database open beside that lock. The lock is
/// the human session; the databases alone are not.
fn agy_active_session_ids(family: &[(u32, u8)], jail: &Path) -> Vec<String> {
    if family.is_empty() || jail.as_os_str().is_empty() {
        return Vec::new();
    }
    let mut lock_ids = Vec::new();
    let mut db_ids = Vec::new();
    for (pid, _) in family {
        for path in open_paths(*pid) {
            let Some(parent_name) = path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
            else {
                continue;
            };
            if parent_name == "presence"
                && path.extension().and_then(|e| e.to_str()) == Some("lock")
                && under_jail(jail, &path).is_some()
            {
                if let Some(id) = path.file_stem().and_then(|s| s.to_str()) {
                    if safe_component(id) && !lock_ids.iter().any(|existing| existing == id) {
                        lock_ids.push(id.to_string());
                    }
                }
            } else if parent_name == "conversations" && under_jail(jail, &path).is_some() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if let Some(id) = name
                        .strip_suffix(".db")
                        .or_else(|| name.strip_suffix(".db-wal"))
                        .or_else(|| name.strip_suffix(".db-shm"))
                    {
                        if safe_component(id) && !db_ids.iter().any(|existing| existing == id) {
                            db_ids.push(id.to_string());
                        }
                    }
                }
            }
        }
    }
    if !lock_ids.is_empty() {
        lock_ids
    } else {
        db_ids
    }
}

fn agy_locks_held_by_others(family: &[(u32, u8)], root: &Path) -> Vec<PathBuf> {
    if family.is_empty() || root.as_os_str().is_empty() {
        return Vec::new();
    }
    let presence_dir = root.join("presence");
    let Ok(entries) = std::fs::read_dir(&presence_dir) else {
        return Vec::new();
    };
    let mut held = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("lock") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if is_file_flock_held(&path) {
            if let Some(transcript) = agy_transcript(root, id) {
                if !held.contains(&transcript) {
                    held.push(transcript);
                }
            }
        }
    }
    held
}

#[cfg(unix)]
fn is_file_flock_held(path: &Path) -> bool {
    use std::os::unix::io::AsRawFd;
    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;
    const LOCK_UN: i32 = 8;
    unsafe extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    let Ok(file) = File::open(path) else {
        return false;
    };
    let fd = file.as_raw_fd();
    let rc = unsafe { flock(fd, LOCK_EX | LOCK_NB) };
    if rc == 0 {
        unsafe {
            let _ = flock(fd, LOCK_UN);
        }
        false
    } else {
        true
    }
}

#[cfg(not(unix))]
fn is_file_flock_held(_path: &Path) -> bool {
    false
}

fn agy_for_cwd(cwd: &str, roots: &TranscriptRoots) -> Vec<PathBuf> {
    let Some(mut dir) = normalize_cwd(cwd) else {
        return Vec::new();
    };
    if roots.agy_root.as_os_str().is_empty() {
        return Vec::new();
    }
    let index =
        read_last_conversations(&roots.agy_root.join("cache").join("last_conversations.json"));
    for _ in 0..8 {
        if let Some(ids) = index.get(&dir) {
            let mut hits = Vec::new();
            for id in ids {
                if let Some(path) = agy_transcript(&roots.agy_root, id) {
                    if !hits.contains(&path) {
                        hits.push(path);
                    }
                }
            }
            return hits;
        }
        if !dir.pop() {
            break;
        }
    }
    Vec::new()
}

fn agy_transcript(root: &Path, id: &str) -> Option<PathBuf> {
    if !safe_component(id) {
        return None;
    }
    let path = root
        .join("brain")
        .join(id)
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");
    under_jail(root, &path)
}

fn read_last_conversations(path: &Path) -> HashMap<PathBuf, Vec<String>> {
    let Ok(file) = File::open(path) else {
        return HashMap::new();
    };
    let Ok(value) = serde_json::from_reader::<_, Value>(file.take(1024 * 1024)) else {
        return HashMap::new();
    };
    let Some(obj) = value.as_object() else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for (key, val) in obj {
        let Some(workspace) = workspace_key(key) else {
            continue;
        };
        let ids = conversation_ids(val);
        if !ids.is_empty() {
            out.insert(workspace, ids);
        }
    }
    out
}

fn conversation_ids(value: &Value) -> Vec<String> {
    let mut out = Vec::new();
    match value {
        Value::String(id) => {
            if let Some(id) = clean_conversation_id(id) {
                out.push(id);
            }
        }
        Value::Array(items) => {
            for item in items {
                if let Some(id) = item.as_str().and_then(clean_conversation_id) {
                    if !out.contains(&id) {
                        out.push(id);
                    }
                }
            }
        }
        _ => {}
    }
    out
}

fn clean_conversation_id(id: &str) -> Option<String> {
    let id = id.trim();
    if safe_component(id) {
        Some(id.to_string())
    } else {
        None
    }
}

/// `last_conversations.json` uses absolute paths. Summaries use `file://` URIs.
fn workspace_key(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    let text = text.strip_prefix("file://").unwrap_or(text);
    normalize_cwd(&percent_decode_path(text))
}

fn percent_decode_path(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn grok_active_transcript(
    kind: CliKind,
    pane_cwd: &str,
    title: &str,
    family: &[(u32, u8)],
    roots: &TranscriptRoots,
) -> Option<PathBuf> {
    if kind != CliKind::Grok || family.is_empty() {
        return None;
    }
    let sessions = read_active_sessions(&roots.grok_active_sessions);
    let mut paths = Vec::new();
    for session in &sessions {
        if !family.iter().any(|(pid, _)| *pid == session.pid) {
            continue;
        }
        if let Some(path) = grok_session_transcript(session, roots) {
            paths.push(path);
        }
    }
    // Several rows share one Grok pid. The pane title names the live session.
    // The newest row can be an empty sibling with no `usage.json`.
    if let Some(path) = match_title(kind, &paths, title) {
        return Some(path);
    }
    let best = select_active_session(&sessions, family, pane_cwd, roots)?;
    grok_session_transcript(best, roots)
}

fn grok_session_transcript(session: &ActiveSession, roots: &TranscriptRoots) -> Option<PathBuf> {
    if !safe_component(&session.session_id) {
        return None;
    }
    let cwd = normalize_cwd(&session.cwd)?;
    let path = roots
        .grok_sessions
        .join(encode_grok_path(&cwd))
        .join(&session.session_id)
        .join("chat_history.jsonl");
    under_jail(&roots.grok_sessions, &path)
}

/// Worktree agents share the Grok pid with source-repo rows. The process cwd
/// stays the source repo, so pane-cwd equality would hide the worktree
/// transcript. When the shallowest pid has a worktree row, that row wins.
/// Several worktree rows rank by `summary.json` `last_active_at`, then later
/// `opened_at`, then greater `session_id`. `last_active_at` is activity time,
/// not a TUI focus mark. No worktree row keeps [`best_active`].
fn select_active_session<'a>(
    sessions: &'a [ActiveSession],
    family: &[(u32, u8)],
    pane_cwd: &str,
    roots: &TranscriptRoots,
) -> Option<&'a ActiveSession> {
    let depth = winning_depth(sessions, family)?;
    if let Some(session) = best_worktree(sessions, family, depth, roots) {
        return Some(session);
    }
    best_active(sessions, family, pane_cwd)
}

fn winning_depth(sessions: &[ActiveSession], family: &[(u32, u8)]) -> Option<u8> {
    let mut best: Option<u8> = None;
    for session in sessions {
        let Some((_, depth)) = family.iter().find(|(pid, _)| *pid == session.pid) else {
            continue;
        };
        best = Some(best.map_or(*depth, |prev| prev.min(*depth)));
    }
    best
}

fn best_worktree<'a>(
    sessions: &'a [ActiveSession],
    family: &[(u32, u8)],
    depth: u8,
    roots: &TranscriptRoots,
) -> Option<&'a ActiveSession> {
    let mut best: Option<(bool, String, &str, &str, &ActiveSession)> = None;
    for session in sessions {
        let Some((_, row_depth)) = family.iter().find(|(pid, _)| *pid == session.pid) else {
            continue;
        };
        if *row_depth != depth || !safe_component(&session.session_id) {
            continue;
        }
        let Some(cwd) = normalize_cwd(&session.cwd) else {
            continue;
        };
        if !is_human_worktree_cwd(&cwd) {
            continue;
        }
        let Some(last_active) = worktree_last_active(roots, &cwd, &session.session_id) else {
            continue;
        };
        let has_active = !last_active.is_empty();
        let replace = match &best {
            None => true,
            Some((prev_has, prev_active, prev_opened, prev_id, _)) => {
                (
                    has_active,
                    last_active.as_str(),
                    session.opened_at.as_str(),
                    session.session_id.as_str(),
                ) > (*prev_has, prev_active.as_str(), *prev_opened, *prev_id)
            }
        };
        if replace {
            best = Some((
                has_active,
                last_active,
                session.opened_at.as_str(),
                session.session_id.as_str(),
                session,
            ));
        }
    }
    best.map(|(_, _, _, _, session)| session)
}

/// `…/.grok/worktrees/<repo>/<name>`, where `<name>` is not a subagent checkout.
fn is_human_worktree_cwd(cwd: &Path) -> bool {
    let mut parts = Vec::new();
    for comp in cwd.components() {
        match comp {
            Component::Normal(part) => parts.push(part.to_string_lossy()),
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir | Component::Prefix(_) => return false,
        }
    }
    let n = parts.len();
    if n < 4 {
        return false;
    }
    let name = parts[n - 1].as_ref();
    let repo = parts[n - 2].as_ref();
    parts[n - 4].as_ref() == ".grok"
        && parts[n - 3].as_ref() == "worktrees"
        && !repo.is_empty()
        && !name.is_empty()
        && !name.starts_with("subagent-")
}

/// `Some` when this row is a worktree agent. The string is `last_active_at`,
/// or empty when the summary has not recorded one. `None` means the row stays
/// on the ordinary comparator: a subagent summary, another kind, or a summary
/// that leaves the session jail.
fn worktree_last_active(roots: &TranscriptRoots, cwd: &Path, session_id: &str) -> Option<String> {
    let path = roots
        .grok_sessions
        .join(encode_grok_path(cwd))
        .join(session_id)
        .join("summary.json");
    let Some(jailed) = under_jail(&roots.grok_sessions, &path) else {
        return path.symlink_metadata().is_err().then(String::new);
    };
    let file = File::open(jailed).ok()?;
    let value: Value = serde_json::from_reader(file.take(1024 * 1024)).ok()?;
    let kind = value
        .get("session_kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    // A summary that is present must name this session `worktree`. Subagent
    // checkouts and ordinary kinds stay on the pane-cwd comparator.
    if kind != "worktree" {
        return None;
    }
    let last_active = value
        .get("last_active_at")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    Some(last_active)
}

fn best_active<'a>(
    sessions: &'a [ActiveSession],
    family: &[(u32, u8)],
    pane_cwd: &str,
) -> Option<&'a ActiveSession> {
    let pane_cwd = normalize_cwd(pane_cwd);
    let mut best: Option<(u8, bool, &str, &ActiveSession)> = None;
    for session in sessions {
        let Some((_, depth)) = family.iter().find(|(pid, _)| *pid == session.pid) else {
            continue;
        };
        let same_cwd = pane_cwd
            .as_ref()
            .is_some_and(|cwd| normalize_cwd(&session.cwd).as_ref() == Some(cwd));
        let replace = match best {
            None => true,
            Some((prev_depth, prev_cwd, prev_opened, _)) => {
                *depth < prev_depth
                    || (*depth == prev_depth && same_cwd && !prev_cwd)
                    || (*depth == prev_depth
                        && same_cwd == prev_cwd
                        && session.opened_at.as_str() > prev_opened)
            }
        };
        if replace {
            best = Some((*depth, same_cwd, session.opened_at.as_str(), session));
        }
    }
    best.map(|(_, _, _, session)| session)
}

fn read_active_sessions(path: &Path) -> Vec<ActiveSession> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_reader::<_, Value>(file.take(256 * 1024)) else {
        return Vec::new();
    };
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(id) = item.get("session_id").and_then(Value::as_str) else {
            continue;
        };
        if !safe_component(id) {
            continue;
        }
        let Some(pid) = item.get("pid").and_then(Value::as_u64) else {
            continue;
        };
        if pid == 0 || pid > u64::from(u32::MAX) {
            continue;
        }
        out.push(ActiveSession {
            session_id: id.to_string(),
            pid: pid as u32,
            cwd: item
                .get("cwd")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            opened_at: item
                .get("opened_at")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        });
    }
    out
}

/// Transcripts in the nearest project directory, walking up to eight parents.
/// The first directory that has any session wins, so a parent project does not
/// leak into a nested one.
fn transcripts_for_cwd(kind: CliKind, cwd: &str, roots: &TranscriptRoots) -> Vec<PathBuf> {
    let Some(start) = normalize_cwd(cwd) else {
        return Vec::new();
    };
    let mut path = start.clone();
    let jail = match kind {
        CliKind::Grok => &roots.grok_sessions,
        CliKind::Claude => &roots.claude_projects,
        CliKind::Factory => &roots.factory_sessions,
        CliKind::Antigravity => return Vec::new(),
    };
    if jail.as_os_str().is_empty() {
        return Vec::new();
    }
    for _ in 0..8 {
        let name = match kind {
            CliKind::Grok => encode_grok_path(&path),
            CliKind::Claude | CliKind::Factory => match encode_claude_path(&path) {
                Some(name) => name,
                None => break,
            },
            CliKind::Antigravity => break,
        };
        if safe_component(&name) {
            let found = transcripts_in(kind, &jail.join(&name), jail);
            if !found.is_empty() {
                return found;
            }
        }
        if !path.pop() {
            break;
        }
    }
    if kind == CliKind::Factory {
        return factory_flat_fallback(&start, jail);
    }
    Vec::new()
}

fn transcripts_in(kind: CliKind, dir: &Path, jail: &Path) -> Vec<PathBuf> {
    if !dir.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        if out.len() >= 128 {
            break;
        }
        let candidate = match kind {
            CliKind::Grok => entry.path().join("chat_history.jsonl"),
            CliKind::Antigravity => continue,
            CliKind::Claude | CliKind::Factory => {
                let path = entry.path();
                let is_jsonl = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext == "jsonl");
                if !is_jsonl {
                    continue;
                }
                path
            }
        };
        if let Some(canon) = under_jail(jail, &candidate) {
            out.push(canon);
        }
    }
    out
}

/// Longest `generated_title` that appears in the pane title. Short titles are
/// skipped so a status word like "Thinking" does not bind the wrong session.
fn match_title(kind: CliKind, paths: &[PathBuf], title: &str) -> Option<PathBuf> {
    if kind != CliKind::Grok {
        return None;
    }
    let hay = title.to_ascii_lowercase();
    if hay.trim().is_empty() {
        return None;
    }
    let mut best: Option<(usize, &Path)> = None;
    for path in paths {
        let Some(generated) = generated_title(path) else {
            continue;
        };
        let needle = generated.trim().to_ascii_lowercase();
        let len = needle.chars().count();
        if len < 12 || !hay.contains(&needle) {
            continue;
        }
        let replace = match best {
            None => true,
            Some((prev, _)) => len > prev,
        };
        if replace {
            best = Some((len, path));
        }
    }
    best.map(|(_, path)| path.to_path_buf())
}

fn generated_title(transcript: &Path) -> Option<String> {
    let summary = transcript.parent()?.join("summary.json");
    let file = File::open(summary).ok()?;
    let value: Value = serde_json::from_reader(file.take(64 * 1024)).ok()?;
    let text = value.get("generated_title").and_then(Value::as_str)?.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn open_transcript(
    kind: CliKind,
    family: &[(u32, u8)],
    title: &str,
    roots: &TranscriptRoots,
) -> Option<PathBuf> {
    let jail = match kind {
        CliKind::Grok => &roots.grok_sessions,
        CliKind::Claude => &roots.claude_projects,
        CliKind::Antigravity => &roots.agy_root,
        CliKind::Factory => &roots.factory_sessions,
    };
    let hits = opened_transcripts(kind, family, jail);
    if hits.len() == 1 {
        return hits.into_iter().next();
    }
    if kind == CliKind::Factory {
        return match_factory_title(&hits, title);
    }
    match_title(kind, &hits, title)
}

fn opened_transcripts(kind: CliKind, family: &[(u32, u8)], jail: &Path) -> Vec<PathBuf> {
    if family.is_empty() || jail.as_os_str().is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for (pid, _) in family {
        for path in open_paths(*pid) {
            let Some(transcript) = transcript_from_open(kind, &path, jail) else {
                continue;
            };
            if !hits.contains(&transcript) {
                hits.push(transcript);
            }
            if hits.len() >= 32 {
                return hits;
            }
        }
    }
    hits
}

fn transcript_from_open(kind: CliKind, path: &Path, jail: &Path) -> Option<PathBuf> {
    match kind {
        CliKind::Grok => {
            let name = path.file_name()?.to_str()?;
            if name != "chat_history.jsonl" && name != "events.jsonl" {
                return None;
            }
            under_jail(jail, &path.parent()?.join("chat_history.jsonl"))
        }
        CliKind::Claude => {
            let ext = path.extension()?.to_str()?;
            if ext != "jsonl" {
                return None;
            }
            under_jail(jail, path)
        }
        CliKind::Factory => {
            let ext = path.extension().and_then(|ext| ext.to_str());
            if ext == Some("jsonl") {
                return under_jail(jail, path);
            }
            let name = path.file_name().and_then(|n| n.to_str())?;
            let stem = name.strip_suffix(".settings.json")?;
            if !safe_component(stem) {
                return None;
            }
            let jsonl = path.parent()?.join(format!("{stem}.jsonl"));
            under_jail(jail, &jsonl)
        }
        CliKind::Antigravity => {
            let name = path.file_name()?.to_str()?;
            if name == "transcript.jsonl" || name == "transcript_full.jsonl" {
                return under_jail(jail, &path.parent()?.join("transcript.jsonl"));
            }
            let parent_name = path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str());
            if parent_name == Some("presence")
                && path.extension().and_then(|e| e.to_str()) == Some("lock")
            {
                let id = path.file_stem()?.to_str()?;
                return agy_transcript(jail, id);
            }
            if parent_name == Some("conversations") {
                if let Some(id) = name
                    .strip_suffix(".db")
                    .or_else(|| name.strip_suffix(".db-wal"))
                    .or_else(|| name.strip_suffix(".db-shm"))
                {
                    return agy_transcript(jail, id);
                }
            }
            None
        }
    }
}

fn under_jail(jail: &Path, file: &Path) -> Option<PathBuf> {
    let jail = jail.canonicalize().ok()?;
    let file = file.canonicalize().ok()?;
    if file.starts_with(&jail) {
        Some(file)
    } else {
        None
    }
}

fn child_pids(ppid: u32) -> Vec<u32> {
    #[cfg(target_os = "macos")]
    {
        macos_child_pids(ppid)
    }
    #[cfg(target_os = "linux")]
    {
        linux_child_pids(ppid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = ppid;
        Vec::new()
    }
}

fn open_paths(pid: u32) -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        macos_open_paths(pid)
    }
    #[cfg(target_os = "linux")]
    {
        linux_open_paths(pid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
mod macos_proc {
    use std::path::PathBuf;

    /// `vnode_fdinfowithpath` is 1200 bytes on the macOS 15.4 and 26.5 SDKs.
    /// `proc_pidfdinfo` rejects any other size. The path is a C string at byte 176.
    const VNODE_PATH_SIZE: i32 = 1200;
    const VNODE_PATH_OFFSET: usize = 176;
    const PROC_PIDLISTFDS: i32 = 1;
    const PROC_PIDFDVNODEPATHINFO: i32 = 2;
    const FDTYPE_VNODE: u32 = 1;

    #[link(name = "proc")]
    unsafe extern "C" {
        fn proc_listchildpids(ppid: i32, buffer: *mut std::ffi::c_void, buffersize: i32) -> i32;
        fn proc_pidinfo(
            pid: i32,
            flavor: i32,
            arg: u64,
            buffer: *mut std::ffi::c_void,
            buffersize: i32,
        ) -> i32;
        fn proc_pidfdinfo(
            pid: i32,
            fd: i32,
            flavor: i32,
            buffer: *mut std::ffi::c_void,
            buffersize: i32,
        ) -> i32;
        fn proc_pidpath(pid: i32, buffer: *mut std::ffi::c_void, buffersize: u32) -> i32;
    }

    pub fn pid_path(pid: u32) -> Option<PathBuf> {
        let mut buf = [0u8; 1024];
        let ret = unsafe { proc_pidpath(pid as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if ret <= 0 {
            return None;
        }
        let n = (ret as usize).min(buf.len());
        let text = std::str::from_utf8(&buf[..n]).ok()?;
        let trimmed = text.trim_matches('\0').trim();
        if trimmed.starts_with('/') {
            Some(PathBuf::from(trimmed))
        } else {
            None
        }
    }

    pub fn child_pids(ppid: u32) -> Vec<u32> {
        let mut buf = [0i32; 64];
        let n = unsafe {
            proc_listchildpids(
                ppid as i32,
                buf.as_mut_ptr().cast(),
                (buf.len() * std::mem::size_of::<i32>()) as i32,
            )
        };
        if n <= 0 {
            return Vec::new();
        }
        let n = (n as usize).min(buf.len());
        buf[..n]
            .iter()
            .copied()
            .filter(|pid| *pid > 0)
            .map(|pid| pid as u32)
            .collect()
    }

    pub fn open_paths(pid: u32) -> Vec<PathBuf> {
        let mut cap = 256usize;
        let mut raw = vec![0u8; 8 * cap];
        let got = loop {
            let got = unsafe {
                proc_pidinfo(
                    pid as i32,
                    PROC_PIDLISTFDS,
                    0,
                    raw.as_mut_ptr().cast(),
                    raw.len() as i32,
                )
            };
            if got <= 0 {
                return Vec::new();
            }
            if (got as usize) < raw.len() || cap >= 8192 {
                break got;
            }
            cap = cap.saturating_mul(2).min(8192);
            raw.resize(8 * cap, 0);
        };
        let count = (got as usize).min(raw.len()) / 8;
        let mut out = Vec::new();
        for index in 0..count {
            let base = index * 8;
            let fd = i32::from_ne_bytes(raw[base..base + 4].try_into().unwrap_or([0; 4]));
            let kind = u32::from_ne_bytes(raw[base + 4..base + 8].try_into().unwrap_or([0; 4]));
            if kind != FDTYPE_VNODE {
                continue;
            }
            if let Some(path) = fd_path(pid, fd) {
                out.push(path);
            }
            if out.len() >= super::MAX_OPEN_PATHS {
                break;
            }
        }
        out
    }

    fn fd_path(pid: u32, fd: i32) -> Option<PathBuf> {
        let mut buf = vec![0u8; VNODE_PATH_SIZE as usize];
        let rc = unsafe {
            proc_pidfdinfo(
                pid as i32,
                fd,
                PROC_PIDFDVNODEPATHINFO,
                buf.as_mut_ptr().cast(),
                VNODE_PATH_SIZE,
            )
        };
        if rc != VNODE_PATH_SIZE {
            return None;
        }
        let bytes = buf.get(VNODE_PATH_OFFSET..VNODE_PATH_OFFSET + 1024)?;
        let nul = bytes
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(bytes.len());
        let text = std::str::from_utf8(&bytes[..nul]).ok()?;
        if text.starts_with('/') {
            Some(PathBuf::from(text))
        } else {
            None
        }
    }
}

#[cfg(target_os = "macos")]
fn macos_child_pids(ppid: u32) -> Vec<u32> {
    macos_proc::child_pids(ppid)
}

#[cfg(target_os = "macos")]
fn macos_open_paths(pid: u32) -> Vec<PathBuf> {
    macos_proc::open_paths(pid)
}

#[cfg(target_os = "macos")]
fn macos_pid_path(pid: u32) -> Option<PathBuf> {
    macos_proc::pid_path(pid)
}

#[cfg(target_os = "linux")]
fn linux_child_pids(ppid: u32) -> Vec<u32> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in dir.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if ppid_of(pid) == Some(ppid) {
            out.push(pid);
        }
        if out.len() >= 64 {
            break;
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn ppid_of(pid: u32) -> Option<u32> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let end = text.rfind(')')?;
    let mut fields = text[end + 1..].split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse().ok()
}

#[cfg(target_os = "linux")]
fn linux_open_paths(pid: u32) -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in dir.flatten() {
        if let Ok(target) = std::fs::read_link(entry.path()) {
            if target.is_absolute() {
                out.push(target);
            }
        }
        if out.len() >= MAX_OPEN_PATHS {
            break;
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn linux_pid_path(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

fn proc_path(pid: u32) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        macos_pid_path(pid)
    }
    #[cfg(target_os = "linux")]
    {
        linux_pid_path(pid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

pub(crate) fn family_kind(family: &[(u32, u8)]) -> Option<CliKind> {
    for (pid, _) in family {
        if let Some(path) = proc_path(*pid) {
            let path_str = path.to_string_lossy();
            if let Some(kind) = cli_kind(&path_str) {
                return Some(kind);
            }
            let is_node = path_str.ends_with("/node")
                || path_str.ends_with("/node.exe")
                || path_str == "node";
            if is_node {
                for open_path in open_paths(*pid) {
                    let open_str = open_path.to_string_lossy();
                    if let Some(kind) = cli_kind(&open_str) {
                        return Some(kind);
                    }
                }
            }
        }
    }
    None
}

pub(crate) fn detect_cli(command: &str, title: &str, family: &[(u32, u8)]) -> Option<CliKind> {
    cli_kind(command)
        .or_else(|| cli_kind(title))
        .or_else(|| family_kind(family))
}

pub(crate) fn factory_settings_path(transcript: &Path) -> Option<PathBuf> {
    let stem = transcript.file_stem()?.to_str()?;
    if !safe_component(stem) {
        return None;
    }
    let name = format!("{stem}.settings.json");
    jailed_sibling(transcript, &name)
}

pub(crate) fn factory_settings_model(transcript: &Path) -> Option<String> {
    let path = factory_settings_path(transcript)?;
    let file = File::open(path).ok()?;
    let value: Value = serde_json::from_reader(file.take(64 * 1024)).ok()?;
    let model = value.get("model")?.as_str()?.trim();
    (!model.is_empty()).then(|| model.to_string())
}

fn read_transcript(
    kind: CliKind,
    path: &Path,
    max_tail: u64,
) -> std::io::Result<(u64, Vec<ArtifactEntry>)> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let start = file_len.saturating_sub(max_tail);
    let mut skip_partial = false;
    if start > 0 {
        let mut prev = [0u8; 1];
        file.seek(SeekFrom::Start(start - 1))?;
        if file.read(&mut prev)? == 1 && prev[0] != b'\n' {
            skip_partial = true;
        }
    }
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.take(max_tail.saturating_add(8))
        .read_to_end(&mut buf)?;
    let marker = b"truncated_fields";
    let needs_full =
        kind == CliKind::Antigravity && buf.windows(marker.len()).any(|word| word == marker);

    let mut offset = start;
    let mut lines = buf.split(|&byte| byte == b'\n');
    if skip_partial {
        if let Some(partial) = lines.next() {
            offset = offset.saturating_add(partial.len() as u64 + 1);
        }
    }

    let full_steps = if needs_full {
        load_full_steps(path)
    } else {
        HashMap::new()
    };

    let factory_model = if kind == CliKind::Factory {
        factory_settings_model(path)
    } else {
        None
    };

    let mut entries = Vec::new();
    for line in lines {
        let line_off = offset;
        offset = offset.saturating_add(line.len() as u64 + 1);
        if line.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(line);
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        match kind {
            CliKind::Grok => push_grok(&mut entries, line_off, &value),
            CliKind::Claude => push_claude(&mut entries, line_off, &value),
            CliKind::Factory => {
                push_factory(&mut entries, line_off, &value, factory_model.as_deref())
            }
            CliKind::Antigravity => {
                let step = step_index(&value);
                push_agy(
                    &mut entries,
                    line_off,
                    &value,
                    step.and_then(|index| full_steps.get(&index)),
                );
            }
        }
    }
    if entries.len() > MAX_ENTRIES {
        let excess = entries.len() - MAX_ENTRIES;
        let mut dropped = 0;
        entries.retain(|entry| {
            if dropped < excess && entry.kind != "user" {
                dropped += 1;
                false
            } else {
                true
            }
        });
        if entries.len() > MAX_ENTRIES {
            let drop_n = entries.len() - MAX_ENTRIES;
            entries.drain(0..drop_n);
        }
    }
    Ok((file_len, entries))
}

fn push_grok(entries: &mut Vec<ArtifactEntry>, offset: u64, value: &Value) {
    let Some(obj) = value.as_object() else {
        return;
    };
    match obj.get("type").and_then(Value::as_str).unwrap_or("") {
        "user" => {
            if obj.get("synthetic_reason").is_some_and(|v| !v.is_null()) {
                return;
            }
            let raw = text_from_value(obj.get("content").unwrap_or(&Value::Null));
            let query = extract_user_query(&raw);
            if query.is_empty() || noise_prompt(&query) {
                return;
            }
            push_text(entries, offset, "user", "You", &query, USER_CAP);
        }
        "assistant" => {
            let raw = text_from_value(obj.get("content").unwrap_or(&Value::Null));
            push_text(
                entries,
                offset,
                "assistant",
                "Assistant",
                &raw,
                ASSISTANT_CAP,
            );
            attach_model(entries, offset, obj.get("model").and_then(Value::as_str));
            if let Some(calls) = obj.get("tool_calls").and_then(Value::as_array) {
                for call in calls {
                    let name = call.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let detail = args_detail(call.get("arguments").unwrap_or(&Value::Null));
                    push_text(entries, offset, "tool", name, &detail, ARG_CAP);
                }
            }
        }
        "tool_result" => {
            let raw = text_from_value(obj.get("content").unwrap_or(&Value::Null));
            push_text(entries, offset, "tool_result", "Result", &raw, RESULT_CAP);
        }
        "reasoning" => {
            push_text(
                entries,
                offset,
                "reasoning",
                "Thinking",
                &reasoning_text(obj),
                REASON_CAP,
            );
        }
        _ => {}
    }
}

fn push_claude(entries: &mut Vec<ArtifactEntry>, offset: u64, value: &Value) {
    let Some(obj) = value.as_object() else {
        return;
    };
    if obj.get("isMeta").and_then(Value::as_bool) == Some(true)
        || obj.get("isSidechain").and_then(Value::as_bool) == Some(true)
        || obj.get("synthetic_reason").is_some_and(|v| !v.is_null())
    {
        return;
    }
    let record = obj.get("type").and_then(Value::as_str).unwrap_or("");
    if record != "user" && record != "assistant" {
        return;
    }
    let Some(message) = obj.get("message").and_then(Value::as_object) else {
        return;
    };
    let recorded_model = message.get("model").and_then(Value::as_str);
    let content = message.get("content").unwrap_or(&Value::Null);
    let Some(blocks) = content.as_array() else {
        let raw = text_from_value(content);
        if record == "assistant" {
            push_text(
                entries,
                offset,
                "assistant",
                "Assistant",
                &raw,
                ASSISTANT_CAP,
            );
        } else {
            let query = extract_user_query(&raw);
            if !query.is_empty() && !noise_prompt(&query) {
                push_text(entries, offset, "user", "You", &query, USER_CAP);
            }
        }
        attach_model(entries, offset, recorded_model);
        return;
    };

    let mut text = Vec::new();
    let mut thinking = Vec::new();
    let mut tools = Vec::new();
    for block in blocks {
        let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "text" => {
                if let Some(piece) = block.get("text").and_then(Value::as_str) {
                    text.push(piece.to_string());
                }
            }
            "thinking" => {
                if let Some(piece) = block.get("thinking").and_then(Value::as_str) {
                    thinking.push(piece.to_string());
                }
            }
            "tool_use" => {
                let name = block.get("name").and_then(Value::as_str).unwrap_or("tool");
                let detail = args_detail(block.get("input").unwrap_or(&Value::Null));
                tools.push((name.to_string(), detail));
            }
            "tool_result" => {
                let raw = text_from_value(block.get("content").unwrap_or(&Value::Null));
                push_text(entries, offset, "tool_result", "Result", &raw, RESULT_CAP);
            }
            _ => {}
        }
    }
    if record == "assistant" {
        push_text(
            entries,
            offset,
            "reasoning",
            "Thinking",
            &thinking.join("\n"),
            REASON_CAP,
        );
        push_text(
            entries,
            offset,
            "assistant",
            "Assistant",
            &text.join("\n"),
            ASSISTANT_CAP,
        );
    } else if !text.is_empty() {
        let query = extract_user_query(&text.join("\n"));
        if !query.is_empty() && !noise_prompt(&query) {
            push_text(entries, offset, "user", "You", &query, USER_CAP);
        }
    }
    for (name, summary) in tools {
        push_text(entries, offset, "tool", &name, &summary, ARG_CAP);
    }
    attach_model(entries, offset, recorded_model);
}

fn push_factory(
    entries: &mut Vec<ArtifactEntry>,
    offset: u64,
    value: &Value,
    default_model: Option<&str>,
) {
    let Some(obj) = value.as_object() else {
        return;
    };
    if obj.get("type").and_then(Value::as_str) != Some("message") {
        return;
    }
    let Some(message) = obj.get("message").and_then(Value::as_object) else {
        return;
    };
    if let Some("hidden" | "internal") = message.get("visibility").and_then(Value::as_str) {
        return;
    }
    let role = message.get("role").and_then(Value::as_str).unwrap_or("");
    if role != "user" && role != "assistant" {
        return;
    }
    let recorded_model = message
        .get("model")
        .and_then(Value::as_str)
        .or(default_model);
    let mut thinking = factory_reasoning_extra(message);
    let content = message.get("content").unwrap_or(&Value::Null);
    let Some(blocks) = content.as_array() else {
        let raw = text_from_value(content);
        if role == "assistant" {
            push_text(
                entries,
                offset,
                "reasoning",
                "Thinking",
                &thinking.join("\n"),
                REASON_CAP,
            );
            push_text(
                entries,
                offset,
                "assistant",
                "Assistant",
                &raw,
                ASSISTANT_CAP,
            );
        } else {
            let query = extract_user_query(&raw);
            if !query.is_empty() && !noise_prompt(&query) {
                push_text(entries, offset, "user", "You", &query, USER_CAP);
            }
        }
        attach_model(entries, offset, recorded_model);
        return;
    };

    let mut text = Vec::new();
    let mut user_parts = Vec::new();
    let mut tools = Vec::new();
    for block in blocks {
        let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "text" => {
                let Some(piece) = block.get("text").and_then(Value::as_str) else {
                    continue;
                };
                if role == "user" {
                    let query = extract_user_query(piece);
                    if !query.is_empty() && !noise_prompt(&query) {
                        user_parts.push(query);
                    }
                } else if !piece.trim().is_empty() {
                    text.push(piece.to_string());
                }
            }
            "thinking" | "redacted_thinking" => {
                let piece = factory_block_thinking(block);
                if !piece.is_empty() {
                    thinking.push(piece);
                }
            }
            "tool_use" => {
                let name = block.get("name").and_then(Value::as_str).unwrap_or("tool");
                let detail = args_detail(block.get("input").unwrap_or(&Value::Null));
                tools.push((name.to_string(), detail));
            }
            "tool_result" => {
                let raw = text_from_value(block.get("content").unwrap_or(&Value::Null));
                push_text(entries, offset, "tool_result", "Result", &raw, RESULT_CAP);
            }
            _ => {}
        }
    }
    if role == "assistant" {
        push_text(
            entries,
            offset,
            "reasoning",
            "Thinking",
            &thinking.join("\n"),
            REASON_CAP,
        );
        push_text(
            entries,
            offset,
            "assistant",
            "Assistant",
            &text.join("\n"),
            ASSISTANT_CAP,
        );
    } else if !user_parts.is_empty() {
        push_text(
            entries,
            offset,
            "user",
            "You",
            &user_parts.join("\n"),
            USER_CAP,
        );
    }
    for (name, summary) in tools {
        push_text(entries, offset, "tool", &name, &summary, ARG_CAP);
    }
    attach_model(entries, offset, recorded_model);
}

fn factory_reasoning_extra(message: &serde_json::Map<String, Value>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(text) = message
        .get("chatCompletionReasoningContent")
        .and_then(Value::as_str)
    {
        let text = text.trim();
        if !text.is_empty() {
            out.push(text.to_string());
        }
    }
    match message.get("openaiReasoningSummary") {
        Some(Value::String(text)) => {
            let text = text.trim();
            if !text.is_empty() {
                out.push(text.to_string());
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(text) = item.as_str() {
                    let text = text.trim();
                    if !text.is_empty() {
                        out.push(text.to_string());
                    }
                } else if let Some(obj) = item.as_object() {
                    for key in ["summary", "text", "thinking"] {
                        if let Some(text) = obj.get(key).and_then(Value::as_str) {
                            let text = text.trim();
                            if !text.is_empty() {
                                out.push(text.to_string());
                                break;
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }
    out
}

fn factory_block_thinking(block: &Value) -> String {
    for key in ["thinking", "summary", "text"] {
        if let Some(text) = block.get(key).and_then(Value::as_str) {
            let text = text.trim();
            if !text.is_empty() {
                return text.to_string();
            }
        }
    }
    String::new()
}

fn step_index(value: &Value) -> Option<i64> {
    let index = value.get("step_index")?;
    index
        .as_i64()
        .or_else(|| index.as_u64().and_then(|n| i64::try_from(n).ok()))
}

/// `transcript.jsonl` marks oversized fields and keeps the rest in the sibling log.
fn load_full_steps(transcript: &Path) -> HashMap<i64, Value> {
    let Some(path) = jailed_sibling(transcript, "transcript_full.jsonl") else {
        return HashMap::new();
    };
    let Ok(file) = File::open(path) else {
        return HashMap::new();
    };
    let mut buf = Vec::new();
    if file.take(32 * 1024 * 1024).read_to_end(&mut buf).is_err() {
        return HashMap::new();
    }
    let mut out = HashMap::new();
    for line in buf.split(|&byte| byte == b'\n') {
        if line.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if let Some(index) = step_index(&value) {
            out.insert(index, value);
        }
    }
    out
}

pub(crate) fn jailed_sibling(transcript: &Path, name: &str) -> Option<PathBuf> {
    let parent = transcript.parent()?;
    let parent = parent.canonicalize().ok()?;
    let file = parent.join(name).canonicalize().ok()?;
    file.starts_with(&parent).then_some(file)
}

fn resolve_truncated(value: &Value, full: Option<&Value>) -> Value {
    let Some(obj) = value.as_object() else {
        return value.clone();
    };
    let Some(fields) = obj.get("truncated_fields").and_then(Value::as_array) else {
        return value.clone();
    };
    if fields.is_empty() {
        return value.clone();
    }
    let Some(full_obj) = full.and_then(Value::as_object) else {
        return value.clone();
    };
    let mut merged = obj.clone();
    for field in fields {
        let Some(name) = field.as_str() else {
            continue;
        };
        if let Some(full_val) = full_obj.get(name) {
            merged.insert(name.to_string(), full_val.clone());
        }
    }
    Value::Object(merged)
}

/// Checkpoints, system notes, and conversation-history copies are not the reply.
pub(crate) fn agy_bookkeeping(record_type: &str) -> bool {
    match record_type {
        "CHECKPOINT" | "SYSTEM_MESSAGE" | "ERROR_MESSAGE" | "CONVERSATION_HISTORY" => true,
        other => {
            let upper = other.to_ascii_uppercase();
            upper.contains("HISTORY") || upper.contains("CHECKPOINT")
        }
    }
}

/// Tool-result step. Published transcripts name the tool (`SEARCH_WEB`,
/// `RUN_COMMAND`, `VIEW_FILE`, `LIST_DIRECTORY`, `GREP_SEARCH`, `CODE_ACTION`).
/// Some logs collapse that step to `GENERIC`. User, planner, and bookkeeping
/// records are not results.
pub(crate) fn agy_tool_result(record_type: &str) -> bool {
    if record_type.is_empty() || agy_bookkeeping(record_type) {
        return false;
    }
    let upper = record_type.to_ascii_uppercase();
    !matches!(upper.as_str(), "USER_INPUT" | "PLANNER_RESPONSE")
}

fn history_blob(text: &str) -> bool {
    let head = text.trim_start();
    head.starts_with("# Resuming from a compaction")
        || head.contains("<CONVERSATION_HISTORY>")
        || head.starts_with("The following is a conversation history")
}

fn push_agy(entries: &mut Vec<ArtifactEntry>, offset: u64, value: &Value, full: Option<&Value>) {
    let Some(obj) = value.as_object() else {
        return;
    };
    let record = obj.get("type").and_then(Value::as_str).unwrap_or("");
    if agy_bookkeeping(record) {
        return;
    }
    let resolved = resolve_truncated(value, full);
    let Some(obj) = resolved.as_object() else {
        return;
    };
    match record {
        "USER_INPUT" => {
            if obj.get("synthetic_reason").is_some_and(|v| !v.is_null()) {
                return;
            }
            let raw = text_from_value(obj.get("content").unwrap_or(&Value::Null));
            let query = extract_user_query(&raw);
            if !query.is_empty() && !noise_prompt(&query) {
                push_text(entries, offset, "user", "You", &query, USER_CAP);
            }
        }
        "PLANNER_RESPONSE" => {
            let thinking = obj.get("thinking").and_then(Value::as_str).unwrap_or("");
            push_text(
                entries,
                offset,
                "reasoning",
                "Thinking",
                thinking,
                REASON_CAP,
            );
            let content = text_from_value(obj.get("content").unwrap_or(&Value::Null));
            push_text(
                entries,
                offset,
                "assistant",
                "Assistant",
                &content,
                ASSISTANT_CAP,
            );
            attach_model(entries, offset, obj.get("model").and_then(Value::as_str));
            if let Some(calls) = obj.get("tool_calls").and_then(Value::as_array) {
                for call in calls {
                    let name = call.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let detail = args_detail(tool_args(call));
                    push_text(entries, offset, "tool", name, &detail, ARG_CAP);
                }
            }
        }
        _ if agy_tool_result(record) => {
            let source = obj.get("source").and_then(Value::as_str).unwrap_or("");
            if source.eq_ignore_ascii_case("SYSTEM") {
                return;
            }
            let raw = text_from_value(obj.get("content").unwrap_or(&Value::Null));
            if history_blob(&raw) {
                return;
            }
            push_text(entries, offset, "tool_result", "Result", &raw, RESULT_CAP);
        }
        _ => {}
    }
}

pub(crate) fn tool_args(call: &Value) -> &Value {
    call.get("args")
        .or_else(|| call.get("arguments"))
        .or_else(|| call.get("input"))
        .unwrap_or(&Value::Null)
}

pub(crate) fn reasoning_text(obj: &serde_json::Map<String, Value>) -> String {
    let Some(items) = obj.get("summary").and_then(Value::as_array) else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in items {
        if let Some(text) = item.get("text").and_then(Value::as_str) {
            let text = text.trim();
            if !text.is_empty() {
                parts.push(text.to_string());
            }
        }
    }
    parts.join("\n")
}

pub(crate) fn text_from_value(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                if let Some(text) = item.get("text").and_then(Value::as_str) {
                    let kind = item.get("type").and_then(Value::as_str).unwrap_or("text");
                    if kind == "text" || kind == "input_text" || kind == "output_text" {
                        parts.push(text.to_string());
                    }
                } else if let Some(text) = item.as_str() {
                    parts.push(text.to_string());
                }
            }
            parts.join("\n")
        }
        _ => String::new(),
    }
}

pub(crate) fn noise_prompt(text: &str) -> bool {
    let head = text.trim_start();
    head.starts_with("<system-reminder")
        || head.starts_with("<system_reminder")
        || head.starts_with("<command-")
        || head.starts_with("<local-command-")
        || head.starts_with("Caveat:")
        || head.starts_with("<rules")
        || head.starts_with("This session is being continued from a previous conversation")
}

fn extract_goal_prompt(text: &str) -> Option<String> {
    let marker = "A goal has been set:";
    let start = text.find(marker)?;
    let after = text[start + marker.len()..].trim_start();
    let end = after
        .find("\n\nYou are working directly on this goal across multiple turns.")
        .or_else(|| after.find("\n\nA structured plan for this goal is on disk"))
        .or_else(|| after.find("\n\nPlan:"))
        .or_else(|| after.find("<task_completion_discipline>"))
        .or_else(|| after.find("</system-reminder>"))
        .unwrap_or(after.len());
    let objective = after[..end].trim();
    if objective.is_empty() {
        None
    } else {
        Some(format!("/goal {objective}"))
    }
}

pub(crate) fn extract_user_query(text: &str) -> String {
    if let Some(query) = last_tag(text, "user_query") {
        let stripped = strip_metadata_tags(&query);
        if !stripped.is_empty() && !noise_prompt(&stripped) {
            return stripped;
        }
        if let Some(goal) = extract_goal_prompt(&query) {
            return goal;
        }
        if !noise_prompt(&query) {
            return query;
        }
        return String::new();
    }
    if let Some(query) = last_tag(text, "USER_REQUEST") {
        let stripped = strip_metadata_tags(&query);
        if !stripped.is_empty() && !noise_prompt(&stripped) {
            return stripped;
        }
        if !noise_prompt(&query) {
            return query;
        }
        return String::new();
    }
    let stripped = strip_metadata_tags(text);
    if !stripped.is_empty() && !noise_prompt(&stripped) {
        return stripped;
    }
    if let Some(goal) = extract_goal_prompt(text) {
        return goal;
    }
    if text.contains("<user_info>")
        || text.contains("<system_reminder>")
        || text.contains("<system-reminder>")
        || text.contains("<rules>")
        || text.contains("<ADDITIONAL_METADATA>")
        || text.contains("<USER_SETTINGS_CHANGE>")
        || noise_prompt(text)
    {
        return String::new();
    }
    text.trim().to_string()
}

fn strip_metadata_tags(text: &str) -> String {
    let mut s = strip_tag(text, "ADDITIONAL_METADATA");
    s = strip_tag(&s, "USER_SETTINGS_CHANGE");
    s = strip_tag(&s, "user_info");
    s = strip_tag(&s, "system_reminder");
    s = strip_tag(&s, "system-reminder");
    s = strip_tag(&s, "rules");
    s = strip_tag(&s, "command-name");
    s = strip_tag(&s, "command-message");
    s = strip_tag(&s, "command-results");
    s = strip_tag(&s, "local-command-results");
    s = strip_tag(&s, "local-command-caveat");
    s.trim().to_string()
}

fn strip_tag(text: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(&open) {
        result.push_str(&rest[..start]);
        let after = &rest[start + open.len()..];
        if let Some(end) = after.find(&close) {
            rest = &after[end + close.len()..];
        } else {
            rest = "";
            break;
        }
    }
    result.push_str(rest);
    result.trim().to_string()
}

fn last_tag(text: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut rest = text;
    let mut last = None;
    while let Some(index) = rest.find(&open) {
        let after = &rest[index + open.len()..];
        let Some(end) = after.find(&close) else {
            break;
        };
        let body = after[..end].trim();
        if !body.is_empty() {
            last = Some(body.to_string());
        }
        rest = &after[end + close.len()..];
    }
    last
}

/// Every argument, one field per line, so a log row can expand past the
/// single path or command [`args_summary`] keeps.
pub(crate) fn args_detail(args: &Value) -> String {
    let parsed;
    let value = match args {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                parsed = serde_json::from_str::<Value>(trimmed).unwrap_or(Value::Null);
                if parsed.is_null() {
                    return text.clone();
                }
                &parsed
            } else {
                return text.clone();
            }
        }
        other => other,
    };
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|left, right| arg_rank(left).cmp(&arg_rank(right)).then(left.cmp(right)));
            let mut lines = Vec::new();
            for key in keys {
                let rendered = render_arg_value(&map[key]);
                if rendered.is_empty() {
                    continue;
                }
                lines.push(format!("{key}: {rendered}"));
            }
            lines.join("\n")
        }
        Value::Array(_) => serde_json::to_string(value).unwrap_or_default(),
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn arg_rank(key: &str) -> u8 {
    match key {
        "file_path" | "target_file" | "path" | "AbsolutePath" | "TargetFile" | "notebook_path" => 0,
        "command" | "CommandLine" | "cmd" => 1,
        "pattern" | "query" | "url" | "Url" | "Prompt" => 2,
        _ => 9,
    }
}

fn render_arg_value(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

pub(crate) fn args_summary(args: &Value) -> String {
    let owned;
    let obj = match args {
        Value::Object(_) => args,
        Value::String(text) => {
            owned = serde_json::from_str::<Value>(text).unwrap_or(Value::Null);
            &owned
        }
        _ => return String::new(),
    };
    let Some(map) = obj.as_object() else {
        return String::new();
    };
    for key in [
        "target_file",
        "file_path",
        "path",
        "AbsolutePath",
        "TargetFile",
        "pattern",
        "query",
        "url",
        "Url",
        "command",
        "CommandLine",
        "Prompt",
    ] {
        if let Some(value) = map.get(key).and_then(Value::as_str) {
            let value = value.trim();
            if !value.is_empty() {
                return value.to_string();
            }
        }
    }
    String::new()
}

fn push_text(
    entries: &mut Vec<ArtifactEntry>,
    offset: u64,
    kind: &str,
    label: &str,
    text: &str,
    cap: usize,
) {
    let body = text.trim();
    if body.is_empty() && kind != "tool" {
        return;
    }
    let count_at_offset = entries.iter().filter(|e| e.offset == offset).count();
    let id = format!("{offset}:{kind}:{count_at_offset}");
    entries.push(ArtifactEntry {
        id,
        offset,
        kind: kind.to_string(),
        label: label.to_string(),
        body: truncate_chars(body, cap),
        model: String::new(),
    });
}

fn attach_model(entries: &mut [ArtifactEntry], offset: u64, model: Option<&str>) {
    let Some(model) = model.map(str::trim).filter(|model| !model.is_empty()) else {
        return;
    };
    if model.chars().any(|ch| ch.is_control()) {
        return;
    }
    let model: String = model.chars().take(80).collect();
    if let Some(entry) = entries
        .iter_mut()
        .rev()
        .find(|entry| entry.offset == offset && entry.model.is_empty())
    {
        entry.model = model;
    }
}

pub(crate) fn truncate_chars(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let mut iter = text.chars();
    let mut out = String::new();
    for _ in 0..max {
        match iter.next() {
            Some(ch) => out.push(ch),
            None => return out,
        }
    }
    if iter.next().is_some() {
        out.pop();
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sparkmux-artifacts-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn roots(dir: &Path, sessions: PathBuf, projects: PathBuf) -> TranscriptRoots {
        TranscriptRoots {
            grok_sessions: sessions,
            claude_projects: projects,
            grok_active_sessions: dir.join("active_sessions.json"),
            agy_root: dir.join("no-agy"),
            factory_sessions: dir.join("no-factory"),
        }
    }

    #[test]
    fn encode_grok_path_percent_encodes_slashes_and_spaces() {
        let path = Path::new("/Users/darrenkoh/github/sparkmux");
        assert_eq!(
            encode_grok_path(path),
            "%2FUsers%2Fdarrenkoh%2Fgithub%2Fsparkmux"
        );
        assert_eq!(percent_encode("/a b"), "%2Fa%20b");
    }

    #[test]
    fn claude_message_model_is_the_board_model() {
        let dir = scratch("claude-model");
        let path = dir.join("session.jsonl");
        fs::write(
            &path,
            "{\"type\":\"assistant\",\"message\":{\"model\":\"nemotron_3_nano_omni\",\"content\":[{\"type\":\"text\",\"text\":\"done\"}]}}\n",
        )
        .unwrap();
        let (_len, entries) = read_transcript(CliKind::Claude, &path, MAX_TAIL).unwrap();
        let hinted = crate::board_api::model_hint(&entries);
        assert_eq!(hinted.as_deref(), Some("nemotron_3_nano_omni"));
        let row = crate::attention::board_row(&crate::attention::BoardFields {
            session: "spark",
            window_id: "@1",
            window_name: "agent",
            pane_id: "%1",
            command: "claude",
            title: "",
            label: Some(crate::attention::AttentionLabel::Running),
            model: hinted.as_deref(),
            ask: None,
            assistant: Some("done"),
            cli: None,
        })
        .expect("claude row");
        assert_eq!(row.model, "nemotron_3_nano_omni");
        assert!(
            entries.iter().all(|entry| !entry.body.contains("nemotron")),
            "{entries:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn encode_claude_path_uses_dashes() {
        let path = Path::new("/Users/darrenkoh/github/household-item-tracker");
        assert_eq!(
            encode_claude_path(path).as_deref(),
            Some("-Users-darrenkoh-github-household-item-tracker")
        );
        assert_eq!(encode_claude_path(Path::new("/")), None);
    }

    #[test]
    fn normalize_cwd_drops_dotdot() {
        let path = normalize_cwd("/tmp/proj/sub/../leaf").unwrap();
        assert_eq!(path, PathBuf::from("/tmp/proj/leaf"));
        assert!(normalize_cwd("relative/path").is_none());
    }

    #[test]
    fn grok_transcript_extracts_query_assistant_and_tool() {
        let raw = r#"
{"type":"system","content":"You are Grok"}
{"type":"user","content":[{"type":"text","text":"<user_info>os</user_info>\n<user_query>\nbuild the panel\n</user_query>"}]}
{"type":"reasoning","id":"r1","summary":[{"type":"summary_text","text":"check the layout"}],"encrypted_content":"SECRET","status":"completed"}
{"type":"assistant","content":"Done.","tool_calls":[{"id":"c1","name":"read_file","arguments":"{\"target_file\":\"src/App.tsx\"}"}]}
{"type":"tool_result","tool_call_id":"c1","content":"fn main() {\n}"}
"#;
        let dir = scratch("grok-parse");
        let path = dir.join("chat_history.jsonl");
        fs::write(&path, raw.trim_start()).unwrap();
        let (len, entries) = read_transcript(CliKind::Grok, &path, MAX_TAIL).unwrap();
        assert!(len > 0);
        let blob = entries
            .iter()
            .map(|entry| format!("{} {}", entry.label, entry.body))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(blob.contains("You build the panel"), "{blob}");
        assert!(blob.contains("Thinking check the layout"), "{blob}");
        assert!(blob.contains("Assistant Done."), "{blob}");
        assert!(
            blob.contains("read_file target_file: src/App.tsx"),
            "{blob}"
        );
        assert!(blob.contains("Result fn main()"), "{blob}");
        assert!(!blob.contains("SECRET"), "{blob}");
        assert!(!blob.contains("You are Grok"), "{blob}");
        assert!(!blob.contains("<user_info>"), "{blob}");
        assert!(entries
            .windows(2)
            .all(|pair| pair[0].offset <= pair[1].offset));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn grok_transcript_skips_compaction_meta_and_system_reminders() {
        let raw = r#"
{"type":"system","content":"You are Grok"}
{"type":"user","content":[{"type":"text","text":"<user_info>\nOS: macos\n</user_info>\n\n<rules>\nRules here\n</rules>"}],"synthetic_reason":"compaction_meta"}
{"type":"user","content":[{"type":"text","text":"<user_query>\nImplement the Prompt Graph feature\n</user_query>"}]}
{"type":"user","content":[{"type":"text","text":"This session is being continued from a previous conversation that ran out of context. The summary below covers the earlier portion of the conversation."}],"synthetic_reason":"compaction_meta"}
{"type":"user","content":[{"type":"text","text":"<system-reminder>\n## Available Skills\n- sparkmux\n</system-reminder>"}],"synthetic_reason":"system_reminder"}
{"type":"user","content":[{"type":"text","text":"<system-reminder>\nCall `search_tool` before you call `use_tool`\n</system-reminder>"}],"synthetic_reason":"system_reminder"}
{"type":"assistant","content":"Working on it...","tool_calls":[{"id":"c1","name":"read_file","arguments":"{\"target_file\":\"src/App.tsx\"}"}]}
"#;
        let dir = scratch("grok-compaction");
        let path = dir.join("chat_history.jsonl");
        fs::write(&path, raw.trim_start()).unwrap();
        let (_len, entries) = read_transcript(CliKind::Grok, &path, MAX_TAIL).unwrap();
        let user_prompts: Vec<&str> = entries
            .iter()
            .filter(|e| e.kind == "user")
            .map(|e| e.body.as_str())
            .collect();
        assert_eq!(
            user_prompts,
            vec!["Implement the Prompt Graph feature"],
            "Compaction metadata and system reminders must not be parsed as user prompts"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn claude_transcript_keeps_reply_and_skips_meta() {
        let raw = r#"
{"type":"user","isMeta":true,"message":{"role":"user","content":"hidden system"}}
{"type":"user","message":{"role":"user","content":"ship the panel"}}
{"type":"assistant","message":{"role":"assistant","content":[{"type":"thinking","thinking":"look at the layout"},{"type":"text","text":"The panel is ready."},{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"src/App.tsx"}}]}}
{"type":"user","isSidechain":true,"message":{"role":"user","content":"side path"}}
{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"file starts here\nrest"}]}}
"#;
        let dir = scratch("claude-parse");
        let path = dir.join("session.jsonl");
        fs::write(&path, raw.trim_start()).unwrap();
        let (_, entries) = read_transcript(CliKind::Claude, &path, MAX_TAIL).unwrap();
        let blob = entries
            .iter()
            .map(|entry| format!("{} {}", entry.kind, entry.body))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(blob.contains("user ship the panel"), "{blob}");
        assert!(blob.contains("reasoning look at the layout"), "{blob}");
        assert!(blob.contains("assistant The panel is ready."), "{blob}");
        assert!(blob.contains("tool file_path: src/App.tsx"), "{blob}");
        assert!(blob.contains("tool_result file starts here"), "{blob}");
        assert!(!blob.contains("hidden system"), "{blob}");
        assert!(!blob.contains("side path"), "{blob}");
        let _ = fs::remove_dir_all(&dir);
    }

    fn write_grok(dir: &Path, session: &str, body: &str) {
        let folder = dir.join(session);
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("chat_history.jsonl"),
            format!("{{\"type\":\"assistant\",\"content\":\"{body}\"}}\n"),
        )
        .unwrap();
    }

    fn remote_of(roots: &TranscriptRoots) -> crate::ssh_bind::RemoteRoots {
        crate::ssh_bind::RemoteRoots {
            grok_sessions: roots.grok_sessions.clone(),
            claude_projects: roots.claude_projects.clone(),
            grok_active_sessions: roots.grok_active_sessions.clone(),
            agy_root: roots.agy_root.clone(),
            factory_sessions: roots.factory_sessions.clone(),
        }
    }

    #[test]
    fn ssh_without_a_remote_store_does_not_bind_the_local_transcript() {
        let dir = scratch("ssh-local");
        let project = dir.join("proj");
        fs::create_dir_all(&project).unwrap();
        let sessions = dir.join("sessions");
        let encoded = sessions.join(encode_grok_path(&project));
        write_grok(&encoded, "local", "local reply");
        let local = roots(&dir, sessions, dir.join("no-claude"));
        let local_file = encoded.join("local").join("chat_history.jsonl");
        let feed = load_artifacts(
            "/usr/bin/ssh",
            &project.to_string_lossy(),
            "dev - grok",
            0,
            &local,
        );
        assert!(feed.cli.is_none(), "{feed:?}");
        assert!(feed.entries.is_empty(), "{feed:?}");
        assert!(feed.transcript_path.is_none(), "{feed:?}");
        assert_ne!(
            feed.transcript_path.as_deref(),
            Some(local_file.to_str().unwrap())
        );
        assert!(resolve_pane_transcript(
            "/usr/bin/ssh",
            &project.to_string_lossy(),
            "dev - grok",
            0,
            &local,
        )
        .is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ssh_with_a_readable_remote_fixture_binds_only_that_pane_store() {
        let local_dir = scratch("ssh-home-local");
        let remote_dir = scratch("ssh-home-remote");
        let project = local_dir.join("proj");
        fs::create_dir_all(&project).unwrap();
        let local_sessions = local_dir.join("sessions");
        let remote_sessions = remote_dir.join("sessions");
        write_grok(
            &local_sessions.join(encode_grok_path(&project)),
            "local",
            "local reply",
        );
        write_grok(
            &remote_sessions.join(encode_grok_path(&project)),
            "remote",
            "remote reply",
        );
        let local = roots(&local_dir, local_sessions, local_dir.join("no-claude"));
        let remote = roots(&remote_dir, remote_sessions, remote_dir.join("no-claude"));
        let pid = 424_242;
        crate::ssh_bind::stage_remote_roots(pid, remote_of(&remote));
        let cwd = project.to_string_lossy();
        let feed = load_artifacts("ssh", &cwd, "dev - grok", pid, &local);
        let untitled = resolve_pane_transcript("ssh", &cwd, "zsh", pid, &local);
        crate::ssh_bind::clear_remote_roots(pid);
        let untitled = untitled.expect("untitled ssh follows the remote store");
        assert_eq!(untitled.0, CliKind::Grok);
        let remote_sessions = remote.grok_sessions.canonicalize().unwrap();
        let local_sessions = local.grok_sessions.canonicalize().unwrap();
        assert!(
            untitled.1.starts_with(&remote_sessions),
            "untitled path left the remote store: {}",
            untitled.1.display()
        );
        assert!(
            !untitled.1.starts_with(&local_sessions),
            "untitled path used the local home: {}",
            untitled.1.display()
        );
        let path = PathBuf::from(feed.transcript_path.clone().unwrap_or_default());
        let path = path.canonicalize().unwrap_or(path);
        assert!(
            path.starts_with(&remote_sessions) && path.ends_with("remote/chat_history.jsonl"),
            "bound the wrong store: {}",
            path.display()
        );
        assert!(
            !path.starts_with(&local_sessions),
            "bound the local home: {}",
            path.display()
        );
        assert!(
            feed.entries
                .iter()
                .any(|entry| entry.body == "remote reply"),
            "{feed:?}"
        );
        assert!(
            feed.entries.iter().all(|entry| entry.body != "local reply"),
            "{feed:?}"
        );
        let _ = fs::remove_dir_all(&local_dir);
        let _ = fs::remove_dir_all(&remote_dir);
    }

    #[test]
    fn one_session_in_a_parent_directory_is_the_pane_transcript() {
        let dir = scratch("grok-find");
        let project = dir.join("proj");
        fs::create_dir_all(project.join("sub")).unwrap();
        let sessions = dir.join("sessions");
        let encoded = sessions.join(encode_grok_path(&project));
        write_grok(&encoded, "only", "only reply");
        let roots = roots(&dir, sessions, dir.join("no-claude"));
        let cwd = project.join("sub");
        let feed = load_artifacts("grok", &cwd.to_string_lossy(), "", 0, &roots);
        assert_eq!(feed.cli.as_deref(), Some("grok"));
        assert!(
            feed.entries.iter().any(|entry| entry.body == "only reply"),
            "{feed:?}"
        );
        let shell = load_artifacts("zsh", &cwd.to_string_lossy(), "zsh", 0, &roots);
        assert!(shell.cli.is_none());
        assert!(shell.entries.is_empty());
        let titled = load_artifacts("zsh", &cwd.to_string_lossy(), "grok", 0, &roots);
        assert_eq!(titled.cli.as_deref(), Some("grok"));
        assert!(titled
            .entries
            .iter()
            .any(|entry| entry.body == "only reply"));
        let versioned = load_artifacts("grok-1.0.50", &cwd.to_string_lossy(), "", 0, &roots);
        assert_eq!(versioned.cli.as_deref(), Some("grok"));
        let status = load_artifacts(
            "zsh",
            &cwd.to_string_lossy(),
            "⠸ - Find a browser - Add pages - grok",
            0,
            &roots,
        );
        assert_eq!(status.cli.as_deref(), Some("grok"));
        let packaged = load_artifacts(
            "/Users/x/.grok/bin/grok-1.0.41-macos-aarch64",
            &cwd.to_string_lossy(),
            "",
            0,
            &roots,
        );
        assert_eq!(packaged.cli.as_deref(), Some("grok"));
        let other = load_artifacts("grokbot", &cwd.to_string_lossy(), "notes", 0, &roots);
        assert!(other.cli.is_none());
        let extra = load_artifacts("grok-extra", &cwd.to_string_lossy(), "", 0, &roots);
        assert!(extra.cli.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pane_process_selects_its_session_and_other_consoles_stay_out() {
        let dir = scratch("grok-pid");
        let project = dir.join("proj");
        fs::create_dir_all(&project).unwrap();
        let sessions = dir.join("sessions");
        let encoded = sessions.join(encode_grok_path(&project));
        write_grok(&encoded, "old", "old reply");
        write_grok(&encoded, "new", "new reply");
        let cwd = project.to_string_lossy().into_owned();
        fs::write(
            dir.join("active_sessions.json"),
            format!(
                "[{{\"session_id\":\"old\",\"pid\":42,\"cwd\":\"{cwd}\",\"opened_at\":\"2026-01-01T00:00:00Z\"}},{{\"session_id\":\"new\",\"pid\":99,\"cwd\":\"{cwd}\",\"opened_at\":\"2026-06-01T00:00:00Z\"}}]"
            ),
        )
        .unwrap();
        let roots = roots(&dir, sessions, dir.join("no-claude"));
        // Shell pid 7, Grok child pid 42. The newer session belongs to another console.
        let feed = load_for_family(
            "grok-1.0.50",
            &cwd,
            "⠙ - Thinking - grok",
            &[(7, 0), (42, 1)],
            &roots,
        );
        assert!(
            feed.entries.iter().any(|entry| entry.body == "old reply"),
            "{feed:?}"
        );
        assert!(feed.entries.iter().all(|entry| entry.body != "new reply"));
        let unbound = load_artifacts("grok", &cwd, "", 0, &roots);
        assert!(unbound.transcript_path.is_none(), "{unbound:?}");
        assert!(unbound.entries.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    fn case_dir(dir: &Path, name: &str) -> PathBuf {
        let case = dir.join(name);
        fs::create_dir_all(case.join("sessions")).unwrap();
        case
    }

    fn place_grok(dir: &Path, cwd: &str, session: &str, body: &str, summary: Option<&str>) {
        let encoded = dir.join("sessions").join(encode_grok_path(Path::new(cwd)));
        write_grok(&encoded, session, body);
        if let Some(summary) = summary {
            fs::write(encoded.join(session).join("summary.json"), summary).unwrap();
        }
    }

    fn write_active(dir: &Path, rows: &[(&str, u32, &str, &str)]) {
        let items: Vec<Value> = rows
            .iter()
            .map(|(id, pid, cwd, opened)| {
                serde_json::json!({
                    "session_id": id,
                    "pid": pid,
                    "cwd": cwd,
                    "opened_at": opened,
                })
            })
            .collect();
        fs::write(
            dir.join("active_sessions.json"),
            serde_json::to_vec(&items).unwrap(),
        )
        .unwrap();
    }

    fn worktree_summary(source: &str, label: &str, last_active: Option<&str>) -> String {
        let mut value = serde_json::json!({
            "session_kind": "worktree",
            "source_workspace_dir": source,
            "worktree_label": label,
        });
        if let Some(last_active) = last_active {
            value["last_active_at"] = serde_json::json!(last_active);
        }
        value.to_string()
    }

    fn grok_feed(dir: &Path, pane_cwd: &str) -> ArtifactFeed {
        let roots = roots(dir, dir.join("sessions"), dir.join("no-claude"));
        load_for_family("grok-1.0.70", pane_cwd, "grok", &[(7, 0), (42, 1)], &roots)
    }

    fn assert_session(feed: &ArtifactFeed, cwd: &str, session: &str, body: &str) {
        let path = feed.transcript_path.as_deref().expect("transcript");
        let encoded = encode_grok_path(Path::new(cwd));
        assert!(
            Path::new(path).ends_with(format!("{encoded}/{session}/chat_history.jsonl")),
            "{path}"
        );
        assert!(
            feed.entries.iter().any(|entry| entry.body == body),
            "{feed:?}"
        );
    }

    #[test]
    fn worktree_row_beats_same_pid_source_row() {
        let dir = scratch("grok-worktree");
        let case = case_dir(&dir, "beat");
        let source = "/repo/app";
        let worktree = "/home/u/.grok/worktrees/app/feat";
        place_grok(&case, source, "src-early", "early source reply", None);
        place_grok(&case, source, "src", "source reply", None);
        place_grok(
            &case,
            worktree,
            "wt",
            "worktree reply",
            Some(&worktree_summary(
                source,
                "feat",
                Some("2026-10-26T17:04:06Z"),
            )),
        );
        place_grok(&case, source, "other", "other console reply", None);
        write_active(
            &case,
            &[
                ("src-early", 42, source, "2026-10-26T16:00:00Z"),
                ("src", 42, source, "2026-10-26T16:42:22Z"),
                ("wt", 42, worktree, "2026-10-26T16:40:00Z"),
                ("other", 99, source, "2026-10-26T18:00:00Z"),
            ],
        );
        let feed = grok_feed(&case, source);
        assert_session(&feed, worktree, "wt", "worktree reply");
        let source_encoded = encode_grok_path(Path::new(source));
        let path = feed.transcript_path.as_deref().unwrap();
        assert!(
            !Path::new(path)
                .components()
                .any(|component| component.as_os_str() == source_encoded.as_str()),
            "{path}"
        );
        assert!(feed.entries.iter().all(|entry| {
            entry.body != "source reply"
                && entry.body != "early source reply"
                && entry.body != "other console reply"
        }));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ordinary_session_binding_unchanged() {
        let dir = scratch("grok-ordinary");
        let source = "/repo/app";

        let only = case_dir(&dir, "only");
        place_grok(&only, source, "src", "only reply", None);
        write_active(&only, &[("src", 42, source, "2026-10-26T16:00:00Z")]);
        assert_session(&grok_feed(&only, source), source, "src", "only reply");

        let pair = case_dir(&dir, "pair");
        place_grok(&pair, source, "early", "early reply", None);
        place_grok(&pair, source, "late", "late reply", None);
        write_active(
            &pair,
            &[
                ("early", 42, source, "2026-01-01T00:00:00Z"),
                ("late", 42, source, "2026-06-01T00:00:00Z"),
            ],
        );
        let pair_feed = grok_feed(&pair, source);
        assert_session(&pair_feed, source, "late", "late reply");
        assert!(pair_feed
            .entries
            .iter()
            .all(|entry| entry.body != "early reply"));

        let nested = case_dir(&dir, "nested");
        place_grok(&nested, source, "src", "parent reply", None);
        write_active(&nested, &[("src", 42, source, "2026-10-26T16:00:00Z")]);
        assert_session(
            &grok_feed(&nested, "/repo/app/sub"),
            source,
            "src",
            "parent reply",
        );

        let lone = case_dir(&dir, "lone-worktree");
        let worktree = "/home/u/.grok/worktrees/app/feat";
        place_grok(
            &lone,
            worktree,
            "wt",
            "lone worktree reply",
            Some(&worktree_summary(
                source,
                "feat",
                Some("2026-10-26T17:04:06Z"),
            )),
        );
        write_active(&lone, &[("wt", 42, worktree, "2026-10-26T16:40:00Z")]);
        assert_session(
            &grok_feed(&lone, source),
            worktree,
            "wt",
            "lone worktree reply",
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn later_worktree_activity_wins_over_newer_opened_at() {
        let dir = scratch("grok-worktree-rank");
        let source = "/repo/app";
        let busy = "/home/u/.grok/worktrees/app/old-busy";
        let idle = "/home/u/.grok/worktrees/app/new-idle";
        let subagent = "/home/u/.grok/worktrees/app/subagent-01a10000-0000-7000-8000-000000000099";

        let rank = case_dir(&dir, "rank");
        place_grok(&rank, source, "src", "source reply", None);
        place_grok(
            &rank,
            busy,
            "old-busy",
            "busy reply",
            Some(&worktree_summary(
                source,
                "old-busy",
                Some("2026-10-26T17:04:06Z"),
            )),
        );
        place_grok(
            &rank,
            idle,
            "new-idle",
            "idle reply",
            Some(&worktree_summary(
                source,
                "new-idle",
                Some("2026-10-26T16:42:00Z"),
            )),
        );
        place_grok(
            &rank,
            subagent,
            "sub-agent",
            "subagent reply",
            Some(r#"{"session_kind":"subagent","last_active_at":"2026-10-26T19:00:00Z"}"#),
        );
        write_active(
            &rank,
            &[
                ("src", 42, source, "2026-10-26T18:00:00Z"),
                ("old-busy", 42, busy, "2026-10-26T16:40:00Z"),
                ("new-idle", 42, idle, "2026-10-26T16:57:22Z"),
                ("sub-agent", 42, subagent, "2026-10-26T19:30:00Z"),
            ],
        );
        let ranked = grok_feed(&rank, source);
        assert_session(&ranked, busy, "old-busy", "busy reply");
        assert!(ranked.entries.iter().all(|entry| {
            entry.body != "source reply"
                && entry.body != "idle reply"
                && entry.body != "subagent reply"
        }));

        let opened = case_dir(&dir, "opened");
        let older = "/home/u/.grok/worktrees/app/older";
        let newer = "/home/u/.grok/worktrees/app/newer";
        let stamp = Some("2026-10-26T17:00:00Z");
        place_grok(
            &opened,
            older,
            "older",
            "older reply",
            Some(&worktree_summary(source, "older", stamp)),
        );
        place_grok(
            &opened,
            newer,
            "newer",
            "newer reply",
            Some(&worktree_summary(source, "newer", stamp)),
        );
        write_active(
            &opened,
            &[
                ("older", 42, older, "2026-10-26T16:00:00Z"),
                ("newer", 42, newer, "2026-10-26T16:57:22Z"),
            ],
        );
        assert_session(&grok_feed(&opened, source), newer, "newer", "newer reply");

        let missing = case_dir(&dir, "missing");
        place_grok(
            &missing,
            older,
            "older",
            "older missing reply",
            Some(&worktree_summary(source, "older", None)),
        );
        place_grok(
            &missing,
            newer,
            "newer",
            "newer missing reply",
            Some(&worktree_summary(source, "newer", None)),
        );
        write_active(
            &missing,
            &[
                ("older", 42, older, "2026-10-26T16:00:00Z"),
                ("newer", 42, newer, "2026-10-26T16:57:22Z"),
            ],
        );
        assert_session(
            &grok_feed(&missing, source),
            newer,
            "newer",
            "newer missing reply",
        );

        let tied = case_dir(&dir, "tied");
        let tie_a = "/home/u/.grok/worktrees/app/tie-a";
        let tie_b = "/home/u/.grok/worktrees/app/tie-b";
        place_grok(
            &tied,
            tie_a,
            "session-a",
            "session a reply",
            Some(&worktree_summary(source, "a", stamp)),
        );
        place_grok(
            &tied,
            tie_b,
            "session-b",
            "session b reply",
            Some(&worktree_summary(source, "b", stamp)),
        );
        write_active(
            &tied,
            &[
                ("session-a", 42, tie_a, "2026-10-26T16:00:00Z"),
                ("session-b", 42, tie_b, "2026-10-26T16:00:00Z"),
            ],
        );
        assert_session(
            &grok_feed(&tied, source),
            tie_b,
            "session-b",
            "session b reply",
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pane_title_beats_a_newer_session_on_the_same_pid() {
        let dir = scratch("grok-same-pid");
        let project = dir.join("proj");
        fs::create_dir_all(&project).unwrap();
        let sessions = dir.join("sessions");
        let encoded = sessions.join(encode_grok_path(&project));
        write_grok(&encoded, "live", "live reply");
        write_grok(&encoded, "ghost", "ghost reply");
        fs::write(
            encoded.join("live").join("summary.json"),
            "{\"generated_title\":\"Match sparkmux costs to /usage\"}\n",
        )
        .unwrap();
        let cwd = project.to_string_lossy().into_owned();
        fs::write(
            dir.join("active_sessions.json"),
            format!(
                "[{{\"session_id\":\"live\",\"pid\":42,\"cwd\":\"{cwd}\",\"opened_at\":\"2026-01-01T00:00:00Z\"}},{{\"session_id\":\"ghost\",\"pid\":42,\"cwd\":\"{cwd}\",\"opened_at\":\"2026-06-01T00:00:00Z\"}}]"
            ),
        )
        .unwrap();
        let roots = roots(&dir, sessions, dir.join("no-claude"));
        let feed = load_for_family(
            "grok-1.0.70",
            &cwd,
            "⠼ - Match sparkmux costs to /usage - grok",
            &[(7, 0), (42, 1)],
            &roots,
        );
        assert!(
            feed.entries.iter().any(|entry| entry.body == "live reply"),
            "{feed:?}"
        );
        assert!(feed.entries.iter().all(|entry| entry.body != "ghost reply"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pane_title_selects_the_named_session() {
        let dir = scratch("grok-title");
        let project = dir.join("proj");
        fs::create_dir_all(&project).unwrap();
        let sessions = dir.join("sessions");
        let encoded = sessions.join(encode_grok_path(&project));
        write_grok(&encoded, "alpha", "alpha reply");
        write_grok(&encoded, "beta", "beta reply");
        fs::write(
            encoded.join("beta").join("summary.json"),
            "{\"generated_title\":\"Revert MiniMax H3 V2 to Turbo\"}\n",
        )
        .unwrap();
        fs::write(
            encoded.join("alpha").join("summary.json"),
            "{\"generated_title\":\"Color the output panel\"}\n",
        )
        .unwrap();
        let roots = roots(&dir, sessions, dir.join("no-claude"));
        let cwd = project.to_string_lossy().into_owned();
        let feed = load_artifacts(
            "grok-1.0.50",
            &cwd,
            "⠙ - Thinking - Revert MiniMax H3 V2 to Turbo - grok",
            0,
            &roots,
        );
        assert!(
            feed.entries.iter().any(|entry| entry.body == "beta reply"),
            "{feed:?}"
        );
        assert!(feed.entries.iter().all(|entry| entry.body != "alpha reply"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn symlink_outside_the_root_is_ignored() {
        let dir = scratch("grok-link");
        let project = dir.join("proj");
        fs::create_dir_all(&project).unwrap();
        let outside = dir.join("outside.jsonl");
        fs::write(
            &outside,
            "{\"type\":\"assistant\",\"content\":\"secret-outside\"}\n",
        )
        .unwrap();
        let sessions = dir.join("sessions");
        let sess = sessions.join(encode_grok_path(&project)).join("s1");
        fs::create_dir_all(&sess).unwrap();
        std::os::unix::fs::symlink(&outside, sess.join("chat_history.jsonl")).unwrap();
        let roots = roots(&dir, sessions, dir.join("no-claude"));
        let feed = load_artifacts("grok", &project.to_string_lossy(), "", 0, &roots);
        assert!(feed.transcript_path.is_none(), "{feed:?}");
        assert!(feed.entries.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn claude_project_dir_is_found_from_cwd() {
        let dir = scratch("claude-find");
        let project = dir.join("repo");
        fs::create_dir_all(&project).unwrap();
        let projects = dir.join("projects");
        let encoded = encode_claude_path(&project).unwrap();
        let folder = projects.join(encoded);
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("abc.jsonl"),
            "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"hello from claude\"}}\n",
        )
        .unwrap();
        let roots = roots(&dir, dir.join("no-grok"), projects);
        let feed = load_artifacts("zsh", &project.to_string_lossy(), "Claude Code", 0, &roots);
        assert_eq!(feed.cli.as_deref(), Some("claude"));
        assert!(
            feed.entries
                .iter()
                .any(|entry| entry.body == "hello from claude"),
            "{feed:?}"
        );
        fs::write(
            folder.join("other.jsonl"),
            "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"other console\"}}\n",
        )
        .unwrap();
        let mixed = load_artifacts(
            "claude",
            &project.to_string_lossy(),
            "Claude Code",
            0,
            &roots,
        );
        assert!(mixed.transcript_path.is_none(), "{mixed:?}");
        assert!(mixed.entries.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_skips_a_partial_first_line() {
        let dir = scratch("tail");
        let path = dir.join("chat_history.jsonl");
        let first = "{\"type\":\"assistant\",\"content\":\"first record is deliberately long\"}\n";
        let second = "{\"type\":\"assistant\",\"content\":\"second record\"}\n";
        fs::write(&path, format!("{first}{second}")).unwrap();
        let (_, entries) = read_transcript(CliKind::Grok, &path, second.len() as u64 + 12).unwrap();
        assert!(
            entries.iter().any(|entry| entry.body == "second record"),
            "{entries:?}"
        );
        assert!(entries
            .iter()
            .all(|entry| entry.body != "first record is deliberately long"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn output_panel_is_wired_without_touching_the_pane() {
        let app = include_str!("../../src/App.tsx");
        assert!(app.contains("ArtifactPanel"));
        assert!(app.contains("outputOpen"));
        let bar = include_str!("../../src/chrome/StatusBar.tsx");
        assert!(bar.contains("status-output"));
        assert!(bar.contains("aria-label=\"Agent output\""));
        let panel = include_str!("../../src/chrome/ArtifactPanel.tsx");
        assert!(panel.contains("aria-label=\"Prompt Logs\""));
        assert!(!panel.contains("Your Prompts"));
        assert!(!panel.contains("artifact-stats-btn"));
        assert!(!panel.contains("artifact-graph-btn"));
        assert!(panel.contains("onCollapse"));
        assert!(panel.contains("paneArtifacts"));
        assert!(app.contains("outputPaneForTab"));
        assert!(app.contains("pid={outputPane?.pid ?? 0}"));
        assert!(panel.contains("pid"));
        let css = include_str!("../../src/index.css");
        assert!(css.contains(".artifact-item.user"));
        assert!(css.contains(".artifact-item.reasoning"));
        assert!(css.contains(".artifact-item.assistant"));
        let lib = include_str!("lib.rs");
        assert!(lib.contains("artifacts::pane_artifacts"));
    }

    fn write_agy_conv(root: &Path, id: &str, body: &str, full: Option<&str>) {
        let logs = root
            .join("brain")
            .join(id)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("transcript.jsonl"), body).unwrap();
        if let Some(full) = full {
            fs::write(logs.join("transcript_full.jsonl"), full).unwrap();
        }
    }

    #[test]
    fn agy_load_selects_the_workspace_transcript_and_unwraps_steps() {
        let dir = scratch("agy-load");
        let root = dir.join("antigravity-cli");
        let proj_a = dir.join("proj-a");
        let proj_b = dir.join("proj-b");
        fs::create_dir_all(proj_a.join("sub")).unwrap();
        fs::create_dir_all(&proj_b).unwrap();
        let id_a = "aaaaaaaa-1111-4111-8111-111111111111";
        let id_b = "bbbbbbbb-2222-4222-8222-222222222222";
        let short = concat!(
            "{\"step_index\":1,\"type\":\"USER_INPUT\",\"status\":\"DONE\",\"created_at\":\"2026-10-10T01:00:00Z\",\"content\":\"<USER_REQUEST>\\nfix the alignment\\n</USER_REQUEST>\\n<ADDITIONAL_METADATA>\\nlocal time\\n</ADDITIONAL_METADATA>\\n<USER_SETTINGS_CHANGE>\\nhide the model id\\n</USER_SETTINGS_CHANGE>\"}\n",
            "{\"step_index\":2,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"2026-10-10T01:00:05Z\",\"thinking\":\"check the cells\",\"content\":\"The grid is fixed.\",\"tool_calls\":[{\"name\":\"run_command\",\"args\":{\"CommandLine\":\"cargo test\",\"Cwd\":\"/tmp/proj-a\"}}]}\n",
            "{\"step_index\":3,\"type\":\"RUN_COMMAND\",\"source\":\"MODEL\",\"status\":\"ERROR\",\"created_at\":\"2026-10-10T01:00:09Z\",\"error\":\"command failed\",\"content\":\"cut preview\\nrest\",\"truncated_fields\":[\"content\"]}\n",
            "{\"step_index\":7,\"type\":\"SEARCH_WEB\",\"source\":\"MODEL\",\"status\":\"DONE\",\"created_at\":\"2026-10-10T01:00:10Z\",\"content\":\"The search returned Cloud Run\\nrest\"}\n",
            "{\"step_index\":8,\"type\":\"VIEW_FILE\",\"source\":\"MODEL\",\"status\":\"DONE\",\"content\":\"File Path: artifacts.rs\\nline\"}\n",
            "{\"step_index\":9,\"type\":\"LIST_DIRECTORY\",\"source\":\"MODEL\",\"status\":\"DONE\",\"content\":\"Listed the workspace\\nmore\"}\n",
            "{\"step_index\":10,\"type\":\"GREP_SEARCH\",\"source\":\"MODEL\",\"status\":\"DONE\",\"content\":\"Matched agy_tool_result\\nmore\"}\n",
            "{\"step_index\":11,\"type\":\"CODE_ACTION\",\"source\":\"MODEL\",\"status\":\"ERROR\",\"error\":\"edit failed\",\"content\":\"Could not apply the edit\\nmore\"}\n",
            "{\"step_index\":12,\"type\":\"GENERIC\",\"source\":\"SYSTEM\",\"content\":\"generic system record\"}\n",
            "{\"step_index\":4,\"type\":\"CHECKPOINT\",\"status\":\"DONE\",\"content\":\"checkpoint secret\"}\n",
            "{\"step_index\":5,\"type\":\"SYSTEM_MESSAGE\",\"source\":\"SYSTEM\",\"status\":\"DONE\",\"content\":\"system bookkeeping\"}\n",
            "{\"step_index\":6,\"type\":\"CONVERSATION_HISTORY\",\"content\":\"old conversation history\"}\n",
        );
        let full = concat!(
            "{\"step_index\":3,\"type\":\"RUN_COMMAND\",\"source\":\"MODEL\",\"status\":\"ERROR\",\"content\":\"untruncated tool line\\nrest of the command output\"}\n",
        );
        write_agy_conv(&root, id_a, short, Some(full));
        write_agy_conv(
            &root,
            id_b,
            "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"content\":\"other workspace reply\"}\n",
            None,
        );
        // Editor markdown is not the CLI transcript, even when it sits beside the store.
        let editor = dir.join("antigravity").join("brain").join(id_a);
        fs::create_dir_all(&editor).unwrap();
        fs::write(editor.join("task.md"), "editor brain markdown").unwrap();
        fs::create_dir_all(root.join("cache")).unwrap();
        let cwd_a = proj_a.to_string_lossy();
        let cwd_b = proj_b.to_string_lossy();
        fs::write(
            root.join("cache").join("last_conversations.json"),
            format!(
                "{{\"{cwd_a}\":\"{id_a}\",\"{cwd_b}\":\"{id_b}\",\"file://{cwd_a}\":\"{id_a}\"}}"
            ),
        )
        .unwrap();
        let mut roots = roots(&dir, dir.join("no-grok"), dir.join("no-claude"));
        roots.agy_root = root;

        let feed = load_artifacts("agy", &cwd_a, "", 0, &roots);
        assert_eq!(feed.cli.as_deref(), Some("antigravity"));
        let blob = feed
            .entries
            .iter()
            .map(|entry| format!("{} {} {}", entry.kind, entry.label, entry.body))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(blob.contains("user You fix the alignment"), "{blob}");
        assert!(!blob.contains("ADDITIONAL_METADATA"), "{blob}");
        assert!(!blob.contains("USER_SETTINGS_CHANGE"), "{blob}");
        assert!(
            blob.contains("reasoning Thinking check the cells"),
            "{blob}"
        );
        assert!(
            blob.contains("assistant Assistant The grid is fixed."),
            "{blob}"
        );
        assert!(
            blob.contains("tool run_command CommandLine: cargo test"),
            "{blob}"
        );
        assert!(blob.contains("Cwd: /tmp/proj-a"), "{blob}");
        assert!(
            blob.contains("tool_result Result untruncated tool line"),
            "{blob}"
        );
        assert!(
            blob.contains("tool_result Result The search returned Cloud Run"),
            "{blob}"
        );
        assert!(
            blob.contains("tool_result Result File Path: artifacts.rs"),
            "{blob}"
        );
        assert!(
            blob.contains("tool_result Result Listed the workspace"),
            "{blob}"
        );
        assert!(
            blob.contains("tool_result Result Matched agy_tool_result"),
            "{blob}"
        );
        assert!(
            blob.contains("tool_result Result Could not apply the edit"),
            "{blob}"
        );
        assert!(!blob.contains("cut preview"), "{blob}");
        assert!(!blob.contains("generic system record"), "{blob}");
        assert!(!blob.contains("checkpoint secret"), "{blob}");
        assert!(!blob.contains("system bookkeeping"), "{blob}");
        assert!(!blob.contains("old conversation history"), "{blob}");
        assert!(!blob.contains("other workspace reply"), "{blob}");
        assert!(!blob.contains("editor brain markdown"), "{blob}");

        let nested = proj_a.join("sub");
        let from_child = load_artifacts("agy", &nested.to_string_lossy(), "", 0, &roots);
        assert!(
            from_child
                .entries
                .iter()
                .any(|entry| entry.body == "fix the alignment"),
            "{from_child:?}"
        );

        let titled = load_artifacts("zsh", &cwd_a, "Sparkmux - Antigravity", 0, &roots);
        assert_eq!(titled.cli.as_deref(), Some("antigravity"));
        let titled_agy = load_artifacts("zsh", &cwd_a, "agent agy", 0, &roots);
        assert_eq!(titled_agy.cli.as_deref(), Some("antigravity"));
        assert!(titled.transcript_path.is_some(), "{titled:?}");
        assert!(
            titled
                .entries
                .iter()
                .any(|entry| entry.body == "fix the alignment"),
            "{titled:?}"
        );

        let other = load_artifacts("agy", &cwd_b, "Antigravity", 0, &roots);
        assert!(
            other
                .entries
                .iter()
                .any(|entry| entry.body == "other workspace reply"),
            "{other:?}"
        );
        assert!(other
            .entries
            .iter()
            .all(|entry| entry.body != "fix the alignment"));

        let versioned = load_artifacts("/usr/local/bin/agy-1.2.3", &cwd_a, "", 0, &roots);
        assert_eq!(versioned.cli.as_deref(), Some("antigravity"));
        let windows = load_artifacts("agy.exe", &cwd_a, "", 0, &roots);
        assert_eq!(windows.cli.as_deref(), Some("antigravity"));

        let empty = load_artifacts("agy", "/tmp/sparkmux-no-agy-workspace", "", 0, &roots);
        assert_eq!(empty.cli.as_deref(), Some("antigravity"));
        assert!(empty.transcript_path.is_none(), "{empty:?}");
        assert!(empty.entries.is_empty());

        let shell = load_artifacts("zsh", &cwd_a, "zsh", 0, &roots);
        assert!(shell.cli.is_none(), "{shell:?}");
        let bot = load_artifacts("agybot", &cwd_a, "notes", 0, &roots);
        assert!(bot.cli.is_none(), "{bot:?}");
        let extra = load_artifacts("agy-extra", &cwd_a, "", 0, &roots);
        assert!(extra.cli.is_none(), "{extra:?}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_symlink_outside_the_store_is_ignored() {
        let dir = scratch("agy-link");
        let root = dir.join("antigravity-cli");
        let project = dir.join("proj");
        fs::create_dir_all(&project).unwrap();
        let outside = dir.join("outside.jsonl");
        fs::write(
            &outside,
            "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"secret-outside\"}\n",
        )
        .unwrap();
        let id = "cccccccc-3333-4333-8333-333333333333";
        let logs = root
            .join("brain")
            .join(id)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&logs).unwrap();
        std::os::unix::fs::symlink(&outside, logs.join("transcript.jsonl")).unwrap();
        fs::create_dir_all(root.join("cache")).unwrap();
        let cwd = project.to_string_lossy();
        fs::write(
            root.join("cache").join("last_conversations.json"),
            format!("{{\"{cwd}\":\"{id}\"}}"),
        )
        .unwrap();
        let mut roots = roots(&dir, dir.join("no-grok"), dir.join("no-claude"));
        roots.agy_root = root;
        let feed = load_artifacts("agy", &cwd, "Antigravity", 0, &roots);
        assert_eq!(feed.cli.as_deref(), Some("antigravity"));
        assert!(feed.transcript_path.is_none(), "{feed:?}");
        assert!(feed.entries.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_presence_lock_resolves_to_transcript() {
        let dir = scratch("agy-presence");
        let root = dir.join("antigravity-cli");
        let id = "11111111-2222-3333-4444-555555555555";
        let logs = root
            .join("brain")
            .join(id)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&logs).unwrap();
        let transcript = logs.join("transcript.jsonl");
        fs::write(
            &transcript,
            "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"hello from agy\"}\n",
        )
        .unwrap();

        let presence_dir = root.join("presence");
        fs::create_dir_all(&presence_dir).unwrap();
        let lock_path = presence_dir.join(format!("{id}.lock"));
        fs::write(&lock_path, "").unwrap();

        let resolved = transcript_from_open(CliKind::Antigravity, &lock_path, &root);
        assert_eq!(
            resolved.and_then(|p| p.canonicalize().ok()),
            Some(transcript.canonicalize().unwrap())
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_opened_transcripts_finds_held_presence_lock() {
        let dir = scratch("agy-opened-lock");
        let root = dir.join("antigravity-cli");
        let id = "22222222-3333-4444-5555-666666666666";
        let logs = root
            .join("brain")
            .join(id)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&logs).unwrap();
        let transcript = logs.join("transcript.jsonl");
        fs::write(
            &transcript,
            "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"active session\"}\n",
        )
        .unwrap();

        let presence_dir = root.join("presence");
        fs::create_dir_all(&presence_dir).unwrap();
        let lock_path = presence_dir.join(format!("{id}.lock"));
        fs::write(&lock_path, "").unwrap();

        let _held_file = File::open(&lock_path).unwrap();
        let family = [(std::process::id(), 0u8)];
        let hits = opened_transcripts(CliKind::Antigravity, &family, &root);
        assert_eq!(
            hits.len(),
            1,
            "expected 1 hit from held presence lock: {hits:?}"
        );
        assert_eq!(
            hits[0].canonicalize().unwrap(),
            transcript.canonicalize().unwrap()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_multiple_tabs_same_cwd_bind_to_their_own_process() {
        let dir = scratch("agy-multi-tabs");
        let root = dir.join("antigravity-cli");
        let project = dir.join("proj");
        fs::create_dir_all(&project).unwrap();

        let id1 = "aaaaaaaa-1111-2222-3333-444444444444";
        let logs1 = root
            .join("brain")
            .join(id1)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&logs1).unwrap();
        let transcript1 = logs1.join("transcript.jsonl");
        fs::write(
            &transcript1,
            "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"tab 1 reply\"}\n",
        )
        .unwrap();

        let id2 = "bbbbbbbb-1111-2222-3333-444444444444";
        let logs2 = root
            .join("brain")
            .join(id2)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&logs2).unwrap();
        let transcript2 = logs2.join("transcript.jsonl");
        fs::write(
            &transcript2,
            "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"tab 2 reply\"}\n",
        )
        .unwrap();

        let presence_dir = root.join("presence");
        fs::create_dir_all(&presence_dir).unwrap();
        let lock1_path = presence_dir.join(format!("{id1}.lock"));
        fs::write(&lock1_path, "").unwrap();
        let lock2_path = presence_dir.join(format!("{id2}.lock"));
        fs::write(&lock2_path, "").unwrap();

        // last_conversations.json was overwritten by tab 2
        fs::create_dir_all(root.join("cache")).unwrap();
        let cwd = project.to_string_lossy();
        fs::write(
            root.join("cache").join("last_conversations.json"),
            format!("{{\"{cwd}\":\"{id2}\"}}"),
        )
        .unwrap();

        let mut roots = roots(&dir, dir.join("no-grok"), dir.join("no-claude"));
        roots.agy_root = root;

        // Process for Tab 1 holds lock1
        let _held_file = File::open(&lock1_path).unwrap();
        let family_tab1 = [(std::process::id(), 0u8)];

        let selected = select_agy(&cwd, &family_tab1, &roots);
        assert_eq!(
            selected.and_then(|p| p.canonicalize().ok()),
            Some(transcript1.canonicalize().unwrap()),
            "tab 1 must resolve to transcript 1 via held presence lock, not overwritten last_conversations"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_fresh_tab2_without_prompt_does_not_show_tab1_session() {
        let dir = scratch("agy-fresh-tab2");
        let root = dir.join("antigravity-cli");
        let project = dir.join("proj");
        fs::create_dir_all(&project).unwrap();

        // Tab 1 has an active conversation and transcript
        let id1 = "aaaaaaaa-1111-2222-3333-444444444444";
        let logs1 = root
            .join("brain")
            .join(id1)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&logs1).unwrap();
        let transcript1 = logs1.join("transcript.jsonl");
        fs::write(
            &transcript1,
            "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"tab 1 reply\"}\n",
        )
        .unwrap();

        // Tab 2 was just launched in the same folder: it holds a presence lock / db for id2,
        // OR Tab 1 holds an exclusive flock on id1.lock while Tab 2 is still at the welcome screen.
        let id2 = "bbbbbbbb-1111-2222-3333-444444444444";
        let presence_dir = root.join("presence");
        fs::create_dir_all(&presence_dir).unwrap();
        let lock1_path = presence_dir.join(format!("{id1}.lock"));
        fs::write(&lock1_path, "").unwrap();
        let lock2_path = presence_dir.join(format!("{id2}.lock"));
        fs::write(&lock2_path, "").unwrap();

        // last_conversations.json still points to Tab 1's session id1
        fs::create_dir_all(root.join("cache")).unwrap();
        let cwd = project.to_string_lossy();
        fs::write(
            root.join("cache").join("last_conversations.json"),
            format!("{{\"{cwd}\":\"{id1}\"}}"),
        )
        .unwrap();

        let mut roots = roots(&dir, dir.join("no-grok"), dir.join("no-claude"));
        roots.agy_root = root;

        // Case A: Tab 2 process has opened its own lock2 (or db2), but transcript2 doesn't exist on disk yet.
        {
            let _held_lock2 = File::open(&lock2_path).unwrap();
            let family_tab2 = [(std::process::id(), 0u8)];
            let selected = select_agy(&cwd, &family_tab2, &roots);
            assert!(
                selected.is_none(),
                "tab 2 with its own unprompted session must not fall back to tab 1's transcript: {selected:?}"
            );
        }

        // Case B: Tab 1 holds an OS flock on lock1, and Tab 2 has not opened any session lock yet.
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            unsafe extern "C" {
                fn flock(fd: i32, operation: i32) -> i32;
            }
            let lock1_file = File::open(&lock1_path).unwrap();
            let rc = unsafe { flock(lock1_file.as_raw_fd(), 2 | 4) };
            assert_eq!(rc, 0);

            // Family for Tab 2 is a process that does not have lock1 or lock2 open in its fds
            // (use pid 1 which has no open files in our scratch dir).
            let family_tab2 = [(1, 0u8)];
            let selected = select_agy(&cwd, &family_tab2, &roots);
            assert!(
                selected.is_none(),
                "tab 2 must not claim tab 1's transcript while tab 1 holds the flock: {selected:?}"
            );

            unsafe {
                let _ = flock(lock1_file.as_raw_fd(), 8);
            }
        }

        // Case C: Tab 1 runs `/new` -> it closes lock1.lock, opens lock3.lock (no transcript3 yet),
        // while keeping directory fds open on brain/id1/.system_generated.
        // Tab 1 must show empty logs (None), NOT the old id1 transcript or another tab's transcript.
        let id3 = "cccccccc-1111-2222-3333-444444444444";
        let lock3_path = presence_dir.join(format!("{id3}.lock"));
        fs::write(&lock3_path, "").unwrap();
        {
            let _held_lock3 = File::open(&lock3_path).unwrap();
            let _stale_brain_dir = File::open(logs1.parent().unwrap()).unwrap();
            let family_tab1_after_new = [(std::process::id(), 0u8)];
            let selected = select_agy(&cwd, &family_tab1_after_new, &roots);
            assert!(
                selected.is_none(),
                "after /new, tab 1 with new lock3 (no transcript yet) and stale brain dir fd must return None: {selected:?}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    fn agy_logs(root: &Path, id: &str, body: &str) -> PathBuf {
        let logs = root
            .join("brain")
            .join(id)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&logs).unwrap();
        let transcript = logs.join("transcript.jsonl");
        fs::write(&transcript, body).unwrap();
        transcript
    }

    #[test]
    fn agy_parent_transcript_is_the_conversation_that_spawned_the_other() {
        let dir = scratch("agy-parent-fn");
        let root = dir.join("antigravity-cli");
        let parent_id = "11111111-1111-4111-8111-111111111111";
        let child_id = "22222222-2222-4222-8222-222222222222";
        let parent = agy_logs(
            &root,
            parent_id,
            &format!(
                "{{\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[{{\"name\":\"invoke_subagent\"}}]}}\n\
                 {{\"type\":\"GENERIC\",\"content\":\"Created the following subagent: {{\\\"conversationId\\\": \\\"{child_id}\\\"}}\"}}\n"
            ),
        );
        let child = agy_logs(
            &root,
            child_id,
            "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"working\"}\n",
        );
        let picked = agy_parent_transcript(&[child.clone(), parent.clone()]);
        assert_eq!(picked, Some(parent));
        assert!(agy_parent_transcript(&[child]).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_open_subagent_db_does_not_replace_the_parent() {
        let dir = scratch("agy-sub-dbs");
        let root = dir.join("antigravity-cli");
        let project = dir.join("proj");
        fs::create_dir_all(&project).unwrap();
        let parent_id = "11111111-1111-4111-8111-111111111111";
        let child_id = "22222222-2222-4222-8222-222222222222";
        let parent = agy_logs(
            &root,
            parent_id,
            &format!(
                "{{\"type\":\"USER_INPUT\",\"content\":\"do the upgrade\"}}\n\
                 {{\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[{{\"name\":\"invoke_subagent\",\"args\":{{\"Role\":\"\\\"Spark Model\\\"\"}}}}]}}\n\
                 {{\"type\":\"GENERIC\",\"content\":\"Created the following subagent: {{\\\"conversationId\\\": \\\"{child_id}\\\"}}\"}}\n"
            ),
        );
        let _child = agy_logs(
            &root,
            child_id,
            "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"child is newer\"}\n",
        );
        let conversations = root.join("conversations");
        fs::create_dir_all(&conversations).unwrap();
        let parent_db = conversations.join(format!("{parent_id}.db"));
        let child_db = conversations.join(format!("{child_id}.db"));
        fs::write(&parent_db, b"parent").unwrap();
        fs::write(&child_db, b"child").unwrap();
        fs::create_dir_all(root.join("cache")).unwrap();
        let cwd = project.to_string_lossy().to_string();
        fs::write(
            root.join("cache").join("last_conversations.json"),
            format!("{{\"{cwd}\":\"{child_id}\"}}"),
        )
        .unwrap();
        let _parent_db = File::open(&parent_db).unwrap();
        let _child_db = File::open(&child_db).unwrap();
        let mut roots = roots(&dir, dir.join("no-grok"), dir.join("no-claude"));
        roots.agy_root = root;
        let selected = select_agy(&cwd, &[(std::process::id(), 0)], &roots);
        assert_eq!(
            selected.as_ref().and_then(|path| path.canonicalize().ok()),
            Some(parent.canonicalize().unwrap()),
            "a newer subagent database must not become the pane transcript: {selected:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_presence_lock_past_many_fds_beats_a_newer_subagent() {
        let dir = scratch("agy-sub-lock");
        let root = dir.join("antigravity-cli");
        let project = dir.join("proj");
        fs::create_dir_all(&project).unwrap();
        let parent_id = "33333333-3333-4333-8333-333333333333";
        let child_id = "44444444-4444-4444-8444-444444444444";
        let parent = agy_logs(
            &root,
            parent_id,
            &format!(
                "{{\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[{{\"name\":\"invoke_subagent\"}}]}}\n\
                 {{\"type\":\"GENERIC\",\"content\":\"conversationId {child_id}\"}}\n"
            ),
        );
        let _child = agy_logs(
            &root,
            child_id,
            "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"still writing\"}\n",
        );
        let conversations = root.join("conversations");
        fs::create_dir_all(&conversations).unwrap();
        let child_db = conversations.join(format!("{child_id}.db"));
        fs::write(&child_db, b"child").unwrap();
        let presence = root.join("presence");
        fs::create_dir_all(&presence).unwrap();
        let lock = presence.join(format!("{parent_id}.lock"));
        fs::write(&lock, b"").unwrap();
        fs::create_dir_all(root.join("cache")).unwrap();
        let cwd = project.to_string_lossy().to_string();
        fs::write(
            root.join("cache").join("last_conversations.json"),
            format!("{{\"{cwd}\":\"{child_id}\"}}"),
        )
        .unwrap();

        let mut held = Vec::new();
        held.push(File::open(&child_db).unwrap());
        for i in 0..80 {
            let filler = dir.join(format!("filler-{i}"));
            fs::write(&filler, b"x").unwrap();
            held.push(File::open(&filler).unwrap());
        }
        held.push(File::open(&lock).unwrap());

        let mut roots = roots(&dir, dir.join("no-grok"), dir.join("no-claude"));
        roots.agy_root = root;
        let selected = select_agy(&cwd, &[(std::process::id(), 0)], &roots);
        assert_eq!(
            selected.as_ref().and_then(|path| path.canonicalize().ok()),
            Some(parent.canonicalize().unwrap()),
            "the human session lock must win over a newer subagent database: {selected:?}"
        );
        let _ = fs::remove_dir_all(&dir);
        drop(held);
    }

    #[test]
    fn claude_detects_bedrock_and_symbol_titles() {
        assert_eq!(cli_kind("✳ Claude Code"), Some(CliKind::Claude));
        assert_eq!(cli_kind("Claude Code"), Some(CliKind::Claude));
        assert_eq!(
            cli_kind("✳ Claude Code (Amazon Bedrock)"),
            Some(CliKind::Claude)
        );
        assert_eq!(cli_kind("Claude Code (Bedrock)"), Some(CliKind::Claude));
        assert_eq!(cli_kind("[Bedrock] Claude Code"), Some(CliKind::Claude));
        assert_eq!(cli_kind("Claude - Amazon Bedrock"), Some(CliKind::Claude));
        assert_eq!(cli_kind("claude-code"), Some(CliKind::Claude));
        assert_eq!(
            cli_kind("/Users/x/.local/share/claude/versions/2.1.296"),
            Some(CliKind::Claude)
        );
        assert_eq!(
            cli_kind("C:\\Users\\x\\AppData\\Local\\claude\\versions\\2.1.296.exe"),
            Some(CliKind::Claude)
        );
        assert_eq!(
            cli_kind("✳ Plan: Refactor auth flow"),
            Some(CliKind::Claude)
        );
        assert_eq!(cli_kind("◐ Planning..."), Some(CliKind::Claude));
        assert_eq!(cli_kind("◑ Ready to execute"), Some(CliKind::Claude));
        assert_eq!(cli_kind("vim claude.txt"), None);
    }

    #[test]
    fn claude_selects_active_transcript_when_family_is_present() {
        let dir = scratch("claude-active");
        let project = dir.join("repo");
        fs::create_dir_all(&project).unwrap();
        let projects = dir.join("projects");
        let encoded = encode_claude_path(&project).unwrap();
        let folder = projects.join(encoded);
        fs::create_dir_all(&folder).unwrap();

        let old_file = folder.join("old.jsonl");
        fs::write(
            &old_file,
            "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"older reply\"}}\n",
        )
        .unwrap();

        // Give old file an older mtime
        std::thread::sleep(std::time::Duration::from_millis(50));

        let new_file = folder.join("new.jsonl");
        fs::write(
            &new_file,
            "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"active reply\"}}\n",
        )
        .unwrap();

        let roots = roots(&dir, dir.join("no-grok"), projects);
        // With family (live pane process), it picks the latest active session
        let feed = load_for_family(
            "2.1.296",
            &project.to_string_lossy(),
            "✳ Claude Code",
            &[(100, 0), (101, 1)],
            &roots,
        );
        assert_eq!(feed.cli.as_deref(), Some("claude"));
        assert_eq!(
            feed.transcript_path.as_deref(),
            Some(new_file.canonicalize().unwrap().to_str().unwrap())
        );
        assert!(
            feed.entries
                .iter()
                .any(|entry| entry.body == "active reply"),
            "{feed:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn claude_multiple_tabs_in_same_session_do_not_join_or_clear_each_other() {
        let dir = scratch("claude-multi-tab");
        let project = dir.join("repo");
        fs::create_dir_all(&project).unwrap();
        let cwd = project.to_string_lossy().to_string();
        let claude_root = dir.join("claude");
        let projects = claude_root.join("projects");
        let sessions = claude_root.join("sessions");
        let encoded = encode_claude_path(&project).unwrap();
        let folder = projects.join(&encoded);
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(&sessions).unwrap();

        let id1 = "11111111-aaaa-bbbb-cccc-111111111111";
        let id2 = "22222222-aaaa-bbbb-cccc-222222222222";
        let id3 = "33333333-aaaa-bbbb-cccc-333333333333";

        let file1 = folder.join(format!("{id1}.jsonl"));
        fs::write(
            &file1,
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"tab 1 prompt\"}}\n\
             {\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"tab 1 reply\"}}\n",
        )
        .unwrap();

        let pid_tab1: u32 = 1001;
        let pid_tab2: u32 = 2002;
        fs::write(
            sessions.join(format!("{pid_tab1}.json")),
            format!(
                "{{\"pid\":{pid_tab1},\"sessionId\":\"{id1}\",\"cwd\":\"{cwd}\",\"startedAt\":1000,\"kind\":\"interactive\"}}"
            ),
        )
        .unwrap();
        fs::write(
            sessions.join(format!("{pid_tab2}.json")),
            format!(
                "{{\"pid\":{pid_tab2},\"sessionId\":\"{id2}\",\"cwd\":\"{cwd}\",\"startedAt\":2000,\"kind\":\"interactive\"}}"
            ),
        )
        .unwrap();

        let roots = roots(&dir, dir.join("no-grok"), projects);
        let family_tab1 = [(1000, 0), (pid_tab1, 1)];
        let family_tab2 = [(2000, 0), (pid_tab2, 1)];

        // 1. Tab 2 has launched `claude` (session id2 in 2002.json) before sending any prompt
        // (id2.jsonl does not exist yet). Tab 2 must NOT fall back to Tab 1's transcript.
        let feed_tab1 = load_for_family("2.1.312", &cwd, "✳ Claude Code", &family_tab1, &roots);
        let feed_tab2 = load_for_family("2.1.312", &cwd, "✳ Claude Code", &family_tab2, &roots);
        assert_eq!(
            feed_tab1.transcript_path.as_deref(),
            Some(file1.canonicalize().unwrap().to_str().unwrap())
        );
        assert!(
            feed_tab2.transcript_path.is_none() && feed_tab2.entries.is_empty(),
            "unprompted tab 2 must not join tab 1's prompt logs: {feed_tab2:?}"
        );

        // 2. Tab 2 sends a prompt, creating id2.jsonl with a newer mtime than id1.jsonl.
        // Tab 1 must stay bound to id1.jsonl while Tab 2 binds to id2.jsonl.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let file2 = folder.join(format!("{id2}.jsonl"));
        fs::write(
            &file2,
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"tab 2 prompt\"}}\n\
             {\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"tab 2 reply\"}}\n",
        )
        .unwrap();

        let feed_tab1 = load_for_family("2.1.312", &cwd, "✳ Claude Code", &family_tab1, &roots);
        let feed_tab2 = load_for_family("2.1.312", &cwd, "✳ Claude Code", &family_tab2, &roots);
        assert_eq!(
            feed_tab1.transcript_path.as_deref(),
            Some(file1.canonicalize().unwrap().to_str().unwrap()),
            "tab 1 must remain on its own transcript even when tab 2 is newer"
        );
        assert_eq!(
            feed_tab2.transcript_path.as_deref(),
            Some(file2.canonicalize().unwrap().to_str().unwrap())
        );

        // 3. Tab 2 runs `/new` (updating 2002.json in place to id3).
        // Case 3a: Before id3.jsonl is written, Tab 2 clears to None while Tab 1 keeps id1.jsonl.
        fs::write(
            sessions.join(format!("{pid_tab2}.json")),
            format!(
                "{{\"pid\":{pid_tab2},\"sessionId\":\"{id3}\",\"cwd\":\"{cwd}\",\"startedAt\":2000,\"updatedAt\":3000,\"kind\":\"interactive\"}}"
            ),
        )
        .unwrap();
        let feed_tab1_after_new =
            load_for_family("2.1.312", &cwd, "✳ Claude Code", &family_tab1, &roots);
        let feed_tab2_after_new =
            load_for_family("2.1.312", &cwd, "✳ Claude Code", &family_tab2, &roots);
        assert_eq!(
            feed_tab1_after_new.transcript_path.as_deref(),
            Some(file1.canonicalize().unwrap().to_str().unwrap()),
            "tab 2 running /new must not clear tab 1's prompt logs"
        );
        assert!(feed_tab1_after_new
            .entries
            .iter()
            .any(|e| e.body == "tab 1 prompt"));
        assert!(
            feed_tab2_after_new.transcript_path.is_none() && feed_tab2_after_new.entries.is_empty(),
            "tab 2 after /new must clear its own prompt logs: {feed_tab2_after_new:?}"
        );

        // Case 3b: Claude writes a reset/command record to id3.jsonl (making id3.jsonl the newest file).
        // Tab 1 STILL keeps id1.jsonl and its prompt logs; Tab 2 binds to id3.jsonl (with empty prompt logs).
        std::thread::sleep(std::time::Duration::from_millis(20));
        let file3 = folder.join(format!("{id3}.jsonl"));
        fs::write(
            &file3,
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"<command-name>/new</command-name>\"}}\n",
        )
        .unwrap();
        let feed_tab1_with_file3 =
            load_for_family("2.1.312", &cwd, "✳ Claude Code", &family_tab1, &roots);
        let feed_tab2_with_file3 =
            load_for_family("2.1.312", &cwd, "✳ Claude Code", &family_tab2, &roots);
        assert_eq!(
            feed_tab1_with_file3.transcript_path.as_deref(),
            Some(file1.canonicalize().unwrap().to_str().unwrap())
        );
        assert!(feed_tab1_with_file3
            .entries
            .iter()
            .any(|e| e.body == "tab 1 prompt"));
        assert_eq!(
            feed_tab2_with_file3.transcript_path.as_deref(),
            Some(file3.canonicalize().unwrap().to_str().unwrap())
        );
        assert!(
            feed_tab2_with_file3.entries.is_empty(),
            "tab 2 after /new has empty entries: {feed_tab2_with_file3:?}"
        );

        // 4. Live PID ownership exclusion: if a live process (std::process::id()) holds id1 in
        // sessions/<pid>.json, an unregistered pane family must not steal id1.jsonl.
        let _ = fs::remove_file(&file2);
        let _ = fs::remove_file(&file3);
        let _ = fs::remove_file(sessions.join(format!("{pid_tab1}.json")));
        let _ = fs::remove_file(sessions.join(format!("{pid_tab2}.json")));
        let live_pid = std::process::id();
        fs::write(
            sessions.join(format!("{live_pid}.json")),
            format!(
                "{{\"pid\":{live_pid},\"sessionId\":\"{id1}\",\"cwd\":\"{cwd}\",\"startedAt\":1000,\"kind\":\"interactive\"}}"
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            let other_family = [(999_991, 0)];
            let feed_other =
                load_for_family("2.1.312", &cwd, "✳ Claude Code", &other_family, &roots);
            assert!(
                feed_other.transcript_path.is_none(),
                "unregistered pane must not steal transcript held by another live claude pid: {feed_other:?}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_prompts_are_all_preserved_across_many_tool_steps() {
        let dir = scratch("many-turns");
        let path = dir.join("transcript.jsonl");
        let mut content = String::new();

        // Turn 1
        content.push_str(
            "{\"type\":\"USER_INPUT\",\"content\":\"<USER_REQUEST>First prompt</USER_REQUEST>\"}\n",
        );
        for i in 0..40 {
            content.push_str(&format!(
                "{{\"type\":\"PLANNER_RESPONSE\",\"thinking\":\"thinking {i}\",\"content\":\"reply {i}\",\"tool_calls\":[{{\"name\":\"run\",\"arguments\":{{\"cmd\":\"ls {i}\"}}}}]}}\n"
            ));
            content.push_str(&format!(
                "{{\"type\":\"RUN_COMMAND\",\"content\":\"result {i}\"}}\n"
            ));
        }

        // Turn 2
        content.push_str("{\"type\":\"USER_INPUT\",\"content\":\"<USER_REQUEST>Second prompt</USER_REQUEST>\"}\n");
        for i in 40..80 {
            content.push_str(&format!(
                "{{\"type\":\"PLANNER_RESPONSE\",\"thinking\":\"thinking {i}\",\"content\":\"reply {i}\",\"tool_calls\":[{{\"name\":\"run\",\"arguments\":{{\"cmd\":\"ls {i}\"}}}}]}}\n"
            ));
            content.push_str(&format!(
                "{{\"type\":\"RUN_COMMAND\",\"content\":\"result {i}\"}}\n"
            ));
        }

        // Turn 3
        content.push_str(
            "{\"type\":\"USER_INPUT\",\"content\":\"<USER_REQUEST>Third prompt</USER_REQUEST>\"}\n",
        );
        content.push_str("{\"type\":\"PLANNER_RESPONSE\",\"content\":\"Final reply\"}\n");

        fs::write(&path, content).unwrap();

        let (_len, entries) = read_transcript(CliKind::Antigravity, &path, MAX_TAIL).unwrap();
        let user_prompts: Vec<&str> = entries
            .iter()
            .filter(|e| e.kind == "user")
            .map(|e| e.body.as_str())
            .collect();

        assert_eq!(
            user_prompts,
            vec!["First prompt", "Second prompt", "Third prompt"],
            "All user prompts must be preserved regardless of intermediate tool steps"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_user_query_handles_metadata_and_raw_requests() {
        // Tagged user request with metadata
        let tagged = "<USER_REQUEST>\nFix the bug\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\ntime=now\n</ADDITIONAL_METADATA>";
        assert_eq!(extract_user_query(tagged), "Fix the bug");

        // Grok tagged user query
        let grok_query = "<user_query>\nBuild the prompt graph\n</user_query>";
        assert_eq!(extract_user_query(grok_query), "Build the prompt graph");

        // Untagged request with metadata stripped
        let untagged = "Fix the bug\n<ADDITIONAL_METADATA>\ntime=now\n</ADDITIONAL_METADATA>";
        assert_eq!(extract_user_query(untagged), "Fix the bug");

        // Plain prompt
        assert_eq!(extract_user_query("Plain prompt"), "Plain prompt");

        // Pure metadata returns empty
        let pure_meta = "<ADDITIONAL_METADATA>\ntime=now\n</ADDITIONAL_METADATA>";
        assert_eq!(extract_user_query(pure_meta), "");

        // System reminders return empty
        assert_eq!(
            extract_user_query("<system-reminder>\nAvailable skills\n</system-reminder>"),
            ""
        );
        assert_eq!(
            extract_user_query("<system_reminder>\nAvailable skills\n</system_reminder>"),
            ""
        );

        // Continuation summary returns empty
        assert_eq!(
            extract_user_query("This session is being continued from a previous conversation that ran out of context. The summary below covers the earlier portion."),
            ""
        );

        // Rules and user info return empty
        assert_eq!(
            extract_user_query("<user_info>\nos=macos\n</user_info>\n\n<rules>\nRules\n</rules>"),
            ""
        );
        assert_eq!(extract_user_query("<rules>\nOnly rules\n</rules>"), "");

        // Command messages return empty
        assert_eq!(
            extract_user_query("<command-name>/clear</command-name>"),
            ""
        );
    }

    fn touch_mtime(path: &Path, secs: u64) {
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    fn factory_roots(dir: &Path) -> TranscriptRoots {
        TranscriptRoots {
            grok_sessions: dir.join("no-grok"),
            claude_projects: dir.join("no-claude"),
            grok_active_sessions: dir.join("active_sessions.json"),
            agy_root: dir.join("no-agy"),
            factory_sessions: dir.join("factory").join("sessions"),
        }
    }

    #[test]
    fn factory_cli_kind_matches_droid_and_not_a_generic_factory_path() {
        assert_eq!(cli_kind("droid"), Some(CliKind::Factory));
        assert_eq!(cli_kind("droid-0.55.1"), Some(CliKind::Factory));
        assert_eq!(
            cli_kind("/Users/u/.local/bin/droid"),
            Some(CliKind::Factory)
        );
        assert_eq!(cli_kind("Factory Droid"), Some(CliKind::Factory));
        assert_eq!(cli_kind("status droid"), Some(CliKind::Factory));
        assert_eq!(
            cli_kind("/Users/u/.factory/sessions/-repo/id.jsonl"),
            Some(CliKind::Factory)
        );
        assert_eq!(
            cli_kind(r"C:\Users\u\.factory\sessions\id.jsonl"),
            Some(CliKind::Factory)
        );
        assert_eq!(cli_kind("/Users/u/github/factory/src/main.rs"), None);
        assert_eq!(cli_kind("/tmp/factory-widget"), None);
        assert_eq!(cli_kind("my factory app"), None);
    }

    #[test]
    fn select_factory_skips_workers_and_children_then_picks_the_newest() {
        let dir = scratch("factory-select");
        let project = dir.join("repo");
        fs::create_dir_all(&project).unwrap();
        let roots = factory_roots(&dir);
        let encoded = encode_claude_path(&project).unwrap();
        let folder = roots.factory_sessions.join(&encoded);
        fs::create_dir_all(&folder).unwrap();
        let parent_id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let worker_id = "bbbbbbbb-bbbb-cccc-dddd-eeeeeeeeeeee";
        let child_id = "cccccccc-bbbb-cccc-dddd-eeeeeeeeeeee";
        let write_start = |id: &str, extra: &str, body: &str| {
            let path = folder.join(format!("{id}.jsonl"));
            fs::write(
                &path,
                format!(
                    "{{\"type\":\"session_start\",\"id\":\"{id}\",\"cwd\":\"{}\"{extra}}}\n{body}",
                    project.display()
                ),
            )
            .unwrap();
            path
        };
        let parent = write_start(
            parent_id,
            "",
            "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"parent\"}}\n",
        );
        let worker = write_start(
            worker_id,
            &format!(",\"parent\":\"{parent_id}\",\"decompSessionType\":\"worker\""),
            "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"worker\"}}\n",
        );
        let child = write_start(
            child_id,
            &format!(",\"parent\":\"{parent_id}\""),
            "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"child\"}}\n",
        );
        touch_mtime(&parent, 1_700_000_000);
        touch_mtime(&child, 1_700_000_050);
        touch_mtime(&worker, 1_700_000_100);
        let cwd = project.to_string_lossy().to_string();
        let picked = select_factory(&cwd, "", &[], &roots).unwrap();
        assert_eq!(picked, parent.canonicalize().unwrap());

        let only_worker = folder.join("only-worker.jsonl");
        fs::write(
            &only_worker,
            format!(
                "{{\"type\":\"session_start\",\"id\":\"only-worker\",\"cwd\":\"{}\",\"decompSessionType\":\"worker\"}}\n{{\"type\":\"message\",\"message\":{{\"role\":\"user\",\"content\":\"solo\"}}}}\n",
                project.display()
            ),
        )
        .unwrap();
        let _ = fs::remove_file(&parent);
        let _ = fs::remove_file(&child);
        touch_mtime(&worker, 1_700_000_010);
        touch_mtime(&only_worker, 1_700_000_200);
        let fallback = select_factory(&cwd, "", &[], &roots).unwrap();
        assert_eq!(fallback, only_worker.canonicalize().unwrap());

        let titled = folder.join("titled.jsonl");
        fs::write(
            &titled,
            format!(
                "{{\"type\":\"session_start\",\"id\":\"titled\",\"title\":\"Refactor the auth middleware\",\"sessionTitle\":\"Refactor the auth middleware\",\"cwd\":\"{}\"}}\n{{\"type\":\"message\",\"message\":{{\"role\":\"user\",\"content\":\"titled\"}}}}\n",
                project.display()
            ),
        )
        .unwrap();
        touch_mtime(&titled, 1_700_000_001);
        let by_title =
            select_factory(&cwd, "pane: Refactor the auth middleware now", &[], &roots).unwrap();
        assert_eq!(by_title, titled.canonicalize().unwrap());

        let flat_id = "dddddddd-bbbb-cccc-dddd-eeeeeeeeeeee";
        let flat = roots.factory_sessions.join(format!("{flat_id}.jsonl"));
        fs::create_dir_all(&roots.factory_sessions).unwrap();
        let other = dir.join("other-project");
        fs::create_dir_all(&other).unwrap();
        let _ = fs::remove_dir_all(&folder);
        fs::write(
            &flat,
            format!(
                "{{\"type\":\"session_start\",\"id\":\"{flat_id}\",\"cwd\":\"{}\"}}\n{{\"type\":\"message\",\"message\":{{\"role\":\"user\",\"content\":\"flat\"}}}}\n",
                other.display()
            ),
        )
        .unwrap();
        let missed = roots
            .factory_sessions
            .join("eeeeeeee-bbbb-cccc-dddd-eeeeeeeeeeee.jsonl");
        fs::write(
            &missed,
            format!(
                "{{\"type\":\"session_start\",\"id\":\"miss\",\"cwd\":\"{}\"}}\n",
                project.display()
            ),
        )
        .unwrap();
        let flat_pick = select_factory(&other.to_string_lossy(), "", &[], &roots).unwrap();
        assert_eq!(flat_pick, flat.canonicalize().unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_factory_settings_map_to_the_jsonl_transcript() {
        let dir = scratch("factory-open");
        let jail = dir.join("sessions");
        let slug = jail.join("-repo");
        fs::create_dir_all(&slug).unwrap();
        let jsonl = slug.join("abc.jsonl");
        fs::write(&jsonl, "{\"type\":\"session_start\"}\n").unwrap();
        fs::write(slug.join("abc.settings.json"), "{\"model\":\"m\"}\n").unwrap();
        let mapped =
            transcript_from_open(CliKind::Factory, &slug.join("abc.settings.json"), &jail).unwrap();
        assert_eq!(mapped, jsonl.canonicalize().unwrap());
        let direct = transcript_from_open(CliKind::Factory, &jsonl, &jail).unwrap();
        assert_eq!(direct, jsonl.canonicalize().unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn push_factory_strips_reminders_and_reads_the_settings_model() {
        let dir = scratch("factory-push");
        let path = dir.join("sess.jsonl");
        fs::write(
            &path,
            concat!(
                "{\"type\":\"session_start\",\"id\":\"sess\",\"title\":\"ignored\"}\n",
                "{\"type\":\"todo_state\",\"todos\":{\"todos\":\"1. step\"}}\n",
                "{\"type\":\"compaction_state\",\"summaryText\":\"nope\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"visibility\":\"hidden\",\"content\":[{\"type\":\"text\",\"text\":\"secret\"}]}}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"<system-reminder>env snapshot</system-reminder>\"},{\"type\":\"text\",\"text\":\"Refactor the auth middleware.\"}]}}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"chatCompletionReasoningContent\":\"extra reason\",\"openaiReasoningSummary\":[\"sum one\"],\"content\":[{\"type\":\"thinking\",\"thinking\":\"look at auth\"},{\"type\":\"text\",\"text\":\"Done.\"},{\"type\":\"tool_use\",\"id\":\"call_1\",\"name\":\"Read\",\"input\":{\"file_path\":\"src/a.rs\"}}]}}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"call_1\",\"is_error\":false,\"content\":\"file body\"}]}}\n",
            ),
        )
        .unwrap();
        fs::write(
            dir.join("sess.settings.json"),
            "{\"model\":\"claude-3-7-sonnet\"}\n",
        )
        .unwrap();
        let (_len, entries) = read_transcript(CliKind::Factory, &path, MAX_TAIL).unwrap();
        let kinds: Vec<&str> = entries.iter().map(|entry| entry.kind.as_str()).collect();
        assert_eq!(
            kinds,
            vec!["user", "reasoning", "assistant", "tool", "tool_result"]
        );
        assert_eq!(entries[0].body, "Refactor the auth middleware.");
        assert!(!entries.iter().any(|entry| entry.body.contains("secret")));
        assert!(!entries
            .iter()
            .any(|entry| entry.body.contains("system-reminder")));
        assert!(!entries.iter().any(|entry| entry.body.contains("nope")));
        assert!(entries[1].body.contains("extra reason"));
        assert!(entries[1].body.contains("sum one"));
        assert!(entries[1].body.contains("look at auth"));
        assert_eq!(entries[2].body, "Done.");
        assert_eq!(entries[3].label, "Read");
        assert!(entries[3].body.contains("src/a.rs"));
        assert_eq!(entries[4].body, "file body");
        assert!(entries
            .iter()
            .any(|entry| entry.model == "claude-3-7-sonnet"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_goal_prompt_unwraps_grok_goal_user_turn() {
        let dir = scratch("grok-goal-turn");
        let path = dir.join("chat_history.jsonl");
        let wrapped = "<user_query>\n<system-reminder>\nA goal has been set: read AGENTS.md and factory_droid_plan.md and implement all phases.\n\nYou are working directly on this goal across multiple turns.\n\nPlan: /tmp/plan.md\n</system-reminder>\n</user_query>";
        let record = serde_json::json!({
            "type": "user",
            "content": [{"type": "text", "text": wrapped}],
            "prompt_index": 0
        });
        fs::write(&path, format!("{record}\n")).unwrap();

        let (_len, entries) = read_transcript(CliKind::Grok, &path, MAX_TAIL).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, "user");
        assert_eq!(
            entries[0].body,
            "/goal read AGENTS.md and factory_droid_plan.md and implement all phases."
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
