//! Steam's side of the library: the account's Workshop subscriptions, what `wallora-steam` answers,
//! and what steamcmd prints while it logs in and downloads.
//!
//! Nothing here talks to Steam: these are the readers, kept apart so that they can be tested.

use crate::{APP_ID, Rating, data_dir, steam_libraries};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

// ---------- subscriptions, as Steam keeps them on disk ----------

/// The ids in a `431960_subscriptions.vdf` file (Steam's own list, written by the Steam client).
pub fn parse_subscriptions(vdf: &str) -> Vec<String> {
    vdf.lines()
        .filter_map(|line| {
            let mut parts = line.split('"').filter(|p| !p.trim().is_empty());
            (parts.next() == Some("publishedfileid")).then(|| parts.next()).flatten()
        })
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_owned)
        .collect()
}

/// Every Wallpaper Engine item the Steam accounts of this machine are subscribed to
/// (`userdata/<account>/ugc/431960_subscriptions.vdf`). Read from disk: works with Steam closed,
/// and may lag a few seconds behind a change made just now.
pub fn subscriptions() -> HashSet<String> {
    let mut ids = HashSet::new();
    for steam in steam_libraries() {
        let Ok(accounts) = std::fs::read_dir(steam.join("userdata")) else { continue };
        for account in accounts.flatten() {
            let file = account.path().join("ugc").join(format!("{APP_ID}_subscriptions.vdf"));
            if let Ok(text) = std::fs::read_to_string(file) {
                ids.extend(parse_subscriptions(&text));
            }
        }
    }
    ids
}

/// The Workshop id in what the user typed or pasted: a number, or a Workshop address
/// (`…/sharedfiles/filedetails/?id=123&…`, `…/workshop/filedetails?id=123`).
pub fn workshop_id(text: &str) -> Option<u64> {
    let text = text.trim();
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().ok();
    }
    let query = text.split_once('?')?.1;
    query
        .split(['&', '#'])
        .find_map(|pair| pair.strip_prefix("id="))
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|id| id.parse().ok())
}

// ---------- what `wallora-steam` prints ----------

/// A Workshop item as Steam describes it (`item <id> <kind> <children> <tags> <title>`, tab-separated).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkshopItem {
    pub id: String,
    pub collection: bool,
    /// How many items a collection holds.
    pub children: usize,
    pub tags: Vec<String>,
    pub title: String,
}

impl WorkshopItem {
    /// One `item …` line of `wallora-steam details` or `wallora-steam collection`.
    pub fn parse(line: &str) -> Option<Self> {
        let mut fields = line.strip_prefix("item ")?.split('\t');
        let id = fields.next().filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))?;
        let kind = fields.next()?;
        let children = fields.next()?.parse().ok()?;
        let tags = fields.next()?.split(',').filter(|t| !t.is_empty()).map(str::to_owned).collect();
        let title = fields.next().unwrap_or("").to_owned();
        Some(WorkshopItem { id: id.to_owned(), collection: kind == "collection", children, tags, title: if title.is_empty() { id.to_owned() } else { title } })
    }

    /// The age rating among the Workshop's tags ("Everyone", "Questionable", "Mature").
    pub fn rating(&self) -> Rating {
        Rating::of(&serde_json::json!({ "tags": self.tags }))
    }
}

/// The title of the collection in the first line of `wallora-steam collection` (`collection <id> <title>`).
pub fn parse_collection_title(line: &str) -> Option<String> {
    let rest = line.strip_prefix("collection ")?;
    let (id, title) = rest.split_once('\t').unwrap_or((rest, ""));
    // The helper always prints a numeric id: an empty one is broken output, not a wallpaper
    // (`all` alone would accept the empty string).
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .then(|| if title.is_empty() { id.to_owned() } else { title.to_owned() })
}

