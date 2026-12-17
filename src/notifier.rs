use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::executable::{executable_in_path, home_dir, is_executable_file};
use crate::util::{notification_group_id, shell_quote};

const SYSTEM_VERSION_PLIST: &str = "/System/Library/CoreServices/SystemVersion.plist";

/// From this macOS release on, alerter 26.5 runs but its notifications never
/// arrive (vjeantet/alerter#61).
const ALERTER_UNDELIVERED_FROM_MACOS: u32 = 27;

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

    fn executable_name(self) -> &'static str {
        match self {
            NotifierKind::Alerter => "alerter",
            NotifierKind::TerminalNotifier => "terminal-notifier",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notifier {
    pub(crate) kind: NotifierKind,
    pub(crate) bin: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchLocation {
    Path,
    Fallback,
}

pub(crate) fn resolve_notifier() -> Result<Notifier, String> {
    select_notifier(macos_major_version(), |kind, location| {
        let name = kind.executable_name();
        match location {
            SearchLocation::Path => executable_in_path(name),
            SearchLocation::Fallback => notifier_fallback_paths(name)
                .into_iter()
                .find(|path| is_executable_file(path)),
        }
        .map(|path| path.to_string_lossy().into_owned())
    })
    .ok_or_else(|| {
        "no notifier found; install alerter with `brew install vjeantet/tap/alerter` or terminal-notifier with `brew install terminal-notifier`"
            .to_string()
    })
}

/// alerter is the first choice where it delivers and terminal-notifier where
/// it does not; the other one is used when it is the only one installed. An
/// unknown macOS version counts as one where alerter delivers.
///
/// Location outranks that preference: a notifier on `PATH` wins over one that
/// exists only in a fallback location, even the preferred one. `PATH` is the
/// user's own setup, and it is the only part of the lookup a process test can
/// control, so this is what keeps those tests independent of the machine.
fn select_notifier(
    macos_major_version: Option<u32>,
    find: impl Fn(NotifierKind, SearchLocation) -> Option<String>,
) -> Option<Notifier> {
    let alerter_is_silent =
        macos_major_version.is_some_and(|major| major >= ALERTER_UNDELIVERED_FROM_MACOS);
    let preference = if alerter_is_silent {
        [NotifierKind::TerminalNotifier, NotifierKind::Alerter]
    } else {
        [NotifierKind::Alerter, NotifierKind::TerminalNotifier]
    };

    [SearchLocation::Path, SearchLocation::Fallback]
        .into_iter()
        .flat_map(|location| preference.map(|kind| (kind, location)))
        .find_map(|(kind, location)| find(kind, location).map(|bin| Notifier { kind, bin }))
}

/// Read from the file rather than `sw_vers`, which would cost a process on
/// every notification.
fn macos_major_version() -> Option<u32> {
    product_major_version(&fs::read_to_string(SYSTEM_VERSION_PLIST).ok()?)
}

fn product_major_version(system_version_plist: &str) -> Option<u32> {
    let (_, after_key) = system_version_plist.split_once("<key>ProductVersion</key>")?;
    let (_, after_tag) = after_key.split_once("<string>")?;
    let (version, _) = after_tag.split_once("</string>")?;
    version.trim().split('.').next()?.parse().ok()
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

fn notifier_fallback_paths(name: &str) -> Vec<PathBuf> {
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

    const MACOS_WHERE_ALERTER_DELIVERS: Option<u32> = Some(26);
    const MACOS_WHERE_ALERTER_IS_SILENT: Option<u32> = Some(27);

    fn installed(
        installs: &'static [(NotifierKind, SearchLocation)],
    ) -> impl Fn(NotifierKind, SearchLocation) -> Option<String> {
        move |kind, location| {
            installs
                .contains(&(kind, location))
                .then(|| format!("{location:?}/{}", kind.executable_name()))
        }
    }

    const BOTH_ON_PATH: &[(NotifierKind, SearchLocation)] = &[
        (NotifierKind::Alerter, SearchLocation::Path),
        (NotifierKind::TerminalNotifier, SearchLocation::Path),
    ];

    #[test]
    fn alerter_is_preferred_where_it_delivers() {
        let find = installed(BOTH_ON_PATH);

        let notifier = select_notifier(MACOS_WHERE_ALERTER_DELIVERS, find);

        assert_eq!(
            notifier,
            Some(Notifier {
                kind: NotifierKind::Alerter,
                bin: "Path/alerter".to_string(),
            })
        );
    }

    #[test]
    fn terminal_notifier_is_preferred_where_alerter_is_silent() {
        let find = installed(BOTH_ON_PATH);

        let notifier = select_notifier(MACOS_WHERE_ALERTER_IS_SILENT, find);

        assert_eq!(
            notifier,
            Some(Notifier {
                kind: NotifierKind::TerminalNotifier,
                bin: "Path/terminal-notifier".to_string(),
            })
        );
    }

    #[test]
    fn terminal_notifier_stays_preferred_on_later_macos_releases() {
        let find = installed(BOTH_ON_PATH);

        let notifier = select_notifier(Some(28), find);

        assert_eq!(
            notifier.map(|notifier| notifier.kind),
            Some(NotifierKind::TerminalNotifier)
        );
    }

    #[test]
    fn alerter_is_preferred_when_the_macos_version_is_unknown() {
        let find = installed(BOTH_ON_PATH);

        let notifier = select_notifier(None, find);

        assert_eq!(
            notifier.map(|notifier| notifier.kind),
            Some(NotifierKind::Alerter)
        );
    }

    #[test]
    fn terminal_notifier_is_used_where_alerter_delivers_but_is_not_installed() {
        let find = installed(&[(NotifierKind::TerminalNotifier, SearchLocation::Fallback)]);

        let notifier = select_notifier(MACOS_WHERE_ALERTER_DELIVERS, find);

        assert_eq!(
            notifier.map(|notifier| notifier.kind),
            Some(NotifierKind::TerminalNotifier)
        );
    }

    #[test]
    fn alerter_is_used_where_it_is_silent_but_the_only_notifier_installed() {
        let find = installed(&[(NotifierKind::Alerter, SearchLocation::Fallback)]);

        let notifier = select_notifier(MACOS_WHERE_ALERTER_IS_SILENT, find);

        assert_eq!(
            notifier.map(|notifier| notifier.kind),
            Some(NotifierKind::Alerter)
        );
    }

    #[test]
    fn a_notifier_on_path_wins_over_a_preferred_one_in_a_fallback_location() {
        let find = installed(&[
            (NotifierKind::Alerter, SearchLocation::Fallback),
            (NotifierKind::TerminalNotifier, SearchLocation::Path),
        ]);

        let notifier = select_notifier(MACOS_WHERE_ALERTER_DELIVERS, find);

        assert_eq!(
            notifier,
            Some(Notifier {
                kind: NotifierKind::TerminalNotifier,
                bin: "Path/terminal-notifier".to_string(),
            })
        );
    }

    #[test]
    fn a_silent_alerter_on_path_still_wins_over_a_terminal_notifier_in_a_fallback_location() {
        let find = installed(&[
            (NotifierKind::Alerter, SearchLocation::Path),
            (NotifierKind::TerminalNotifier, SearchLocation::Fallback),
        ]);

        let notifier = select_notifier(MACOS_WHERE_ALERTER_IS_SILENT, find);

        assert_eq!(
            notifier.map(|notifier| notifier.kind),
            Some(NotifierKind::Alerter)
        );
    }

    #[test]
    fn no_installed_notifier_selects_nothing() {
        let find = installed(&[]);

        let notifier = select_notifier(MACOS_WHERE_ALERTER_DELIVERS, find);

        assert_eq!(notifier, None);
    }

    #[test]
    fn major_version_is_read_from_the_system_version_plist() {
        let plist = "<dict>\n\t<key>ProductName</key>\n\t<string>macOS</string>\n\t<key>ProductUserVisibleVersion</key>\n\t<string>27.2.1</string>\n\t<key>ProductVersion</key>\n\t<string>27.2.1</string>\n</dict>\n";

        let major = product_major_version(plist);

        assert_eq!(major, Some(27));
    }

    #[test]
    fn a_plist_without_a_product_version_has_no_major_version() {
        let plist = "<dict>\n\t<key>ProductName</key>\n\t<string>macOS</string>\n</dict>\n";

        let major = product_major_version(plist);

        assert_eq!(major, None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn this_machine_reports_a_macos_major_version() {
        let major = macos_major_version();

        assert!(major.is_some_and(|major| major >= 11), "{major:?}");
    }

    #[test]
    fn notifier_fallbacks_include_common_homebrew_paths() {
        for name in ["alerter", "terminal-notifier"] {
            let paths = notifier_fallback_paths(name);

            assert!(paths.contains(&Path::new("/opt/homebrew/bin").join(name)));
            assert!(paths.contains(&Path::new("/usr/local/bin").join(name)));
        }
    }
}
