//! The programs that draw wallpapers, as one: `wallora-view`, `wallora-wayland`, `wallora-play`,
//! `wallora-report` and `wallora-snapshot` are links to this program, which runs the one it is
//! called as. Their sources are their own crates' (built there too, as separate programs, for
//! development); here each is a module.

#[path = "../../wallora-view/src/main.rs"]
mod view;
#[path = "../../wallora-wayland/src/main.rs"]
mod wayland;
#[path = "../../wallora-render/src/bin/wallora-play.rs"]
mod play;
#[path = "../../wallora-report/src/bin/wallora-report.rs"]
mod report;
#[path = "../../wallora-report/src/bin/wallora-snapshot.rs"]
mod snapshot;

/// The programs, by the name they are called as.
const PROGRAMS: &[(&str, fn())] = &[
    ("wallora-view", view::main),
    ("wallora-wayland", wayland::main),
    ("wallora-play", play::main),
    ("wallora-report", report::main),
    ("wallora-snapshot", snapshot::main),
];

/// The program called: the name of the link it was run through (its first argument). The
/// programs read their own arguments, so the choice cannot be an argument.
fn chosen(arg0: &str) -> Option<fn()> {
    let called = arg0.rsplit('/').next().unwrap_or(arg0);
    PROGRAMS.iter().find(|(n, _)| *n == called).map(|(_, f)| *f)
}

fn main() {
    let arg0 = std::env::args().next().unwrap_or_default();
    let Some(program) = chosen(&arg0) else {
        let names: Vec<&str> = PROGRAMS.iter().map(|(n, _)| *n).collect();
        eprintln!("wallora-engine: run it through a link named {}", names.join(", "));
        std::process::exit(2);
    };
    program();
}

#[cfg(test)]
mod engine_tests {
    use super::*;

    fn index(arg0: &str) -> Option<usize> {
        let f = chosen(arg0)?;
        PROGRAMS.iter().position(|(_, g)| std::ptr::fn_addr_eq(*g, f))
    }

    #[test]
    fn the_program_is_the_name_it_is_called_as() {
        assert_eq!(index("/opt/wallora/bin/wallora-view"), Some(0));
        assert_eq!(index("wallora-wayland"), Some(1));
        assert_eq!(index("/tmp/.mount_x/usr/bin/wallora-play"), Some(2));
        assert_eq!(index("wallora-report"), Some(3));
        assert_eq!(index("/tmp/.mount_x/usr/bin/wallora-snapshot"), Some(4));
        assert_eq!(index("wallora-engine"), None);
        assert_eq!(index("/usr/bin/wallora-view-old"), None);
    }
}