/// The ids `wallora-steam subscribe` / `unsubscribe` reports done (`ok <id>`) and failed (`fail <id> <reason>`).
pub fn parse_changes(output: &str) -> (Vec<String>, Vec<(String, String)>) {
    let (mut done, mut failed) = (Vec::new(), Vec::new());
    for line in output.lines() {
        if let Some(id) = line.strip_prefix("ok ") {
            let id = id.trim();
            // An id the helper left empty cannot be subscribed or shown: not a result.
            if !id.is_empty() {
                done.push(id.to_owned());
            }
        } else if let Some(rest) = line.strip_prefix("fail ") {
            let (id, why) = rest.split_once(' ').unwrap_or((rest, ""));
            if !id.is_empty() {
                failed.push((id.to_owned(), why.to_owned()));
            }
        }
    }
    (done, failed)
}

/// A page of the Workshop as `wallora-steam browse` prints it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkshopPage {
    /// How many wallpapers answer the request, over all its pages.
    pub total: u32,
    /// The wallpapers of this page, each with the address of its preview picture when it has one.
    pub items: Vec<(WorkshopItem, Option<String>)>,
}

/// Steam's answer holds this many wallpapers per page.
pub const WORKSHOP_PAGE: u32 = 50;

impl WorkshopPage {
    /// Reads `total <n>`, then per wallpaper an `item …` line and a `preview <id> <url>` line.
    pub fn parse(output: &str) -> Self {
        let mut page = WorkshopPage::default();
        for line in output.lines() {
            if let Some(total) = line.strip_prefix("total ") {
                page.total = total.trim().parse().unwrap_or(0);
            } else if let Some(item) = WorkshopItem::parse(line) {
                page.items.push((item, None));
            } else if let Some(rest) = line.strip_prefix("preview ") {
                let (id, url) = rest.split_once('\t').unwrap_or((rest, ""));
                if let Some((_, preview)) = page.items.iter_mut().find(|(item, _)| item.id == id) {
                    *preview = preview_address(url);
                }
            }
        }
        page
    }

    /// How many pages the request has (at least one).
    pub fn pages(&self) -> u32 {
        self.total.div_ceil(WORKSHOP_PAGE).max(1)
    }
}

/// The address of a preview picture, when it is one Wallora will fetch: https, on one of Steam's
/// picture servers. Anything else (another site, another scheme, a local path) is refused: the
/// address comes from the Workshop, not from the user.
pub fn preview_address(url: &str) -> Option<String> {
    let url = url.trim();
    // The scheme is compared without its case (a server may answer `HTTPS://…`) and given
    // back in lowercase, the way every client reads it.
    let rest = url.get(8..).filter(|_| url[..8].eq_ignore_ascii_case("https://"))?;
    let host = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    let known = ["steamusercontent.com", "steamuserimages-a.akamaihd.net", "steamstatic.com", "steamcommunity.com"];
    let trusted = !host.contains(['@', ':']) && known.iter().any(|k| host == *k || host.ends_with(&format!(".{k}")));
    (trusted && url.len() < 2000 && !url.contains(char::is_whitespace)).then(|| format!("https://{rest}"))
}

// ---------- steamcmd ----------

/// Valve's steamcmd, when installed: the copy next to Wallora's data (`~/.local/share/steamcmd`,
/// where `tools/download-test-base.sh` puts it), else `steamcmd` from `PATH`.
pub fn steamcmd() -> Option<PathBuf> {
    let own = data_dir().parent().map(|share| share.join("steamcmd/steamcmd.sh"));
    // Debian and Ubuntu put it in /usr/games, which an application started from the desktop
    // does not always have in its PATH.
    own.filter(|p| p.is_file())
        .or_else(|| std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).flat_map(|dir| [dir.join("steamcmd"), dir.join("steamcmd.sh")]).find(|p| p.is_file())))
        .or_else(|| Some(PathBuf::from("/usr/games/steamcmd")).filter(|p| p.is_file()))
}

/// The folders steamcmd may keep its files in under `home`: `.steam` when that folder is there,
/// else `Steam`, which steamcmd makes itself in a home without `.steam` (a first login on a
/// fresh Wallora install). Both are looked at, so a session in either one counts.
const STEAMCMD_ROOTS: [&str; 2] = [".steam", "Steam"];

/// The folder steamcmd uses under `home`: the first of `STEAMCMD_ROOTS` that exists, `.steam`
/// when none does yet.
pub fn steamcmd_root(home: &Path) -> PathBuf {
    STEAMCMD_ROOTS.iter().map(|r| home.join(r)).find(|p| p.is_dir()).unwrap_or_else(|| home.join(STEAMCMD_ROOTS[0]))
}

