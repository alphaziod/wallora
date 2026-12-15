//! The filters of the Workshop page, the ones Wallpaper Engine's own Workshop page offers: the
//! order, "show only", type, category, age rating, resolution and genre.
//!
//! Every tag here is a tag of the Workshop (checked against Steam on 2026-12-05). A group either
//! *requires* its ticked tags ("show only") or *shows* what is ticked: an unticked tag is then
//! excluded from the list.

use crate::i18n::{tr, trf};
use crate::settings;
use adw::prelude::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

/// The orders: what the menu shows, how `wallora-steam browse` names it, and for the popularity
/// orders over how many days it is counted.
pub const SORTS: [(&str, &str, u32); 8] = [
    ("Populaires aujourd'hui", "trend", 1),
    ("Populaires cette semaine", "trend", 7),
    ("Populaires ce mois", "trend", 30),
    ("Populaires cette année", "trend", 365),
    ("Plus récents", "recent", 0),
    ("Mis à jour récemment", "updated", 0),
    ("Plus d'abonnés", "subscribed", 0),
    ("Mieux notés", "votes", 0),
];
/// Popular over the year, as in Wallpaper Engine.
pub const DEFAULT_SORT: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A ticked tag is required.
    Only,
    /// An unticked tag is left out.
    Shown,
}

/// Tags under one sub-heading (none: the group has a single list).
pub struct Section {
    pub title: &'static str,
    /// The Workshop tag, then what the user reads.
    pub tags: &'static [(&'static str, &'static str)],
}

pub struct Group {
    pub key: &'static str,
    pub title: &'static str,
    pub mode: Mode,
    pub sections: &'static [Section],
    /// Open when the panel is first shown.
    pub open: bool,
}

pub const RATING: &str = "rating";
/// Width of the panel.
const PANEL_W: i32 = 330;

pub const GROUPS: [Group; 6] = [
    Group {
        key: "only",
        title: "Afficher seulement",
        mode: Mode::Only,
        open: true,
        sections: &[Section {
            title: "",
            tags: &[
                ("Approved", "Approuvés"),
                ("Audio responsive", "Réactifs au son"),
                ("Customizable", "Personnalisables"),
                ("Media Integration", "Lecteur multimédia"),
                ("Puppet Warp", "Personnage animé"),
                ("Video Texture", "Texture vidéo"),
                ("HDR", "HDR"),
                ("3D", "3D"),
                ("User Shortcut", "Raccourcis"),
                ("No Animation", "Sans animation"),
            ],
        }],
    },
    Group {
        key: "type",
        title: "Type",
        mode: Mode::Shown,
        open: true,
        sections: &[Section { title: "", tags: &[("Scene", "Scènes"), ("Video", "Vidéos"), ("Web", "Web (non lu par Wallora)"), ("Application", "Applications (non lues)")] }],
    },
    Group { key: "category", title: "Catégorie", mode: Mode::Shown, open: false, sections: &[Section { title: "", tags: &[("Wallpaper", "Fonds d'écran"), ("Preset", "Préréglages")] }] },
    Group { key: RATING, title: "Classement d'âge", mode: Mode::Shown, open: true, sections: &[Section { title: "", tags: &[("Everyone", "Tout public"), ("Questionable", "Sensible"), ("Mature", "Mature")] }] },
    Group {
        key: "resolution",
        title: "Résolution",
        mode: Mode::Shown,
        open: false,
        sections: &[
            Section { title: "Écran large", tags: &[("Standard Definition", "SD"), ("1280 x 720", "1280 × 720"), ("1366 x 768", "1366 × 768"), ("1920 x 1080", "1920 × 1080"), ("2560 x 1440", "2560 × 1440"), ("3840 x 2160", "3840 × 2160")] },
            Section { title: "Ultralarge", tags: &[("Ultrawide Standard Definition", "SD"), ("Ultrawide 2560 x 1080", "2560 × 1080"), ("Ultrawide 3440 x 1440", "3440 × 1440")] },
            Section { title: "Double écran", tags: &[("Dual Standard Definition", "SD"), ("Dual 3840 x 1080", "3840 × 1080"), ("Dual 5120 x 1440", "5120 × 1440"), ("Dual 7680 x 2160", "7680 × 2160")] },
            Section {
                title: "Triple écran",
                tags: &[("Triple Standard Definition", "SD"), ("Triple 4096 x 768", "4096 × 768"), ("Triple 5760 x 1080", "5760 × 1080"), ("Triple 7680 x 1440", "7680 × 1440"), ("Triple 11520 x 2160", "11520 × 2160")],
            },
            Section {
                title: "Portrait",
                tags: &[("Portrait Standard Definition", "SD"), ("Portrait 720 x 1280", "720 × 1280"), ("Portrait 1080 x 1920", "1080 × 1920"), ("Portrait 1440 x 2560", "1440 × 2560"), ("Portrait 2160 x 3840", "2160 × 3840")],
            },
            Section { title: "Autres", tags: &[("Dynamic resolution", "Adaptative"), ("Other resolution", "Autre résolution")] },
        ],
    },
    Group {
        key: "genre",
        title: "Genre",
        mode: Mode::Shown,
        open: false,
        sections: &[Section {
            title: "",
            tags: &[
                ("Abstract", "Abstrait"),
                ("Animal", "Animaux"),
                ("Anime", "Anime"),
                ("Cartoon", "Dessin animé"),
                ("CGI", "Synthèse 3D"),
                ("Cyberpunk", "Cyberpunk"),
                ("Fantasy", "Fantastique"),
                ("Game", "Jeux vidéo"),
                ("Girls", "Filles"),
                ("Guys", "Garçons"),
                ("Landscape", "Paysages"),
                ("Medieval", "Médiéval"),
                ("Memes", "Mèmes"),
                ("MMD", "MMD"),
                ("Music", "Musique"),
                ("Nature", "Nature"),
                ("Pixel art", "Pixel art"),
                ("Relaxing", "Détente"),
                ("Retro", "Rétro"),
                ("Sci-Fi", "Science-fiction"),
                ("Sports", "Sports"),
                ("Technology", "Technologie"),
                ("Television", "Télévision"),
                ("Vehicle", "Véhicules"),
                ("Unspecified", "Non précisé"),
            ],
        }],
    },
];

