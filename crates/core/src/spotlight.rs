use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Search,
    Apps,
    Files,
    Actions,
    Clipboard,
}

impl Mode {
    pub fn from_digit(d: u32) -> Option<Mode> {
        match d {
            1 => Some(Mode::Apps),
            2 => Some(Mode::Files),
            3 => Some(Mode::Actions),
            4 => Some(Mode::Clipboard),
            _ => None,
        }
    }

    pub fn digit(self) -> u32 {
        match self {
            Mode::Search => 0,
            Mode::Apps => 1,
            Mode::Files => 2,
            Mode::Actions => 3,
            Mode::Clipboard => 4,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Mode::Search => "Quick Search",
            Mode::Apps => "Applications",
            Mode::Files => "Files",
            Mode::Actions => "Actions",
            Mode::Clipboard => "Clipboard",
        }
    }
}

pub struct ActionDef {
    pub id: &'static str,
    pub title: &'static str,
    pub app: &'static str,
    pub default_key: &'static str,
}

pub const ACTIONS: &[ActionDef] = &[
    ActionDef {
        id: "note",
        title: "Create Note",
        app: "Notepad",
        default_key: "nn",
    },
    ActionDef {
        id: "timer",
        title: "Start Timer",
        app: "Clock",
        default_key: "tm",
    },
    ActionDef {
        id: "email",
        title: "Send Email",
        app: "Email",
        default_key: "",
    },
    ActionDef {
        id: "screenshot",
        title: "Take Screenshot",
        app: "Snipping Tool",
        default_key: "ss",
    },
    ActionDef {
        id: "lock",
        title: "Lock Screen",
        app: "System",
        default_key: "lk",
    },
    ActionDef {
        id: "desktop",
        title: "Show Desktop",
        app: "System",
        default_key: "",
    },
    ActionDef {
        id: "dark",
        title: "Toggle Dark Mode",
        app: "Azr",
        default_key: "dm",
    },
    ActionDef {
        id: "stage",
        title: "Toggle window manager",
        app: "Azr",
        default_key: "sm",
    },
    ActionDef {
        id: "mission",
        title: "Overview",
        app: "Azr",
        default_key: "mc",
    },
    ActionDef {
        id: "calc",
        title: "Open Calculator",
        app: "Calculator",
        default_key: "ca",
    },
    ActionDef {
        id: "taskmgr",
        title: "Open Task Manager",
        app: "System",
        default_key: "",
    },
    ActionDef {
        id: "settings",
        title: "Open Windows Settings",
        app: "Settings",
        default_key: "st",
    },
    ActionDef {
        id: "clearclip",
        title: "Clear Clipboard History",
        app: "Azr",
        default_key: "",
    },
    ActionDef {
        id: "open-notes",
        title: "Open Notes",
        app: "Notes",
        default_key: "on",
    },
    ActionDef {
        id: "clear-done-notes",
        title: "Clear Completed Notes",
        app: "Notes",
        default_key: "",
    },
];

pub fn parse_quick_keys(text: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for line in text.lines() {
        let Some((id, key)) = line.split_once('=') else {
            continue;
        };
        let (id, key) = (id.trim(), key.trim().to_lowercase());
        if ACTIONS.iter().any(|a| a.id == id)
            && key.chars().all(|c| c.is_ascii_alphanumeric())
            && key.len() <= 6
        {
            m.insert(id.to_string(), key);
        }
    }
    m
}

pub fn quick_keys_to_text(m: &HashMap<String, String>) -> String {
    let mut lines: Vec<String> = m.iter().map(|(k, v)| format!("{k}={v}")).collect();
    lines.sort();
    lines.join("\n")
}

pub fn key_of<'a>(a: &'a ActionDef, user: &'a HashMap<String, String>) -> &'a str {
    user.get(a.id).map(|s| s.as_str()).unwrap_or(a.default_key)
}

