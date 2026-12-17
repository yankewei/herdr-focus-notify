use std::collections::hash_map::DefaultHasher;
use std::env;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};

use crate::notification::FocusNotification;
use crate::notifier::{Notifier, NotifierKind};
use crate::state::{
    cleanup_stale_state_files, cleared_notification_marker_path, plugin_state_dir,
    prune_stale_workspace_bindings, remembered_terminal,
};
use crate::util::shell_quote;

/// How long an unclicked notification is looked after (seconds). alerter
/// auto-dismisses it then; 0 would keep it forever. terminal-notifier has no
/// auto-dismiss, so there it only bounds the visibility monitor.
const NOTIFICATION_TIMEOUT_SECS: u64 = 3600;

/// Asking terminal-notifier whether a notification still exists launches its
/// app bundle, so the visibility monitor asks on every fifth poll only.
const TERMINAL_NOTIFIER_LISTING_INTERVAL_POLLS: u64 = 5;

pub(crate) fn write_focus_script(
    notification: &FocusNotification,
    herdr_bin: &str,
    notifier: &Notifier,
    monitor_visibility: bool,
    test_mode: bool,
) -> io::Result<PathBuf> {
    let state_dir = plugin_state_dir();
    fs::create_dir_all(&state_dir)?;
    // State cleanup is maintenance work; a stale file must not prevent a new
    // notification from being delivered.
    let _ = cleanup_stale_state_files();
    let _ = rewrite_generated_scripts_without_activation();
    let _ = prune_stale_workspace_bindings(herdr_bin);

    let timeout_secs = if test_mode {
        test_timeout_secs(NOTIFICATION_TIMEOUT_SECS)
    } else {
        NOTIFICATION_TIMEOUT_SECS
    };

    let mut hasher = DefaultHasher::new();
    notification.pane_id.hash(&mut hasher);

    let script_path = state_dir.join(format!("focus-{:016x}.sh", hasher.finish()));
    let executable_path = env::current_exe()?;
    let click_command = click_command(
        &click_environment(herdr_bin, &state_dir),
        &executable_path,
        &notification.pane_id,
    );
    let script = focus_script_content_with_timeout(
        notification,
        herdr_bin,
        notifier,
        timeout_secs,
        monitor_visibility.then_some(executable_path.as_path()),
        &executable_path,
        &click_command,
    );

    fs::write(&script_path, script)?;
    make_executable(&script_path)?;

    Ok(script_path)
}

fn focus_script_content_with_timeout(
    notification: &FocusNotification,
    herdr_bin: &str,
    notifier: &Notifier,
    timeout_secs: u64,
    executable_path: Option<&Path>,
    focus_binary: &Path,
    click_command: &str,
) -> String {
    let workspace = crate::util::workspace_of(&notification.pane_id);
    // The visibility monitor needs a terminal it can match the frontmost app
    // against; with none learned, deliver a plain notification.
    let visibility_check_binary = if remembered_terminal(workspace).is_none() {
        None
    } else {
        executable_path
    };

    match notifier.kind {
        NotifierKind::Alerter => alerter_focus_script(
            notification,
            herdr_bin,
            &notifier.bin,
            timeout_secs,
            visibility_check_binary,
            focus_binary,
        ),
        NotifierKind::TerminalNotifier => terminal_notifier_focus_script(
            notification,
            &notifier.bin,
            timeout_secs,
            visibility_check_binary,
            click_command,
        ),
    }
}

fn test_timeout_secs(configured: u64) -> u64 {
    if configured == 0 {
        10
    } else {
        configured.min(10)
    }
}

/// One of alerter's free-text arguments, in the `--option=value` form. Text
/// such as the pane's terminal title can start with `-` (`-zsh`,
/// `--resume ...`); passed as a separate value, alerter takes it for an option
/// and refuses to notify.
fn alerter_text_arg(option: &str, text: &str) -> String {
    format!(" --{option}={}", shell_quote(text))
}

