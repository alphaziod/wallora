//! wallora-steam — what Wallora asks the running Steam client about Wallpaper Engine's Workshop.
//!
//! ```text
//! wallora-steam list                 the account's subscriptions:   item <id> <state,…>
//! wallora-steam subscribe <id>…      ok <id>  |  fail <id> <reason>
//! wallora-steam unsubscribe <id>…    ok <id>  |  fail <id> <reason>
//! wallora-steam details <id>…        item <id> <kind> <children> <tags> <title>      (tab-separated)
//! wallora-steam collection <id>      collection <id> <title>, then one "item …" line per wallpaper in it
//! wallora-steam download <id>…       by the Steam client itself, one at a time, as they go:
//!                                    progress <id> <bytes done> <bytes in all>
//!                                    installed <id> <folder>  |  fail <id> <reason>
//!                                    offline  (the client is not logged on to Steam: nothing tried)
//! wallora-steam browse <sort> <page> [text=…] [tag=…]… [not=…]… [days=N]
//!                                    total <n>, then per wallpaper an "item …" line and "preview <id> <url>"
//!                                    sort: trend | recent | subscribed | updated | votes ; pages start at 1
//! ```
//!
//! Exit status: 0 done, 1 Steam cannot be reached (not running, not logged in, or the account does
//! not own Wallpaper Engine), 2 wrong arguments, 3 at least one item failed, 4 Steam did not answer.
//!
//! The account is the one logged in the Steam client; while this runs, Steam shows it as playing
//! Wallpaper Engine, so each call is kept short.

use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use steamworks::{AppIDs, AppId, Client, ClientManager, FileType, ItemState, PublishedFileId, SingleClient, UGCQueryType, UGCType};

/// Wallpaper Engine's Steam app id.
const APP: u32 = 431960;
/// How long Steam gets to answer one request.
const PATIENCE: Duration = Duration::from_secs(30);
/// Steam answers a details request for at most this many items.
const PAGE: usize = 50;

const DONE: u8 = 0;
const NO_STEAM: u8 = 1;
const USAGE: u8 = 2;
const SOME_FAILED: u8 = 3;
const NO_ANSWER: u8 = 4;
/// The Steam client runs but is not logged on to Steam's servers.
const OFFLINE: u8 = 5;
/// A download that has not moved for this long is given up (Steam may refuse it without saying).
const STALLED: Duration = Duration::from_secs(90);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = Command::parse(&args) else {
        eprintln!("usage: wallora-steam list | subscribe ID… | unsubscribe ID… | details ID… | collection ID | browse SORT PAGE [text=…] [tag=…]… [not=…]…");
        return ExitCode::from(USAGE);
    };
    let (client, single) = match Client::init_app(AppId(APP)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("steam unavailable: {e}");
            return ExitCode::from(NO_STEAM);
        }
    };
    ExitCode::from(command.run(&client, &single))
}

#[derive(Debug, PartialEq)]
enum Command {
    List,
    Subscribe(Vec<u64>),
    Unsubscribe(Vec<u64>),
    Details(Vec<u64>),
    Collection(u64),
    Browse(Browse),
    Download(Vec<u64>),
}

/// How a page of the Workshop is ordered.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Sort {
    Trend,
    Recent,
    Subscribed,
    Updated,
    Votes,
}

/// A page of the Workshop: what to list and in what order.
#[derive(Debug, PartialEq)]
struct Browse {
    sort: Sort,
    /// Starts at 1, as Steam counts.
    page: u32,
    /// Words to look for; empty: everything.
    text: String,
    /// Tags every wallpaper listed must have, and tags none may have.
    tags: Vec<String>,
    not: Vec<String>,
    /// For the trend order: over how many days (1 to 365) popularity is counted.
    days: u32,
}

