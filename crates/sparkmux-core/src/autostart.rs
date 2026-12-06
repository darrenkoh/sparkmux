//! OS boot service helper (`sparkmux autostart install|uninstall|status`).
//!
//! - macOS: `launchd` user LaunchAgent at `~/Library/LaunchAgents/com.sparkmux.autostart.plist`
//! - Linux: `systemd --user` unit at `~/.config/systemd/user/sparkmux-autostart.service`

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::project_dirs;
use crate::error::{Error, Result};

pub const MACOS_LAUNCHD_LABEL: &str = "com.sparkmux.autostart";
#[cfg(not(target_os = "macos"))]
pub const LINUX_SYSTEMD_UNIT: &str = "sparkmux-autostart.service";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AutostartOptions {
    pub sparkmux_bin: PathBuf,
    pub serve: bool,
    pub bind: String,
    pub port: u16,
    pub socket_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AutostartStatus {
    pub platform: String,
    pub installed: bool,
    pub service_path: PathBuf,
    pub mode: Option<String>,
    pub detail: Option<String>,
}

pub fn default_service_path() -> Result<PathBuf> {
    let home = directories::BaseDirs::new()
        .map(|b| b.home_dir().to_path_buf())
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or_else(|| Error::Command("could not resolve HOME directory".into()))?;
    Ok(service_path_for_home(&home))
}

pub fn service_path_for_home(home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home.join("Library")
            .join("LaunchAgents")
            .join(format!("{MACOS_LAUNCHD_LABEL}.plist"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        home.join(".config")
            .join("systemd")
            .join("user")
            .join(LINUX_SYSTEMD_UNIT)
    }
}

pub fn default_log_dir() -> PathBuf {
    project_dirs()
        .map(|d| d.data_local_dir().join("logs"))
        .unwrap_or_else(|| std::env::temp_dir().join("sparkmux-logs"))
}

pub fn build_program_args(opts: &AutostartOptions) -> Vec<String> {
    let mut args = vec![opts.sparkmux_bin.display().to_string()];
    if let Some(sock) = opts.socket_name.as_deref().filter(|s| !s.is_empty()) {
        if sock != crate::SOCKET_NAME {
            args.push("-L".into());
            args.push(sock.into());
        }
    }
    if opts.serve {
        args.push("serve".into());
        args.push("--bind".into());
        args.push(opts.bind.clone());
        args.push("--port".into());
        args.push(opts.port.to_string());
    } else {
        args.push("restore".into());
        args.push("--quiet-if-empty".into());
    }
    args
}

pub fn render_launchd_plist(opts: &AutostartOptions, log_dir: &Path, path_env: &str) -> String {
    let args = build_program_args(opts);
    let mut arg_xml = String::new();
    for arg in &args {
        arg_xml.push_str("    <string>");
        arg_xml.push_str(&xml_escape(arg));
        arg_xml.push_str("</string>\n");
    }
    let keep_alive = if opts.serve {
        "  <key>KeepAlive</key>\n  <true/>\n"
    } else {
        ""
    };
    let out_log = log_dir.join("autostart.out.log");
    let err_log = log_dir.join("autostart.err.log");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>
{arg_xml}  </array>
  <key>RunAtLoad</key>
  <true/>
{keep_alive}  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>{path}</string>
  </dict>
  <key>StandardOutPath</key>
  <string>{out_log}</string>
  <key>StandardErrorPath</key>
  <string>{err_log}</string>
</dict>
</plist>
"#,
        label = MACOS_LAUNCHD_LABEL,
        path = xml_escape(path_env),
        out_log = xml_escape(&out_log.display().to_string()),
        err_log = xml_escape(&err_log.display().to_string()),
    )
}

pub fn render_systemd_unit(opts: &AutostartOptions, path_env: &str) -> String {
    let args = build_program_args(opts);
    let exec_start = args
        .iter()
        .map(|a| systemd_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    let (svc_type, extra) = if opts.serve {
        ("simple", "Restart=on-failure\nRestartSec=3\n")
    } else {
        ("oneshot", "RemainAfterExit=yes\n")
    };
    format!(
        "[Unit]\n\
Description=Sparkmux workspace restore{}\n\
After=network-online.target\n\
\n\
[Service]\n\
Type={svc_type}\n\
Environment=\"PATH={path}\"\n\
ExecStart={exec_start}\n\
{extra}\n\
[Install]\n\
WantedBy=default.target\n",
        if opts.serve {
            " and mobile remote server"
        } else {
            ""
        },
        path = path_env.replace('"', "\\\""),
    )
}

pub fn install(opts: &AutostartOptions) -> Result<AutostartStatus> {
    let path = default_service_path()?;
    let log_dir = default_log_dir();
    fs::create_dir_all(&log_dir)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let path_env = autostart_path_env();

    #[cfg(target_os = "macos")]
    {
        let content = render_launchd_plist(opts, &log_dir, &path_env);
        fs::write(&path, content)?;
        let uid = current_uid();
        let domain = format!("gui/{uid}");
        let _ = Command::new("launchctl")
            .args(["bootout", &domain, &path.display().to_string()])
            .output();
        let boot = Command::new("launchctl")
            .args(["bootstrap", &domain, &path.display().to_string()])
            .output();
        let detail = match boot {
            Ok(out) if out.status.success() => Some("loaded into launchd".into()),
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                Some(if err.is_empty() {
                    "plist written (will load at next login)".into()
                } else {
                    format!("plist written; launchctl note: {err}")
                })
            }
            Err(e) => Some(format!("plist written; launchctl unavailable: {e}")),
        };
        Ok(AutostartStatus {
            platform: "macos-launchd".into(),
            installed: true,
            service_path: path,
            mode: Some(if opts.serve {
                "restore+serve".into()
            } else {
                "restore".into()
            }),
            detail,
        })
    }

    #[cfg(not(target_os = "macos"))]
    {
        let content = render_systemd_unit(opts, &path_env);
        fs::write(&path, content)?;
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .output();
        let enable = Command::new("systemctl")
            .args(["--user", "enable", LINUX_SYSTEMD_UNIT])
            .output();
        let detail = match enable {
            Ok(out) if out.status.success() => Some("enabled via systemd --user".into()),
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                Some(if err.is_empty() {
                    "unit written".into()
                } else {
                    format!("unit written; systemctl note: {err}")
                })
            }
            Err(e) => Some(format!("unit written; systemctl unavailable: {e}")),
        };
        Ok(AutostartStatus {
            platform: "linux-systemd".into(),
            installed: true,
            service_path: path,
            mode: Some(if opts.serve {
                "restore+serve".into()
            } else {
                "restore".into()
            }),
            detail,
        })
    }
}