fn alerter_focus_script(
    notification: &FocusNotification,
    herdr_bin: &str,
    notifier_bin: &str,
    timeout_secs: u64,
    visibility_check_binary: Option<&Path>,
    focus_binary: &Path,
) -> String {
    let title_arg = alerter_text_arg("title", &notification.title);
    let message_arg = alerter_text_arg("message", &notification.body);
    let group_q = shell_quote(&notification.group);
    let pane_q = shell_quote(&notification.pane_id);
    let herdr_q = shell_quote(herdr_bin);
    let focus_binary_q = shell_quote(&focus_binary.to_string_lossy());
    let notifier_q = shell_quote(notifier_bin);
    let cleared_marker = cleared_notification_marker_path(&notification.pane_id);
    let cleared_marker_q = shell_quote(cleared_marker.to_string_lossy().as_ref());
    let app_icon_args = notification
        .app_icon
        .as_ref()
        .map(|path| format!(" --app-icon {}", shell_quote(path)))
        .unwrap_or_default();
    let subtitle_arg = notification
        .subtitle
        .as_deref()
        .map(|subtitle| alerter_text_arg("subtitle", subtitle))
        .unwrap_or_default();
    let timeout_args = if timeout_secs > 0 {
        format!(" --timeout {}", timeout_secs)
    } else {
        String::new()
    };
    let visibility_check_command = visibility_check_binary.map(|binary| {
        format!(
            "{} --check-pane-visibility {}",
            shell_quote(binary.to_string_lossy().as_ref()),
            pane_q
        )
    });
    let result_template_q = shell_quote(&format!("{}.result.XXXXXX", cleared_marker.display()));
    let status_template_q = shell_quote(&format!("{}.status.XXXXXX", cleared_marker.display()));

    let mut script = String::from("#!/bin/sh\n");
    script.push_str(&format!(
        "[ -e {cleared_marker} ] && exit 0\n",
        cleared_marker = cleared_marker_q
    ));
    script.push_str(&format!(
        "result_path=$(mktemp {result_template}) || exit 1\nstatus_path=$(mktemp {status_template}) || {{ rm -f \"$result_path\"; exit 1; }}\nmonitor_pid=\ncleanup() {{\n  [ -z \"$monitor_pid\" ] || kill \"$monitor_pid\" 2>/dev/null\n  rm -f \"$result_path\" \"$status_path\"\n}}\ntrap cleanup EXIT\n(\n  {notifier}{title_arg}{message_arg}{subtitle_arg} --group {group}{app_icon_args} --actions {action} --close-label {close_label}{timeout_args} > \"$result_path\" 2>/dev/null\n  printf '%s' \"$?\" > \"$status_path\"\n) &\nnotifier_pid=$!\n",
        result_template = result_template_q,
        status_template = status_template_q,
        notifier = notifier_q,
        title_arg = title_arg,
        message_arg = message_arg,
        subtitle_arg = subtitle_arg,
        group = group_q,
        app_icon_args = app_icon_args,
        action = shell_quote("Focus"),
        close_label = shell_quote("Dismiss"),
        timeout_args = timeout_args,
    ));
    if let Some(ref visibility_check_command) = visibility_check_command {
        script.push_str(&format!(
            "(\n  while kill -0 \"$notifier_pid\" 2>/dev/null; do\n    sleep 2\n    kill -0 \"$notifier_pid\" 2>/dev/null || exit 0\n    if {visibility_check} >/dev/null 2>&1 && {notifier} --remove {group} >/dev/null 2>&1; then\n      exit 0\n    fi\n  done\n) &\nmonitor_pid=$!\n",
            visibility_check = visibility_check_command,
            notifier = notifier_q,
            group = group_q,
        ));
    }
    script.push_str("wait \"$notifier_pid\"\n");
    if visibility_check_command.is_some() {
        script.push_str(
            "kill \"$monitor_pid\" 2>/dev/null\nwait \"$monitor_pid\" 2>/dev/null\nmonitor_pid=\n",
        );
    }
    script.push_str("notifier_status=$(cat \"$status_path\" 2>/dev/null || printf '1')\nresult=$(cat \"$result_path\")\nrm -f \"$result_path\" \"$status_path\"\n");

    script.push_str("if [ \"$notifier_status\" -ne 0 ]; then\n");
    script.push_str("    exit \"$notifier_status\"\n");
    script.push_str("fi\n");
    script.push_str("case \"$result\" in\n");
    script.push_str(&format!(
        "  Focus|@ACTIONCLICKED|@CONTENTCLICKED)\n    HERDR_BIN_PATH={herdr} exec {focus_binary} --focus-pane {pane}\n    ;;\n",
        herdr = herdr_q,
        focus_binary = focus_binary_q,
        pane = pane_q,
    ));
    script.push_str("esac\n");

    script
}

