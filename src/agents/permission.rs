//! The permission guard: one rule for every client about the mode an agent starts in.
//!
//! The push guard stops a plain `git push`, but an explicit `git push origin` is stopped only by the
//! agent asking you first. So by default an agent must start in a mode that asks before acting:
//! `default` (also called `manual`), `acceptEdits` or `plan`. `auto` lets a classifier decide instead
//! of you, and `dontAsk` and `bypassPermissions` do not ask at all.
//!
//! How a client keeps to it depends on what it lets GitHoot do:
//!
//!   * **It sets the mode itself.** The Herdr clients start `claude` with GitHoot's arguments, so
//!     `--permission-mode default` is added, and it beats any `defaultMode` in your settings.
//!   * **It only reads the mode.** Orca picks the agent's arguments and Claude Desktop takes no mode
//!     in its link, so the starting mode is read (Orca's arguments, and `permissions.defaultMode` from
//!     managed settings or `~/.claude/settings.json`), and a start that would not ask is refused.
//!
//! `agentsPermissionGuard=run` switches the guard off: nothing is added and nothing is refused, so
//! your own settings decide, bypass included. Never set means the guard is on, and the first time it
//! changes or stops a start, one desktop notification points at the setting.

use std::path::{Path, PathBuf};

/// The setting that switches the guard off.
pub const KEY: &str = "agentsPermissionGuard";

/// What a client that sets the mode itself adds to `claude`'s arguments while the guard is on.
pub const FLAG: [&str; 2] = ["--permission-mode", "default"];

/// The marker file, in the Agents folder, that says the notification about the guard was shown.
const NOTICED: &str = "permission.noticed";

/// The modes that ask before acting. An allowlist, so a mode added later is refused until somebody
/// looks at it.
const ASKING: &[&str] = &["default", "manual", "acceptEdits", "plan"];

/// The guard setting as you left it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// Never chosen: on, and the first time it acts it tells you.
    Unset,
    /// Chosen: on.
    Block,
    /// Chosen: off. Your own settings decide.
    Run,
}

impl Guard {
    /// The setting's value, `None` when `config.txt` has no line for it. Anything but `run` is on.
    pub fn from_setting(value: Option<&str>) -> Guard {
        match value.map(str::trim) {
            None | Some("") => Guard::Unset,
            Some("run") => Guard::Run,
            Some(_) => Guard::Block,
        }
    }

    pub fn on(self) -> bool {
        self != Guard::Run
    }
}

/// Whether `mode` asks before acting.
pub fn asks(mode: &str) -> bool {
    ASKING.contains(&mode)
}

/// The settings that decide how a new Claude session starts when nothing on its command line does,
/// strongest first, as `(how a message names it, path)`.
pub fn settings_files() -> Vec<(String, PathBuf)> {
    let managed = if cfg!(windows) {
        PathBuf::from(r"C:\Program Files\ClaudeCode\managed-settings.json")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/ClaudeCode/managed-settings.json")
    } else {
        PathBuf::from("/etc/claude-code/managed-settings.json")
    };
    let mut files = vec![(managed.display().to_string(), managed)];
    if let Some(home) = dirs::home_dir() {
        let mine = home.join(".claude").join("settings.json");
        files.push((mine.display().to_string(), mine));
    }
    files
}

/// `settings_files`, read. A file that is missing reads as `None`.
pub fn read_settings() -> Vec<(String, Option<String>)> {
    settings_files().into_iter().map(|(shown, path)| (shown, std::fs::read_to_string(path).ok())).collect()
}

/// The first `permissions.defaultMode` among `settings`, strongest first, as `(mode, where)`. A file
/// that is missing, not JSON or without the key leaves it to the next.
pub fn starting_mode(settings: &[(String, Option<String>)]) -> Option<(String, String)> {
    settings.iter().find_map(|(shown, text)| {
        let value: serde_json::Value = serde_json::from_str(text.as_deref()?).ok()?;
        let mode = value.get("permissions")?.get("defaultMode")?.as_str()?;
        Some((mode.to_string(), shown.clone()))
    })
}

