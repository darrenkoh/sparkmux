# Changelog

## 0.1.92

### Features

- **Session Start Directory for New Tabs**: New tabs (`new_window_ex`) now open in their session's `#{session_path}` start directory instead of overriding `-c` with the app-wide spawn directory, falling back to `spawn.cwd` when the session path is empty or no longer exists on disk (#71).

## 0.1.91

### Features

- **SparkMux Fleet Mission Control & Live File-Collision Radar**: Added a cross-pane multi-agent command center (`❖ Fleet` in the status bar and standalone `?window=fleet` popout) that correlates active Claude Code, Grok Build, Antigravity CLI, and Factory Droid panes on `-L sparkmux`. Automatically groups sibling checkouts via `git rev-parse --git-common-dir` to flag both same-checkout **Active Races** and cross-worktree **Merge Hotspots** with side-by-side hunk diff inspection, while keeping `ssh` panes strictly jailed and external CLI directories 100% read-only.
- **Fleet Deck, Inline Triage & Cross-Agent Relay**: Approve `Waiting on you` prompts or nudge any agent inline via `send-keys -H` without switching tabs, and 1-click **Relay** a finished agent’s structured read-only context brief (branch, touched files, diff stats, last conclusion) into another agent pane (*Review*, *Tests*, or *Continue* playbooks).
- **Worktree Dispatch & Parallel Model Race Judge**: Spawn 1 agent into an isolated `git worktree` tab or dispatch 2–4 CLIs into a side-by-side tiled **Parallel Race** window via `sparkmux-core`, compare diffs/cost/cache efficiency in the Race Judge, and 1-click **Adopt Winner** (with automatic `merge --abort` conflict protection and losing worktree cleanup).
- **Fleet Burn Rollup & Mobile Remote Parity**: Rolls up cached `TabAnalyticsStats` across all active agents (estimated spend, cache savings, stacked token bars, subagent counts) and surfaces live Fleet collision banners and spend summaries in the Mobile Remote PWA over WebSocket RPC.

## 0.1.90

### Maintenance

