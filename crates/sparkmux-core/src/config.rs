use std::fs;
use std::path::PathBuf;

use directories::ProjectDirs;
use serde::Deserialize;

use crate::SOCKET_NAME;

#[derive(Debug, Clone)]
pub struct Config {
    pub tmux_bin: Option<PathBuf>,
    pub socket_name: Option<String>,
    pub socket_path: Option<PathBuf>,
    pub refresh_ms: u64,
    pub default_session: String,
    pub last_session: Option<String>,
    /// Automatically restore the latest workspace snapshot when `-L sparkmux` is down/empty on cold start.
    pub auto_restore: bool,
    /// Background autosave cadence in seconds (`0` disables interval autosave).
    pub autosave_interval_secs: u64,
    /// Maximum number of rolling workspace snapshots to retain.
    pub max_snapshots: usize,
    /// Bounded scrollback lines preserved per non-agent shell pane (`0` disables scrollback capture).
    pub scrollback_lines: u32,
    /// Automatically resume supported AI coding agents (`claude`, `grok`, `agy`, `droid`) via `--resume`.
    pub resume_agents: bool,
    /// Optional allowlist of additional command basenames (e.g. `["ssh", "nvim"]`) permitted to relaunch.
    pub resume_allowlist: Vec<String>,
    /// Enable OSC 7577 Program Resume Protocol (`OSC7577_TOKEN` injection + `%output` verification).
    pub osc7577_enabled: bool,
    /// Explicit trust rules for OSC 7577 resume commands (basenames or `"*"`).
    pub osc7577_trust: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            tmux_bin: None,
            socket_name: Some(SOCKET_NAME.to_string()),
            socket_path: None,
            refresh_ms: 1000,
            default_session: crate::DEFAULT_SESSION.to_string(),
            last_session: None,
            auto_restore: true,
            autosave_interval_secs: 30,
            max_snapshots: 10,
            scrollback_lines: 1000,
            resume_agents: true,
            resume_allowlist: Vec::new(),
            osc7577_enabled: true,
            osc7577_trust: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct ConfigOverrides {
    pub tmux_bin: Option<PathBuf>,
    pub socket_name: Option<String>,
    pub socket_path: Option<PathBuf>,
    pub config_path: Option<PathBuf>,
    pub system: bool,
}

#[derive(Debug, Deserialize, Default)]
struct FileConfig {
    #[serde(default)]
    tmux_bin: String,
    #[serde(default)]
    socket_name: String,
    #[serde(default)]
    socket_path: String,
    refresh_ms: Option<u64>,
    default_session: Option<String>,
    last_session: Option<String>,
    auto_restore: Option<bool>,
    autosave_interval_secs: Option<u64>,
    max_snapshots: Option<usize>,
    scrollback_lines: Option<u32>,
    resume_agents: Option<bool>,
    #[serde(default)]
    resume_allowlist: Vec<String>,
    osc7577_enabled: Option<bool>,
    #[serde(default)]
    osc7577_trust: Vec<String>,
}

pub fn load(overrides: ConfigOverrides) -> (Config, Option<String>) {
    let mut cfg = Config::default();
    let mut warning = None;
    let path = overrides.config_path.clone().or_else(default_config_path);
    if let Some(path) = path {
        match fs::read_to_string(&path) {
            Ok(text) => match toml::from_str::<FileConfig>(&text) {
                Ok(file) => apply_file(&mut cfg, file),
                Err(e) => {
                    warning = Some(format!(
                        "invalid config {}, using defaults: {e}",
                        path.display()
                    ));
                }
            },
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound && overrides.config_path.is_none() => {}
            Err(e) => {
                warning = Some(format!(
                    "could not read config {}, using defaults: {e}",
                    path.display()
                ));
            }
        }
    }
    apply_env(&mut cfg);
    if let Some(bin) = overrides.tmux_bin {
        cfg.tmux_bin = Some(bin);
    }
    if overrides.system {
        cfg.socket_name = Some("default".into());
        cfg.socket_path = None;
    }
    if let Some(name) = overrides.socket_name {
        cfg.socket_name = Some(name);
        cfg.socket_path = None;
    }
    if let Some(path) = overrides.socket_path {
        cfg.socket_path = Some(path);
        cfg.socket_name = None;
    }
    (cfg, warning)
}

fn apply_file(cfg: &mut Config, file: FileConfig) {
    if !file.tmux_bin.is_empty() {
        cfg.tmux_bin = Some(PathBuf::from(file.tmux_bin));
    }
    if !file.socket_name.is_empty() {
        cfg.socket_name = Some(file.socket_name);
    }
    if !file.socket_path.is_empty() {
        cfg.socket_path = Some(PathBuf::from(file.socket_path));
    }
    if let Some(ms) = file.refresh_ms.filter(|v| *v > 0) {
        cfg.refresh_ms = ms;
    }
    if let Some(name) = file.default_session.filter(|s| !s.is_empty()) {
        cfg.default_session = name;
    }
    if let Some(name) = file.last_session.filter(|s| !s.is_empty()) {
        cfg.last_session = Some(name);
    }
    if let Some(v) = file.auto_restore {
        cfg.auto_restore = v;
    }
    if let Some(secs) = file.autosave_interval_secs {
        cfg.autosave_interval_secs = secs;
    }
    if let Some(max) = file.max_snapshots.filter(|v| *v > 0) {
        cfg.max_snapshots = max.min(100);
    }
    if let Some(lines) = file.scrollback_lines {
        cfg.scrollback_lines = lines.min(5000);
    }
    if let Some(v) = file.resume_agents {
        cfg.resume_agents = v;
    }
    if !file.resume_allowlist.is_empty() {
        cfg.resume_allowlist = file
            .resume_allowlist
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(v) = file.osc7577_enabled {
        cfg.osc7577_enabled = v;
    }
    if !file.osc7577_trust.is_empty() {
        cfg.osc7577_trust = file
            .osc7577_trust
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
}

fn apply_env(cfg: &mut Config) {
    if let Ok(bin) = std::env::var("SPARKMUX_TMUX") {
        if !bin.is_empty() {
            cfg.tmux_bin = Some(PathBuf::from(bin));
        }
    }
}

pub fn default_config_path() -> Option<PathBuf> {
    project_dirs().map(|d| d.config_dir().join("config.toml"))
}

pub fn default_snapshots_dir() -> Option<PathBuf> {
    project_dirs().map(|d| d.data_local_dir().join("snapshots"))
}

pub fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("", "", "sparkmux")
}

pub fn gui_spawn_env() -> crate::client::SessionSpawn {
    let home = directories::BaseDirs::new()
        .map(|b| b.home_dir().to_path_buf())
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/"));
    let local_bin = home.join(".local/bin");
    let cargo_bin = home.join(".cargo/bin");
    let extras = format!(
        "{}:{}:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin",
        local_bin.display(),
        cargo_bin.display()
    );
    let path = match std::env::var("PATH") {
        Ok(p) if !p.is_empty() => format!("{p}:{extras}"),
        _ => extras,
    };
    let mut env = vec![
        ("PATH".into(), path),
        ("HOME".into(), home.display().to_string()),
    ];
    if let Ok(sock) = std::env::var("SSH_AUTH_SOCK") {
        if !sock.is_empty() {
            env.push(("SSH_AUTH_SOCK".into(), sock));
        }
    }
    let lang = std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".to_string());
    let lang = if lang.is_empty() {
        "en_US.UTF-8".to_string()
    } else {
        lang
    };
    env.push(("LANG".into(), lang));
    if let Ok(lc_all) = std::env::var("LC_ALL") {
        if !lc_all.is_empty() {
            env.push(("LC_ALL".into(), lc_all));
        }
    }
    if let Ok(lc_ctype) = std::env::var("LC_CTYPE") {
        if !lc_ctype.is_empty() {
            env.push(("LC_CTYPE".into(), lc_ctype));
        }
    }
    env.push(("COLORTERM".into(), "truecolor".into()));
    crate::client::SessionSpawn { cwd: home, env }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_file_ignores_empty_and_zero() {
        let mut cfg = Config::default();
        apply_file(
            &mut cfg,
            FileConfig {
                tmux_bin: String::new(),
                socket_name: String::new(),
                socket_path: String::new(),
                refresh_ms: Some(0),
                default_session: None,
                last_session: None,
                ..FileConfig::default()
            },
        );
        assert!(cfg.tmux_bin.is_none());
        assert_eq!(cfg.socket_name.as_deref(), Some(SOCKET_NAME));
        assert_eq!(cfg.refresh_ms, 1000);
        assert_eq!(cfg.default_session, "main");
    }

    #[test]
    fn apply_file_positive_overrides() {
        let mut cfg = Config::default();
        apply_file(
            &mut cfg,
            FileConfig {
                tmux_bin: "/usr/bin/tmux".into(),
                socket_name: "other".into(),
                socket_path: String::new(),
                refresh_ms: Some(2500),
                default_session: Some("work".into()),
                last_session: Some("play".into()),
                auto_restore: Some(false),
                autosave_interval_secs: Some(60),
                max_snapshots: Some(25),
                scrollback_lines: Some(2000),
                resume_agents: Some(false),
                resume_allowlist: vec!["nvim".into(), "ssh".into()],
                osc7577_enabled: Some(false),
                osc7577_trust: vec!["nvim".into()],
            },
        );
        assert_eq!(
            cfg.tmux_bin.as_deref(),
            Some(std::path::Path::new("/usr/bin/tmux"))
        );
        assert_eq!(cfg.socket_name.as_deref(), Some("other"));
        assert_eq!(cfg.refresh_ms, 2500);
        assert_eq!(cfg.default_session, "work");
        assert_eq!(cfg.last_session.as_deref(), Some("play"));
        assert!(!cfg.auto_restore);
        assert_eq!(cfg.autosave_interval_secs, 60);
        assert_eq!(cfg.max_snapshots, 25);
        assert_eq!(cfg.scrollback_lines, 2000);
        assert!(!cfg.resume_agents);
        assert_eq!(cfg.resume_allowlist, vec!["nvim", "ssh"]);
        assert!(!cfg.osc7577_enabled);
        assert_eq!(cfg.osc7577_trust, vec!["nvim"]);
    }

    #[test]
    fn system_override_uses_default_socket() {
        let (cfg, _) = load(ConfigOverrides {
            system: true,
            ..ConfigOverrides::default()
        });
        assert_eq!(cfg.socket_name.as_deref(), Some("default"));
        assert!(cfg.socket_path.is_none());
    }
}
