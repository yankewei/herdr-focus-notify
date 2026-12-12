use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::executable::{find_executable, home_dir};
use crate::util::{notification_group_id, shell_quote};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotifierKind {
    Alerter,
    TerminalNotifier,
}

impl NotifierKind {
    pub(crate) fn remove_option(self) -> &'static str {
        match self {
            NotifierKind::Alerter => "--remove",
            NotifierKind::TerminalNotifier => "-remove",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notifier {
    pub(crate) kind: NotifierKind,
    pub(crate) bin: String,
}

/// alerter keeps its place as the first choice, so an install that already
/// works does not change; terminal-notifier covers the installs without it.
pub(crate) fn resolve_notifier() -> Result<Notifier, String> {
    let notifier = |kind, name| {
        find_executable(name, notifier_candidate_paths(name)).map(|bin| Notifier { kind, bin })
    };

    notifier(NotifierKind::Alerter, "alerter")
        .or_else(|| notifier(NotifierKind::TerminalNotifier, "terminal-notifier"))
        .ok_or_else(|| {
            "no notifier found; install alerter with `brew install vjeantet/tap/alerter` or terminal-notifier with `brew install terminal-notifier`"
                .to_string()
        })
}

pub(crate) fn send_notification(script_path: &Path, foreground: bool) -> io::Result<()> {
    if foreground {
        run_script_foreground(script_path)
    } else {
        spawn_detached_script(script_path)
    }
}

pub(crate) fn remove_notification(pane_id: &str, notifier: &Notifier) -> io::Result<()> {
    let group = notification_group_id(pane_id);

    let mut command = Command::new(&notifier.bin);
    command.arg(notifier.kind.remove_option()).arg(group);
    if notifier.kind == NotifierKind::TerminalNotifier {
        // terminal-notifier announces every successful removal on stderr,
        // which Herdr would record in the plugin log on each pane focus.
        command.stderr(Stdio::null());
    }

    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(io::Error::other(format!(
            "notification removal exited with {status}"
        ))),
        Err(err) => Err(err),
    }
}

fn notifier_candidate_paths(name: &str) -> Vec<PathBuf> {
    let mut paths = vec![
        Path::new("/opt/homebrew/bin").join(name),
        Path::new("/usr/local/bin").join(name),
    ];
    if let Some(home) = home_dir() {
        paths.push(home.join(".local/bin").join(name));
    }
    paths
}

fn run_script_foreground(script_path: &Path) -> io::Result<()> {
    match Command::new("sh").arg(script_path).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(io::Error::other(format!(
            "notification script exited with {status}"
        ))),
        Err(err) => Err(err),
    }
}

fn spawn_detached_script(script_path: &Path) -> io::Result<()> {
    let script_str = script_path.to_string_lossy();
    let cmd = format!(
        "nohup sh {} >/dev/null 2>&1 &",
        shell_quote(script_str.as_ref())
    );

    Command::new("sh")
        .arg("-c")
        .arg(&cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifier_candidates_include_common_homebrew_paths() {
        for name in ["alerter", "terminal-notifier"] {
            let paths = notifier_candidate_paths(name);

            assert!(paths.contains(&Path::new("/opt/homebrew/bin").join(name)));
            assert!(paths.contains(&Path::new("/usr/local/bin").join(name)));
        }
    }

    #[test]
    fn each_notifier_removes_a_group_with_its_own_option() {
        assert_eq!(NotifierKind::Alerter.remove_option(), "--remove");
        assert_eq!(NotifierKind::TerminalNotifier.remove_option(), "-remove");
    }
}
