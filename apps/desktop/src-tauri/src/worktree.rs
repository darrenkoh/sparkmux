//! SparkMux Fleet Worktree Dispatch, Parallel Model Race, and Safe Adoption.
//!
//! Creates and manages isolated `git worktree` checkouts and spawns real tmux
//! windows/panes exclusively through `sparkmux_core::TmuxClient` on `-L sparkmux`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::fleet::run_git_readonly;
use crate::state::AppState;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeInfo {
    pub path: String,
    pub branch: String,
    pub is_main: bool,
    pub head_sha: String,
    pub dirty_count: usize,
    pub lines_added: u64,
    pub lines_removed: u64,
    pub ahead_commits: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WorktreeSpawnSpec {
    pub session: String,
    pub repo_cwd: String,
    pub branch_prefix: String,
    /// One CLI ("claude" | "grok" | "agy" | "droid" | "shell") for a single
    /// isolated worktree tab, or 2+ CLIs for a tiled Parallel Race window.
    pub clis: Vec<String>,
    #[serde(default)]
    pub seed_prompt: String,
    #[serde(default)]
    pub window_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpawnedWorktreePane {
    pub cli: String,
    pub branch: String,
    pub worktree_path: String,
    pub window_id: String,
    pub pane_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeSpawnReport {
    pub session: String,
    pub window_id: String,
    pub window_name: String,
    pub is_race: bool,
    pub spawned: Vec<SpawnedWorktreePane>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WorktreeAdoptSpec {
    pub target_cwd: String,
    pub winner_worktree: String,
    pub winner_branch: String,
    #[serde(default)]
    pub commit_uncommitted: bool,
    #[serde(default)]
    pub prune_winner: bool,
    #[serde(default)]
    pub loser_worktrees: Vec<String>,
    #[serde(default)]
    pub loser_branches: Vec<String>,
    #[serde(default)]
    pub loser_pane_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeAdoptReport {
    pub merged_branch: String,
    pub target_branch: String,
    pub pruned_worktrees: Vec<String>,
    pub closed_panes: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WorktreePruneSpec {
    pub repo_cwd: String,
    pub worktree_path: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub pane_ids: Vec<String>,
    #[serde(default)]
    pub force: bool,
}

#[tauri::command]
pub async fn fleet_worktree_list(repo_cwd: String) -> Result<Vec<WorktreeInfo>, String> {
    tokio::task::spawn_blocking(move || list_worktrees_sync(&repo_cwd))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
pub async fn fleet_worktree_spawn(
    state: State<'_, AppState>,
    spec: WorktreeSpawnSpec,
) -> Result<WorktreeSpawnReport, String> {
    fleet_worktree_spawn_core(&state, spec).await
}

#[tauri::command]
pub async fn fleet_worktree_adopt(
    state: State<'_, AppState>,
    spec: WorktreeAdoptSpec,
) -> Result<WorktreeAdoptReport, String> {
    fleet_worktree_adopt_core(&state, spec).await
}

#[tauri::command]
pub async fn fleet_worktree_prune(
    state: State<'_, AppState>,
    spec: WorktreePruneSpec,
) -> Result<String, String> {
    fleet_worktree_prune_core(&state, spec).await
}

pub async fn fleet_worktree_spawn_core(
    state: &AppState,
    spec: WorktreeSpawnSpec,
) -> Result<WorktreeSpawnReport, String> {
    if spec.clis.is_empty() || spec.clis.len() > 4 {
        return Err("Select between 1 and 4 coding agent CLIs to dispatch.".into());
    }
    let client = {
        let mut inner = state.inner.lock().await;
        inner.ensure_client()?.clone()
    };
    tokio::task::spawn_blocking(move || spawn_worktree_sync(&client, &spec))
        .await
        .map_err(|err| err.to_string())?
}

pub async fn fleet_worktree_adopt_core(
    state: &AppState,
    spec: WorktreeAdoptSpec,
) -> Result<WorktreeAdoptReport, String> {
    let client = {
        let mut inner = state.inner.lock().await;
        inner.ensure_client().ok().cloned()
    };
    tokio::task::spawn_blocking(move || adopt_worktree_sync(client.as_ref(), &spec))
        .await
        .map_err(|err| err.to_string())?
}

pub async fn fleet_worktree_prune_core(
    state: &AppState,
    spec: WorktreePruneSpec,
) -> Result<String, String> {
    let client = {
        let mut inner = state.inner.lock().await;
        inner.ensure_client().ok().cloned()
    };
    tokio::task::spawn_blocking(move || prune_worktree_sync(client.as_ref(), &spec))
        .await
        .map_err(|err| err.to_string())?
}

fn run_git(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("failed to run git: {err}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!("git {} failed: {detail}", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn canonical_path(raw: &str) -> PathBuf {
    std::fs::canonicalize(raw).unwrap_or_else(|_| PathBuf::from(raw))
}

fn resolve_repo_identity(cwd: &str) -> Result<(PathBuf, PathBuf, String), String> {
    let p = Path::new(cwd);
    if cwd.trim().is_empty() || !p.exists() {
        return Err("Target working directory does not exist.".into());
    }
    let top_raw = run_git(p, &["rev-parse", "--show-toplevel"])?;
    let top = canonical_path(top_raw.trim());
    let common_raw = run_git(
        &top,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .or_else(|_| run_git(&top, &["rev-parse", "--git-common-dir"]))?;
    let common_raw_p = Path::new(common_raw.trim());
    let common = if common_raw_p.is_absolute() {
        canonical_path(&common_raw_p.to_string_lossy())
    } else {
        canonical_path(&top.join(common_raw_p).to_string_lossy())
    };
    let repo_name = common
        .parent()
        .and_then(|parent| parent.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "repo".to_string());
    Ok((top, common, repo_name))
}

pub(crate) fn sanitize_branch_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '/' {
            if c == '/' && (out.is_empty() || prev_sep) {
                continue;
            }
            out.push(c);
            prev_sep = c == '/';
        } else if !prev_sep && !out.is_empty() {
            out.push('-');
            prev_sep = true;
        }
    }
    let cleaned = out.trim_matches(['-', '_', '/']).replace("..", "-");
    if cleaned.is_empty() {
        "fleet-task".to_string()
    } else {
        cleaned.chars().take(48).collect()
    }
}

pub(crate) fn shell_single_quote(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('\'');
    for ch in raw.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub(crate) fn cli_launch_command(cli: &str, seed_prompt: &str) -> Result<Option<String>, String> {
    let prompt = seed_prompt.trim();
    let bin = match cli.trim().to_ascii_lowercase().as_str() {
        "claude" => "claude",
        "grok" => "grok",
        "agy" | "antigravity" => "agy",
        "droid" | "factory" => "droid",
        "shell" => return Ok(None),
        other => return Err(format!("Unsupported agent CLI: {other}")),
    };
    if prompt.is_empty() {
        Ok(Some(bin.to_string()))
    } else {
        Ok(Some(format!("{bin} {}", shell_single_quote(prompt))))
    }
}

fn pick_unique_branch(repo_top: &Path, base_branch: &str) -> String {
    let mut candidate = base_branch.to_string();
    for suffix in 2..=99 {
        let ref_name = format!("refs/heads/{candidate}");
        let exists = Command::new("git")
            .arg("-C")
            .arg(repo_top)
            .args(["show-ref", "--verify", "--quiet", &ref_name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !exists {
            return candidate;
        }
        candidate = format!("{base_branch}-{suffix}");
    }
    candidate
}

fn worktree_base_dir(common_dir: &Path, repo_name: &str) -> PathBuf {
    let repo_root = common_dir.parent().unwrap_or(common_dir);
    let parent = repo_root.parent().unwrap_or(repo_root);
    parent.join(".sparkmux-worktrees").join(repo_name)
}

fn create_worktree_checkout(
    repo_top: &Path,
    common_dir: &Path,
    repo_name: &str,
    branch_base: &str,
) -> Result<(String, PathBuf), String> {
    let branch = pick_unique_branch(repo_top, branch_base);
    let folder_slug = branch.replace('/', "-");
    let base_dir = worktree_base_dir(common_dir, repo_name);
    std::fs::create_dir_all(&base_dir).map_err(|err| {
        format!(
            "failed to create worktree root {}: {err}",
            base_dir.display()
        )
    })?;

    let mut wt_path = base_dir.join(&folder_slug);
    for suffix in 2..=99 {
        if !wt_path.exists() {
            break;
        }
        wt_path = base_dir.join(format!("{folder_slug}-{suffix}"));
    }

    run_git(
        repo_top,
        &[
            "worktree",
            "add",
            "-b",
            &branch,
            &wt_path.to_string_lossy(),
            "HEAD",
        ],
    )?;
    let canon = canonical_path(&wt_path.to_string_lossy());
    Ok((branch, canon))
}

fn spawn_worktree_sync(
    client: &sparkmux_core::TmuxClient,
    spec: &WorktreeSpawnSpec,
) -> Result<WorktreeSpawnReport, String> {
    let (repo_top, common_dir, repo_name) = resolve_repo_identity(&spec.repo_cwd)?;
    let slug = sanitize_branch_slug(&spec.branch_prefix);
    let is_race = spec.clis.len() > 1;
    let short_slug = slug.rsplit('/').next().unwrap_or(&slug);
    let default_win_name = if is_race {
        format!("race-{short_slug}")
    } else {
        format!("{}-{short_slug}", spec.clis[0].trim())
    };
    let win_name: String = spec
        .window_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_win_name)
        .chars()
        .take(28)
        .collect();

    // Validate all CLI names before creating any worktrees or windows.
    let mut launch_cmds = Vec::with_capacity(spec.clis.len());
    for cli in &spec.clis {
        launch_cmds.push(cli_launch_command(cli, &spec.seed_prompt)?);
    }

    let mut spawned = Vec::new();
    let mut created_window_id = String::new();
    let mut first_pane_id = String::new();

    for (idx, cli) in spec.clis.iter().enumerate() {
        let cli_slug = sanitize_branch_slug(cli);
        let branch_base = if is_race {
            format!("{slug}-{cli_slug}")
        } else {
            slug.clone()
        };
        let (branch, wt_path) =
            create_worktree_checkout(&repo_top, &common_dir, &repo_name, &branch_base)?;

        let pane_id = if idx == 0 {
            let (win_id, p_id) = client
                .new_window_in(&spec.session, &win_name, &wt_path, None)
                .map_err(|err| format!("tmux new-window failed: {err}"))?;
            created_window_id = win_id;
            first_pane_id = p_id.clone();
            p_id
        } else {
            client
                .split_window_in(&first_pane_id, false, &wt_path, None)
                .map_err(|err| format!("tmux split-window failed: {err}"))?
        };

        if let Some(ref cmd) = launch_cmds[idx] {
            let _ = client.send_keys_literal(&pane_id, cmd, true);
        }

        spawned.push(SpawnedWorktreePane {
            cli: cli.trim().to_ascii_lowercase(),
            branch,
            worktree_path: wt_path.to_string_lossy().into_owned(),
            window_id: created_window_id.clone(),
            pane_id,
        });
    }

    if is_race && !created_window_id.is_empty() {
        let _ = client.select_layout(&created_window_id, "even-horizontal");
    }

    Ok(WorktreeSpawnReport {
        session: spec.session.clone(),
        window_id: created_window_id,
        window_name: win_name,
        is_race,
        spawned,
    })
}

pub(crate) fn list_worktrees_sync(repo_cwd: &str) -> Result<Vec<WorktreeInfo>, String> {
    let (repo_top, common_dir, _repo_name) = resolve_repo_identity(repo_cwd)?;
    let raw = run_git(&repo_top, &["worktree", "list", "--porcelain"])?;
    let main_branch = run_git_readonly(&repo_top, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "HEAD".to_string());

    let mut entries: Vec<(String, String, String)> = Vec::new();
    let mut cur_path: Option<String> = None;
    let mut cur_head = String::new();
    let mut cur_branch = String::new();

    let flush = |entries: &mut Vec<(String, String, String)>,
                 cur_path: &mut Option<String>,
                 cur_head: &mut String,
                 cur_branch: &mut String| {
        if let Some(p) = cur_path.take() {
            let b = if cur_branch.is_empty() {
                "detached".to_string()
            } else {
                cur_branch.clone()
            };
            entries.push((p, cur_head.clone(), b));
            cur_head.clear();
            cur_branch.clear();
        }
    };

    for line in raw.lines() {
        if line.trim().is_empty() {
            flush(&mut entries, &mut cur_path, &mut cur_head, &mut cur_branch);
        } else if let Some(rest) = line.strip_prefix("worktree ") {
            flush(&mut entries, &mut cur_path, &mut cur_head, &mut cur_branch);
            cur_path = Some(rest.trim().to_string());
        } else if let Some(rest) = line.strip_prefix("HEAD ") {
            cur_head = rest.trim().chars().take(8).collect();
        } else if let Some(rest) = line.strip_prefix("branch ") {
            let b = rest.trim();
            cur_branch = b.strip_prefix("refs/heads/").unwrap_or(b).to_string();
        }
    }
    flush(&mut entries, &mut cur_path, &mut cur_head, &mut cur_branch);

    let mut out = Vec::new();
    for (idx, (path_raw, head_sha, branch)) in entries.into_iter().enumerate() {
        let canon = canonical_path(&path_raw);
        let is_main = canon.join(".git").is_dir()
            || canonical_path(&canon.join(".git").to_string_lossy()) == common_dir
            || idx == 0 && !canon.join(".git").is_file();

        let dirty_count = run_git_readonly(&canon, &["status", "--porcelain=v1", "-uall"])
            .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
            .unwrap_or(0);

        let (lines_added, lines_removed) = worktree_diff_totals(&canon, &main_branch, is_main);

        let ahead_commits = if is_main || branch == main_branch || branch == "detached" {
            0
        } else {
            let range = format!("{main_branch}..HEAD");
            Command::new("git")
                .arg("-C")
                .arg(&canon)
                .args(["rev-list", "--count", &range])
                .stdin(Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .trim()
                        .parse::<u64>()
                        .ok()
                })
                .unwrap_or(0)
        };

        out.push(WorktreeInfo {
            path: canon.to_string_lossy().into_owned(),
            branch,
            is_main,
            head_sha,
            dirty_count,
            lines_added,
            lines_removed,
            ahead_commits,
        });
    }
    Ok(out)
}

fn worktree_diff_totals(wt: &Path, base_branch: &str, is_main: bool) -> (u64, u64) {
    let out = if is_main {
        run_git_readonly(wt, &["diff", "--numstat", "HEAD"])
    } else {
        run_git_readonly(wt, &["diff", "--numstat", base_branch])
            .or_else(|| run_git_readonly(wt, &["diff", "--numstat", "HEAD"]))
    };
    let mut added = 0u64;
    let mut removed = 0u64;
    if let Some(text) = out {
        for line in text.lines() {
            let mut parts = line.split('\t');
            let a = parts
                .next()
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(0);
            let r = parts
                .next()
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(0);
            added += a;
            removed += r;
        }
    }
    (added, removed)
}

pub(crate) fn adopt_worktree_sync(
    client: Option<&sparkmux_core::TmuxClient>,
    spec: &WorktreeAdoptSpec,
) -> Result<WorktreeAdoptReport, String> {
    let (target_top, target_common, _) = resolve_repo_identity(&spec.target_cwd)?;
    let (winner_top, winner_common, _) = resolve_repo_identity(&spec.winner_worktree)?;
    if target_common != winner_common {
        return Err("Winner worktree does not belong to the same git repository.".into());
    }
    if target_top == winner_top {
        return Err("Winner worktree is already the active target checkout.".into());
    }

    let winner_dirty = run_git(&winner_top, &["status", "--porcelain=v1"])?
        .lines()
        .any(|l| !l.trim().is_empty());
    if winner_dirty {
        if spec.commit_uncommitted {
            run_git(&winner_top, &["add", "-A"])?;
            let msg = format!("fleet: adopt {}", spec.winner_branch);
            run_git(&winner_top, &["commit", "-m", &msg])?;
        } else {
            return Err(
                "Winner worktree has uncommitted changes. Enable 'Auto-commit uncommitted changes' or commit them first."
                    .into(),
            );
        }
    }

    let target_branch = run_git(&target_top, &["rev-parse", "--abbrev-ref", "HEAD"])?
        .trim()
        .to_string();

    if let Err(merge_err) = run_git(
        &target_top,
        &["merge", "--no-edit", spec.winner_branch.trim()],
    ) {
        let _ = run_git(&target_top, &["merge", "--abort"]);
        return Err(format!(
            "Merge conflict adopting '{}' into '{}' (aborted cleanly): {}",
            spec.winner_branch, target_branch, merge_err
        ));
    }

    let mut closed_panes = Vec::new();
    if let Some(tmux) = client {
        for pane_id in &spec.loser_pane_ids {
            if !pane_id.trim().is_empty() && tmux.kill_pane(pane_id).is_ok() {
                closed_panes.push(pane_id.clone());
            }
        }
    }

    let mut pruned_worktrees = Vec::new();
    for (idx, wt) in spec.loser_worktrees.iter().enumerate() {
        let wt_canon = canonical_path(wt);
        if wt_canon == target_top || wt_canon.join(".git").is_dir() {
            continue;
        }
        if run_git(
            &target_top,
            &["worktree", "remove", "--force", &wt_canon.to_string_lossy()],
        )
        .is_ok()
        {
            pruned_worktrees.push(wt.clone());
        }
        if let Some(branch) = spec.loser_branches.get(idx) {
            if !branch.trim().is_empty() && branch.trim() != target_branch {
                let _ = run_git(&target_top, &["branch", "-D", branch.trim()]);
            }
        }
    }

    if spec.prune_winner
        && !winner_top.join(".git").is_dir()
        && run_git(
            &target_top,
            &[
                "worktree",
                "remove",
                "--force",
                &winner_top.to_string_lossy(),
            ],
        )
        .is_ok()
    {
        pruned_worktrees.push(spec.winner_worktree.clone());
        if spec.winner_branch.trim() != target_branch {
            let _ = run_git(&target_top, &["branch", "-d", spec.winner_branch.trim()]);
        }
    }

    let summary = format!(
        "Merged '{}' into '{}' (pruned {} worktree{}, closed {} pane{})",
        spec.winner_branch,
        target_branch,
        pruned_worktrees.len(),
        if pruned_worktrees.len() == 1 { "" } else { "s" },
        closed_panes.len(),
        if closed_panes.len() == 1 { "" } else { "s" }
    );

    Ok(WorktreeAdoptReport {
        merged_branch: spec.winner_branch.clone(),
        target_branch,
        pruned_worktrees,
        closed_panes,
        summary,
    })
}

pub(crate) fn prune_worktree_sync(
    client: Option<&sparkmux_core::TmuxClient>,
    spec: &WorktreePruneSpec,
) -> Result<String, String> {
    let (repo_top, repo_common, _) = resolve_repo_identity(&spec.repo_cwd)?;
    let wt_canon = canonical_path(&spec.worktree_path);
    if wt_canon.join(".git").is_dir() {
        return Err("Refusing to prune the primary repository checkout.".into());
    }
    if wt_canon.exists() {
        let (_, wt_common, _) = resolve_repo_identity(&wt_canon.to_string_lossy())?;
        if wt_common != repo_common {
            return Err("Worktree does not belong to this repository.".into());
        }
    }

    if let Some(tmux) = client {
        for pane_id in &spec.pane_ids {
            let _ = tmux.kill_pane(pane_id);
        }
    }

    let wt_str = wt_canon.to_string_lossy().into_owned();
    if spec.force {
        run_git(&repo_top, &["worktree", "remove", "--force", &wt_str])?;
    } else {
        run_git(&repo_top, &["worktree", "remove", &wt_str])?;
    }

    if let Some(branch) = spec
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        let flag = if spec.force { "-D" } else { "-d" };
        let _ = run_git(&repo_top, &["branch", flag, branch]);
    }

    Ok(format!("Removed worktree {wt_str}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(label: &str) -> PathBuf {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "sparkmux-wt-test-{}-{}-{}",
            label,
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn init_repo(dir: &Path) {
        run_git(dir, &["init"]).unwrap();
        run_git(dir, &["config", "user.email", "test@sparkmux.dev"]).unwrap();
        run_git(dir, &["config", "user.name", "SparkMux Test"]).unwrap();
        fs::write(dir.join("main.rs"), "fn main() {}\n").unwrap();
        run_git(dir, &["add", "."]).unwrap();
        run_git(dir, &["commit", "-m", "init"]).unwrap();
    }

    #[test]
    fn sanitizes_branch_and_quotes_prompts() {
        assert_eq!(
            sanitize_branch_slug("Feat: Rate Limiter!!"),
            "feat-rate-limiter"
        );
        assert_eq!(sanitize_branch_slug("../bad//branch"), "bad/branch");
        assert_eq!(shell_single_quote("it's safe"), "'it'\\''s safe'");
        assert_eq!(
            cli_launch_command("claude", "fix auth").unwrap(),
            Some("claude 'fix auth'".into())
        );
        assert_eq!(cli_launch_command("shell", "ignored").unwrap(), None);
        assert!(cli_launch_command("rm -rf /", "").is_err());
    }

    #[test]
    fn create_adopt_and_prune_worktrees_cleanly() {
        let base = temp_dir("lifecycle");
        let repo = base.join("app");
        fs::create_dir_all(&repo).unwrap();
        init_repo(&repo);

        let (top, common, name) = resolve_repo_identity(&repo.to_string_lossy()).unwrap();
        let (br_win, wt_win) =
            create_worktree_checkout(&top, &common, &name, "feat/rate-claude").unwrap();
        let (br_lose, wt_lose) =
            create_worktree_checkout(&top, &common, &name, "feat/rate-grok").unwrap();

        fs::write(
            wt_win.join("limiter.rs"),
            "pub fn allow() -> bool { true }\n",
        )
        .unwrap();
        fs::write(wt_lose.join("alt.rs"), "pub fn alt() {}\n").unwrap();

        let listed = list_worktrees_sync(&repo.to_string_lossy()).unwrap();
        assert_eq!(listed.len(), 3);

        // Refuses to prune primary checkout
        assert!(prune_worktree_sync(
            None,
            &WorktreePruneSpec {
                repo_cwd: repo.to_string_lossy().into_owned(),
                worktree_path: repo.to_string_lossy().into_owned(),
                branch: None,
                pane_ids: vec![],
                force: true,
            }
        )
        .is_err());

        // Adopt winner (with auto-commit) and prune loser
        let report = adopt_worktree_sync(
            None,
            &WorktreeAdoptSpec {
                target_cwd: repo.to_string_lossy().into_owned(),
                winner_worktree: wt_win.to_string_lossy().into_owned(),
                winner_branch: br_win.clone(),
                commit_uncommitted: true,
                prune_winner: true,
                loser_worktrees: vec![wt_lose.to_string_lossy().into_owned()],
                loser_branches: vec![br_lose],
                loser_pane_ids: vec![],
            },
        )
        .unwrap();

        assert_eq!(report.merged_branch, br_win);
        assert!(repo.join("limiter.rs").exists());
        assert!(!wt_lose.exists());
        assert!(!wt_win.exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn adopt_aborts_cleanly_on_merge_conflict() {
        let base = temp_dir("conflict");
        let repo = base.join("app");
        fs::create_dir_all(&repo).unwrap();
        init_repo(&repo);

        let (top, common, name) = resolve_repo_identity(&repo.to_string_lossy()).unwrap();
        let (br_win, wt_win) =
            create_worktree_checkout(&top, &common, &name, "feat/conflict").unwrap();

        fs::write(repo.join("main.rs"), "fn main() { println!(\"main\"); }\n").unwrap();
        run_git(&repo, &["add", "."]).unwrap();
        run_git(&repo, &["commit", "-m", "main change"]).unwrap();

        fs::write(wt_win.join("main.rs"), "fn main() { println!(\"wt\"); }\n").unwrap();
        let res = adopt_worktree_sync(
            None,
            &WorktreeAdoptSpec {
                target_cwd: repo.to_string_lossy().into_owned(),
                winner_worktree: wt_win.to_string_lossy().into_owned(),
                winner_branch: br_win,
                commit_uncommitted: true,
                prune_winner: false,
                loser_worktrees: vec![],
                loser_branches: vec![],
                loser_pane_ids: vec![],
            },
        );
        assert!(res.is_err());
        // Main checkout must remain clean (merge was aborted!)
        let status = run_git(&repo, &["status", "--porcelain=v1"]).unwrap();
        assert!(
            status.trim().is_empty(),
            "expected clean checkout, got: {status}"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