impl Group {
    pub fn tags(&self) -> impl Iterator<Item = &'static str> {
        self.sections.iter().flat_map(|s| s.tags.iter().map(|t| t.0))
    }
}

/// What the user reads for a Workshop tag (in a card or the details), when it is one of the
/// filters' tags.
pub fn label(tag: &str) -> Option<&'static str> {
    // Resolutions read alike in every language, and "SD" alone would say nothing in a card.
    GROUPS.iter().filter(|g| g.key != "resolution").flat_map(|g| g.sections.iter()).flat_map(|s| s.tags.iter()).find(|t| t.0 == tag).map(|t| match t.0 {
        "Web" => "Web",
        "Application" => "Application",
        "Scene" => "Scène",
        "Video" => "Vidéo",
        "Wallpaper" => "Fond d'écran",
        "Preset" => "Préréglage",
        _ => t.1,
    })
}

/// What the Workshop page lists: the order and the boxes ticked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    /// Index in `SORTS`.
    pub sort: usize,
    /// Tags unticked in the groups that show what is ticked.
    pub off: BTreeSet<String>,
    /// Tags ticked in "show only".
    pub only: BTreeSet<String>,
}

impl Default for Filter {
    /// Everything shown, except the two types Wallora cannot play.
    fn default() -> Self {
        Filter { sort: DEFAULT_SORT, off: ["Web", "Application"].iter().map(|t| t.to_string()).collect(), only: BTreeSet::new() }
    }
}

impl Filter {
    /// Reads the filter kept in the settings; anything unknown there is dropped.
    pub fn from_settings(cfg: &serde_json::Map<String, Value>) -> Self {
        let tags = |key: &str, mode: Mode| -> Option<BTreeSet<String>> {
            let known: BTreeSet<&str> = GROUPS.iter().filter(|g| g.mode == mode).flat_map(|g| g.tags()).collect();
            Some(cfg.get(key)?.as_array()?.iter().filter_map(Value::as_str).filter(|t| known.contains(t)).map(str::to_owned).collect())
        };
        let default = Filter::default();
        let sort = cfg.get("workshopsort").and_then(Value::as_str).and_then(|name| SORTS.iter().position(|s| sort_name(s) == name)).unwrap_or(default.sort);
        Filter { sort, off: tags("workshopoff", Mode::Shown).unwrap_or(default.off), only: tags("workshoponly", Mode::Only).unwrap_or(default.only) }
    }

