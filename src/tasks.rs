//! The tasks NIRU-SESSIOND can run, and which of them run.

use std::sync::Arc;

pub struct TaskDef {
    pub name: &'static str,
    pub about: &'static str,
}

/// In start order. The session daemon first: it applies the display layout
/// and night light the other tasks and the window manager see.
pub const ALL: &[TaskDef] = &[
    TaskDef {
        name: "session",
        about: "session daemon (niructl session): night light, power profile, displays, places, frugal mode, lock before suspend",
    },
    TaskDef {
        name: "idle",
        about: "idle ladder (NIRUIDLE): screensaver, lock, display off; org.freedesktop.ScreenSaver",
    },
    TaskDef {
        name: "clipboard",
        about: "clipboard history (niruclipboard daemon)",
    },
    TaskDef {
        name: "gestures",
        about: "touchpad gestures (nirugestured daemon, through libinput)",
    },
];

pub type Entry = Arc<dyn Fn() -> i32 + Send + Sync>;

/// Which tasks run, from the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub enabled: Vec<&'static str>,
    pub sleep_lock: bool,
    /// `--session-parts`: the session daemon's parts (`niructl session
    /// --only`); all of them when not given.
    pub session_parts: Option<String>,
}

fn names(list: &str) -> Result<Vec<&'static str>, String> {
    let mut out = Vec::new();
    for word in list.split(',').map(str::trim).filter(|w| !w.is_empty()) {
        match ALL.iter().find(|t| t.name == word) {
            Some(t) => out.push(t.name),
            None => return Err(format!("unknown task: {word}")),
        }
    }
    Ok(out)
}

impl Selection {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut enabled: Vec<&'static str> = ALL.iter().map(|t| t.name).collect();
        let mut sleep_lock = true;
        let mut session_parts = None;
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--only" => {
                    let list = args.get(i + 1).ok_or("--only needs a list of tasks")?;
                    let only = names(list)?;
                    enabled.retain(|n| only.contains(n));
                    i += 1;
                }
                "--without" => {
                    let list = args.get(i + 1).ok_or("--without needs a list of tasks")?;
                    let without = names(list)?;
                    enabled.retain(|n| !without.contains(n));
                    i += 1;
                }
                "--no-sleep-lock" => sleep_lock = false,
                "--session-parts" => {
                    let list = args
                        .get(i + 1)
                        .ok_or("--session-parts needs a list of parts")?;
                    session_parts = Some(list.clone());
                    i += 1;
                }
                other => return Err(format!("unknown option: {other}")),
            }
            i += 1;
        }
        Ok(Self {
            enabled,
            sleep_lock,
            session_parts,
        })
    }

    pub fn wants(&self, name: &str) -> bool {
        self.enabled.contains(&name)
    }
}

/// The code a task runs: the helper's own daemon function.
pub fn entry(name: &str, selection: &Selection) -> Entry {
    match name {
        "session" => {
            let mut args = vec!["run".to_string(), "--quiet".to_string()];
            if !selection.sleep_lock {
                args.push("--no-sleep-lock".into());
            }
            if let Some(parts) = &selection.session_parts {
                args.push("--only".into());
                args.push(parts.clone());
            }
            Arc::new(move || niruwm_embed_ctl::embedded_session(&args))
        }
        "idle" => Arc::new(niruwm_embed_idle::daemon),
        "clipboard" => Arc::new(niruwm_embed_clipboard::daemon),
        "gestures" => Arc::new(niruwm_embed_gestures::run),
        other => {
            let other = other.to_string();
            Arc::new(move || {
                eprintln!("niru-sessiond: no such task: {other}");
                2
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn all_tasks_by_default() {
        let sel = Selection::parse(&[]).unwrap();
        assert_eq!(
            sel.enabled,
            vec!["session", "idle", "clipboard", "gestures"]
        );
        assert!(sel.sleep_lock);
    }

    #[test]
    fn only_and_without() {
        let sel = Selection::parse(&s(&["--only", "idle,clipboard"])).unwrap();
        assert_eq!(sel.enabled, vec!["idle", "clipboard"]);
        let sel = Selection::parse(&s(&["--without", "gestures", "--no-sleep-lock"])).unwrap();
        assert_eq!(sel.enabled, vec!["session", "idle", "clipboard"]);
        assert!(!sel.sleep_lock);
        let sel = Selection::parse(&s(&["--without", ""])).unwrap();
        assert_eq!(sel.enabled.len(), 4);
        let sel = Selection::parse(&s(&["--session-parts", "nightlight,display"])).unwrap();
        assert_eq!(sel.session_parts.as_deref(), Some("nightlight,display"));
    }

    #[test]
    fn unknown_names_are_errors() {
        assert!(Selection::parse(&s(&["--only", "idle,nirulock"])).is_err());
        assert!(Selection::parse(&s(&["--only"])).is_err());
        assert!(Selection::parse(&s(&["--bogus"])).is_err());
    }
}