impl Browse {
    fn parse(args: &[String]) -> Option<Self> {
        let [sort, page, filters @ ..] = args else { return None };
        let sort = match sort.as_str() {
            "trend" => Sort::Trend,
            "recent" => Sort::Recent,
            "subscribed" => Sort::Subscribed,
            "updated" => Sort::Updated,
            "votes" => Sort::Votes,
            _ => return None,
        };
        let page = page.parse().ok().filter(|p| *p >= 1)?;
        let mut browse = Browse { sort, page, text: String::new(), tags: Vec::new(), not: Vec::new(), days: 7 };
        for filter in filters {
            let (key, value) = filter.split_once('=')?;
            // Steam takes these as C strings: no NUL inside, and an empty one filters nothing.
            if value.is_empty() || value.contains('\0') {
                return None;
            }
            match key {
                "text" => browse.text = value.to_owned(),
                "tag" => browse.tags.push(value.to_owned()),
                "not" => browse.not.push(value.to_owned()),
                "days" => browse.days = value.parse().ok().filter(|d| (1..=365).contains(d))?,
                _ => return None,
            }
        }
        Some(browse)
    }

    /// Steam's ordering: words typed are ranked by how well they match unless another order was asked.
    fn query_type(&self) -> UGCQueryType {
        match (self.sort, self.text.is_empty()) {
            (Sort::Trend, false) => UGCQueryType::RankedByTextSearch,
            (Sort::Trend, true) => UGCQueryType::RankedByTrend,
            (Sort::Recent, _) => UGCQueryType::RankedByPublicationDate,
            (Sort::Subscribed, _) => UGCQueryType::RankedByTotalUniqueSubscriptions,
            (Sort::Updated, _) => UGCQueryType::RankedByLastUpdatedDate,
            (Sort::Votes, _) => UGCQueryType::RankedByVote,
        }
    }
}

impl Command {
    fn parse(args: &[String]) -> Option<Self> {
        let (name, rest) = args.split_first()?;
        if name == "browse" {
            return Browse::parse(rest).map(Command::Browse);
        }
        let ids: Option<Vec<u64>> = rest.iter().map(|a| a.parse().ok()).collect();
        let ids = ids?;
        match (name.as_str(), ids.as_slice()) {
            ("list", []) => Some(Command::List),
            ("subscribe", [_, ..]) => Some(Command::Subscribe(ids)),
            ("unsubscribe", [_, ..]) => Some(Command::Unsubscribe(ids)),
            ("details", [_, ..]) => Some(Command::Details(ids)),
            ("collection", [id]) => Some(Command::Collection(*id)),
            ("download", [_, ..]) => Some(Command::Download(ids)),
            _ => None,
        }
    }

    fn run(self, client: &Client<ClientManager>, single: &SingleClient<ClientManager>) -> u8 {
        match self {
            Command::List => {
                let ugc = client.ugc();
                for id in ugc.subscribed_items() {
                    println!("item {} {}", id.0, state_words(ugc.item_state(id)));
                }
                DONE
            }
            Command::Subscribe(ids) => change(client, single, &ids, true),
            Command::Unsubscribe(ids) => change(client, single, &ids, false),
            Command::Details(ids) => match details(client, single, &ids) {
                Ok(items) => {
                    items.iter().for_each(Item::print);
                    if items.len() == ids.len() { DONE } else { SOME_FAILED }
                }
                Err(code) => code,
            },
            Command::Browse(what) => browse(client, single, &what),
            Command::Download(ids) => download(client, single, &ids),
            Command::Collection(id) => {
                let found = match details(client, single, &[id]) {
                    Ok(items) => items.into_iter().next(),
                    Err(code) => return code,
                };
                let Some(collection) = found.filter(|c| c.collection) else {
                    eprintln!("{id} is not a collection");
                    return SOME_FAILED;
                };
                println!("collection {}\t{}", collection.id, collection.title);
                match details(client, single, &collection.children) {
                    Ok(items) => {
                        // A collection can hold other collections: only wallpapers are listed.
                        items.iter().filter(|i| !i.collection).for_each(Item::print);
                        DONE
                    }
                    Err(code) => code,
                }
            }
        }
    }
}

/// The state of an item as comma-separated words (`subscribed,installed`), `none` when Steam knows nothing of it.
fn state_words(state: ItemState) -> String {
    let words: Vec<&str> = [
        (ItemState::SUBSCRIBED, "subscribed"),
        (ItemState::INSTALLED, "installed"),
        (ItemState::NEEDS_UPDATE, "needs-update"),
        (ItemState::DOWNLOADING, "downloading"),
        (ItemState::DOWNLOAD_PENDING, "pending"),
    ]
    .into_iter()
    .filter(|(flag, _)| state.contains(*flag))
    .map(|(_, word)| word)
    .collect();
    if words.is_empty() { "none".into() } else { words.join(",") }
}