- **Dependency Updates**: Bumped `@tauri-apps/cli` to `2.13.1` (#62), `tracing` to `0.1.45` (#63), `@types/react` to `19.3.4` (#64), `typescript` to `7.1.2` (#65), and `tracing-subscriber` to `0.3.24` (#66).

## 0.1.89

### Bug Fixes

- **UTF-8 File Path Crash**: Fixed a panic (`core::str::slice_error_fail`) in `open_path::is_file_uri` when clickable-path detection inspected terminal strings containing multi-byte UTF-8 characters spanning byte index 7 (#67, #68).

## 0.1.88

### Bug Fixes & Maintenance

- **Linux Clippy Compatibility**: Gated the non-Linux `split_shell_like` helper behind `#[cfg(not(target_os = "linux"))]` so Linux builds pass `cargo clippy -- -D warnings` cleanly (#60).
- **Dependency Updates**: Bumped `rusqlite` to `0.44.0` (bundled SQLite `3.55.0`) (#55), `serde` to `1.0.230` (#56), `serde_json` to `1.0.157` (#57), `vite` to `8.4.4` (#58), and `tokio` to `1.54.2` (#59).

## 0.1.87

### Features

- **Clickable CLI File Paths**: File paths printed in terminal panes by Antigravity, Claude Code, Grok Build, and shell commands (`~/...`, `/abs/path`, `./rel/path`, `src/file.ts:42`, `#L10-L20`, `(line,col)`, quoted paths with spaces, and `file://` links) now highlight on hover when they exist on disk and open on plain single click in your OS default app (`/usr/bin/open` / `xdg-open`). Automatically disabled on `ssh` panes to preserve remote isolation.
- **Artifact Panel File & Web Links**: Markdown links (`file://`, `~/...`, `/...`, and `http(s)://`) inside the Artifact panel now open cleanly via the desktop opener instead of being blocked by the webview.
- **Tmux OSC 8 Hyperlinks**: Best-effort enabled tmux `terminal-features` `hyperlinks` on `-L sparkmux` so tmux 3.4+ forwards OSC 8 hyperlinks.

## 0.1.86

### Bug Fixes & Improvements

- **Snapshots List Scrolling & Card Layout**: Prevented snapshot cards from flexing/clipping vertically (`flex: 0 0 auto`) and made the snapshot list smoothly scrollable inside the modal with pinned header, restore options, and footer.
- **Single Rolling Autosave & 5-Snapshot Cap**: Background autosaves now update a single rolling `autosave` slot in place (automatically collapsing legacy duplicate autosaves and preserving scrollback references between checkpoints), and lowered default `max_snapshots` from `10` to `5` (FIFO).
- **Clear Autosaves Action**: Added a **Clear Autosaves** cleanup button in the Workspace Snapshots header backed by `clear_autosave_snapshots` in Tauri and WebSocket RPC.

## 0.1.85

### Bug Fixes & UI Polish

- **Workspace Snapshots Modal Layout**: Scoped global modal text-input width so checkboxes no longer stretch across their labels, widened the modal cleanly (`560px`), styled action buttons so **Save Now** and **Restore** stay single-line, organized **Create Snapshot** and **Saved Snapshots** into clear sections with status pill and expandable chevrons, and fixed singular/plural count formatting.

## 0.1.84

### Bug Fixes

- **macOS Startup Crash**: Fixed an immediate startup abort (`panic_cannot_unwind` in `did_finish_launching`) caused by spawning the workspace autosave loop with `tokio::spawn` from Tauri's synchronous `.setup()` hook instead of `tauri::async_runtime::spawn`.
- **Early-Boot Autosave Safety**: Replaced `Instant::now() - Duration::from_secs(300)` in the autosave scrollback cadence tracker with `Option<Instant>` so launching within 5 minutes of system boot cannot underflow.

## 0.1.83

### Features & Improvements

- **Survives Server Restart & Reboot**: Added atomic workspace snapshot persistence (`auto_restore`, background periodic autosave, plus full save on Quit and Stop Server) capturing sessions, tabs, nested split layouts (`LayoutNode`), working directories, bounded shell scrollback tails (replayed without polluting shell history), read-only AI agent resume commands (`claude`, `grok`, `agy`, `droid` via `--resume <id>`), optional allowlisted commands, and HMAC-verified **OSC 7577** Program Resume Protocol reports.
- **Cold-Start Auto-Restore & Snapshots UI**: Automatically restores the latest workspace snapshot when `-L sparkmux` is down or empty on startup (desktop and headless `sparkmux serve`), with a startup toast, a **Workspace Snapshots** modal in the Sidebar & File menu, and a **Restore Snapshot…** action on stopped/empty workspace views.
- **CLI Persistence & OS Boot Autostart**: Added `sparkmux save`, `sparkmux restore`, `sparkmux snapshots`, and `sparkmux autostart <install|uninstall|status>` (macOS `launchd` LaunchAgent & Linux `systemd --user` unit, with `--serve` support for headless mobile remote recovery after reboot).

## 0.1.82

### Security & Dependencies

- **Update `cookie` to `0.18.3`**: Bumped `cookie` from `0.18.2` to `0.18.3` in `Cargo.lock`, resolving Dependabot alert #16 (`GHSA-8wcq-xq25-7fhm` / `CVE-2026-140014`).
- **Update `clap` to `4.6.10`**: Bumped `clap` (`4.6.9` → `4.6.10`) and `clap_builder` (`4.6.7` → `4.6.10`) in `Cargo.lock`.

## 0.1.81

### Features & Improvements

- **Mobile Image Attachment**: Added image attachment support to the mobile composer bar (both Chat and Terminal tabs) via the photo/file picker, clipboard image paste, and drag-and-drop, with thumbnail previews, upload progress/retry, automatic client-side HEIC/oversized image normalization, and an authenticated `POST /api/upload-image` endpoint storing validated PNG/JPEG/WebP/GIF files in the Sparkmux cache directory.

## 0.1.80

### Features & Improvements

- **Dedicated Mobile Remote View**: Mobile browsers (such as iPhone 17 Pro Max) now route to a purpose-built mobile UI instead of mirroring desktop chrome, featuring an Agents & Sessions inbox with 1-tap quick replies, an **Agent Chat Feed** (default for AI CLI panes) with collapsible tool/thought steps and 5-line tap-to-expand/collapse message blocks, a soft-wrapped ANSI-colored **Live Terminal** with an on-demand key drawer, a mobile **Git** diff & commit history viewer, and compact **Stats** telemetry cards.
- **Tab Rename Focus & Sidebar Rename**: Preserves focus during tab renaming and supports renaming tabs directly from the sidebar.
- **Streamlined Workspace**: Removed legacy Agent Office and HQ views and updated Tauri, Vite, and Rust dependencies.

## 0.1.79

### Features & Improvements

- **Clipboard image paste**: `⌘V` / `Ctrl+Shift+V` with an image and no text on the clipboard saves a PNG under the Sparkmux cache directory (`pasted-images/`) and pastes its shell-quoted path at the prompt without submitting, so agent CLIs attach it as an image.
- **Shift+Return new line**: Pressing `Shift+Return` in a terminal pane sends `ESC CR` so agent CLI prompts (Claude, Grok, Gemini) start a new line instead of submitting.
- **Factory Droid transcripts**: Read-only discovery and tracking for Factory Droid sessions under `~/.factory/sessions` (with remote staging for SSH panes), surfaced in analytics, attention, office, chronicle, and the usage chip.

## 0.1.78

### Bug Fixes

- **tmux 3.8 layouts**: Window layouts that tmux 3.8 reports as v2 JSON now parse, so panes still tile.
- **GrokNight row bars**: The terminal canvas is `#141414`, the same gray GrokNight paints on message rows, so empty rows no longer show as a lighter band behind each line.

## 0.1.77

### Security

- **Remove Unused `zip` Dependency**: Disabled the unused `zip` default feature on `tauri-plugin-updater` (`rustls-tls` and `system-proxy` remain enabled), eliminating `zip` v4.6.1 from `Cargo.lock` and resolving Dependabot alerts #13 (`CVE-2026-115905`), #14 (`CVE-2026-115909`), and #15 (`CVE-2026-115906`).

## 0.1.76

### Bug Fixes

- **Agents Board `NEW` State**: Agents without a transcript or prompt yet (such as right after `/new` in Claude Code) now display `NEW` in the Agents list instead of `RUNNING`.
- **Session Unread Dot Clearing**: Clicking a session in the sidebar that has a hidden unread window now switches directly to that unread window (preferring `needs_user` or `failed`) so the glowing red dot clears.

## 0.1.75

### Bug Fixes

- **Cross-Session Terminal Rendering**: Fixed scrambled and misaligned terminal text when switching directly to a tab in another tmux session running Claude Code or other scrollback-enabled TUIs. Cross-session switches now match `@xterm/addon-fit` scrollbar width on initial attach, activate the target tab before resizing and snapshotting, serialize overlapping `applyPaneSeed` history loads, isolate subscription channels across reseeds, and capture pane metadata and scrollback atomically in a single tmux command.

## 0.1.74

### Bug Fixes

- **Claude Code Multi-Tab Isolation**: Fixed a bug where multiple tabs running Claude Code in the same tmux session (`cwd`) shared Prompt Logs and Stats, and where running `/new` or `/clear` in one tab cleared out other tabs' Prompt Logs. Each pane now binds to its own process session record in `~/.claude/sessions/<pid>.json`.

## 0.1.73

### Features & Improvements

- **Agent HQ**: The status bar opens a building view of the live Grok, Claude, and Antigravity panes on this socket. Each tmux session is a floor and each agent pane is a room. A green ring means the agent is working, amber means it needs you, and red means it failed. Idle and finished agents are dim. An ask can be answered from the roster. The same view opens as its own window.

## 0.1.72

### Features & Improvements

- **Agent Office**: Refined the 3D circular rotunda room layout with sand-oak parquet flooring, overhead halo ring chandelier, CLI-specific avatar head accessories (Antigravity levitating halo, Grok orbital ring, Claude twin antennas), and live tool-calling pills above active agents.

## 0.1.71

### Features & Improvements

- **Agent Office**: The status bar opens an isometric office of the live Grok, Claude, and Antigravity panes on this socket. Avatars act out the current tool, a raised hand when an agent needs you, and a walk to the sofa when the turn is finished. SSH panes are not shown. The same view opens as its own window.

## 0.1.70

### Features & Improvements

- **Tab order**: Drag a tab in the tab bar, or a window row in the sidebar, to move it within the same session. The tab you are viewing stays selected.

## 0.1.69

### Features & Improvements

- **Claude on AWS Bedrock Pricing & Subagent Tracking**:
  - Matched Claude Code 2.1+ default 1-hour TTL prompt cache write pricing ($8.00/1M for Opus 5.5, $2.00/1M for Haiku 4.5, $6.00/1M for Sonnet 3.5/3.7/4.5, $4.00/1M for Sonnet 5/5.5, $10.00/1M for Opus 4.5..5.0, $30.00/1M for Opus 4.0/3 Opus, $1.60/1M for Haiku 3.5, $0.20/1M for Haiku 5.5).
  - Included child subagent transcripts (`<session>/subagents/agent-*.jsonl`) in the active session's cost aggregation, ensuring both Mini Stat (`COST · CACHE`) and the bottom telemetry cost pill (`Session Cost` & `Today's Total`) accurately reflect total session spend across all spawned subagents.
  - When Claude runs via AWS Bedrock with an unpriced `$0.00` total, Mini Stat now prices the complete session-wide multi-model tokens from `stats.models` rather than being masked by partial parent turns in `cost-state`.

## 0.1.68

### Features & Improvements

- **Claude on AWS Bedrock Cost Tracking**:
  - Restored real-time cost estimation for Claude Code sessions running via AWS Bedrock. When Claude records an unpriced `$0.00` total or flags `hasUnknownModelCost`, sparkmux now calculates session and today spend from token usage (input, output, cache read, cache write) against AWS Bedrock's published rates for the active model (Claude 3.5/3.7 Sonnet, Haiku 3.5, Claude 3 Haiku, Opus).
- **Tab Rename**:
  - Fixed terminal click handler unintentionally stealing focus and dismissing the tab rename input on double click.

## 0.1.67

### Fixes

- **Left panel**: The collapse chevron on the sessions sash receives clicks again. The widened touch target no longer sits on top of the button.

## 0.1.66

### Features & Improvements

- **Terminal session switching**:
  - Fixed terminal rendering desync when switching between terminal sessions (e.g. Grok and Gemini/AGY) by resetting container scroll offsets and clearing cached dimensions so the active terminal immediately re-fits without requiring a manual window resize.
- **Sidebar**:
  - Removed redundant amber "Off screen" sessions banner in the session tree.

## 0.1.65

### Features & Improvements

- **iPhone transcript**:
  - A finger on the phone scrolls its own copy of the transcript. The Mac stays on the live prompt, and the software keyboard stays down until the bottom composer is tapped.
  - Lines stay at least 16px, do not wrap, and scroll sideways as well as up and down.
  - Typing goes through the bottom field. Sending dismisses the keyboard.
  - The Mac window stays on the desktop layout. A phone connection does not resize the shared tmux window unless Fit phone is chosen.
- **Window title**: The window title is SparkMux plus the build version.
- **Opening a session**: Overlapping Stats walks return busy instead of filling the tmux command pool, so Retry no longer sits on "tmux command timed out".

## 0.1.64

### Features & Improvements

- **Status Bar Segmented Action Pill**:
  - Unified the footer action triggers (`Logs`, `Stats`, `GIT`, `Remote`) into a single bordered capsule pill with section dividers and subtle hover/active states.
  - Progressive responsiveness: on narrower window widths, footer pills automatically collapse into sleek circular icon badges to avoid overflow, while preserving full detail tooltips and hover HUD cards.
- **Prompt Logs Styling & Docked Defaults**:
  - Prominently styled the "Prompt Logs" header in bright terminal green (`#4ade80`), with matching green accents for the collapsed prompt logs state.
  - Clicking the "Stats" button in the status bar now defaults directly to the docked Mini STAT area map.
  - Seamless, borderless panel integration inside the docked companion sidebar.

## 0.1.63

### Features & Improvements

- **iPhone portrait and landscape remote client**:
  - Portrait uses a top bar, quick reply, touch key bar, and a bottom sheet for Output, the 3D Map, Gits, Stats, and Agents.
  - Landscape keeps a full-width terminal, with slide-over drawers for the sidebar and companions.
  - Fit resizes the server to the phone. Mirror scales a wide pane down and leaves the desktop size alone.
  - The pairing token is saved and reused across restarts. An explicit token or `SPARKMUX_WEB_TOKEN` overrides one process and does not replace the saved file. An authenticated Home Screen manifest includes the token in its start URL.
  - A desktop server changes the tmux window size only when it is headless or the client sends force.
- **Logs panel**: The docked transcript panel is Logs, with a close button. Stats and Gits stay on the status bar. Gits keeps a teal border, and the status bar no longer clips that row.
- **Terminal after a remote resize**: A phone client connecting to a desktop server no longer collapses the terminal viewport. The pane re-seeds after the tmux grid size changes.

## 0.1.62

### Improvements & Bug Fixes

- **Mobile Web Terminal Input Prompt Auto-Scroll & Viewport Panning**:
  - Automatically keep the terminal caret and shell input prompt continuously in view across `onCursorMove`, `onRender`, user keystrokes (`onData`), incoming streaming tmux output writes, and `ResizeObserver`.
  - Added natural one-finger touch drag panning for overflowing terminal viewports on mobile devices (`touch-action: pan-x pan-y`), smoothly navigating across rows and columns without getting trapped.
  - Automatically clear bottom safe-area padding when the software keyboard opens (`.app.keyboard-open`), maximizing visible terminal height above the keyboard.
- **Status Bar Mobile Overflow & Pill Layout**:
  - Enforced non-shrinking flex behavior (`flex: 0 0 auto`) on telemetry metrics, model quotas, and hardware pills to eliminate squishing and overlapping on narrow screens.
  - Added smooth horizontal scrolling (`overflow-x: auto`) with hidden scrollbars to the status bar on mobile devices.
  - Hid desktop tmux and socket debug prefix (`tmux 3.4 · -L sparkmux`) on compact phone postures to prioritize session tabs, quota metrics, and action buttons.
  - Centered floating quota and telemetry detail cards within mobile viewports.

## 0.1.61

### Improvements & Bug Fixes

- **Prevent Orphaned tmux Client Leaks**: Added `FD_CLOEXEC` to pseudo-terminal master and slave descriptors in `sparkmux-core::ScreenClient`, ensuring that ungraceful app exits or relaunches automatically terminate read-only clients instead of leaking them as orphaned processes on `-L sparkmux`.
- **Docked Area Map & Telemetry CPU Optimization**: 
  - Lazily initialized particle generation in `TerrainViewport` to eliminate 50,000 particle allocations per React render.
  - Automatically pause WebGL animation loop when the window or tab is hidden (`document.visibilitychange`).
  - Memoized `DockedStatsPanel` and `TerrainViewport` to prevent 1-second telemetry ticks from triggering unnecessary re-renders.
  - Added in-memory caching to `tab_analytics` to reuse computed metrics across identical poll intervals, and cached storage disk scans with a 30-second TTL.
- **Web Terminal Mobile Experience**:
  - Restored natural terminal scrolling and auto-scroll behavior for mobile and tablet browsers.
  - Added status bar Remote button and desktop menu items to view remote pairing URLs and QR codes anytime.

## 0.1.60

### Features & Improvements

- **iPhone and iPad Web Server & PWA (`sparkmux serve`)**: Host a pure web and installable PWA terminal session from your workstation (`sparkmux serve` or via desktop menu). Full feature parity including `%output` streaming, pane seeding, reconnection logic, TouchKeyBar (Esc, Ctrl-C, Tab, Arrows), and foldable iPhone Duo posture handling (book/clamshell) & iPad Pro Split View.
- **Dynamic Pairing QR Code**: Desktop server window displays interactive QR code cards that dynamically update to match the selected IP address (Wi-Fi, Tailscale, LAN, or local).
- **Docked Area Map CPU & GPU Optimization**: Eliminated 60 FPS layout thrashing in `TerrainViewport` by caching canvas bounding dimensions via `ResizeObserver`, and throttled the docked mini-map render loop to 30 FPS.

## 0.1.59

### Improvements

- **Balanced 2×2 Telemetry Cards in Section 05**: Reorganized the Cache Efficiency & Code Delta panel into a clean 2×2 card deck with dedicated tiles for Cache Hit Efficiency, Context Capacity, Session Economy, and Latency & Code Delta.
- **Prompt Cache Savings Ticker**: Added real-time dollar cost savings estimation from prompt cache hits vs. uncached baseline pricing, alongside cache discount ROI metrics.
- **Context Window Capacity Meter**: Integrated dynamic multi-threshold gauge tracking context saturation and remaining headroom with alert color transitions.
- **Latency & Code Delta Diff Bar**: Added Time to First Token (TTFT) metrics, generation throughput (tok/s), and a proportional green/red diff ratio bar with churn tracking.

## 0.1.58

### Improvements

- **Question-mark command button**: The status-bar command catalog is a circled question mark. The tooltip is still Frequently Used Command.
- **Larger Mini Stat**: Labels, metrics, and controls are larger. Turn, average, and TTFT values are brighter than their labels.

## 0.1.57

### Improvements

- **Quota Countdown Halos**: Added circular progress halos to model quota pills indicating time elapsed towards quota reset, with urgent glowing indicators as reset approaches.
- **Micro Hardware Charts in Status Bar**: Integrated live mini-visualizations directly in the status bar pills—a micro histogram for CPU utilization and sparkline for Sparkmux memory footprint, with jitter-free tabular padding.
- **Sci-Fi Hardware Telemetry HUD Cards**: Hovering over CPU or Memory pills now reveals an interactive HUD card with high-resolution 30-second rolling waveforms, peak utilization telemetry, process metadata, and uptime metrics.
- **Frequently Used Commands (FUC) Dialog**: Added a quick command catalog accessible via the status bar (`FUC`), featuring curated shell recipes, search commands, list tools, and git workflows that can be executed or copied with a single click.

## 0.1.56

### Improvements

- **Multi-Model Quota Pill Badges**: Replaced verbose quota strings with compact, rounded capsule badges in the bottom status bar for all active model pools (Gemini, Argon, Claude, Grok), featuring dedicated micro SVG icons, active time-window tags, and embedded progress bars.
- **Floating Sci-Fi HUD Info Card**: Hovering over any model quota badge presents a high-tech frosted glass HUD card detailing all quota windows (5-Hour vs Weekly), exact absolute reset timestamps, countdown timers, and active constraining limit indicators.
- **Multi-Model CLI Parser**: Upgraded `agy --print /usage` and terminal screen parsing to cleanly support multi-space aligned tables and custom model limits, recognizing separate quota pools such as `Gemini 4 Argon`.
- **Streamlined Desktop Telemetry**: Streamlined telemetry dependencies and memory reporting.

## 0.1.55

### Improvements

- Converted Token Spectrum into a clean 2D stacked continuous area chart with streamlined time boundaries (`T0` and `LATEST`).
- Added adjustable scan ray light intensity (`LIGHT: OFF`, `0.25x`, `0.5x`, `1x`, `2x`, `MAX`) and chrono sweep speeds in the 3D Area Map.
- Decluttered the Area Map viewport: consolidated floating controls into an integrated translucent HUD toolbar ribbon, shortened button labels (`⟳ ROT`, `TRACE`), and dynamically prevented collision with interaction hints.
- Adjusted altitude ruler frames and telemetry readouts to eliminate overlap with the viewport toolbar and timeline scrubber.

### Bug Fixes

- Switched attention notifications to native notification paths, avoiding triggering Script Editor.

## 0.1.54

### Bug Fixes

- Keep Claude Code on the AgentBoard when planning mode finishes and prompts to execute the plan, correctly classifying `ExitPlanMode` tool calls as waiting on user attention and preventing window tabs from reverting to shell.

## 0.1.53

### Bug Fixes

- Stats collects Antigravity subagents on the focused pane. A newer child transcript no longer replaces the conversation the person started, so tokens, tools, and the SUBAGENTS table stay on that pane.

## 0.1.52

### Improvements

- Redesigned docked agent logs into minimalist **Your Prompts** cards displaying clean prompt preview, status indicator (`Working…`, `Done`, `No reply`), and step counts.
- Added a full **Prompt Details** modal window with full markdown prompt preview, collapsible intermediate reasoning thoughts and tool events, final LLM reply, and prev/next navigation.
- Integrated dependency-free rich Markdown parser supporting fenced code blocks with language headers and copy action, inline formatting, lists, quotes, and formatted tool calls.

### Bug Fixes

- Fixed an issue where intermediate steps in prompt detail modals were shrunk and clipped by CSS flexbox.
- Stale agent logs are cleanly cleared on `/new` command and fresh agent tabs avoid adopting unrelated session logs.

## 0.1.51

### Improvements

- Render docked channel node labels above terrain peaks in the 3D Area Map viewport.

### Bug Fixes

- Resolved transcript comingling and flip-flopping across tabs running Antigravity (`agy`) in the same workspace directory by prioritizing the pane's process-family open presence lock.
- Prevented false positive failure states on completed agent turns in attention notification monitoring.

## 0.1.50

### Improvements

- AGENT LOGS preserves every user prompt across multi-turn sessions until `/new` or `/exit`, reading transcripts up to 64 MB and ensuring user prompts are never dropped by step-capping or tail-slicing.
- Added a full Git History screen in Gits featuring chronological commits feed, branch indicator, changed files tree, and side-by-side or docked file diff viewer.
- Area Map persists auto-rotation preferences across sessions and renders value ruler labels in docked mode.

### Bug Fixes

- Fixed an issue where AGENT LOGS turns lost their user prompt after heavy tool/reasoning steps and showed "Earlier" instead of "You".
- Enhanced user query extraction to cleanly strip system and metadata tags across Antigravity, Claude, and Grok transcripts.

## 0.1.49

### Bug Fixes

- Gits retains and displays changed files from the latest commit when the working copy is clean after committing and pushing, showing commit diffs on card selection.
- Gits change graph, chronicle, and telemetry ingest support Antigravity tool parameter keys (`Path`, `Target`, `Replacement`, `Content`).
- Antigravity transcript resolution reliably falls back to the latest workspace conversation when multiple sessions exist.
- Selecting a repository filter in Gits automatically clears if the filtered repo is no longer in the active change graph.

## 0.1.48

### Improvements

- Agent Logs groups each user prompt with the thinking, tools, and closing reply that follow it. The newest turn is first. A turn still in progress shows Still working until the reply is stored.
- Hovering a collapsed Agent Logs row shows the full prompt and reply.

## 0.1.47

### Improvements

- Clicking a session name in the sidebar expands or collapses its windows and still attaches the session.
- The Globe area map draws USER, THINK, ASSISTANT, and TOOL on four inner rings. Time runs around the rings, and a radar ping expands outward. Rect mode stays as it is.

## 0.1.46

### Improvements

- A tab named shell takes the foreground CLI and its version: Grok v1.0.62, Claude v2.1.296, or AGY v1.4.2. A name you typed stays. When the CLI exits, the tab returns to shell.
- The sidebar Agents board lists Grok, Claude, and Antigravity panes. Choosing a row opens that pane.
- A hidden window shows the question an agent is waiting on, and a quiet finished mark after it completes.
- When Sparkmux is not the front window, a system notification fires the first time a hidden agent starts waiting.
- Command-F finds text in the pane scrollback.
- A recorded file path on an agent tool row opens in the default editor.

### Bug Fixes

- An ssh pane does not read the local Grok, Claude, or Antigravity transcripts.

## 0.1.45

### Improvements

- Area Map and Token Spectrum fold quiet time with a threshold that grows with the session: five minutes up to an hour, ten up to six hours, fifteen up to a day, and thirty after that. A burst shorter than thirty seconds between two gaps becomes one seam, and a crowded timeline draws each seam narrower.
- Folded time shows as a scrubber mark and a seams summary. Hover a mark for the clock range. The map and the spectrum no longer print a duration on every gap.
- The Stats header keeps the session, tab, engine, and model on one line, with the window controls grouped at the end.
- The Gits toolbar stays on one row.

### Bug Fixes

- The terminal column count no longer reserves a scrollbar gutter, so the pane uses the full width.

## 0.1.44

### Improvements

- The docked area map is a Mini Stat: the focused agent, token and tool totals, sub-agents, and a quieter terrain underneath.
- Stats follows Grok sub-agents recorded on the parent session, including a resume, so their tokens and tools show in the Subagents table.
- The app icon is a new mark.

### Bug Fixes

- A missing clock no longer marks the Mini Stat agent as live.

## 0.1.43

### Improvements

- Stats follows Grok, Claude, and Antigravity sub-agents launched from the focused pane. Their tokens, tools, and file edits are included in the pane totals, and a Subagents table lists each one. A child's own prompt stays out of the human prompt count and turn time.

### Bug Fixes

- The unread dot lights only when a hidden agent is waiting on you or reports a failure. A background agent that keeps repainting no longer leaves the session row lit.

## 0.1.42

### Improvements

- Stats and Gits can now be popped out into separate desktop windows.
- Popout windows follow the main window's active session and tab in real time, with an option to pin/lock to a specific tab.
- Added Pop Out controls to the Stats HUD, docked area map panel, and Gits toolbar.
- Separate windows can be closed independently (`Cmd+W` or window close) without quitting the main window or detaching tmux.

## 0.1.41

### Improvements

- The Gits header wraps onto extra rows instead of scrolling sideways.
- Canvas layout modes are a dropdown: Grid, Pipeline, Modules, Impact, and Radial.

## 0.1.40

### Bug Fixes

- Restored Claude Code LLM usage and cost tracking for sessions running on AWS Bedrock. Enhanced multi-signal detection across Claude settings files, transcripts with AWS Bedrock model IDs, environment flags, and Unicode terminal title variations.

## 0.1.39

### Improvements

- The Gits screen fills the window the same way Stats does. Canvas and Chronicle cover the viewport. Close stays on the header and Escape.

## 0.1.38

### Improvements

- Token Spectrum contour and burst fold a quiet stretch longer than five minutes into a short seam labeled with the real duration, such as +2h. A column stays in place when it has tokens or an event. Clock labels stay on wall-clock time.

## 0.1.37

### Improvements

- Redesigned Chronicle in the Gits screen as a pure 2D Sci-Fi Timeline & Diff Studio:
  - Top horizontal scrubbable Cybernetic Revision Deck with revision counters, tool badges, file extension tags, and real-time churn metrics (+add / −del).
  - Split studio workspace with an Intel Sidebar featuring file path, execution status, proportional churn ratio meter, and clickable Diff Hunk index to jump directly to code lines.
  - Native DOM code viewer with dual line numbers (`old-ln` / `new-ln`), diff syntax highlighting, search/filter input, and one-click clipboard copy.

## 0.1.36

### Improvements

- The Area Map folds a quiet stretch longer than five minutes into a short seam labeled with the real duration, such as +2h. Activity on either side keeps its spacing. The time window and scrubber follow that compressed axis.
- Chronicle in the Gits screen draws the session's edits as a 3D topographical relief. Click a peak to open that file. A timeline scrubber plays through the session, and the hologram panel shows the diff.

## 0.1.35

### Bug Fixes

- Clicking [Dashboard] in a Grok Build session still works after switching tabs. The terminal keeps the mouse tracking Grok already turned on.

## 0.1.34

### Bug Fixes

- Fixed UI freezing when switching to a tab running Antigravity. Antigravity usage quota is now fetched asynchronously in a background thread and cached without blocking the main UI thread or tab switching.

## 0.1.33

### Improvements

- The status bar shows Bedrock API cost for the focused Claude conversation and for today when that Claude process is using Bedrock. The chip uses Claude's recorded cost, or an estimate from token rates when Claude recorded no price. There is no quota meter. Subscription Claude is unchanged.

## 0.1.32

### Improvements

- Added support for text search across changed files in the Gits screen, reusing the file search input field:
  - **Unified search**: typing a query instantly filters for matching file paths, repository clusters, and text content within the files.
  - **Quick Scope Toggle**: added a header button (`⚡ DIFF` / `📄 FULL`) to toggle between searching only changed diff lines (additions/deletions) and searching full working copy file contents.
  - **Graph Card Badges**: cards with matching text display an amber match count badge (e.g. `⌕ 3`) and border glow.
  - **Diff Highlighting**: matching occurrences are highlighted in yellow (`<mark>`) in both Unified Diff and Split Diff views, with an active match badge in the diff header.

## 0.1.31

### Improvements

- Enhanced the Gits screen with screen real-estate adaptive card organization and added 5 selectable organization modes:
  - **Auto-Fit Grid**: Responsive balanced matrix optimizing space usage based on current viewport dimensions.
  - **Pipeline**: Git change lifecycle stages (Agent Edits, Modified, Added, Other) rendered in structured Kanban columns with headers and counts.
  - **Modules**: Architectural subsystem clusters grouped by directory hierarchy with folder badges.
  - **Impact**: Churn magnitude waterfall prioritized by lines delta and AI agent edit weights.
  - **Radial**: Sci-fi constellation layout orbiting radiating rings with SVG guides.
- Added a one-click **AUTO FIT** button to recalculate card positions and camera framing to fit the available screen.
- Added smooth positional transitions when toggling between card organization modes.
- Added a dedicated **Vertical Zoom Dial** widget with graduated tick marks (35% to 200%), interactive drag physics, zoom steppers, quick 1:1 reset, and Auto-Fit buttons.
- Replaced mouse wheel zooming with multi-touch pinch-to-zoom (trackpad pinch, touchscreen gestures, WebKit native gestures) and repurposed regular mouse wheel / swipe gestures to smoothly pan the workspace.

## 0.1.30

### Improvements

- In the Gits screen, clicking a file card now displays an inline, resizable 50% split-pane git diff viewer instead of a floating popup inspector card or modal dialog.
- Added a draggable vertical splitter between the 2D graph canvas and the git changes panel, supporting double-click to reset back to 50%.
- Added support for both Unified and synchronized Side-by-Side diff viewing modes with a header toggle.
- Integrated file details, line deltas, and quick-jump connected chain links directly into the diff panel header.

## 0.1.29

### Fixes

- Fixed lines added and removed count discrepancy in the Gits screen when viewing committed files (aligned card metrics and file inspector with git commit numstat).
- Added additions and deletions badge (`+added` / `-removed`) in the Git Changes diff viewer header.
- Improved diff viewer responsiveness and added commit details banner for clean working tree files.

## 0.1.28

### Improvements

- The Graph button is now **Gits**. In the Gits screen, select a card and choose View Git Changes, or press `diff` beside a connected file, to open a diff view for that file with line numbers and colored additions and deletions. `Esc` closes it.

### Fixes

- Fixed the same file appearing twice in the Gits screen (e.g. `lib.rs` and `"lib.rs"`) when an agent transcript stored the path wrapped in quotes.

## 0.1.27

### Fixes

- Fixed 3D CONTOUR mode in Section 04 (TOKEN SPECTRUM) where the time-axis laser scanning line was moving slower than the ridge crest nodes; unified sweep velocity and synchronized the scanning line with the crest node pulses in lockstep across all channels.

## 0.1.26

### Improvements

- Agent Logs and the Event Stream Log open to the full text of each entry. A tool call shows every argument, and a tool result keeps the rest of the output.
- A Claude turn in the event stream shows how long the turn took and how many messages it contained.

### Fixes

- Claude thinking blocks that have no text no longer appear as empty THINK rows.

## 0.1.25

### Improvements

- Accurate EST. COST calculation aligned with Claude Code `/usage` breakdown.
- Added tiered pricing for Claude Haiku (3.5, 4.5, 5.5), Sonnet (3.5, 3.7, 4.x, 5, 5.5), Opus (4.0, 4.1, 4.5–5, 5.5), Grok, and Gemini models.
- Support prompt cache creation (write) token accounting across model stats and telemetry.
- Multi-model cost estimation calculates precise aggregate totals across all models used in a session.

### Fixes

- Fixed Claude fresh input tokens double-counting cache read and write tokens in usage events.

## 0.1.24

### Improvements

- Support Claude Code running via Amazon Bedrock, custom wrappers, and modern Bun/Node runtime layouts.
- Enhance CLI detection across title spinner symbols (e.g. `✳ Claude Code`) and live process trees.
- Automatically bind active Claude Code conversation transcripts during turn pauses when no open file descriptors are held.

### Fixes

- Fixed Agent Logs showing "This pane is not running Grok, Claude, or Antigravity" when Claude Code runs via Amazon Bedrock or with title spinner prefixes.

## 0.1.23

### Improvements

- 3D Area Map GLOBE mode bounds and camera framing: dynamic timeline scrubbing extent adapts seamlessly to spherical and rectangular geometry without edge truncation.
- Base grid and perimeter ring are preserved continuously during timeline playback.
- Interactive milestone hit testing and 3D axis coordinates dynamically scale to active base geometry.

### Fixes

- Fixed East / right-side clipping in 3D Area Map GLOBE mode caused by hardcoded rectangular timeline clipping boundaries.
- Adjusted camera framing and double-click reset distance in GLOBE mode so the spherical dome remains fully in view without edge cutoff.

## 0.1.22

### Improvements

- Stats Token Spectrum features a 3D isometric 45° perspective relief mode with interactive orbital rotation and altitude iso-contours alongside Contour, Burst Velocity, and Gauge views.
- 3D Area Map and Neural Cortex Telemetry feature dense multi-tiered topographical contours, bio-neural connectome network firing, and custom base geometries (Island, Chamfer, Rect, Globe).
- Telemetry telemetry HUD displays real-time cache efficiency metrics, input/output/reasoning token breakdown, code line deltas, and session-scoped cost estimates.
- Status bar displays live Antigravity quota and Grok weekly allowance reset countdowns.

### Fixes

- Stats hover popups properly dismiss when switching modes or moving the cursor away.
- Fixed canvas sizing and auto-rotation smoothness when docking or expanding panels.
- Agent log scroll position is preserved when new streaming steps arrive.

## 0.1.21

### Improvements

- Output and Stats follow Google Antigravity the same way they follow Grok and Claude. The panel shows the prompt, thinking, the planner reply, and each tool call. Stats counts those steps, and token totals only when the transcript records them.
- Output stays on the newest reply. Auto scroll can be turned off, and scrolling up pauses it. You, Thinking, Assistant, tools, and results each have their own color. Each tab keeps its own transcript.
- Stats records the session and shows activity, tokens, tools, and a terrain map of the transcript.
- The mouse wheel scrolls a program that is using the alternate screen.

## 0.1.20

### Improvements

- Output, on the status bar, shows Grok and Claude replies beside the terminal. Collapse hides the panel. Clear hides what it has already shown. The terminal keeps running.

## 0.1.19

### Fixes

- Scrolling up while Grok Build is running shows the earlier console output. The scrollbar and composer stay on the alternate screen.

## 0.1.18

### Improvements

- Dropping a file or folder on a console pastes its path into the prompt. The prompt is not submitted.
- The bottom panel shows the Command Helper model, and Sparkmux memory and CPU use. Sparkmux Help shows the same figures.

## 0.1.17

### Fixes

- Ask stays on the bottom panel after Command Helper is turned on.
- A content search looks for the word itself, not the quotes around it.

## 0.1.16

### Improvements

- Command Helper can be turned on from the Sparkmux menu. It downloads a local model once from GitHub.
- Ask, on the right of the bottom panel, takes a plain-language request and inserts one shell command. You run it. It is offered only at a normal shell.

## 0.1.15

### Improvements

- A notice appears when a newer Sparkmux release is available. Update Now installs it and relaunches the app.

## 0.1.14

### Fixes

- With text already in the console prompt, scrolling up to select earlier output stays on that text.

## 0.1.13

### Fixes

- After the app restarts, opening a session tab can scroll up through the console output that was already there.

## 0.1.12

### Fixes

- Clicking an http or https link in the session console opens it in the default browser.

## 0.1.11

### Improvements

- Removed the light blue focus border around the console terminal pane.

## 0.1.10

### Fixes

- Terminal character alignment and cursor positions are preserved during relative cursor indexing. Bare line feeds no longer force the cursor column to zero, preventing CLI tools such as Antigravity (`agy`) from corrupting prompts or cutting off characters when rendering interactive slash menus.
- Unicode 11 addon is enabled in xterm.js for accurate emoji, wide-character, and symbol measuring.
- Control client and GUI spawn environments enforce UTF-8 mode (`tmux -u`, `LANG=en_US.UTF-8`, `COLORTERM=truecolor`).

## 0.1.9

### Fixes

- Console rendering and caret alignment no longer desync when switching sessions. Screen dumps use explicit row positioning to prevent buffer scrolling on wrapped or full-height lines, cursor queries use the control client directly without subprocess timeouts, and session window layouts are preserved during client switch.

## 0.1.8

### Fixes

- Switching sessions and clicking the console keeps the terminal caret aligned with the prompt. Full-height seed dumps no longer scroll the buffer by a row, and the caret resyncs with tmux on focus and mouse click.

## 0.1.7

### Fixes

- Resizing the window no longer leaves the terminal caret on the wrong cell. It follows tmux again without needing a keypress.

## 0.1.6

### Fixes

- Characters stay intact while Grok or Claude is streaming. A character split across two pane updates is drawn whole instead of being replaced.

## 0.1.5

### Fixes

- Choice lists from Grok and Claude stay in order. The terminal no longer types a second cursor or size reply into the pane, and the tmux status line no longer shortens the pane by a row.

## 0.1.4

### Fixes

- Opening a session works when tmux splits the list format on a tab. The session id and name are separated with a printable token, and a plain `name: N windows` line is accepted.

## 0.1.3

### Fixes

- Opening the app no longer stays on “Connecting…” when a session list line has no name. Those lines are ignored, and a failed attach stays on screen with Retry instead of repeating the error.

## 0.1.2

### Install

- The curl installer accepts the DMG license agreement. Mounting no longer cancels when the script is piped into bash.
- If tmux is missing or older than 3.2, the installer installs it with Homebrew or apt. `curl | bash` finds Homebrew even when the shell profile was not sourced.
- `tmux next-X.Y` builds count as new enough, the same rule the app uses.

## 0.1.1

### Fixes

- Control mode no longer deadlocks when pane output fills the pipe. New windows and keystrokes finish while a pane is flooding output, including non-UTF-8 bytes.
- `%output` and layout changes that arrive during a command are delivered to the terminal. They are not folded into the command result.
- A stuck tmux server cannot freeze the window. Desktop tmux calls run off the app lock and fail after 5 seconds.

### Security

- Pane, window, and session targets must be a single tmux token. Control commands cannot contain a newline.
- Paste reads the OS clipboard inside the app and sends it to the pane. Clipboard text is not returned to the webview. Copy and paste are capped at 1 MiB.

## 0.1.0

First public desktop release. Sparkmux is a native window that **owns** a private tmux server (`-L sparkmux`) and tiles **real terminals** (xterm.js, one per pane) from `window_layout`.

### App

- Sessions sidebar with resizable, fully collapsible sash
- Window tabs, in-session New Tab, close tab (⌘W / tab ×)
- Unread pip on hidden windows (tmux bell or activity)
- Tiled xterm.js via tmux control mode (`%output` / `send-keys`)
- Native copy/paste (⌘V / Ctrl+Shift+V) through the app, not the WebKit clipboard prompt
- File / Edit / View / tmux / Help menus
- Text size (⌘+/⌘-/⌘0)
- Quit detaches the control client (including macOS ⌘Q and the window close button); **Stop tmux server…** is a confirmed kill
- Missing or too-old tmux is an in-window setup screen, not a crash

### Terminal

- Pane seed from `capture-pane` plus tmux cursor position; live bytes stay on `%output`
- xterm columns match the tmux client, including splits, so zsh does not print a trailing `%` after `ls`
- Resize no longer reseeds the pane (avoids wiping output)

### Install

- `scripts/install.sh` for Apple Silicon macOS and ARM64 Linux
- GitHub Actions builds unsigned `.dmg` / `.app` and `.deb` on `v*` tags
- `sparkmux doctor` prints a setup checklist

### Not in 0.1.0

Notarized Mac builds, Homebrew cask, Windows/x86, bundled tmux, listing the default tmux server in the GUI.
