use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use color_eyre::eyre::{self, WrapErr};
use sparkmux_core::{
    autostart_status, gui_spawn_env, install_autostart, load_config, uninstall_autostart,
    AutostartOptions, Config, ConfigOverrides, TmuxClient, DEFAULT_SESSION,
};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "sparkmux",
    version,
    about = "CLI for a sparkmux-owned tmux server (desktop app is the product UI)"
)]
struct Cli {
    /// Path to the tmux binary
    #[arg(long, env = "SPARKMUX_TMUX")]
    tmux_bin: Option<PathBuf>,

    /// tmux socket name (`tmux -L`). Default: sparkmux
    #[arg(short = 'L', long)]
    socket_name: Option<String>,

    /// tmux socket path (`tmux -S`)
    #[arg(short = 'S', long)]
    socket_path: Option<PathBuf>,

    /// Talk to the user's default tmux server (`-L default`)
    #[arg(long)]
    system: bool,

    /// Config file path
    #[arg(long)]
    config: Option<PathBuf>,

    /// Verbose logging
    #[arg(short, long)]
    verbose: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Print the current tmux snapshot as JSON
    Dump,
    /// Print sparkmux and detected tmux versions
    Version,
    /// Print binary, socket, and session status
    Doctor,
    /// Serve the installable web app for iPhone Duo and iPad.
    ///
    /// `--bind` defaults to `0.0.0.0` so a LAN or Tailscale address can open
    /// the page. Pass `--bind 127.0.0.1` for loopback only.
    Serve {
        /// Port to listen on.
        #[arg(short, long, default_value_t = 7420)]
        port: u16,
        /// Bind address. Default `0.0.0.0` (LAN and Tailscale). Use `127.0.0.1` for loopback only.
        #[arg(short, long, default_value = "0.0.0.0")]
        bind: String,
        /// Bearer token. Defaults to `SPARKMUX_WEB_TOKEN`, or the saved `web_token` file.
        #[arg(long, env = "SPARKMUX_WEB_TOKEN")]
        token: Option<String>,
    },
    /// Save a workspace snapshot (sessions, tabs, splits, cwds, agent resume IDs, and scrollback)
    Save {
        /// Optional human label for this snapshot
        #[arg(short, long)]
        label: Option<String>,
        /// Skip capturing bounded scrollback tails for shell panes
        #[arg(long)]
        no_scrollback: bool,
        /// Print snapshot summary as JSON
        #[arg(long)]
        json: bool,
    },
    /// Restore sessions, tabs, splits, cwds, and AI agents from a saved snapshot
    Restore {
        /// Snapshot ID to restore (defaults to latest for this socket)
        #[arg(long)]
        snapshot: Option<String>,
        /// Do not auto-resume AI agents or allowlisted/OSC-7577 commands
        #[arg(long)]
        no_resume: bool,
        /// Do not replay saved scrollback into shell panes
        #[arg(long)]
        no_scrollback: bool,
        /// Merge missing sessions even if the tmux server already has live sessions
        #[arg(long)]
        force: bool,
        /// Show what would be restored without mutating tmux
        #[arg(long)]
        dry_run: bool,
        /// Exit 0 quietly when no saved snapshot exists (used by boot autostart)
        #[arg(long)]
        quiet_if_empty: bool,
        /// Print restore report as JSON
        #[arg(long)]
        json: bool,
    },
    /// List or prune saved workspace snapshots
    Snapshots {
        /// Delete older snapshots, keeping only the newest N
        #[arg(long)]
        prune: Option<usize>,
        /// Print snapshots as JSON
        #[arg(long)]
        json: bool,
    },
    /// Manage OS boot autostart service (macOS launchd / Linux systemd --user)
    Autostart {
        #[command(subcommand)]
        action: AutostartAction,
    },
}

