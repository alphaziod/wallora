use regex::Regex;
use serde_json::Value;
use std::net::Ipv6Addr;
use std::path::Path;
use std::sync::LazyLock;

pub(crate) struct Privacy {
    home: Option<Regex>,
    user: Option<Regex>,
    host: Option<Regex>,
    steam: Option<Regex>,
}

static ACCOUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?i)(\b(?:steam[ _-]*(?:account(?:[ _-]*name)?|user(?:[ _-]*name)?|persona)|accountname|personaname)\b["']?\s*[:=]?\s*)["']?[^\s"'<>,;})\]]+["']?"#,
).unwrap()
});
static STEAM_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:76[0-9]{15}|STEAM_[0-9]+:[0-9]+:[0-9]+)\b|\[[A-Z]:[0-9]+:[0-9]+(?::[0-9]+)?\]|\bU:[01]:[0-9]+\b",
    )
    .unwrap()
});
static MAC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:(?:[0-9a-f]{2}[:-]){5}[0-9a-f]{2}|(?:[0-9a-f]{4}\.){2}[0-9a-f]{4})\b")
        .unwrap()
});
static IPV4: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b").unwrap());
static IPV6: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:[^\w:.]|^)([a-f0-9:.]*:[a-f0-9:.]+)(?:%[\w.-]+)?").unwrap()
});
static QUOTED_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?i)"(?:file://(?:localhost)?/|(?:[A-Z]:)?[/\\])[^"]*"|'(?:file://(?:localhost)?/|(?:[A-Z]:)?[/\\])[^']*'"#,
).unwrap()
});
// Any variable name, however short: `TZ=Europe/Paris` used to pass (a name took three
// characters to be masked) and told where the reporter lives.
static ENVIRONMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\b[A-Z][A-Z0-9_]*=(?:"[^"]*"|'[^']*'|[^\s,;]+)"#).unwrap());
static PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?i)(^|[\s"'(<=>:\x60])(?:file://(?:localhost)?/|(?:[A-Z]:)?[/\\])[^\s"'()\[\]<>\x60,;]*"#,
).unwrap()
});

impl Privacy {
    pub fn system() -> Self {
        let home = std::env::home_dir();
        let usernames: Vec<String> = ["USER", "LOGNAME"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok())
            .chain(
                home.as_ref()
                    .and_then(|path| path.file_name())
                    .and_then(|name| name.to_str())
                    .map(str::to_owned),
            )
            .collect();
        let hosts: Vec<String> = ["/proc/sys/kernel/hostname", "/etc/hostname"]
            .into_iter()
            .filter_map(|path| std::fs::read_to_string(path).ok())
            .chain(std::env::var("HOSTNAME").ok())
            .flat_map(|name| {
                [
                    name.trim().to_owned(),
                    name.trim().split('.').next().unwrap_or("").to_owned(),
                ]
            })
            .collect();
        let steam = home.as_deref().map(steam_accounts).unwrap_or_default();
        let users: Vec<&str> = usernames.iter().map(String::as_str).collect();
        let hosts: Vec<&str> = hosts.iter().map(String::as_str).collect();
        let steam: Vec<&str> = steam.iter().map(String::as_str).collect();
        Self::new(
            home.as_deref().and_then(Path::to_str),
            &users,
            &hosts,
            &steam,
        )
    }

