//! tmux subprocess client and snapshot parser for sparkmux.

mod autostart;
mod client;
mod config;
mod control;
mod detect;
mod error;
mod layout;
mod osc7577;
mod pane_seed;
mod preview;
mod screen_client;
mod snapshot;
mod target;
mod version;

pub const SOCKET_NAME: &str = "sparkmux";
pub const DEFAULT_SESSION: &str = "main";

pub use autostart::{
    build_program_args as autostart_program_args, install as install_autostart,
    render_launchd_plist, render_systemd_unit, status as autostart_status,
    uninstall as uninstall_autostart, AutostartOptions, AutostartStatus,
};
pub use client::{
    attach_target, decide_attach, is_no_sessions, new_session_args, AttachAction, SessionSpawn,
    TmuxClient,
};
pub use config::{
    default_snapshots_dir, gui_spawn_env, load as load_config, Config, ConfigOverrides,
};
pub use control::{parse_control_line, unescape_output, ControlClient, ControlEvent, ControlLine};
pub use detect::{is_inside_tmux, is_inside_tmux_from};
pub use error::{Error, Result};
pub use layout::{parse_window_layout, LayoutNode, SplitDir};
pub use osc7577::{
    command_basename, format_osc7577, is_trusted_command as is_trusted_osc7577,
    load_or_create_token as load_or_create_osc7577_token, parse_and_verify as parse_osc7577,
    Osc7577Report, Osc7577Scanner, OSC7577_ENV_TOKEN,
};
pub use pane_seed::{
    format_pane_seed, parse_pane_meta, split_pane_capture, visible_seed_body, PANE_SCROLLBACK_LINES,
};
pub use preview::cap_lines;
pub use screen_client::ScreenClient;
pub use snapshot::{
    first_cursor, parse_snapshot, restore_cursor, Cursor, Pane, Session, Snapshot, Window,
};
pub use target::{display_name, pane_id, session_name, session_target, window_id};
pub use version::{parse_version, TmuxVersion, MIN_MAJOR, MIN_MINOR};