pub fn rank_actions(
    query: &str,
    user: &HashMap<String, String>,
    titles: &dyn Fn(&ActionDef) -> String,
) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return (0..ACTIONS.len()).collect();
    }
    let mut scored: Vec<(u32, usize)> = Vec::new();
    for (i, a) in ACTIONS.iter().enumerate() {
        let key = key_of(a, user);
        let title = titles(a).to_lowercase();
        let app = a.app.to_lowercase();
        let s = if !key.is_empty() && key == q {
            0
        } else if title.starts_with(&q) {
            1
        } else if title.split_whitespace().any(|w| w.starts_with(&q)) {
            2
        } else if title.contains(&q) || app.contains(&q) {
            3
        } else {
            continue;
        };
        scored.push((s, i));
    }
    scored.sort();
    scored.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_map_to_modes_like_cmd_1_to_4() {
        assert_eq!(Mode::from_digit(1), Some(Mode::Apps));
        assert_eq!(Mode::from_digit(4), Some(Mode::Clipboard));
        assert_eq!(Mode::from_digit(0), None);
        assert_eq!(Mode::Actions.digit(), 3);
    }

    #[test]
    fn quick_keys_parse_validate_and_round_trip() {
        let m = parse_quick_keys("note=NN\nbogus=zz\ntimer=t m\nlock=lk\n\nmission=toolongkey");
        assert_eq!(m.get("note").map(|s| s.as_str()), Some("nn"));
        assert!(!m.contains_key("bogus"));
        assert!(!m.contains_key("timer"), "spasi tidak valid");
        assert!(!m.contains_key("mission"), "terlalu panjang");
        let t = quick_keys_to_text(&m);
        assert_eq!(parse_quick_keys(&t), m);
    }

    #[test]
    fn exact_quick_key_comes_first_then_prefix_then_contains() {
        let user = HashMap::new();
        let t = |a: &ActionDef| crate::i18n::tr(crate::i18n::Lang::Vi, a.title).to_string();
        let r = rank_actions("nn", &user, &t);
        assert_eq!(ACTIONS[r[0]].id, "note");
        let r = rank_actions("khóa", &user, &t);
        assert_eq!(ACTIONS[r[0]].id, "lock");
        let r = rank_actions("cài đặt", &user, &t);
        assert!(r.iter().any(|i| ACTIONS[*i].id == "settings"));
        assert_eq!(rank_actions("", &user, &t).len(), ACTIONS.len());
        assert!(rank_actions("zzzzqq", &user, &t).is_empty());
    }

    #[test]
    fn user_key_overrides_default() {
        let mut user = HashMap::new();
        user.insert("lock".to_string(), "xx".to_string());
        let a = ACTIONS.iter().find(|a| a.id == "lock").unwrap();
        assert_eq!(key_of(a, &user), "xx");
        let b = ACTIONS.iter().find(|a| a.id == "note").unwrap();
        assert_eq!(key_of(b, &user), "nn");
        let t = |a: &ActionDef| crate::i18n::tr(crate::i18n::Lang::Vi, a.title).to_string();
        assert_eq!(ACTIONS[rank_actions("xx", &user, &t)[0]].id, "lock");
    }

    #[test]
    fn notes_actions_are_searchable_in_en_and_vi() {
        let user = HashMap::new();
        let en = |a: &ActionDef| crate::i18n::tr(crate::i18n::Lang::En, a.title).to_string();
        let vi = |a: &ActionDef| crate::i18n::tr(crate::i18n::Lang::Vi, a.title).to_string();
        assert_eq!(ACTIONS[rank_actions("on", &user, &en)[0]].id, "open-notes");
        assert!(
            rank_actions("clear completed", &user, &en)
                .iter()
                .any(|i| ACTIONS[*i].id == "clear-done-notes")
        );
        assert!(
            rank_actions("mở ghi chú", &user, &vi)
                .iter()
                .any(|i| ACTIONS[*i].id == "open-notes")
        );
        assert!(
            rank_actions("đã hoàn thành", &user, &vi)
                .iter()
                .any(|i| ACTIONS[*i].id == "clear-done-notes")
        );
    }
}