    pub fn save(&self) {
        let mut cfg = settings::load();
        cfg.insert("workshopsort".into(), sort_name(&SORTS[self.sort.min(SORTS.len() - 1)]).into());
        cfg.insert("workshopoff".into(), json!(self.off));
        cfg.insert("workshoponly".into(), json!(self.only));
        settings::save(&cfg);
    }

    /// How many boxes differ from the defaults (the order is not a filter).
    pub fn changes(&self, safe: bool) -> usize {
        let default = Filter::default();
        self.off.symmetric_difference(&default.off)
            .filter(|t| !safe || !matches!(t.as_str(), "Everyone" | "Questionable" | "Mature")).count() + self.only.len()
    }

    /// How many tags of the group are ticked.
    pub fn ticked(&self, group: &Group) -> usize {
        match group.mode {
            Mode::Only => group.tags().filter(|t| self.only.contains(*t)).count(),
            Mode::Shown => group.tags().filter(|t| !self.off.contains(*t)).count(),
        }
    }

    pub fn is_ticked(&self, mode: Mode, tag: &str) -> bool {
        match mode {
            Mode::Only => self.only.contains(tag),
            Mode::Shown => !self.off.contains(tag),
        }
    }

    pub fn set(&mut self, mode: Mode, tag: &str, ticked: bool) {
        match (mode, ticked) {
            (Mode::Only, true) => self.only.insert(tag.to_owned()),
            (Mode::Only, false) => self.only.remove(tag),
            (Mode::Shown, true) => self.off.remove(tag),
            (Mode::Shown, false) => self.off.insert(tag.to_owned()),
        };
    }

    /// The arguments of `wallora-steam browse` for this filter. `hidden`: the age rating tags
    /// the library's own settings leave out, which win over the rating boxes.
    pub fn args(&self, text: &str, page: u32, hidden: &[&str]) -> Vec<String> {
        let (_, key, days) = SORTS[self.sort.min(SORTS.len() - 1)];
        let mut args = vec!["browse".to_owned(), key.to_owned(), page.max(1).to_string()];
        if days > 0 {
            args.push(format!("days={days}"));
        }
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            args.push(format!("text={text}"));
        }
        for group in &GROUPS {
            if group.key == RATING && !hidden.is_empty() {
                // Every wallpaper of the Workshop carries its author's age rating as a tag.
                let ticked: Vec<&str> = group.tags().filter(|t| !self.off.contains(*t) && !hidden.contains(t)).collect();
                match ticked.as_slice() {
                    [one] => args.push(format!("tag={one}")),
                    [] => args.push("tag=Everyone".to_owned()),
                    _ => args.extend(group.tags().filter(|t| self.off.contains(*t) || hidden.contains(t)).map(|t| format!("not={t}"))),
                }
                continue;
            }
            match group.mode {
                Mode::Only => args.extend(group.tags().filter(|t| self.only.contains(*t)).map(|t| format!("tag={t}"))),
                Mode::Shown => {
                    let ticked: Vec<&str> = group.tags().filter(|t| !self.off.contains(*t)).collect();
                    if ticked.len() == group.tags().count() {
                        continue;
                    }
                    // A single box ticked asks for that tag: a wallpaper that also carries
                    // another tag of the group is still listed.
                    match ticked.as_slice() {
                        [one] => args.push(format!("tag={one}")),
                        _ => args.extend(group.tags().filter(|t| self.off.contains(*t)).map(|t| format!("not={t}"))),
                    }
                }
            }
        }
        args
    }
}

/// The name an order is kept under in the settings.
fn sort_name(sort: &(&str, &str, u32)) -> String {
    if sort.2 > 0 { format!("{}:{}", sort.1, sort.2) } else { sort.1.to_owned() }
}

