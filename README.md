<div align="center">

# ⚡ Sparkmux

**A native `tmux` desktop workspace and mobile remote built for AI coding agents.**

[![Release](https://img.shields.io/github/v/release/darrenkoh/sparkmux?color=7aa2f7&label=release&style=flat-square)](https://github.com/darrenkoh/sparkmux/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg?style=flat-square)](LICENSE)
[![Platform](https://img.shields.io/badge/Platform-macOS%20Apple%20Silicon%20%7C%20Linux%20ARM64-orange.svg?style=flat-square)](https://github.com/darrenkoh/sparkmux/releases)
[![tmux 3.2+](https://img.shields.io/badge/tmux-3.2%2B-green.svg?style=flat-square)](https://github.com/tmux/tmux)
[![GitHub Stars](https://img.shields.io/github/stars/darrenkoh/sparkmux?style=social)](https://github.com/darrenkoh/sparkmux)

[Quick Start](#quick-start) · [Supported Agents](#supported-agents) · [Features](#features) · [Mobile Remote](#mobile-remote) · [Shortcuts & CLI](#shortcuts--cli) · [Architecture](#architecture)

<br/>

![Sparkmux Desktop Workspace](docs/screenshot.png)

*Real tiled `tmux` terminals paired with an Agent Board, Prompt Logs, live token/cost telemetry, and a 3D Area Map.*

</div>

---

## Quick Start

Sparkmux runs on **macOS (Apple Silicon)** and **Linux (ARM64 / Ubuntu 24.04)** and requires **tmux 3.2+**.

### 1. Install

```bash
curl -fsSL https://raw.githubusercontent.com/darrenkoh/sparkmux/main/scripts/install.sh | bash
```

### 2. Launch & run any coding agent

1. Open **Sparkmux**. It starts its own isolated tmux server (`tmux -L sparkmux`), leaving your existing `tmux` sessions untouched.
2. Start **Claude Code**, **Grok Build**, **Antigravity CLI**, or **Factory Droid** in any tab.
3. Sparkmux automatically labels the tab, tracks agent status in the **Agents** sidebar, and opens **Logs**, **Stats**, and **GIT** panels in the bottom-right status bar.
4. Quitting the app detaches cleanly — your shells and running agents keep working in the background (`tmux -L sparkmux attach` anytime).

### 3. Pair your phone *(optional)*

Click **Remote** in the bottom-right status bar (or run `sparkmux serve`) and scan the QR code to monitor and reply to agents from iPhone or iPad.

<details>
<summary><b>Manual Install (DMG / .deb), Build from Source & Auto-Updates</b></summary>

#### Installer flags
| Flag | Effect |
| :--- | :--- |
| `--from-source` | Build locally with Cargo and npm instead of downloading a release binary |
| `--skip-tmux` | Skip the automatic `tmux 3.2+` check/install |
| `--prefix DIR` | Custom Linux user-install prefix (default `~/.local`) |

#### macOS (Apple Silicon)
1. `brew install tmux`
2. Download the `.dmg` from [Releases](https://github.com/darrenkoh/sparkmux/releases) and drag **Sparkmux.app** to **Applications**.
3. **First launch**: Right-click `Sparkmux.app` → **Open** → **Open** to bypass Gatekeeper for unsigned builds.

#### Linux (ARM64 / DGX Spark)
```bash
sudo apt-get update && sudo apt-get install -y tmux
sudo dpkg -i sparkmux-desktop_*.deb
```

#### Build from source
Requires **Rust 1.88+**, **Node.js 20.19+ / 22.12+**, and **tmux 3.2+** (plus `libwebkit2gtk-4.1-dev` on Linux).

```bash
git clone https://github.com/darrenkoh/sparkmux.git && cd sparkmux
./scripts/install.sh --from-source

# Or run the live Tauri dev server:
cd apps/desktop && npm install && npm run tauri dev
```
*macOS tip*: If Cargo reports an Xcode license error, run `export DEVELOPER_DIR=/Library/Developer/CommandLineTools`.

#### Auto-updates
Packaged builds check GitHub Releases on launch. Clicking **Update Now** downloads, installs, and relaunches without stopping your `tmux -L sparkmux` server.

</details>

---

## Supported Agents

Sparkmux watches agent transcripts **100% read-only** — it never writes into external CLI directories, and `ssh` panes are jailed so they never read local host logs.

| Coding Agent | Read-Only Source | Highlights |
| :--- | :--- | :--- |
| **Claude Code** | `~/.claude` | Per-pane PID isolation across tabs, Plan Mode attention alerts, child subagent rollups, and AWS Bedrock cost + 1h cache pricing |
| **Grok Build** | `~/.grok` | Live prompt/thinking/tool feed, token & cache efficiency metrics, and quota tracking |
| **Antigravity CLI** | `~/.gemini/antigravity-cli` | Multi-model quota countdown halos, subagent tracking, and Chronicle turn history |
| **Factory Droid** | `~/.factory/sessions` | Automatic session discovery, live analytics, attention states, and SSH remote staging |

---

## Features

### Desktop Workspace & Agent Board
- **True tiled `tmux` panes**: Native `xterm.js` terminals streaming directly over `tmux -C` control mode (supports tmux 3.2+ through tmux 3.8 v2 JSON layouts).
- **Agent Board & notifications**: Tracks `NEW`, `RUNNING`, `WAITING ON YOU`, `FINISHED`, and `FAILED` states across all sessions with native OS notifications and one-click jump to unread panes.
- **Built for agent prompts**: Paste clipboard images directly with `⌘V` / `Ctrl+Shift+V` (saved as PNG and shell-quoted at the prompt), insert multi-line newlines with `Shift+Return`, drag tabs or sidebar rows to reorder, and rename tabs inline.
- **Prompt Logs & Mini Stat**: Dock structured prompt cards beside your terminal alongside live model, turn, token, cost, cache, and 3D Area Map readouts.
- **Status Bar HUD**: View model quota countdown halos (`5h`, `Wk`, or Bedrock USD), live CPU/memory micro-charts, quick shell command recipes (`?`), and a unified `Logs | Stats | GIT | Remote` control pill.
- **Survives Server Restart & Reboot**: Periodic autosave plus save-on-Quit/Stop captures sessions, tabs, split layouts, working directories, bounded shell scrollback, read-only AI agent resume commands (`claude`, `grok`, `agy`, `droid` via `--resume <id>`), and HMAC-verified `OSC 7577` Program Resume Protocol reports. Cold-start launches automatically restore the workspace (manageable via the Sidebar Snapshots dialog, `sparkmux save|restore|snapshots`, and optional `sparkmux autostart install` for macOS `launchd` / Linux `systemd`).

---

### Mobile Remote

![Sparkmux Dedicated Mobile Remote](docs/mobile-remote.png)

Open the pairing QR code from the **Remote** button (or `sparkmux serve`) to launch a dedicated mobile interface over LAN or Tailscale — installable as a full-screen iPhone/iPad PWA:

- **Agents & Sessions inbox**: Filter waiting agents, send 1-tap quick replies, or create and switch tmux sessions and tabs.
- **Agent Chat Feed**: Reads like a clean chat thread with tap-to-expand messages and collapsible tool/thinking step drawers.
- **Image attachments**: Attach screenshots or photos from the photo picker, clipboard paste, or drag-and-drop (with automatic HEIC/size normalization) in both **Chat** and **Term** tabs.
- **Live Terminal, Git & Stats**: Soft-wrapped ANSI terminal with an on-demand key drawer, mobile diff/commit viewer, and compact cost/token/tool cards.

<details>
<summary><b>Remote Server Flags & Tailscale Setup</b></summary>

```bash
sparkmux serve                                # Headless server on 0.0.0.0:7420
sparkmux serve --bind 100.64.1.2 --port 7420  # Bind to a specific Tailscale / LAN IP
sparkmux-desktop --serve                      # Run headless from the desktop binary
SPARKMUX_SERVE=1 sparkmux-desktop             # Run desktop GUI + remote server together
```

The first visit exchanges `?token=` for a 30-day `sparkmux_session` cookie (backed by a mode `0600` `web_token` file in your config directory). Override per-run with `--token` or `SPARKMUX_WEB_TOKEN`. Add `?view=mobile` or `?view=desktop` to force a layout.

</details>

---

### Stats HUD & 3D Area Map

![Sparkmux Stats HUD](docs/stats-hud.png)

- **3D Area Map & Neural Cortex**: WebGL2 4-channel topography (**User**, **Think**, **Reply**, **Tool**) in **Rect** or **Globe** mode with idle-gap time folding ([view 3D animation](docs/terrain-3d.gif)).
- **Token Spectrum & Cache Economy**: Live 2D stacked spectrum (`Cache`, `Input`, `Reasoning`, `Output`), prompt cache savings ticker, context capacity gauge, TTFT, and line churn (`+added / -removed`).
- **Tool Matrix, Subagents & Popout**: Per-tool call counts, latency, error rates, subagent rollups, filterable live event log, and standalone multi-monitor popout windows (`?window=stats`).

---

### Gits, Chronicle & Diff Studio

![Gits Canvas and Diff Studio](docs/gits-canvas.png)

- **5 visual graph layouts**: Explore working-tree changes across **Grid**, **Pipeline**, **Modules**, **Impact**, and **Radial** layouts.
- **Fast search & diff studio**: Search changed lines (`DIFF`) or full files (`FULL`) with unified or side-by-side diffs and one-click editor links.
- **Chronicle & Git History**: Scrub turn-by-turn agent file mutations in **Chronicle**, or browse repository commits and file trees in **History**.

---

## Shortcuts & CLI

| Shortcut | Action |
| :--- | :--- |
| <kbd>⌘N</kbd> / <kbd>Ctrl+Shift+N</kbd> | New tmux session |
| <kbd>⌘T</kbd> / <kbd>Ctrl+Shift+T</kbd> | New tab in active session |
| <kbd>⌘W</kbd> / <kbd>Ctrl+Shift+W</kbd> | Close current tab |
| <kbd>⌘F</kbd> / <kbd>Ctrl+F</kbd> | Search pane scrollback |
| <kbd>⌘V</kbd> / <kbd>Ctrl+Shift+V</kbd> | Paste text, or save clipboard image as PNG and insert its path |
| <kbd>Shift+Return</kbd> | Insert a newline in agent CLI prompts without submitting |
| <kbd>⌘=</kbd> <kbd>⌘-</kbd> <kbd>⌘0</kbd> | Zoom terminal font (`Ctrl` on Linux) |
| <kbd>⌘Q</kbd> | Quit GUI and detach cleanly (`-L sparkmux` keeps running) |
| **Drag tab / Double-click** | Reorder tabs in a session · Double-click to rename or reset 3D camera |

<details>
<summary><b>Diagnostic CLI Reference (<code>sparkmux</code>)</b></summary>

```bash
sparkmux doctor                        # Check socket, tmux version, snapshot, and autostart status
sparkmux dump                          # Print session/window/pane topology as JSON
sparkmux version                       # Print sparkmux and detected tmux versions
sparkmux serve --bind 127.0.0.1        # Launch the web / mobile PWA server (auto-restores on boot)
sparkmux save --label before-reboot    # Capture a workspace snapshot (layout, cwds, agents, scrollback)
sparkmux restore [--dry-run] [--force] # Restore sessions, tabs, splits, cwds, and AI agents
sparkmux snapshots [--prune 10]        # List or prune saved workspace snapshots
sparkmux autostart install [--serve]   # Install macOS launchd / Linux systemd login recovery service
sparkmux --system dump                 # Inspect your default tmux server (-L default) read-only
sparkmux -L custom-sock dump           # Target a named socket (-L) or socket path (-S)
```

</details>

<details>
<summary><b>Configuration (<code>config.toml</code>)</b></summary>

Located at `~/Library/Application Support/sparkmux/config.toml` (macOS) or `~/.config/sparkmux/config.toml` (Linux). Precedence: `CLI flags > SPARKMUX_TMUX env > config.toml`.

```toml
tmux_bin = ""                # Auto-detects PATH / Homebrew when empty
socket_name = "sparkmux"     # Private tmux server (-L sparkmux)
socket_path = ""             # Optional explicit socket path (-S)
refresh_ms = 1000            # Tree sync interval (ms)
default_session = "main"     # Created on cold start if server is empty and no snapshot exists
last_session = ""            # Auto-persisted when switching sessions
auto_restore = true          # Auto-restore latest snapshot when -L sparkmux is down/empty on launch
autosave_interval_secs = 30  # Background autosave cadence (0 disables)
max_snapshots = 5            # Rolling workspace snapshot retention (FIFO cap)
scrollback_lines = 1000      # Bounded shell pane scrollback lines saved (0 disables)
resume_agents = true         # Auto-resume claude, grok, agy, droid via --resume <id>
resume_allowlist = []        # Optional extra command basenames allowed to relaunch (e.g. ["ssh", "nvim"])
osc7577_enabled = true       # Inject OSC7577_TOKEN and verify OSC 7577 Program Resume Protocol reports
osc7577_trust = []           # Explicit trust rules for OSC 7577 commands (basenames or "*")
```

</details>

---

## Architecture

![Sparkmux Architecture](docs/architecture.png)

- **Isolated server (`-L sparkmux`)**: Never lists or modifies your default tmux server.
- **Control-mode streaming**: Live terminal I/O flows over `%output` and `send-keys -H` (`capture-pane` is used only once to seed scrollback).
- **Read-only telemetry & SSH jail**: Agent directories (`~/.grok`, `~/.claude`, `~/.gemini`, `~/.factory`) are never modified, and remote `ssh` sessions are strictly isolated from local transcripts.

---

<div align="center">

**[Changelog](CHANGELOG.md)** · **[Security Policy](SECURITY.md)** · **[MIT License](LICENSE)** · Copyright &copy; 2026 Darren Koh

</div>
