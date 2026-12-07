//! Steam protocol parsing without contacting Steam: line shapes, prompt fragmentation, origins
//! of preview addresses. Ported from the codex audit (chantier 2, D3).

use wallora_library::steam::{
    SteamcmdEvent, SteamcmdReader, WorkshopItem, WorkshopPage, has_saved_login, parse_changes,
    parse_collection_title, parse_subscriptions, preview_address, workshop_id,
};

/// Found by the codex audit: an empty identifier must not stand for a result. The helper
/// (`wallora-steam`) always prints `collection <id>\t<title>` and `ok|fail <id>` with a numeric
/// id, so an empty one is broken output, not a wallpaper.
#[test]
fn an_empty_collection_id_does_not_yield_a_title() {
    assert_eq!(parse_collection_title("collection \tTitle"), None);
}

#[test]
fn empty_change_ids_are_ignored() {
    assert!(parse_changes("ok \nfail ").0.is_empty());
    assert!(parse_changes("ok \nfail ").1.is_empty());
    // Real lines keep working, trailing spaces included.
    assert_eq!(parse_changes("ok 42 \nfail 43 timed out\nok  56\n"),
        (vec!["42".into(), "56".into()], vec![("43".into(), "timed out".into())]));
}

#[test]
fn subscriptions_and_user_item_ids_accept_only_decimal_identifiers() {
    assert_eq!(parse_subscriptions("\"publishedfileid\" \"41\"\n\"publishedfileid\" \"x\"\n\"other\" \"7\"\n"), ["41"]);
    assert!(parse_subscriptions("\"publishedfileid\" \"\"\n\"publishedfileid").is_empty());
    assert_eq!(workshop_id(" 42 "), Some(42));
    assert_eq!(workshop_id("https://workshop.example.invalid/item?id=42&other=1"), Some(42));
    for raw in ["", "  ", "-1", "?id=", "?id=%31", "?id=42x", "18446744073709551616"] {
        assert_eq!(workshop_id(raw), None, "{raw}");
    }
}

#[test]
fn partial_item_lines_and_extra_tabs_have_stable_behavior() {
    for line in ["", "item ", "item \titem\t0\t\tName", "item 4\tcollection\t", "item 4\tcollection\tbad\t"] {
        assert!(WorkshopItem::parse(line).is_none());
    }
    let item = WorkshopItem::parse("item 4\tcollection\t2\tScene,Customizable\tName").unwrap();
    assert!(item.collection);
    assert_eq!((item.children, item.title.as_str(), item.tags.len()), (2, "Name", 2));
    assert_eq!(WorkshopItem::parse("item 4\titem\t0\t\t").unwrap().title, "4");
    assert_eq!(parse_collection_title("collection 4\t"), Some("4".into()));
    assert_eq!(parse_collection_title("collection not-an-id\tTitle"), None);
    assert_eq!(parse_changes("ok 42\nfail 43 timed out\nunrelated"),
        (vec!["42".into()], vec![("43".into(), "timed out".into())]));
}

#[test]
fn empty_state_and_a_megabyte_of_unrecognized_data_are_safe() {
    let line = "x".repeat(1024 * 1024);
    let mut steamcmd = SteamcmdReader::new();
    assert!(steamcmd.feed(line.as_bytes()).is_empty());
    assert!(steamcmd.feed(b"\n").is_empty());
    assert!(WorkshopPage::parse(&line).items.is_empty());
    assert_eq!(WorkshopPage::parse("total not-a-number\npreview 42\tbad").pages(), 1);
    assert_eq!(WorkshopPage::parse("total 51\nitem 42\titem\t0\t\tName\npreview 42\tinvalid").pages(), 2);
    for input in ["", "\"ConnectCache\"", "\"ConnectCache\" {", "\"ConnectCache\" {\n}"] {
        assert!(!has_saved_login(input));
    }
    assert!(has_saved_login("\"ConnectCache\" {\"fixture\" \"synthetic-session\"}"));
}

#[test]
fn preview_origin_validation_rejects_noncanonical_authorities() {
    let domain = "images.steamusercontent.com";
    let at = char::from(64);
    let good = format!("https://{domain}/sample");
    assert_eq!(preview_address(&good).as_deref(), Some(good.as_str()));
    for candidate in [
        format!("https://viewer{at}{domain}/sample"),
        format!("https://{domain}:443/sample"),
        format!("http://{domain}/sample"),
        format!("https://{domain}./sample"),
        "https://images%2esteamusercontent.com/sample".into(),
        "https://images.steamusercоntent.com/sample".into(),
        "https://steamusercontent.com.example.invalid/sample".into(),
        "picture.png".into(),
    ] {
        assert!(preview_address(&candidate).is_none(), "{candidate}");
    }
}

#[test]
fn terminal_prompts_survive_fragmented_colours() {
    let mut reader = SteamcmdReader::new();
    assert!(reader.feed(b"\x1b[3").is_empty());
    assert_eq!(reader.feed(b"1mPassword:"), [SteamcmdEvent::WantsPassword]);
    assert!(reader.feed(b"\x1b[0m\n").is_empty());
    assert!(reader.feed(b"Steam Guard ").is_empty());
    assert_eq!(reader.feed(b"code:"), [SteamcmdEvent::WantsGuardCode]);
}

/// A UTF-8 character cut in two by the boundary between two pieces of output must come out whole,
/// not as replacement characters (the message is shown to the user).
#[test]
fn the_same_message_is_returned_across_a_split_utf8_sequence() {
    let mut reader = SteamcmdReader::new();
    assert!(reader.feed(b"FAILED (caf\xc3").is_empty());
    assert_eq!(reader.feed(b"\xa9)\n"), [SteamcmdEvent::LoginRefused("café".into())]);
    // Invalid bytes still degrade to one replacement character per damaged sequence.
    let mut reader = SteamcmdReader::new();
    assert_eq!(reader.feed(b"FAILED (\xff\xffx)\n"), [SteamcmdEvent::LoginRefused("\u{fffd}\u{fffd}x".into())]);
}
