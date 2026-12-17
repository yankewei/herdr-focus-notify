# Changelog

All notable changes to `herdr-focus-notify` are documented here.

## [0.9.0] - 2026-12-17

### Added

- terminal-notifier 3.x as a second notifier. alerter 26.5 cannot deliver notifications on macOS 27, so the plugin showed nothing there: on macOS 27 and later terminal-notifier is used when it is installed, and on earlier releases when alerter is not. A notifier on `PATH` is used ahead of one found only in the common Homebrew locations. With terminal-notifier the focus command is stored in the notification (`-execute`) together with the Herdr session and state directory it needs, and macOS runs it for exactly the notification that was clicked; no process waits for the click. Text that starts with `-`, `[`, `(`, `{`, `"` or `<` is escaped so terminal-notifier does not reject it. Agent icons and the one-hour auto-dismiss are alerter-only.

## [0.8.1] - 2026-10-29

### Added

- A `LICENSE` file with the MIT License text, matching the `license = "MIT"` that `Cargo.toml` has always declared.

### Fixed

- With more than one Herdr session open (for example `herdr --session work` beside the default one), clicking a notification from one session could do nothing. All sessions share one state directory, and a notification from one session pruned every terminal binding for workspaces it did not have itself, which removed the other sessions' bindings. Workspace ids are also only unique within a session, so two sessions could overwrite each other's binding for the same id. Bindings in `terminal-memory.json` are now kept per session, keyed by the session's `HERDR_SOCKET_PATH`, and a session prunes only its own. Bindings saved by earlier versions are not carried over: focus a pane once in each workspace to save them again.

## [0.8.0] - 2026-10-08

### Added

- Notifications name the pane the way the Agent sidebar does. The title is `{state} · {workspace label} · {tab label}`, the subtitle is the agent plus the pane's git state (`branch* · +inserted/-deleted`), and the message is the pane's terminal title. An unnamed tab is shown by its number, and a long branch is middle-truncated so the counts stay on the subtitle's single line.

### Changed

- The lookups behind a notification share one 2-second budget. A slow Herdr or a pathological repository delays the notification by that much at most, and it goes out with whatever was answered in time; any field left unanswered keeps the event's own text.

## [0.7.2] - 2026-09-26

### Fixed

- Show the GitHub Copilot icon for Herdr's `copilot` agent (GitHub Copilot CLI) and names such as `Copilot CLI`, instead of the Microsoft Copilot logo. Explicitly Microsoft-branded names such as `Microsoft Copilot` keep the Microsoft icon.

## [0.7.1] - 2026-09-24

### Fixed

- Parse the `CFBundleIdentifier` form of `lsappinfo` output on macOS Tahoe, so `pane.focused` events learn the workspace's terminal binding and notification clicks can focus the pane after saved bindings are cleared.

## [0.7.0] - 2026-09-19

### Added

- In kitty, a notification click raises the kitty window running a Herdr client for that session, including its tab and OS window, instead of whichever kitty window macOS brings forward. The client is found through its connection to the session's client socket (`HERDR_CLIENT_SOCKET_PATH`, or the API socket's name with `-client.sock`, such as `herdr-client.sock`), and its `KITTY_WINDOW_ID` and `KITTY_LISTEN_ON` are read from the client process. This needs kitty remote control (`allow_remote_control` and `listen_on`); without it, or in other terminals, the click activates the bound terminal as before.
- In iTerm2, a notification click selects the session running a Herdr client for that session, including its tab and window, through iTerm2's built-in `iterm2:reveal?sessionid=` URL with the client's `ITERM_SESSION_ID`. No iTerm2 setup is needed. Clients that belong to another terminal but inherited `ITERM_SESSION_ID` (a `KITTY_WINDOW_ID`, or a `TERM_PROGRAM` other than `iTerm.app`) are skipped.

## [0.6.0] - 2026-09-17

### Fixed

- Clicking a notification now focuses any pane, including ordinary shell panes without a detected agent. The click helper sends Herdr's raw `pane.focus` socket request over the injected `HERDR_SOCKET_PATH` instead of running `herdr agent focus` followed by `herdr tab focus`, which Herdr rejected with `agent_not_found` for shell panes: the terminal became frontmost but Herdr stayed on the previous tab and pane.

### Changed

- The `pane.focus` response is validated (echoed request id, `pane_info` result type, returned pane id), and the socket read gives up after 5 seconds so a silent Herdr server cannot strand the detached click process or hang the `--test` action in the foreground. Focus-origin marker cleanup is unchanged on every error path.
- The test notification copy is simplified to "Focus notification test / Click to return to this Herdr pane."

