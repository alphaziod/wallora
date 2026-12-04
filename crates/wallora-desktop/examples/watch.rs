//! Prints what the playback rules see, every second: `cargo run --example watch -- [SECONDS]`.
fn main() {
    let secs: u32 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(10);
    let mut displays: Vec<Option<String>> = vec![None];
    displays.extend(wallora_desktop::satellite_displays().into_iter().map(Some));
    let conns: Vec<_> = displays.iter().map(|d| (d.clone(), wallora_desktop::X11Windows::connect(d.as_deref()))).collect();
    let bus = wallora_desktop::gnome::bus();
    println!("GNOME bus: {bus:?}\nscreens: {:?}", bus.as_deref().and_then(wallora_desktop::gnome::screens));
    let logical: Vec<wallora_desktop::Rect> = bus
        .as_deref()
        .and_then(wallora_desktop::gnome::screens)
        .unwrap_or_default()
        .iter()
        .map(|s| wallora_desktop::Rect { x: s.logical[0] as i32, y: s.logical[1] as i32, w: s.logical[2] as u32, h: s.logical[3] as u32 })
        .collect();
    for _ in 0..secs {
        for (d, c) in &conns {
            let name = d.clone().unwrap_or_else(|| std::env::var("DISPLAY").unwrap_or_default());
            println!("{name}: {:?}", c.as_ref().map(|c| c.check(&[])));
            if d.is_some() {
                println!("{name} on GNOME screens: {:?}", c.as_ref().map(|c| c.check(&logical)));
            }
        }
        println!(
            "GameMode {:?}, asleep {:?}, battery {}",
            wallora_desktop::gamemode_clients(),
            bus.as_deref().and_then(wallora_desktop::gnome::screens_asleep),
            wallora_desktop::on_battery()
        );
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}