/// A box of the panel: its group's mode, its tag, the box itself.
type TagBox = (Mode, &'static str, gtk::CheckButton);

/// "Genre · 3 sur 25": the heading of a group.
fn groups(safe: bool) -> impl Iterator<Item = (usize, &'static Group)> {
    GROUPS.iter().enumerate().filter(move |(_, g)| !safe || g.key != RATING)
}

fn heading(group: &Group, filter: &Filter) -> String {
    let (ticked, all) = (filter.ticked(group), group.tags().count());
    match group.mode {
        Mode::Only if ticked == 0 => tr(group.title),
        Mode::Only => trf("{0} · {1}", &[&tr(group.title), &ticked.to_string()]),
        Mode::Shown if ticked == all => tr(group.title),
        Mode::Shown => trf("{0} · {1} sur {2}", &[&tr(group.title), &ticked.to_string(), &all.to_string()]),
    }
}

/// The filters panel. `changed` runs after the user ticks, unticks or resets (the filter is
/// already saved).
pub fn panel(filter: &Rc<RefCell<Filter>>, content: settings::Content, changed: impl Fn() + 'static) -> gtk::Widget {
    let hidden = content.hidden_tags();
    let changed: Rc<dyn Fn()> = Rc::new(changed);
    // Set while the boxes are being put in step with the filter: their signals then do nothing.
    let syncing = Rc::new(Cell::new(false));
    let boxes: Rc<RefCell<Vec<TagBox>>> = Rc::new(RefCell::new(Vec::new()));
    let headings: Rc<RefCell<Vec<(usize, gtk::Label)>>> = Rc::new(RefCell::new(Vec::new()));

    // Puts boxes and headings in step with the filter.
    let sync: Rc<dyn Fn()> = {
        let (filter, syncing, boxes, headings) = (filter.clone(), syncing.clone(), boxes.clone(), headings.clone());
        Rc::new(move || {
            syncing.set(true);
            let filter = filter.borrow();
            for (mode, tag, check) in boxes.borrow().iter() {
                check.set_active(filter.is_ticked(*mode, tag));
            }
            for (group, label) in headings.borrow().iter() {
                label.set_label(&heading(&GROUPS[*group], &filter));
            }
            syncing.set(false);
        })
    };
    // After a change made by the user: keep it, show it, list again.
    let apply: Rc<dyn Fn()> = {
        let (filter, sync, changed) = (filter.clone(), sync.clone(), changed.clone());
        Rc::new(move || {
            filter.borrow().save();
            sync();
            changed();
        })
    };

    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).margin_top(10).margin_bottom(16).margin_start(12).margin_end(10).build();
    let top = gtk::Box::builder().spacing(8).margin_bottom(4).build();
    top.append(&gtk::Label::builder().label(tr("Filtres")).xalign(0.0).hexpand(true).css_classes(["heading"]).build());
    let reset = gtk::Button::builder().label(tr("Réinitialiser")).css_classes(["flat", "caption"]).tooltip_text(tr("Revenir aux filtres de départ")).build();
    top.append(&reset);
    all.append(&top);
    {
        let (filter, apply) = (filter.clone(), apply.clone());
        reset.connect_clicked(move |_| {
            let sort = filter.borrow().sort;
            *filter.borrow_mut() = Filter { sort, ..Filter::default() };
            apply();
        });
    }

    for (index, group) in groups(content.safe) {
        let title = gtk::Label::builder().xalign(0.0).css_classes(["wallora-filter-title"]).build();
        headings.borrow_mut().push((index, title.clone()));
        let inside = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(0).margin_top(4).margin_bottom(8).margin_start(4).build();
        let expander = gtk::Expander::builder().label_widget(&title).expanded(group.open).child(&inside).css_classes(["wallora-filter-group"]).build();
        all.append(&expander);

        let rating = group.key == RATING;
        if rating && hidden.len() >= 2 {
            inside.append(&gtk::Label::builder().label(tr("Tout public seulement : le contenu sensible et mature est masqué (Réglages → Bibliothèque).")).xalign(0.0).wrap(true).max_width_chars(30).css_classes(["caption", "dim-label"]).build());
            continue;
        }
        if rating && hidden.contains(&"Mature") {
            inside.append(&gtk::Label::builder().label(tr("Le contenu mature est masqué (Réglages → Bibliothèque).")).xalign(0.0).wrap(true).max_width_chars(30).css_classes(["caption", "dim-label"]).build());
        }
        if rating && hidden.contains(&"Questionable") {
            inside.append(&gtk::Label::builder().label(tr("Le contenu sensible est masqué (Réglages → Bibliothèque).")).xalign(0.0).wrap(true).max_width_chars(30).css_classes(["caption", "dim-label"]).build());
        }
        let count = group.tags().count();
        if group.mode == Mode::Shown && count > 4 {
            // Long lists: everything or nothing in one click.
            let line = gtk::Box::builder().spacing(4).margin_bottom(2).build();
            for (text, ticked) in [("Tout cocher", true), ("Tout décocher", false)] {
                let button = gtk::Button::builder().label(tr(text)).css_classes(["flat", "caption"]).build();
                let (filter, apply) = (filter.clone(), apply.clone());
                button.connect_clicked(move |_| {
                    for tag in group.tags() {
                        filter.borrow_mut().set(group.mode, tag, ticked);
                    }
                    apply();
                });
                line.append(&button);
            }
            inside.append(&line);
        }
        for section in group.sections {
            if !section.title.is_empty() {
                inside.append(&gtk::Label::builder().label(tr(section.title)).xalign(0.0).margin_top(6).margin_bottom(2).css_classes(["caption", "dim-label"]).build());
            }
            // Short names side by side, the others one under the other.
            let columns = if count > 8 { 2 } else { 1 };
            let grid = gtk::Grid::builder().column_homogeneous(true).column_spacing(6).build();
            let tags: Vec<&(&'static str, &'static str)> = section.tags.iter().filter(|(tag, _)| !(rating && hidden.contains(tag))).collect();
            for (at, &&(tag, text)) in tags.iter().enumerate() {
                // A name too long for its column is cut with "…" (whole in its tooltip)
                // instead of going past the panel.
                let shown = tr(text);
                let name = gtk::Label::builder().label(&shown).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
                let check = gtk::CheckButton::builder().child(&name).tooltip_text(&shown).build();
                boxes.borrow_mut().push((group.mode, tag, check.clone()));
                let (filter, apply, syncing) = (filter.clone(), apply.clone(), syncing.clone());
                check.connect_toggled(move |check| {
                    if syncing.get() {
                        return;
                    }
                    filter.borrow_mut().set(group.mode, tag, check.is_active());
                    apply();
                });
                grid.attach(&check, (at % columns) as i32, (at / columns) as i32, 1, 1);
            }
            inside.append(&grid);
        }
    }
    sync();
    // A fixed width: the grid next to it keeps its columns whatever the panel holds.
    let fixed = adw::Clamp::builder().maximum_size(PANEL_W).tightening_threshold(PANEL_W).child(&all).build();
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).width_request(PANEL_W).hexpand(false).vexpand(true).css_classes(["wallora-filters"]).child(&fixed).build().upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn safe_filter_panel_omits_the_whole_rating_group_in_both_languages() {
        let mut filter = Filter::default();
        filter.off.insert("Everyone".into());
        assert_eq!(filter.changes(true), 0);
        let content = settings::Content { safe: true, ..Default::default() };
        assert!(filter.args("", 1, &content.hidden_tags()).contains(&"tag=Everyone".to_owned()));
        crate::i18n::both_languages(|| {
            for (_, group) in groups(true) {
                assert_ne!(group.key, RATING);
                assert!(settings::neutral(&heading(group, &filter)));
                for section in group.sections {
                    assert!(settings::neutral(&tr(section.title)));
                    for (_, text) in section.tags {
                        assert!(settings::neutral(&tr(text)), "{text}");
                    }
                }
            }
        });
    }

    #[test]
    fn what_is_asked_of_steam() {
        let filter = Filter::default();
        // The starting point: popular over the year, the two unplayable types left out.
        assert_eq!(filter.args("", 1, &[]), ["browse", "trend", "1", "days=365", "not=Web", "not=Application"]);
        // The library's "hide mature" setting wins over the rating boxes.
        assert_eq!(filter.args("", 1, &["Questionable", "Mature"]), ["browse", "trend", "1", "days=365", "not=Web", "not=Application", "tag=Everyone"]);
        // Only mature left out: « Sensible » is still listed.
        assert_eq!(filter.args("", 1, &["Mature"]), ["browse", "trend", "1", "days=365", "not=Web", "not=Application", "not=Mature"]);
        // Words are tidied; a page below 1 is the first one.
        let recent = Filter { sort: 4, ..Filter::default() };
        assert_eq!(recent.args("  night   city ", 0, &[]), ["browse", "recent", "1", "text=night city", "not=Web", "not=Application"]);
        // "Show only" requires; an unticked box excludes; a single ticked box of a group asks for it.
        let picky = Filter { sort: 1, only: tags(&["HDR", "Approved"]), off: tags(&["Web", "Application", "Video", "Mature", "Questionable"]) };
        assert_eq!(picky.args("", 3, &[]), ["browse", "trend", "3", "days=7", "tag=Approved", "tag=HDR", "tag=Scene", "tag=Everyone"]);
        let no_anime = Filter { off: tags(&["Web", "Application", "Anime", "Girls"]), ..Filter::default() };
        assert_eq!(no_anime.args("", 1, &[]), ["browse", "trend", "1", "days=365", "not=Web", "not=Application", "not=Anime", "not=Girls"]);
        // A sort index out of range does not panic.
        assert_eq!(Filter { sort: 99, ..Filter::default() }.args("", 1, &[])[1], "votes");
    }

    #[test]
    fn kept_in_the_settings() {
        let mut cfg = serde_json::Map::new();
        assert_eq!(Filter::from_settings(&cfg), Filter::default());
        cfg.insert("workshopsort".into(), "trend:30".into());
        // Unknown tags, and tags of the wrong kind of group, are dropped.
        cfg.insert("workshopoff".into(), json!(["Anime", "NotATag", "HDR", 4]));
        cfg.insert("workshoponly".into(), json!(["HDR", "Anime"]));
        let filter = Filter::from_settings(&cfg);
        assert_eq!((filter.sort, filter.off.clone(), filter.only.clone()), (2, tags(&["Anime"]), tags(&["HDR"])));
        assert_eq!(sort_name(&SORTS[filter.sort]), "trend:30");
        cfg.insert("workshopsort".into(), "best".into());
        assert_eq!(Filter::from_settings(&cfg).sort, DEFAULT_SORT);
    }

    #[test]
    fn counts_and_headings() {
        let mut filter = Filter::default();
        assert_eq!(filter.changes(false), 0);
        let genre = GROUPS.iter().find(|g| g.key == "genre").unwrap();
        let only = &GROUPS[0];
        assert_eq!((heading(genre, &filter), heading(only, &filter)), ("Genre".to_owned(), "Afficher seulement".to_owned()));
        filter.set(Mode::Shown, "Anime", false);
        filter.set(Mode::Only, "HDR", true);
        filter.set(Mode::Shown, "Web", true);
        assert_eq!(filter.changes(false), 3);
        assert_eq!((heading(genre, &filter), heading(only, &filter)), ("Genre · 24 sur 25".to_owned(), "Afficher seulement · 1".to_owned()));
        assert!(!filter.is_ticked(Mode::Shown, "Anime") && filter.is_ticked(Mode::Only, "HDR") && filter.is_ticked(Mode::Shown, "Web"));
        // Every tag is in one group only, and each sort has its own name in the settings.
        let all: Vec<&str> = GROUPS.iter().flat_map(|g| g.tags()).collect();
        assert_eq!(all.len(), all.iter().collect::<BTreeSet<_>>().len());
        assert_eq!(all.len(), 69);
        assert_eq!(SORTS.iter().map(sort_name).collect::<BTreeSet<_>>().len(), SORTS.len());
        assert_eq!((label("Sci-Fi"), label("Scene"), label("1920 x 1080"), label("Unknown")), (Some("Science-fiction"), Some("Scène"), None, None));
    }
}