## [0.5.2] - 2026-09-17

### Fixed

- Learn a workspace's terminal promptly. The frontmost app is now read once per `pane.focused` event, and from `lsappinfo` instead of AppleScript/System Events, cutting the handler from ~350ms to ~20ms. A binding describes a focus change that has already happened, so the slower lookup observed whatever app was frontmost afterwards: switching apps right after focusing a pane silently left that workspace unbound, and an unbound workspace makes a notification click a silent no-op.

### Changed

- The frontmost-app lookup no longer uses AppleScript, so it no longer depends on System Events automation permission.

## [0.5.1] - 2026-09-15

### Fixed

- Prevent notification-triggered focus events from rebinding a workspace to the frontmost browser or notification app.
- Skip terminal activation and Herdr focus when a workspace has no saved terminal binding.
- Move terminal activation to click time and add a plugin action for clearing saved bindings, including captured activation commands in existing generated scripts.
- Clear the focus-origin marker on every failed notification focus path.
- Continue rewriting generated scripts when individual files disappear or cannot be read.

## [0.5.0] - 2026-09-08

### Fixed

- Restore notification click navigation on Herdr 0.9.0 by focusing the returned agent tab after selecting its pane, synchronizing attached client views.
- Document that Herdr 0.9.0 users need plugin tag `v0.5.0` or later. Workspace-to-terminal binding behavior is unchanged.

## [0.4.0] - 2026-08-18

### Added

- Bind the terminal to each Herdr workspace from `pane.focused` events, replacing the bundled terminal whitelist: any terminal (or IDE with an integrated terminal) is now learned automatically and per-workspace, so switching terminals follows you across workspaces.
- Prune terminal bindings for workspaces that no longer exist (checked against `herdr pane list` during cleanup), so the memory file stays bounded.

### Changed

- Remove the hardcoded terminal bundle-id whitelist (`is_known_terminal_bundle`); terminal recognition now relies entirely on the per-workspace binding learned at focus time.
- Internal refactor: terminal lookup collapsed from a set to the single bound value, and herdr subprocess calls deduplicated into one helper. No behavior change.
- Remove all configuration: no `.env` file, no `HERDR_FOCUS_NOTIFY_*` variables. `blocked`/`done` notification, the 3600-second auto-dismiss timeout, alerting via `alerter` (auto-detected from `PATH` and common Homebrew paths), and per-workspace terminal activation are all built-in defaults. `HERDR_BIN_PATH` and `HERDR_PLUGIN_STATE_DIR` remain as environment hooks for tests and unusual installs.
- Skip detection now keys on the learned per-workspace binding: a focused pane is skipped only when the frontmost app is the terminal bound to its workspace. Any other or unknown frontmost app still notifies, preserving the conservative default.

## [0.3.11] - 2026-08-15

### Added

- Show bundled notification icons for the `omp` and `pi` agents.

## [0.3.10] - 2026-08-13

### Changed

- Replace Herdr detection-rule explanations with simple, status-specific notification titles and descriptions.

## [0.3.9] - 2026-08-12

### Changed

- Reuse already-extracted agent icons instead of rewriting them on every notification.

### Fixed

- Clean stale `.cleared` focus markers during state-directory maintenance.
- Do not leave a `.cleared` marker behind when the notifier binary cannot be resolved.

## [0.3.8] - 2026-08-08

### Added

- Use Herdr's `agent explain --json` output to enrich `blocked` and `done` notifications with the matched detection rule and screen evidence.
- Support Herdr `state_labels` as a fallback notification detail.
- Add a Herdr startup hook that cleans stale generated scripts and notifier temporary files.
- Add `--cleanup` for manual state-directory maintenance.

### Changed

- Use `herdr agent get <pane_id>` for normal pane-focus checks.
- Use `herdr pane list` to find the focused pane in test mode.
- Reuse generated notification scripts per pane instead of creating a new script for every notification variant.
- Cap test notification timeouts at 10 seconds.
- Raise the minimum supported Herdr version to `0.7.5` for startup-hook support.

### Fixed

- Keep Cargo, plugin manifest, and lockfile versions aligned at `0.3.8`.
- Validate an explicitly configured Herdr binary before attempting notification delivery.
- Escape backslashes and quotes in AppleScript app lookups.
- Clean stale generated state files opportunistically during notification delivery.