/// One of terminal-notifier's free-text arguments. terminal-notifier rejects a
/// value that starts with `-`, `[`, `(`, `{`, `"` or `<` (a terminal title such
/// as `-zsh`), and drops one leading backslash from every value, so the
/// backslash added here makes any text safe and never shows up.
fn terminal_notifier_text_arg(option: &str, text: &str) -> String {
    format!(" -{option} {}", shell_quote(&format!("\\{text}")))
}

/// What `--focus-pane` reads from the plugin's environment: the Herdr binary,
/// the session's sockets where Herdr provides them, and the state directory.
fn click_environment(herdr_bin: &str, state_dir: &Path) -> Vec<(&'static str, String)> {
    let mut environment = vec![("HERDR_BIN_PATH", herdr_bin.to_string())];
    environment.extend(
        ["HERDR_SOCKET_PATH", "HERDR_CLIENT_SOCKET_PATH"]
            .into_iter()
            .filter_map(|name| Some((name, env::var(name).ok()?))),
    );
    environment.push((
        "HERDR_PLUGIN_STATE_DIR",
        state_dir.to_string_lossy().into_owned(),
    ));
    environment
}

/// The command terminal-notifier runs when its notification is clicked. macOS
/// starts it from the notification, outside the plugin's environment, so the
/// environment `--focus-pane` needs travels inside the command.
fn click_command(environment: &[(&str, String)], focus_binary: &Path, pane_id: &str) -> String {
    let assignments: String = environment
        .iter()
        .map(|(name, value)| format!("{name}={} ", shell_quote(value)))
        .collect();

    format!(
        "{assignments}{focus_binary} --focus-pane {pane}",
        focus_binary = shell_quote(&focus_binary.to_string_lossy()),
        pane = shell_quote(pane_id),
    )
}

/// terminal-notifier posts and returns at once, and macOS runs the stored
/// click command for exactly the notification that was clicked. Waiting for
/// the click with `-action` instead is not an option: every waiting
/// terminal-notifier shares one bundle id, and with several notifications
/// pending macOS hands a click to the wrong one.
fn terminal_notifier_focus_script(
    notification: &FocusNotification,
    notifier_bin: &str,
    monitor_secs: u64,
    visibility_check_binary: Option<&Path>,
    click_command: &str,
) -> String {
    let notifier_q = shell_quote(notifier_bin);
    let group_q = shell_quote(&notification.group);
    let cleared_marker = cleared_notification_marker_path(&notification.pane_id);
    let cleared_marker_q = shell_quote(cleared_marker.to_string_lossy().as_ref());
    let subtitle_arg = notification
        .subtitle
        .as_deref()
        .map(|subtitle| terminal_notifier_text_arg("subtitle", subtitle))
        .unwrap_or_default();

    let mut script = format!(
        "#!/bin/sh\n[ -e {cleared_marker_q} ] && exit 0\n{notifier_q}{title_arg}{message_arg}{subtitle_arg} -group {group_q} -execute {click} >/dev/null || exit $?\n",
        title_arg = terminal_notifier_text_arg("title", &notification.title),
        message_arg = terminal_notifier_text_arg("message", &notification.body),
        click = shell_quote(click_command),
    );

    if let Some(binary) = visibility_check_binary {
        script.push_str(&format!(
            "deadline=$(($(date +%s) + {monitor_secs}))\npolls=0\nwhile [ \"$(date +%s)\" -lt \"$deadline\" ]; do\n  sleep 2\n  [ -e {cleared_marker_q} ] && exit 0\n  polls=$((polls + 1))\n  if [ $((polls % {TERMINAL_NOTIFIER_LISTING_INTERVAL_POLLS})) -eq 0 ] && [ -z \"$({notifier_q} -list {group_q} 2>/dev/null)\" ]; then\n    exit 0\n  fi\n  if {binary_q} --check-pane-visibility {pane_q} >/dev/null 2>&1; then\n    {notifier_q} -remove {group_q} >/dev/null 2>&1\n    exit 0\n  fi\ndone\n",
            binary_q = shell_quote(binary.to_string_lossy().as_ref()),
            pane_q = shell_quote(&notification.pane_id),
        ));
    }

    script
}

