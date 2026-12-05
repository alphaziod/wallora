//! wallora-steam — what Wallora asks the running Steam client about Wallpaper Engine's Workshop.
//!
//! ```text
//! wallora-steam list                 the account's subscriptions:   item <id> <state,…>
//! wallora-steam subscribe <id>…      ok <id>  |  fail <id> <reason>
//! wallora-steam unsubscribe <id>…    ok <id>  |  fail <id> <reason>
//! wallora-steam details <id>…        item <id> <kind> <children> <tags> <title>      (tab-separated)
//! wallora-steam collection <id>      collection <id> <title>, then one "item …" line per wallpaper in it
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
use steamworks::{AppId, Client, ClientManager, FileType, ItemState, PublishedFileId, SingleClient};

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

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = Command::parse(&args) else {
        eprintln!("usage: wallora-steam list | subscribe ID… | unsubscribe ID… | details ID… | collection ID");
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
}

impl Command {
    fn parse(args: &[String]) -> Option<Self> {
        let (name, rest) = args.split_first()?;
        let ids: Option<Vec<u64>> = rest.iter().map(|a| a.parse().ok()).collect();
        let ids = ids?;
        match (name.as_str(), ids.as_slice()) {
            ("list", []) => Some(Command::List),
            ("subscribe", [_, ..]) => Some(Command::Subscribe(ids)),
            ("unsubscribe", [_, ..]) => Some(Command::Unsubscribe(ids)),
            ("details", [_, ..]) => Some(Command::Details(ids)),
            ("collection", [id]) => Some(Command::Collection(*id)),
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
        assert_eq!(Command::parse(&args(&["unsubscribe", "12"])), Some(Command::Unsubscribe(vec![12])));
        assert_eq!(Command::parse(&args(&["details", "7"])), Some(Command::Details(vec![7])));
        assert_eq!(Command::parse(&args(&["collection", "99"])), Some(Command::Collection(99)));
        // Wrong: nothing, an unknown word, a missing or extra id, an id that is not a number.
        for wrong in [&[][..], &["play"], &["subscribe"], &["list", "1"], &["collection", "1", "2"], &["subscribe", "abc"], &["subscribe", "1", "-2"]] {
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