    pub fn new(home: Option<&str>, users: &[&str], hosts: &[&str], steam: &[&str]) -> Self {
        fn names(names: &[&str]) -> Option<Regex> {
            let mut names: Vec<_> = names
                .iter()
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .collect();
            names.sort_unstable_by_key(|name| std::cmp::Reverse(name.len()));
            names.dedup();
            let alternatives = names
                .into_iter()
                .map(regex::escape)
                .collect::<Vec<_>>()
                .join("|");
            (!alternatives.is_empty())
                .then(|| Regex::new(&format!(r"(?i)\b(?:{alternatives})\b")).unwrap())
        }
        let home = home
            .filter(|home| home.len() > 1)
            .map(|home| Regex::new(&format!(r#"{}([/\\\s"']|$)"#, regex::escape(home))).unwrap());
        Self {
            home,
            user: names(users),
            host: names(hosts),
            steam: names(steam),
        }
    }

    // Run before shortening free-form diagnostics. No renderer string goes straight to disk.
    pub fn scrub(&self, value: &str) -> String {
        let mut text: String = value.chars().filter(|ch| !ch.is_control()).collect();
        if let Some(home) = &self.home {
            text = home.replace_all(&text, "~${1}").into_owned();
        }
        text = QUOTED_PATH.replace_all(&text, "<path>").into_owned();
        text = PATH.replace_all(&text, "${1}<path>").into_owned();
        for (regex, replacement) in [
            (&self.user, "<user>"),
            (&self.host, "<host>"),
            (&self.steam, "<steam-account>"),
        ] {
            if let Some(regex) = regex {
                text = regex.replace_all(&text, replacement).into_owned();
            }
        }
        text = ACCOUNT
            .replace_all(&text, "${1}<steam-account>")
            .into_owned();
        text = ENVIRONMENT.replace_all(&text, "<environment>").into_owned();
        text = STEAM_ID.replace_all(&text, "<steam-id>").into_owned();
        text = IPV6
            .replace_all(&text, |matched: &regex::Captures<'_>| {
                let whole = matched.get(0).unwrap();
                let address = matched.get(1).unwrap();
                let trailing = address.as_str().trim_end_matches('.');
                if trailing.parse::<Ipv6Addr>().is_ok() {
                    let delimiter = &whole.as_str()[..address.start() - whole.start()];
                    format!("{delimiter}<ip>{}", &address.as_str()[trailing.len()..])
                } else {
                    whole.as_str().to_string()
                }
            })
            .into_owned();
        text = MAC.replace_all(&text, "<mac>").into_owned();
        text = IPV4.replace_all(&text, "<ip>").into_owned();
        text
    }

    pub fn scrub_value(&self, value: Value) -> Value {
        match value {
            Value::String(s) => self.scrub(&s).into(),
            Value::Number(n) if STEAM_ID.is_match(&n.to_string()) => "<steam-id>".into(),
            Value::Array(values) => Value::Array(
                values
                    .into_iter()
                    .map(|value| self.scrub_value(value))
                    .collect(),
            ),
            Value::Object(map) => {
                let mut clean = serde_json::Map::new();
                for (key, value) in map {
                    let clean_key = self.scrub(&key);
                    let mut unique = clean_key.clone();
                    let mut discriminator = 2;
                    while clean.contains_key(&unique) {
                        unique = format!("{clean_key} [{discriminator}]");
                        discriminator += 1;
                    }
                    clean.insert(unique, self.scrub_value(value));
                }
                Value::Object(clean)
            }
            other => other,
        }
    }
}

// Use locally known account names only as redaction terms. Never copy account configuration into a report.
fn steam_accounts(home: &Path) -> Vec<String> {
    static ACCOUNT_ENTRY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?im)^\s*"(?:AccountName|PersonaName)"\s*"((?:\\.|[^"\\])*)""#).unwrap()
    });
    [
        ".local/share/Steam/config/loginusers.vdf",
        ".steam/steam/config/loginusers.vdf",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam/config/loginusers.vdf",
    ]
    .iter()
    .filter_map(|path| std::fs::read_to_string(home.join(path)).ok())
    .flat_map(|text| {
        ACCOUNT_ENTRY
            .captures_iter(&text)
            .filter_map(|entry| {
                Some(
                    entry
                        .get(1)?
                        .as_str()
                        .replace(r#"\""#, "\"")
                        .replace(r"\\", "\\"),
                )
            })
            .collect::<Vec<_>>()
    })
    .collect()
}