/// Why a session that takes its mode from `settings` would not ask, or `None` when it would. No mode
/// set anywhere is Claude's own default, which asks.
pub fn refusal(settings: &[(String, Option<String>)]) -> Option<String> {
    let (mode, file) = starting_mode(settings).filter(|(mode, _)| !asks(mode))?;
    Some(format!(
        "it would start in {mode}, set by permissions.defaultMode in {file}, which lets it act without asking you. Set it to \
         default, acceptEdits or plan, or let agents run in your own mode under Permissions on the Agents page"
    ))
}

/// What the guard tells you on the desktop the first time it acts, while you have not chosen.
pub fn notice(blocked: bool) -> &'static str {
    if blocked {
        "An agent was not started, because it would act without asking you. Click to choose whether agents may run in your own permission mode."
    } else {
        "GitHoot started an agent in a mode that asks before it acts, whatever your own settings say. Click to choose whether agents run in your own permission mode."
    }
}

/// Whether the notification about the guard was already shown, ever.
pub fn noticed(dir: &Path) -> bool {
    dir.join(NOTICED).exists()
}

/// Remembers that it was shown, so it is never shown again.
pub fn mark_noticed(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(NOTICED), "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(m: &str) -> Option<String> {
        Some(format!(r#"{{"permissions":{{"defaultMode":"{m}"}}}}"#))
    }

    /// Never chosen and chosen Block are both on; only an explicit `run` is off. A typo stays on.
    #[test]
    fn only_run_switches_the_guard_off() {
        assert_eq!(Guard::from_setting(None), Guard::Unset);
        assert_eq!(Guard::from_setting(Some("block")), Guard::Block);
        assert_eq!(Guard::from_setting(Some(" run ")), Guard::Run);
        assert_eq!(Guard::from_setting(Some("")), Guard::Unset);
        assert_eq!(Guard::from_setting(Some("rnu")), Guard::Block);
        assert!(Guard::Unset.on() && Guard::Block.on() && !Guard::Run.on());
    }

    /// The modes that ask, by both names `default` has; everything else, a new mode included, does not.
    #[test]
    fn only_the_asking_modes_ask() {
        for m in ["default", "manual", "acceptEdits", "plan"] {
            assert!(asks(m), "{m}");
        }
        for m in ["auto", "dontAsk", "bypassPermissions", "somethingNew", ""] {
            assert!(!asks(m), "{m}");
        }
    }

    /// Managed settings win over yours, and a file without the key leaves it to the next.
    #[test]
    fn the_starting_mode_is_managed_first_then_yours() {
        let s = |managed: Option<String>, mine: Option<String>| vec![("managed".to_string(), managed), ("mine".to_string(), mine)];
        assert_eq!(starting_mode(&s(mode("default"), mode("auto"))), Some(("default".into(), "managed".into())));
        assert_eq!(starting_mode(&s(None, mode("auto"))), Some(("auto".into(), "mine".into())));
        assert_eq!(starting_mode(&s(Some("{}".into()), Some("not json".into()))), None);
    }

    /// Nothing set asks, so nothing is refused; a mode that does not ask is refused, naming the mode,
    /// the file that sets it and the setting that lets it run anyway.
    #[test]
    fn a_mode_that_does_not_ask_is_refused_with_where_it_comes_from() {
        assert_eq!(refusal(&[("mine".into(), None)]), None);
        assert_eq!(refusal(&[("mine".into(), mode("plan"))]), None);
        let said = refusal(&[("/home/me/.claude/settings.json".into(), mode("auto"))]).unwrap();
        assert!(said.contains("auto") && said.contains("/home/me/.claude/settings.json"), "{said}");
        assert!(said.contains("default, acceptEdits or plan") && said.contains("Agents page"), "{said}");
    }

    /// Two texts, one for a start that was stopped and one for a start that was changed; both say where
    /// the choice is.
    #[test]
    fn the_notice_says_what_happened_and_where_to_choose() {
        assert!(notice(true).contains("not started") && notice(true).contains("Click"), "{}", notice(true));
        assert!(notice(false).contains("asks before") && notice(false).contains("Click"), "{}", notice(false));
    }

    /// Once ever: a marker file in the Agents folder, made with the folder if need be.
    #[test]
    fn the_notice_is_remembered_once_shown() {
        let dir = std::env::temp_dir().join(format!("githoot-permission-{}", std::process::id())).join("agents");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!noticed(&dir));
        mark_noticed(&dir).unwrap();
        assert!(noticed(&dir));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