/// The files where steamcmd may keep its session once logged in: a session key that Steam gave
/// it, never the password. One per folder of `STEAMCMD_ROOTS`.
pub fn steamcmd_session_files(home: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    STEAMCMD_ROOTS.iter().map(move |r| home.join(r).join("config/config.vdf"))
}

/// Whether steamcmd's settings hold a saved session (`"ConnectCache"` with something in it).
pub fn has_saved_login(config_vdf: &str) -> bool {
    let Some(at) = config_vdf.find("\"ConnectCache\"") else { return false };
    let rest = &config_vdf[at + "\"ConnectCache\"".len()..];
    let Some(open) = rest.find('{') else { return false };
    let Some(close) = rest[open..].find('}') else { return false };
    rest[open + 1..open + close].contains('"')
}

/// Whether steamcmd will log in without asking for the password.
pub fn saved_login() -> bool {
    steamcmd_session_files(&steamcmd_home()).any(|file| std::fs::read_to_string(file).is_ok_and(|text| has_saved_login(&text)))
}

/// Closes steamcmd's home to the other accounts of the machine: its folders for the user only
/// (0700), the session file too (0600). Created when missing.
pub fn secure_home(home: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(home)?;
    let roots = STEAMCMD_ROOTS.iter().flat_map(|r| [home.join(r), home.join(r).join("config")]);
    for dir in std::iter::once(home.to_path_buf()).chain(roots) {
        if dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    for session in steamcmd_session_files(home) {
        if session.symlink_metadata().is_ok_and(|m| m.is_file()) {
            std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(())
}

/// Forgets the session steamcmd kept in `home`: the password is asked again at the next login.
/// (The file only holds the session and steamcmd's own settings, which it writes again.)
pub fn forget_login(home: &Path) -> std::io::Result<()> {
    for session in steamcmd_session_files(home) {
        match std::fs::remove_file(session) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// The home folder steamcmd is run with. Left with the user's own home, steamcmd keeps its login
/// in the Steam client's `config.vdf`, which the client overwrites: the login was lost every time.
pub fn steamcmd_home() -> PathBuf {
    data_dir().join("steamcmd-home")
}

/// Where steamcmd installs what Wallora downloads (`+force_install_dir`).
pub fn steamcmd_install_dir() -> PathBuf {
    data_dir().join("steam")
}

/// Whether the account is a name steamcmd can be given after `+login`. The name is one
/// argument, and steamcmd reads what follows `+login` as a command when it starts with a
/// sign, its own options starting with `@`: a name that could be one of those is refused.
/// Everything else Steam could have given goes through, an email address included.
pub fn plausible_account(account: &str) -> bool {
    // Steam's own names are at most 32 characters; 64 leaves room without letting
    // a wall of text through.
    let mut chars = account.chars();
    let Some(first) = chars.next() else { return false };
    !matches!(first, '+' | '-' | '@')
        && account.len() <= 64
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'))
}

/// Valve's archive of steamcmd, and the SHA-256 it must have: it is unpacked and then run, so a
/// download that was tampered with must not become code that runs here. The digest is the one of
/// the archive Valve serves at that address, checked on 2026-12-09; the Arch package "steamcmd"
/// pins the same digest for the same address, and so does `tools/download-test-base.sh`. Valve
/// republishes the archive with every steamcmd release: a new version needs a new digest here.
pub const STEAMCMD_ARCHIVE_URL: &str = "https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz";
pub const STEAMCMD_ARCHIVE_SHA256: &str = "cebf0046bfd08cf45da6bc094ae47aa39ebf4155e5ede41373b579b8f1071e7c";

/// steamcmd's arguments to download `ids` as `account`, `throttle` in kilobits per second (0: no limit).
/// The account is refused when it is not a name Steam could have given.
pub fn steamcmd_download_args(account: &str, ids: &[String], throttle: u32) -> Result<Vec<String>, String> {
    if !plausible_account(account) {
        return Err("the account name is not a Steam account name".to_owned());
    }
    let mut args = vec!["+force_install_dir".to_owned(), steamcmd_install_dir().display().to_string(), "+login".to_owned(), account.to_owned()];
    if throttle > 0 {
        args.extend(["+set_download_throttle".to_owned(), throttle.to_string()]);
    }
    for id in ids {
        args.extend(["+workshop_download_item".to_owned(), APP_ID.to_owned(), id.clone()]);
    }
    args.push("+quit".to_owned());
    Ok(args)
}

/// Something steamcmd said that the application acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteamcmdEvent {
    /// No saved login: a password will be asked.
    NoSavedLogin,
    /// Waiting for the account's password on its input.
    WantsPassword,
    /// Waiting for a Steam Guard code (e-mail or authenticator) on its input.
    WantsGuardCode,
    /// Waiting for the login to be approved in the Steam mobile application.
    WantsPhoneApproval,
    LoggedIn,
    /// The login was refused ("Invalid Password", "Rate Limit Exceeded", …).
    LoginRefused(String),
    Downloaded(String),
    /// A download failed, with steamcmd's reason.
    DownloadFailed(String, String),
}

/// Turns steamcmd's output into events. Its prompts ("password:", "Steam Guard code:") end without
/// a line break, so the text is looked at as it comes, not line by line.
#[derive(Debug, Default)]
pub struct SteamcmdReader {
    /// The line being received, colour codes included. Kept as raw bytes: a UTF-8 character can be
    /// split across two pieces of output, and a line break (an ASCII byte) never occurs inside a
    /// multi-byte character, so the line is only decoded once it is complete.
    pending: Vec<u8>,
    /// The prompt already reported for `pending`, so that it is reported once.
    prompted: bool,
}

impl SteamcmdReader {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the next piece of output; returns what it means, in order.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<SteamcmdEvent> {
        let mut events = Vec::new();
        for &b in bytes {
            if b == b'\n' || b == b'\r' {
                let line = String::from_utf8_lossy(&std::mem::take(&mut self.pending)).into_owned();
                if !self.prompted {
                    events.extend(Self::prompt(&line));
                }
                self.prompted = false;
                events.extend(Self::line(&line));
            } else {
                self.pending.push(b);
            }
        }
        if !self.prompted
            && let Some(prompt) = Self::prompt(&String::from_utf8_lossy(&self.pending))
        {
            self.prompted = true;
            events.push(prompt);
        }
        events
    }

    /// A question steamcmd is waiting on, from the unfinished line.
    fn prompt(pending: &str) -> Option<SteamcmdEvent> {
        let text = plain(pending).to_ascii_lowercase();
        let text = text.trim_end();
        if text.ends_with("password:") {
            Some(SteamcmdEvent::WantsPassword)
        } else if text.ends_with("steam guard code:") || text.ends_with("two-factor code:") {
            Some(SteamcmdEvent::WantsGuardCode)
        } else {
            None
        }
    }

    /// What a finished line means.
    fn line(line: &str) -> Option<SteamcmdEvent> {
        let line = plain(line);
        let line = line.trim();
        if line.contains("Cached credentials not found") {
            return Some(SteamcmdEvent::NoSavedLogin);
        }
        if line.contains("confirm the login in the Steam Mobile app") {
            return Some(SteamcmdEvent::WantsPhoneApproval);
        }
        if let Some(rest) = line.split("Success. Downloaded item ").nth(1) {
            let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
            return (!id.is_empty()).then_some(SteamcmdEvent::Downloaded(id));
        }
        if let Some(rest) = line.split("ERROR! Download item ").nth(1) {
            let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
            let why = rest[id.len()..].trim().trim_start_matches("failed").trim().trim_matches(['(', ')', '.']).to_owned();
            return (!id.is_empty()).then_some(SteamcmdEvent::DownloadFailed(id, why));
        }
        if let Some(rest) = line.split("ERROR! Timeout downloading item ").nth(1) {
            let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
            return (!id.is_empty()).then_some(SteamcmdEvent::DownloadFailed(id, "Timeout".into()));
        }
        if line.starts_with("Logging in user") || line.starts_with("Waiting for user info") || line.contains("to Steam Public...") {
            if let Some(why) = line.split("ERROR (").nth(1) {
                return Some(SteamcmdEvent::LoginRefused(why.trim_end_matches(')').to_owned()));
            }
            if line.starts_with("Waiting for user info") && line.ends_with("OK") {
                return Some(SteamcmdEvent::LoggedIn);
            }
        }
        if let Some(why) = line.strip_prefix("FAILED (").or_else(|| line.strip_prefix("ERROR (")) {
            return Some(SteamcmdEvent::LoginRefused(why.trim_end_matches(')').to_owned()));
        }
        None
    }
}

/// `text` without terminal colour codes (`ESC [ … m`).
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use SteamcmdEvent::*;

    #[test]
    fn steamcmd_session() {
        use std::os::unix::fs::PermissionsExt;
        let empty = "\"InstallConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"AutoUpdateWindowEnabled\"\t\t\"0\"\n\t\t\t}\n\t\t}\n\t}\n}\n";
        assert!(!has_saved_login(empty));
        assert!(!has_saved_login(""));
        assert!(!has_saved_login("\"ConnectCache\"\n{\n}\n"));
        assert!(!has_saved_login("\"ConnectCache\""));
        assert!(has_saved_login("\t\"ConnectCache\"\n\t{\n\t\t\"1a2b3c4d1\"\t\t\"02000000aabbcc\"\n\t}\n"));

        let home = std::env::temp_dir().join(format!("wallora-steamcmd-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let mode = |p: &Path| p.metadata().unwrap().permissions().mode() & 0o777;
        // steamcmd keeps its files in `.steam` when it is there, else in `Steam`.
        for root in [".steam", "Steam"] {
            std::fs::create_dir_all(home.join(root).join("config")).unwrap();
            assert_eq!(steamcmd_root(&home), home.join(root));
            let session = home.join(root).join("config/config.vdf");
            std::fs::write(&session, "x").unwrap();
            for path in [&home, &session] {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            secure_home(&home).unwrap();
            assert_eq!((mode(&home), mode(&home.join(root)), mode(&home.join(root).join("config")), mode(&session)), (0o700, 0o700, 0o700, 0o600));
            forget_login(&home).unwrap();
            assert!(!session.exists());
            std::fs::remove_dir_all(home.join(root)).unwrap();
        }
        assert_eq!(steamcmd_root(&home), home.join(".steam"));
        // Nothing to forget: not an error.
        forget_login(&home).unwrap();
        // A home that does not exist yet is created closed.
        let fresh = home.join("fresh");
        secure_home(&fresh).unwrap();
        assert_eq!(mode(&fresh), 0o700);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn workshop_page() {
        let output = "total 1234\nitem 12\twallpaper\t0\tScene,Everyone\tBMO\npreview 12\thttps://images.steamusercontent.com/ugc/1/ABC/\nitem 34\twallpaper\t0\tVideo,Mature\tNuit\npreview 34\t\npreview 99\thttps://images.steamusercontent.com/ugc/9/\n";
        let page = WorkshopPage::parse(output);
        assert_eq!(page.total, 1234);
        assert_eq!(page.pages(), 25);
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].1.as_deref(), Some("https://images.steamusercontent.com/ugc/1/ABC/"));
        assert_eq!((page.items[1].0.title.as_str(), &page.items[1].1), ("Nuit", &None));
        assert_eq!(WorkshopPage::parse("").pages(), 1);
        assert_eq!(WorkshopPage { total: 50, items: vec![] }.pages(), 1);
        assert_eq!(WorkshopPage { total: 51, items: vec![] }.pages(), 2);
    }

    /// The scheme is compared without its case: a server may answer `HTTPS://…`, and the
    /// address given back is the one every client reads.
    #[test]
    fn a_scheme_in_capital_letters_is_still_https() {
        assert_eq!(preview_address("HTTPS://images.steamusercontent.com/ugc/1/A/").as_deref(), Some("https://images.steamusercontent.com/ugc/1/A/"));
        assert_eq!(preview_address("Https://cdn.akamai.steamstatic.com/x.jpg").as_deref(), Some("https://cdn.akamai.steamstatic.com/x.jpg"));
        // Another scheme, in capital letters or not, is not https.
        assert!(preview_address("HTTP://images.steamusercontent.com/ugc/1/A/").is_none());
        assert!(preview_address("https:/images.steamusercontent.com/").is_none());
    }

    #[test]
    fn only_steam_pictures_are_fetched() {
        for good in ["https://images.steamusercontent.com/ugc/1/A/", "https://steamuserimages-a.akamaihd.net/ugc/1/A/", "https://shared.fastly.steamstatic.com/x.jpg"] {
            assert_eq!(preview_address(good).as_deref(), Some(good), "{good}");
        }
        for bad in [
            "",
            "http://images.steamusercontent.com/ugc/1/A/",
            "file:///etc/passwd",
            "/home/me/picture.png",
            "https://example.org/steamusercontent.com/a.jpg",
            "https://steamusercontent.com.example.org/a.jpg",
            "https://evilsteamusercontent.com/a.jpg",
            "https://user@images.steamusercontent.com/a.jpg",
            "https://images.steamusercontent.com:8443/a.jpg",
            "https://images.steamusercontent.com/a b.jpg",
        ] {
            assert_eq!(preview_address(bad), None, "{bad}");
        }
    }

    #[test]
    fn subscriptions_file() {
        let vdf = "\"subscribedfiles\"\n{\n\t\"appid\"\t\t\"431960\"\n\t\"time_last_updated\"\t\t\"1796435025\"\n\t\"0\"\n\t{\n\t\t\"publishedfileid\"\t\t\"3837181542\"\n\t\t\"time_subscribed\"\t\t\"1796435026\"\n\t}\n\t\"1\"\n\t{\n\t\t\"publishedfileid\"\t\t\"1582915184\"\n\t\t\"disabled_locally\"\t\t\"0\"\n\t}\n\t\"2\"\n\t{\n\t\t\"publishedfileid\"\t\t\"\"\n\t}\n}\n";
        assert_eq!(parse_subscriptions(vdf), ["3837181542", "1582915184"]);
        assert!(parse_subscriptions("").is_empty());
    }

    #[test]
    fn ids_from_what_the_user_pastes() {
        assert_eq!(workshop_id(" 3774454409 "), Some(3774454409));
        assert_eq!(workshop_id("https://steamcommunity.com/sharedfiles/filedetails/?id=3774454409"), Some(3774454409));
        assert_eq!(workshop_id("https://steamcommunity.com/workshop/filedetails?l=french&id=2801058904&searchtext=x"), Some(2801058904));
        assert_eq!(workshop_id("steam://url/CommunityFilePage/1585397979"), None);
        assert_eq!(workshop_id("https://steamcommunity.com/sharedfiles/filedetails/?id=abc"), None);
        assert_eq!(workshop_id(""), None);
        assert_eq!(workshop_id("fond 12"), None);
    }

    #[test]
    fn helper_lines() {
        let item = WorkshopItem::parse("item 3837181542\twallpaper\t0\tScene,Anime,3840 x 2160,Everyone\t小魔仙爱弥斯[4K]").unwrap();
        assert_eq!((item.id.as_str(), item.collection, item.children, item.tags.len(), item.title.as_str()), ("3837181542", false, 0, 4, "小魔仙爱弥斯[4K]"));
        assert_eq!(item.rating(), Rating::Everyone);
        let mature = WorkshopItem::parse("item 7\twallpaper\t0\tScene,Mature,Anime\tX").unwrap();
        assert_eq!(mature.rating(), Rating::Mature);
        let collection = WorkshopItem::parse("item 6\tcollection\t3\t\tMine").unwrap();
        assert!(collection.collection && collection.children == 3 && collection.tags.is_empty());
        // No title: the id stands for it.
        assert_eq!(WorkshopItem::parse("item 9\twallpaper\t0\tScene\t").unwrap().title, "9");
        for wrong in ["", "item", "item x\twallpaper\t0\t\tT", "ok 12", "item 5\twallpaper\tmany\t\tT"] {
            assert_eq!(WorkshopItem::parse(wrong), None, "{wrong:?}");
        }
        assert_eq!(parse_collection_title("collection 3774454409\tWallpaper Engine (PG-13)").as_deref(), Some("Wallpaper Engine (PG-13)"));
        assert_eq!(parse_collection_title("collection 12").as_deref(), Some("12"));
        assert_eq!(parse_collection_title("item 12"), None);
        let (done, failed) = parse_changes("ok 12\nfail 34 access denied\nnoise\nok 56\n");
        assert_eq!(done, ["12", "56"]);
        assert_eq!(failed, [("34".to_owned(), "access denied".to_owned())]);
    }

    #[test]
    fn download_arguments() {
        let args = steamcmd_download_args("someone", &["12".into(), "34".into()], 8000).unwrap();
        let dir = steamcmd_install_dir().display().to_string();
        assert_eq!(args, ["+force_install_dir", dir.as_str(), "+login", "someone", "+set_download_throttle", "8000", "+workshop_download_item", "431960", "12", "+workshop_download_item", "431960", "34", "+quit"]);
        assert!(!steamcmd_download_args("someone", &["12".into()], 0).unwrap().contains(&"+set_download_throttle".to_owned()));
    }

    /// The account goes on steamcmd's command line: only a name Steam could have
    /// given is accepted there.
    #[test]
    fn steam_account_names() {
        // The "@" in the middle is what a login by address has: it is not refused.
        for good in ["someone", "Some.One_2", "a", "0123456789", "accname@example", "my-name", "héllo"] {
            assert!(plausible_account(good), "{good}");
        }
        // What steamcmd would read as a command or as one of its own options, and what would
        // make the name two arguments.
        for bad in ["", "+quit", "-login", "@sSteamCmdForcePlatformType", "two words", "someone;rm", "a+b", "x\ty", &"a".repeat(65)] {
            assert!(!plausible_account(bad), "{bad}");
        }
        assert!(steamcmd_download_args("+quit", &["12".into()], 0).is_err());
    }

    /// The output of a real run with no saved login (2026-12-05), cut where the password is asked.
    #[test]
    fn steamcmd_asks_for_the_password_without_a_line_break() {
        let mut r = SteamcmdReader::new();
        assert_eq!(r.feed(b"Loading Steam API...OK\nCached credentials not found.\n"), [NoSavedLogin]);
        assert_eq!(r.feed(b"\npass"), []);
        assert_eq!(r.feed(b"word: "), [WantsPassword]);
        // Reported once, however the rest of the output is cut.
        assert_eq!(r.feed(b""), []);
        assert_eq!(r.feed(b"\nProceeding with login using username/password.\n"), []);
        assert_eq!(r.feed(b"Logging in user 'someone' [U:1:0] to Steam Public...ERROR (Invalid Password)\n"), [LoginRefused("Invalid Password".into())]);
    }

    #[test]
    fn steamcmd_login_and_downloads() {
        let mut r = SteamcmdReader::new();
        assert_eq!(r.feed(b"\x1b[0mLogging in user 'someone' [U:1:0] to Steam Public...\n"), []);
        assert_eq!(r.feed(b"This account is protected by a Steam Guard mobile authenticator.\nPlease confirm the login in the Steam Mobile app on your phone.\n"), [WantsPhoneApproval]);
        assert_eq!(r.feed(b"Steam Guard code:"), [WantsGuardCode]);
        assert_eq!(r.feed(b"\nOK\nWaiting for client config...OK\nWaiting for user info...OK\n"), [LoggedIn]);
        assert_eq!(
            r.feed(b"Downloading item 12 ...\r\nSuccess. Downloaded item 12 to \"/x/431960/12\" (1048576 bytes) \nERROR! Download item 34 failed (Failure).\nERROR! Timeout downloading item 56\n"),
            [Downloaded("12".into()), DownloadFailed("34".into(), "Failure".into()), DownloadFailed("56".into(), "Timeout".into())]
        );
        assert_eq!(r.feed(b"Two-factor code:"), [WantsGuardCode]);
        assert_eq!(r.feed(b"\nFAILED (Rate Limit Exceeded)\n"), [LoginRefused("Rate Limit Exceeded".into())]);
    }
}