/// Removes the activation command captured by scripts generated before
/// terminal activation moved into `--focus-pane`. This lets the clear-bindings
/// action make already-visible notifications safe to click as well.
pub(crate) fn rewrite_generated_scripts_without_activation() -> io::Result<()> {
    let state_dir = plugin_state_dir();
    let entries = match fs::read_dir(&state_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };

    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name.starts_with("focus-") || !name.ends_with(".sh") || !path.is_file() {
            continue;
        }

        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let rewritten = without_captured_activation(&content);
        if rewritten != content {
            let _ = fs::write(path, rewritten);
        }
    }

    Ok(())
}

fn without_captured_activation(content: &str) -> String {
    let mut rewritten = content
        .lines()
        .filter(|line| !line.trim_start().starts_with("open -b "))
        .collect::<Vec<_>>()
        .join("\n");
    if content.ends_with('\n') {
        rewritten.push('\n');
    }
    rewritten
}

#[cfg(unix)]
fn make_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o700);
    fs::set_permissions(path, permissions)
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_notification() -> FocusNotification {
        FocusNotification {
            pane_id: "w1:p3".to_string(),
            status: "blocked".to_string(),
            title: "Blocked · sample-repo · status".to_string(),
            body: "Open the pane to review and respond.".to_string(),
            subtitle: Some("Codex".to_string()),
            group: "herdr-w1-p3".to_string(),
            app_icon: Some("/tmp/codex icon.png".to_string()),
        }
    }

    #[test]
    fn alerter_script_invokes_alerter_and_runs_focus_on_click() {
        let script = focus_script_content_with_timeout(
            &sample_notification(),
            "/usr/local/bin/herdr",
            &Notifier {
                kind: NotifierKind::Alerter,
                bin: "/opt/homebrew/bin/alerter".to_string(),
            },
            NOTIFICATION_TIMEOUT_SECS,
            None,
            Path::new("/tmp/herdr-focus-notify"),
            CLICK,
        );

        assert!(script.starts_with("#!/bin/sh\n"));
        assert!(
            script.contains("'/opt/homebrew/bin/alerter' --title='Blocked · sample-repo · status'")
        );
        assert!(script.contains("--message='Open the pane to review and respond.'"));
        assert!(script.contains("--subtitle='Codex'"));
        assert!(script.contains("--group 'herdr-w1-p3'"));
        assert!(script.contains("--app-icon '/tmp/codex icon.png'"));
        assert!(script.contains("--actions 'Focus'"));
        assert!(script.contains("--close-label 'Dismiss'"));
        assert!(script.contains(".cleared' ] && exit 0"));
        assert!(
            script.find(".cleared' ] && exit 0").unwrap()
                < script.find("'/opt/homebrew/bin/alerter' --title=").unwrap()
        );
        assert!(script.contains("notifier_status=$(cat \"$status_path\""));
        assert!(script.contains("exit \"$notifier_status\""));
        assert!(script.contains("Focus|@ACTIONCLICKED|@CONTENTCLICKED)"));
        assert!(script.contains("HERDR_BIN_PATH='/usr/local/bin/herdr' exec '/tmp/herdr-focus-notify' --focus-pane 'w1:p3'"));
    }

    #[test]
    fn alerter_script_includes_timeout_when_configured() {
        let script = alerter_focus_script(
            &sample_notification(),
            "/usr/local/bin/herdr",
            "/opt/homebrew/bin/alerter",
            120,
            None,
            Path::new("/tmp/herdr-focus-notify"),
        );

        assert!(script.contains("--timeout 120"));
    }

    #[test]
    fn alerter_script_keeps_a_dash_led_message_attached_to_its_option() {
        let mut notification = sample_notification();
        notification.body = "--resume the migration".to_string();

        let script = alerter_focus_script(
            &notification,
            "/usr/local/bin/herdr",
            "/opt/homebrew/bin/alerter",
            3600,
            None,
            Path::new("/tmp/herdr-focus-notify"),
        );

        assert!(script.contains("--message='--resume the migration'"));
    }

    #[test]
    fn alerter_script_omits_subtitle_when_there_is_none() {
        let mut notification = sample_notification();
        notification.subtitle = None;

        let script = alerter_focus_script(
            &notification,
            "/usr/local/bin/herdr",
            "/opt/homebrew/bin/alerter",
            3600,
            None,
            Path::new("/tmp/herdr-focus-notify"),
        );

        assert!(!script.contains("--subtitle"));
    }

    #[test]
    fn alerter_script_omits_timeout_when_zero() {
        let script = alerter_focus_script(
            &sample_notification(),
            "/usr/local/bin/herdr",
            "/opt/homebrew/bin/alerter",
            0,
            None,
            Path::new("/tmp/herdr-focus-notify"),
        );

        assert!(!script.contains("--timeout"));
    }

    #[test]
    fn test_mode_uses_a_short_timeout() {
        assert_eq!(test_timeout_secs(3600), 10);
        assert_eq!(test_timeout_secs(0), 10);
        assert_eq!(test_timeout_secs(5), 5);
    }

    #[test]
    fn alerter_script_defers_activation_to_focus_helper() {
        let script = alerter_focus_script(
            &sample_notification(),
            "/usr/local/bin/herdr",
            "/opt/homebrew/bin/alerter",
            3600,
            None,
            Path::new("/tmp/herdr-focus-notify"),
        );

        assert!(!script.contains("open -b "));
        assert!(script.contains("HERDR_BIN_PATH='/usr/local/bin/herdr' exec '/tmp/herdr-focus-notify' --focus-pane 'w1:p3'"));
    }

    #[test]
    fn alerter_script_monitors_visibility_after_starting_the_notifier() {
        let script = alerter_focus_script(
            &sample_notification(),
            "/usr/local/bin/herdr",
            "/opt/homebrew/bin/alerter",
            3600,
            Some(Path::new("/tmp/herdr-focus-notify")),
            Path::new("/tmp/herdr-focus-notify"),
        );

        assert!(script.contains("notifier_pid=$!"));
        assert!(script.contains("while kill -0 \"$notifier_pid\" 2>/dev/null"));
        assert!(script.contains("kill -0 \"$notifier_pid\" 2>/dev/null || exit 0"));
        assert!(script.contains("'/tmp/herdr-focus-notify' --check-pane-visibility 'w1:p3'"));
        assert!(script.contains("'/opt/homebrew/bin/alerter' --remove 'herdr-w1-p3'"));
        assert!(
            script.find("notifier_pid=$!").unwrap()
                < script.find("while kill -0 \"$notifier_pid\"").unwrap()
        );
        assert!(script.contains("kill \"$monitor_pid\" 2>/dev/null"));
    }

    const TERMINAL_NOTIFIER: &str = "/opt/homebrew/bin/terminal-notifier";
    const CLICK: &str = "'/tmp/herdr-focus-notify' --focus-pane 'w1:p3'";

    #[test]
    fn terminal_notifier_script_stores_the_click_command_in_the_notification() {
        let notification = sample_notification();

        let script =
            terminal_notifier_focus_script(&notification, TERMINAL_NOTIFIER, 3600, None, CLICK);

        assert!(script.starts_with("#!/bin/sh\n"));
        assert!(script.contains(
            r"'/opt/homebrew/bin/terminal-notifier' -title '\Blocked · sample-repo · status'"
        ));
        assert!(script.contains(r" -message '\Open the pane to review and respond.'"));
        assert!(script.contains(r" -subtitle '\Codex'"));
        assert!(script.contains(" -group 'herdr-w1-p3'"));
        assert!(script
            .contains(r" -execute ''\''/tmp/herdr-focus-notify'\'' --focus-pane '\''w1:p3'\'''"));
        assert!(!script.contains("-action"));
        assert!(
            script.find(".cleared' ] && exit 0").unwrap()
                < script
                    .find("'/opt/homebrew/bin/terminal-notifier' -title")
                    .unwrap()
        );
    }

    #[test]
    fn terminal_notifier_script_keeps_a_dash_led_message_from_being_read_as_an_option() {
        let mut notification = sample_notification();
        notification.body = "--resume the migration".to_string();

        let script =
            terminal_notifier_focus_script(&notification, TERMINAL_NOTIFIER, 3600, None, CLICK);

        assert!(script.contains(r" -message '\--resume the migration'"));
    }

    #[test]
    fn terminal_notifier_script_omits_subtitle_when_there_is_none() {
        let mut notification = sample_notification();
        notification.subtitle = None;

        let script =
            terminal_notifier_focus_script(&notification, TERMINAL_NOTIFIER, 3600, None, CLICK);

        assert!(!script.contains("-subtitle"));
    }

    #[test]
    fn terminal_notifier_script_without_a_monitor_ends_after_posting() {
        let notification = sample_notification();

        let script =
            terminal_notifier_focus_script(&notification, TERMINAL_NOTIFIER, 3600, None, CLICK);

        assert!(script.ends_with(">/dev/null || exit $?\n"));
    }

    #[test]
    fn terminal_notifier_script_monitors_visibility_until_the_notification_is_gone() {
        let notification = sample_notification();

        let script = terminal_notifier_focus_script(
            &notification,
            TERMINAL_NOTIFIER,
            3600,
            Some(Path::new("/tmp/herdr-focus-notify")),
            CLICK,
        );

        assert!(script.contains("deadline=$(($(date +%s) + 3600))"));
        assert!(script.contains(
            "if [ $((polls % 5)) -eq 0 ] && [ -z \"$('/opt/homebrew/bin/terminal-notifier' -list 'herdr-w1-p3' 2>/dev/null)\" ]; then\n    exit 0\n"
        ));
        assert!(script.contains("'/tmp/herdr-focus-notify' --check-pane-visibility 'w1:p3'"));
        assert!(script.contains("'/opt/homebrew/bin/terminal-notifier' -remove 'herdr-w1-p3'"));
    }

    #[test]
    fn click_command_carries_its_environment_ahead_of_the_focus_action() {
        let environment = [
            ("HERDR_BIN_PATH", "/usr/local/bin/herdr".to_string()),
            ("HERDR_SOCKET_PATH", "/tmp/herdr session.sock".to_string()),
            ("HERDR_PLUGIN_STATE_DIR", "/tmp/state".to_string()),
        ];

        let command = click_command(&environment, Path::new("/tmp/herdr-focus-notify"), "w1:p3");

        assert_eq!(
            command,
            "HERDR_BIN_PATH='/usr/local/bin/herdr' HERDR_SOCKET_PATH='/tmp/herdr session.sock' HERDR_PLUGIN_STATE_DIR='/tmp/state' '/tmp/herdr-focus-notify' --focus-pane 'w1:p3'"
        );
    }

    #[test]
    fn removes_old_captured_activation_commands() {
        let old = "#!/bin/sh\n    open -b 'com.google.Chrome' >/dev/null 2>&1\n    exec focus\n";
        assert_eq!(
            without_captured_activation(old),
            "#!/bin/sh\n    exec focus\n"
        );
    }
}