pub fn uninstall() -> Result<AutostartStatus> {
    let path = default_service_path()?;
    #[cfg(target_os = "macos")]
    {
        let uid = current_uid();
        let domain = format!("gui/{uid}");
        let _ = Command::new("launchctl")
            .args(["bootout", &domain, &path.display().to_string()])
            .output();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "--now", LINUX_SYSTEMD_UNIT])
            .output();
    }
    if path.exists() {
        fs::remove_file(&path)?;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .output();
    }
    status()
}

pub fn status() -> Result<AutostartStatus> {
    let path = default_service_path()?;
    let installed = path.is_file();
    let mode = if installed {
        let content = fs::read_to_string(&path).unwrap_or_default();
        if content.contains("<string>serve</string>") || content.contains(" serve ") {
            Some("restore+serve".into())
        } else {
            Some("restore".into())
        }
    } else {
        None
    };
    Ok(AutostartStatus {
        platform: if cfg!(target_os = "macos") {
            "macos-launchd".into()
        } else {
            "linux-systemd".into()
        },
        installed,
        service_path: path,
        mode,
        detail: None,
    })
}

fn autostart_path_env() -> String {
    let spawn = crate::config::gui_spawn_env();
    spawn
        .env
        .into_iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v)
        .unwrap_or_else(|| "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin".into())
}

#[cfg(target_os = "macos")]
fn current_uid() -> u32 {
    unsafe { libc::getuid() }
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn systemd_quote(arg: &str) -> String {
    if arg
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b':'))
    {
        arg.to_string()
    } else {
        format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_macos_launchd_restore_and_serve_plists() {
        let opts = AutostartOptions {
            sparkmux_bin: PathBuf::from("/usr/local/bin/sparkmux"),
            serve: false,
            bind: "0.0.0.0".into(),
            port: 7420,
            socket_name: Some("sparkmux".into()),
        };
        let plist = render_launchd_plist(&opts, Path::new("/tmp/logs"), "/usr/local/bin:/usr/bin");
        assert!(plist.contains("<string>com.sparkmux.autostart</string>"));
        assert!(plist.contains("<string>restore</string>"));
        assert!(!plist.contains("<key>KeepAlive</key>"));

        let serve_opts = AutostartOptions {
            serve: true,
            ..opts
        };
        let serve_plist = render_launchd_plist(
            &serve_opts,
            Path::new("/tmp/logs"),
            "/usr/local/bin:/usr/bin",
        );
        assert!(serve_plist.contains("<string>serve</string>"));
        assert!(serve_plist.contains("<key>KeepAlive</key>"));
        assert!(serve_plist.contains("<string>7420</string>"));
    }

    #[test]
    fn renders_linux_systemd_units() {
        let opts = AutostartOptions {
            sparkmux_bin: PathBuf::from("/home/user/.local/bin/sparkmux"),
            serve: true,
            bind: "100.64.0.1".into(),
            port: 7420,
            socket_name: Some("custom".into()),
        };
        let unit = render_systemd_unit(&opts, "/home/user/.local/bin:/usr/bin");
        assert!(unit.contains("Type=simple"));
        assert!(unit.contains("Restart=on-failure"));
        assert!(unit.contains("-L custom serve --bind 100.64.0.1 --port 7420"));

        let oneshot = render_systemd_unit(
            &AutostartOptions {
                serve: false,
                socket_name: None,
                ..opts
            },
            "/usr/bin",
        );
        assert!(oneshot.contains("Type=oneshot"));
        assert!(oneshot.contains("RemainAfterExit=yes"));
        assert!(oneshot.contains("restore --quiet-if-empty"));
    }

    #[test]
    fn xml_escapes_special_characters() {
        assert_eq!(xml_escape("a&b<c>\"d'"), "a&amp;b&lt;c&gt;&quot;d&apos;");
    }
}