#[derive(Debug, Subcommand)]
enum AutostartAction {
    /// Install and enable the login/boot recovery service
    Install {
        /// Also keep `sparkmux serve` running after reboot for mobile remote access
        #[arg(long)]
        serve: bool,
        /// Bind address when `--serve` is enabled
        #[arg(short, long, default_value = "0.0.0.0")]
        bind: String,
        /// Port when `--serve` is enabled
        #[arg(short, long, default_value_t = 7420)]
        port: u16,
        /// Print result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Disable and remove the login/boot recovery service
    Uninstall {
        /// Print result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Print current autostart service installation status
    Status {
        /// Print result as JSON
        #[arg(long)]
        json: bool,
    },
}

fn main() -> eyre::Result<ExitCode> {
    color_eyre::install()?;
    let cli = Cli::parse();
    init_tracing(cli.verbose);
    let (cfg, warning) = load_config(ConfigOverrides {
        tmux_bin: cli.tmux_bin.clone(),
        socket_name: cli.socket_name.clone(),
        socket_path: cli.socket_path.clone(),
        config_path: cli.config.clone(),
        system: cli.system,
    });
    if let Some(msg) = warning {
        eprintln!("warning: {msg}");
    }

    match cli.command {
        Some(Commands::Dump) => cmd_dump(&cfg),
        Some(Commands::Version) => Ok(cmd_version(&cfg)),
        Some(Commands::Doctor) => cmd_doctor(&cfg),
        Some(Commands::Serve { port, bind, token }) => {
            sparkmux_desktop_lib::serve_blocking(sparkmux_desktop_lib::ServeOptions {
                bind,
                port,
                token,
                token_dir: None,
            })
            .map_err(|err| eyre::eyre!(err))?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Commands::Save {
            label,
            no_scrollback,
            json,
        }) => cmd_save(&cfg, label, !no_scrollback, json),
        Some(Commands::Restore {
            snapshot,
            no_resume,
            no_scrollback,
            force,
            dry_run,
            quiet_if_empty,
            json,
        }) => cmd_restore(
            &cfg,
            sparkmux_desktop_lib::workspace_snapshot::RestoreOptions {
                snapshot_id: snapshot,
                resume_programs: !no_resume,
                restore_scrollback: !no_scrollback,
                force,
                dry_run,
            },
            quiet_if_empty,
            json,
        ),
        Some(Commands::Snapshots { prune, json }) => cmd_snapshots(&cfg, prune, json),
        Some(Commands::Autostart { action }) => cmd_autostart(&cfg, action),
        None => {
            eprintln!(
                "sparkmux {} — desktop app is the UI.\n\nUsage: sparkmux <COMMAND>\n\nCommands:\n  dump       Print the session tree as JSON\n  version    sparkmux + tmux version\n  doctor     Socket, session, and snapshot status\n  serve      Web/PWA server (default bind 0.0.0.0:7420; use --bind 127.0.0.1 for loopback)\n  save       Save a workspace snapshot for restart/reboot recovery\n  restore    Restore sessions, tabs, splits, cwds, and AI agents from a snapshot\n  snapshots  List or prune saved workspace snapshots\n  autostart  Install/remove OS boot service (macOS launchd / Linux systemd)\n\nOptions:\n  -L, --socket-name <NAME>  tmux -L (default: sparkmux)\n      --system              Use the default tmux server\n",
                env!("CARGO_PKG_VERSION")
            );
            Ok(ExitCode::from(2))
        }
    }
}

fn make_client(cfg: &Config) -> sparkmux_core::Result<TmuxClient> {
    if cfg.socket_path.is_none() && cfg.socket_name.as_deref().is_some_and(|n| n == "default") {
        TmuxClient::new(cfg.tmux_bin.clone(), Some("default".into()), None)
    } else {
        TmuxClient::new_owned(
            cfg.tmux_bin.clone(),
            cfg.socket_name.clone(),
            cfg.socket_path.clone(),
        )
    }
}

fn cmd_dump(cfg: &Config) -> eyre::Result<ExitCode> {
    let client = make_client(cfg).wrap_err("failed to find tmux")?;
    let snap = match client.snapshot() {
        Ok(s) if s.sessions.is_empty() => {
            client.ensure_ready(&gui_spawn_env(), &cfg.default_session)?;
            client.snapshot().wrap_err("failed to list tmux tree")?
        }
        Ok(s) => s,
        Err(sparkmux_core::Error::ServerDown(_)) => {
            client.ensure_ready(&gui_spawn_env(), &cfg.default_session)?;
            client.snapshot().wrap_err("failed to list tmux tree")?
        }
        Err(e) => return Err(e).wrap_err("failed to list tmux tree"),
    };
    println!("{}", serde_json::to_string_pretty(&snap)?);
    Ok(ExitCode::SUCCESS)
}

fn cmd_version(cfg: &Config) -> ExitCode {
    println!("sparkmux {}", env!("CARGO_PKG_VERSION"));
    match make_client(cfg) {
        Ok(client) => match client.version() {
            Ok(v) => {
                println!(
                    "{} ({}.{}) at {}",
                    v.raw,
                    v.major,
                    v.minor,
                    client.bin.display()
                );
                if !v.is_supported() {
                    eprintln!("error: tmux {}.{} is older than 3.2", v.major, v.minor);
                    ExitCode::from(2)
                } else {
                    ExitCode::SUCCESS
                }
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::from(1)
            }
        },
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn cmd_doctor(cfg: &Config) -> eyre::Result<ExitCode> {
    println!("sparkmux {}", env!("CARGO_PKG_VERSION"));
    println!("product: desktop app owns -L sparkmux (default tmux server is unused)");
    let client = match make_client(cfg) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("tmux: {e}");
            if cfg!(target_os = "macos") {
                eprintln!("install: brew install tmux");
            } else {
                eprintln!("install: sudo apt install tmux");
            }
            return Ok(ExitCode::from(1));
        }
    };
    println!("tmux binary: {}", client.bin.display());
    match client.version() {
        Ok(v) => {
            let ok = if v.is_supported() {
                "ok"
            } else {
                "TOO OLD (need 3.2+)"
            };
            println!("tmux version: {} ({}.{}) {ok}", v.raw, v.major, v.minor);
        }
        Err(e) => println!("tmux version: {e}"),
    }
    let sock = cfg
        .socket_name
        .clone()
        .unwrap_or_else(|| sparkmux_core::SOCKET_NAME.to_string());
    println!("socket name: {sock}");
    match client.socket_path_display() {
        Ok(p) => println!("socket path: {p}"),
        Err(e) => println!("socket path: ({e})"),
    }
    println!("attach: tmux -L {sock} attach");
    match client.snapshot() {
        Ok(s) => {
            println!("sessions: {}", s.sessions.len());
            for sess in &s.sessions {
                println!("  - {}", sess.name);
            }
            if s.sessions.is_empty() {
                println!("default session if started: {DEFAULT_SESSION}");
            }
        }
        Err(e) => println!("sessions: {e}"),
    }
    println!(
        "auto-restore: {} (autosave: {}s)",
        if cfg.auto_restore { "on" } else { "off" },
        cfg.autosave_interval_secs
    );
    match sparkmux_desktop_lib::cli_list_snapshots(cfg) {
        Ok(snaps) => {
            println!("saved snapshots: {}", snaps.len());
            if let Some(latest) = snaps.first() {
                println!(
                    "  latest: {} ({}s / {}w / {}p / {} agents)",
                    latest.id,
                    latest.session_count,
                    latest.window_count,
                    latest.pane_count,
                    latest.agent_count
                );
            }
        }
        Err(e) => println!("saved snapshots: ({e})"),
    }
    match autostart_status() {
        Ok(st) => println!(
            "autostart ({}): {} ({})",
            st.platform,
            if st.installed {
                st.mode.as_deref().unwrap_or("installed")
            } else {
                "not installed"
            },
            st.service_path.display()
        ),
        Err(e) => println!("autostart: ({e})"),
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_save(
    cfg: &Config,
    label: Option<String>,
    include_scrollback: bool,
    as_json: bool,
) -> eyre::Result<ExitCode> {
    let client = make_client(cfg).wrap_err("failed to find tmux")?;
    let label = label.or_else(|| Some("manual".into()));
    match sparkmux_desktop_lib::cli_save_snapshot(&client, cfg, label, include_scrollback)
        .map_err(|e| eyre::eyre!(e))?
    {
        Some(summary) => {
            if as_json {
                println!("{}", serde_json::to_string_pretty(&summary)?);
            } else {
                println!(
                    "Saved snapshot {} ({} sessions, {} tabs, {} panes, {} agents, {} scrollbacks)",
                    summary.id,
                    summary.session_count,
                    summary.window_count,
                    summary.pane_count,
                    summary.agent_count,
                    summary.scrollback_count
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        None => {
            if as_json {
                println!("null");
            } else {
                eprintln!("No active tmux sessions on this socket to save.");
            }
            Ok(ExitCode::from(1))
        }
    }
}

fn cmd_restore(
    cfg: &Config,
    opts: sparkmux_desktop_lib::workspace_snapshot::RestoreOptions,
    quiet_if_empty: bool,
    as_json: bool,
) -> eyre::Result<ExitCode> {
    let client = make_client(cfg).wrap_err("failed to find tmux")?;
    match sparkmux_desktop_lib::cli_restore_snapshot(&client, cfg, &opts)
        .map_err(|e| eyre::eyre!(e))?
    {
        Some(report) => {
            if as_json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("{} [{}]", report.summary, report.snapshot_id);
                for warn in &report.warnings {
                    eprintln!("warning: {warn}");
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        None => {
            if quiet_if_empty {
                return Ok(ExitCode::SUCCESS);
            }
            if as_json {
                println!("null");
            } else {
                eprintln!("No saved workspace snapshots found for this socket.");
            }
            Ok(ExitCode::from(1))
        }
    }
}

fn cmd_snapshots(cfg: &Config, prune: Option<usize>, as_json: bool) -> eyre::Result<ExitCode> {
    if let Some(keep) = prune {
        let removed =
            sparkmux_desktop_lib::cli_prune_snapshots(keep).map_err(|e| eyre::eyre!(e))?;
        if !as_json {
            println!("Pruned {removed} old snapshot(s), keeping up to {keep}.");
        }
    }
    let snaps = sparkmux_desktop_lib::cli_list_snapshots(cfg).map_err(|e| eyre::eyre!(e))?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&snaps)?);
        return Ok(ExitCode::SUCCESS);
    }
    if snaps.is_empty() {
        println!("No saved workspace snapshots.");
        return Ok(ExitCode::SUCCESS);
    }
    for s in snaps {
        let label = s.label.as_deref().unwrap_or("-");
        println!(
            "{}  [{}]  {}s/{}w/{}p  {} agents  {} scrollbacks",
            s.id,
            label,
            s.session_count,
            s.window_count,
            s.pane_count,
            s.agent_count,
            s.scrollback_count
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_autostart(cfg: &Config, action: AutostartAction) -> eyre::Result<ExitCode> {
    match action {
        AutostartAction::Install {
            serve,
            bind,
            port,
            json,
        } => {
            let bin = std::env::current_exe().wrap_err("could not locate sparkmux binary")?;
            let st = install_autostart(&AutostartOptions {
                sparkmux_bin: bin,
                serve,
                bind,
                port,
                socket_name: cfg.socket_name.clone(),
            })
            .wrap_err("failed to install autostart service")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&st)?);
            } else {
                println!(
                    "Installed {} autostart ({}) at {}",
                    st.platform,
                    st.mode.as_deref().unwrap_or("restore"),
                    st.service_path.display()
                );
                if let Some(detail) = st.detail {
                    println!("  {detail}");
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        AutostartAction::Uninstall { json } => {
            let st = uninstall_autostart().wrap_err("failed to uninstall autostart service")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&st)?);
            } else {
                println!(
                    "Removed {} autostart ({})",
                    st.platform,
                    st.service_path.display()
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        AutostartAction::Status { json } => {
            let st = autostart_status().wrap_err("failed to query autostart status")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&st)?);
            } else {
                println!(
                    "{}: {} ({})",
                    st.platform,
                    if st.installed {
                        st.mode.as_deref().unwrap_or("installed")
                    } else {
                        "not installed"
                    },
                    st.service_path.display()
                );
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn init_tracing(verbose: bool) {
    let filter = if verbose {
        EnvFilter::new("debug")
    } else {
        EnvFilter::new("info")
    };
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}