/// Runs Steam's callbacks until `expected` answers came through `rx`, or Steam stops answering.
fn wait<T>(single: &SingleClient<ClientManager>, rx: &mpsc::Receiver<T>, expected: usize) -> Vec<T> {
    let mut got = Vec::with_capacity(expected);
    let mut last = Instant::now();
    while got.len() < expected && last.elapsed() < PATIENCE {
        single.run_callbacks();
        while let Ok(answer) = rx.try_recv() {
            got.push(answer);
            last = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    got
}

/// Subscribes to (or unsubscribes from) every id; one line per id.
fn change(client: &Client<ClientManager>, single: &SingleClient<ClientManager>, ids: &[u64], subscribe: bool) -> u8 {
    let ugc = client.ugc();
    let (tx, rx) = mpsc::channel();
    for &id in ids {
        let tx = tx.clone();
        let answer = move |r: Result<(), steamworks::SteamError>| {
            let _ = tx.send((id, r.map_err(|e| e.to_string())));
        };
        if subscribe {
            ugc.subscribe_item(PublishedFileId(id), answer);
        } else {
            ugc.unsubscribe_item(PublishedFileId(id), answer);
        }
    }
    let answers = wait(single, &rx, ids.len());
    let mut failed = 0;
    for (id, result) in &answers {
        match result {
            Ok(()) => println!("ok {id}"),
            Err(why) => {
                failed += 1;
                println!("fail {id} {}", one_line(why));
            }
        }
    }
    if answers.len() < ids.len() {
        eprintln!("steam did not answer for {} item(s)", ids.len() - answers.len());
        NO_ANSWER
    } else if failed > 0 {
        SOME_FAILED
    } else {
        DONE
    }
}

/// Has the Steam client download each id, one after the other, printing how far it got. The
/// client downloads with its own session: unlike steamcmd, it logs nobody out.
fn download(client: &Client<ClientManager>, single: &SingleClient<ClientManager>, ids: &[u64]) -> u8 {
    use std::io::Write;
    if !client.user().logged_on() {
        println!("offline");
        return OFFLINE;
    }
    let ugc = client.ugc();
    let (tx, rx) = mpsc::channel();
    let _answers = client.register_callback(move |r: steamworks::DownloadItemResult| {
        let _ = tx.send((r.published_file_id.0, r.error.map(|e| e.to_string())));
    });
    let mut failed = 0;
    for &id in ids {
        let item = PublishedFileId(id);
        // Installed for Steam, and its folder really there: Wallora moves the wallpapers it keeps
        // out of Steam's folder, which Steam may still believe installed.
        let installed = |ugc: &steamworks::UGC<ClientManager>| {
            ugc.item_install_info(item).filter(|info| ugc.item_state(item).contains(ItemState::INSTALLED) && !ugc.item_state(item).contains(ItemState::NEEDS_UPDATE) && std::path::Path::new(&info.folder).join("project.json").is_file())
        };
        if let Some(info) = installed(&ugc) {
            println!("installed {id} {}", one_line(&info.folder));
            continue;
        }
        if !ugc.download_item(item, true) {
            failed += 1;
            println!("fail {id} Steam refused to start the download");
            continue;
        }
        let (mut last, mut moved) = (None, Instant::now());
        let outcome = loop {
            single.run_callbacks();
            if let Some(why) = rx.try_iter().find(|(got, _)| *got == id).map(|(_, why)| why) {
                break why;
            }
            let now = ugc.item_download_info(item);
            if now != last {
                if let Some((done, total)) = now.filter(|(_, total)| *total > 0) {
                    println!("progress {id} {done} {total}");
                    let _ = std::io::stdout().flush();
                }
                last = now;
                moved = Instant::now();
            }
            if moved.elapsed() > STALLED {
                break Some("Steam did not download it".to_owned());
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        match (outcome, installed(&ugc)) {
            (None, Some(info)) => println!("installed {id} {}", one_line(&info.folder)),
            (None, None) => {
                failed += 1;
                println!("fail {id} Steam said it was done but did not install it");
            }
            (Some(why), _) => {
                failed += 1;
                println!("fail {id} {}", one_line(&why));
            }
        }
        let _ = std::io::stdout().flush();
    }
    if failed > 0 { SOME_FAILED } else { DONE }
}

/// What Steam says of a Workshop item.
#[derive(Debug, Clone, PartialEq)]
struct Item {
    id: u64,
    collection: bool,
    children: Vec<u64>,
    tags: Vec<String>,
    title: String,
}

impl Item {
    fn line(&self) -> String {
        let kind = if self.collection { "collection" } else { "wallpaper" };
        let tags: Vec<String> = self.tags.iter().map(|t| one_line(t).replace(',', " ")).collect();
        format!("item {}\t{kind}\t{}\t{}\t{}", self.id, self.children.len(), tags.join(","), one_line(&self.title))
    }

    fn print(&self) {
        println!("{}", self.line());
    }
}

/// Text made safe for one tab-separated line.
fn one_line(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_owned()
}

/// Title, tags and children of every id Steam knows (unknown ids are left out), in pages of `PAGE`.
fn details(client: &Client<ClientManager>, single: &SingleClient<ClientManager>, ids: &[u64]) -> Result<Vec<Item>, u8> {
    let ugc = client.ugc();
    let mut items = Vec::with_capacity(ids.len());
    for page in ids.chunks(PAGE) {
        let query = ugc.query_items(page.iter().map(|&id| PublishedFileId(id)).collect()).map_err(|e| {
            eprintln!("steam refused the request: {e}");
            SOME_FAILED
        })?;
        let (tx, rx) = mpsc::channel();
        query.include_children(true).fetch(move |results| {
            let page: Result<Vec<Item>, String> = results.map_err(|e| e.to_string()).map(|results| {
                (0..results.returned_results())
                    .filter_map(|i| {
                        let r = results.get(i)?;
                        Some(Item {
                            id: r.published_file_id.0,
                            collection: matches!(r.file_type, FileType::Collection),
                            children: results.get_children(i).unwrap_or_default().into_iter().map(|c| c.0).collect(),
                            tags: r.tags,
                            title: r.title,
                        })
                    })
                    .collect()
            });
            let _ = tx.send(page);
        });
        match wait(single, &rx, 1).pop() {
            Some(Ok(page)) => items.extend(page),
            Some(Err(why)) => {
                eprintln!("steam: {why}");
                return Err(SOME_FAILED);
            }
            None => {
                eprintln!("steam did not answer");
                return Err(NO_ANSWER);
            }
        }
    }
    Ok(items)
}

/// One page of the Workshop's wallpapers.
fn browse(client: &Client<ClientManager>, single: &SingleClient<ClientManager>, what: &Browse) -> u8 {
    let query = match client.ugc().query_all(what.query_type(), UGCType::Items, AppIDs::ConsumerAppId(AppId(APP)), what.page) {
        Ok(query) => query,
        Err(e) => {
            eprintln!("steam refused the request: {e}");
            return SOME_FAILED;
        }
    };
    let mut query = if what.sort == Sort::Trend && what.text.is_empty() { query.set_ranked_by_trend_days(what.days) } else { query };
    if !what.text.is_empty() {
        query = query.set_search_text(&what.text);
    }
    for tag in &what.tags {
        query = query.add_required_tag(tag);
    }
    for tag in &what.not {
        query = query.add_excluded_tag(tag);
    }
    let (tx, rx) = mpsc::channel();
    query.fetch(move |results| {
        let page = results.map_err(|e| e.to_string()).map(|results| {
            let items: Vec<(Item, String)> = (0..results.returned_results())
                .filter_map(|i| {
                    let r = results.get(i)?;
                    let item = Item { id: r.published_file_id.0, collection: matches!(r.file_type, FileType::Collection), children: Vec::new(), tags: r.tags, title: r.title };
                    Some((item, results.preview_url(i).unwrap_or_default()))
                })
                .collect();
            (results.total_results(), items)
        });
        let _ = tx.send(page);
    });
    match wait(single, &rx, 1).pop() {
        Some(Ok((total, items))) => {
            println!("total {total}");
            for (item, preview) in items.iter().filter(|(item, _)| !item.collection) {
                item.print();
                println!("preview {}\t{}", item.id, one_line(preview));
            }
            DONE
        }
        Some(Err(why)) => {
            eprintln!("steam: {why}");
            SOME_FAILED
        }
        None => {
            eprintln!("steam did not answer");
            NO_ANSWER
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn commands() {
        assert_eq!(Command::parse(&args(&["list"])), Some(Command::List));
        assert_eq!(Command::parse(&args(&["subscribe", "12", "34"])), Some(Command::Subscribe(vec![12, 34])));
        assert_eq!(Command::parse(&args(&["download", "12", "34"])), Some(Command::Download(vec![12, 34])));
        assert_eq!(Command::parse(&args(&["unsubscribe", "12"])), Some(Command::Unsubscribe(vec![12])));
        assert_eq!(Command::parse(&args(&["details", "7"])), Some(Command::Details(vec![7])));
        assert_eq!(Command::parse(&args(&["collection", "99"])), Some(Command::Collection(99)));
        // Wrong: nothing, an unknown word, a missing or extra id, an id that is not a number.
        for wrong in [&[][..], &["play"], &["subscribe"], &["download"], &["download", "x"], &["list", "1"], &["collection", "1", "2"], &["subscribe", "abc"], &["subscribe", "1", "-2"]] {
            assert_eq!(Command::parse(&args(wrong)), None, "{wrong:?}");
        }
    }

    fn plain_days(list: &[&str]) -> Option<u32> {
        match Command::parse(&args(list)) {
            Some(Command::Browse(b)) => Some(b.days),
            _ => None,
        }
    }

    #[test]
    fn browsing() {
        let Some(Command::Browse(b)) = Command::parse(&args(&["browse", "trend", "2", "text=night city", "tag=Scene", "tag=Everyone", "not=Mature"])) else { panic!("not parsed") };
        assert_eq!(b, Browse { sort: Sort::Trend, page: 2, text: "night city".into(), tags: vec!["Scene".into(), "Everyone".into()], not: vec!["Mature".into()], days: 7 });
        assert_eq!(plain_days(&["browse", "trend", "1", "days=365"]), Some(365));
        assert_eq!(plain_days(&["browse", "trend", "1", "days=1"]), Some(1));
        // Out of what Steam accepts.
        for wrong in ["days=0", "days=366", "days=week"] {
            assert_eq!(plain_days(&["browse", "trend", "1", wrong]), None, "{wrong}");
        }
        // Words typed: ranked by how well they match, unless another order is asked.
        assert!(matches!(b.query_type(), UGCQueryType::RankedByTextSearch));
        let plain = |sort: &str| match Command::parse(&args(&["browse", sort, "1"])) {
            Some(Command::Browse(b)) => b,
            other => panic!("{sort}: {other:?}"),
        };
        assert!(matches!(plain("trend").query_type(), UGCQueryType::RankedByTrend));
        assert!(matches!(plain("recent").query_type(), UGCQueryType::RankedByPublicationDate));
        assert!(matches!(plain("subscribed").query_type(), UGCQueryType::RankedByTotalUniqueSubscriptions));
        assert!(matches!(plain("updated").query_type(), UGCQueryType::RankedByLastUpdatedDate));
        assert!(matches!(plain("votes").query_type(), UGCQueryType::RankedByVote));
        // Wrong: no page, page 0, an unknown order, an unknown or empty filter, a filter without "=".
        for wrong in [&["browse", "trend"][..], &["browse", "trend", "0"], &["browse", "best", "1"], &["browse", "trend", "1", "colour=red"], &["browse", "trend", "1", "text="], &["browse", "trend", "1", "Scene"]] {
            assert_eq!(Command::parse(&args(wrong)), None, "{wrong:?}");
        }
    }

    #[test]
    fn states() {
        assert_eq!(state_words(ItemState::NONE), "none");
        assert_eq!(state_words(ItemState::SUBSCRIBED | ItemState::INSTALLED), "subscribed,installed");
        assert_eq!(state_words(ItemState::SUBSCRIBED | ItemState::DOWNLOAD_PENDING), "subscribed,pending");
    }

    #[test]
    fn lines_stay_on_one_line() {
        let item = Item { id: 5, collection: false, children: vec![], tags: vec!["Anime".into(), "Sci,Fi".into()], title: " A\ttitle\nhere ".into() };
        assert_eq!(item.line(), "item 5\twallpaper\t0\tAnime,Sci Fi\tA title here");
        let collection = Item { id: 6, collection: true, children: vec![1, 2, 3], tags: vec![], title: "Mine".into() };
        assert_eq!(collection.line(), "item 6\tcollection\t3\t\tMine");
    }
}
