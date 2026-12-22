//! The programs Axentra Word starts while it runs.
//!
//! Each must come from a package the .deb depends on or recommends, so this list is what
//! packaging checks (`packaging/linux/test_package.py`). It is the app's own record: the
//! test below reads the app's code (test code left out, so test fixtures may start any
//! program they like) and fails when a program is started that is not listed, when a
//! program is started through a variable nobody has checked, or when a listed program is
//! no longer started.

/// A program the app starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Program {
    /// The name looked up in `PATH`.
    pub name: &'static str,
    /// What it is used for, and what happens without it.
    pub purpose: &'static str,
    /// The library that starts it, when the app's own code does not.
    pub via: Option<&'static str>,
}

/// Every program the app starts (not counting new windows, which are this program).
pub const RUNTIME_PROGRAMS: &[Program] = &[
    Program {
        name: "fc-list",
        purpose: "the font box's All Fonts list (without it: the fonts Axentra Word knows)",
        via: None,
    },
    Program {
        name: "gsettings",
        purpose: "the desktop's light or dark setting, read and watched (without it: light)",
        via: None,
    },
    Program {
        name: "gdbus",
        purpose: "the desktop portal's color-scheme (without it: gsettings, then light)",
        via: None,
    },
    Program {
        name: "lpstat",
        purpose: "the printers in the Print pane (without it: no printers listed)",
        via: None,
    },
    Program {
        name: "lp",
        purpose: "printing (without it: Print reports that printing is unavailable)",
        via: None,
    },
    Program {
        name: "xdg-open",
        purpose: "opening links and the containing folder",
        via: None,
    },
    Program {
        name: "zenity",
        purpose: "the Open and Save As chooser when no desktop portal answers",
        via: Some("rfd"),
    },
];

/// Whether `name` is a program the app starts.
pub fn is_runtime_program(name: &str) -> bool {
    RUNTIME_PROGRAMS.iter().any(|p| p.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Places that start a program named by a variable, checked by hand: (file, the
    /// argument of `Command::new`, why it is covered).
    const CHECKED_DYNAMIC: &[(&str, &str, &str)] = &[
        (
            "desktop.rs",
            "cmd",
            "desktop::run / run_with_timeout(cmd, ...): every caller is scanned for its literal program",
        ),
        (
            "desktop.rs",
            "exe",
            "spawn_window: a new Axentra Word window (this program itself)",
        ),
    ];

    /// The argument of the call whose `(` is at `open`: up to the matching `)`.
    fn argument(code: &str, open: usize) -> &str {
        let mut depth = 0;
        for (i, c) in code[open..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return &code[open + 1..open + i];
                    }
                }
                _ => {}
            }
        }
        &code[open + 1..]
    }

    /// The first argument when it is a string literal.
    fn literal(arg: &str) -> Option<&str> {
        arg.trim_start().strip_prefix('"')?.split('"').next()
    }

    struct Found {
        programs: Vec<(String, String)>,
        unchecked: Vec<String>,
    }

    /// Programs started by the app's code: `Command::new(...)` anywhere, and calls of
    /// `desktop::run(...)` (bare `run(` inside desktop.rs) and `run_with_timeout(...)`.
    fn scan() -> Found {
        let mut found = Found {
            programs: Vec::new(),
            unchecked: Vec::new(),
        };
        for (path, code) in crate::test_support::app_sources_without_tests(true) {
            let file = path.file_name().unwrap().to_string_lossy().into_owned();
            let rel = path.display().to_string();
            let mut calls: Vec<usize> = code
                .match_indices("Command::new(")
                .map(|(at, m)| at + m.len() - 1)
                .collect();
            calls.extend(
                code.match_indices("desktop::run(")
                    .map(|(at, m)| at + m.len() - 1),
            );
            // `run_with_timeout(program, ...)`, bare or as `desktop::run_with_timeout(`
            // (not its definition).
            calls.extend(
                code.match_indices("run_with_timeout(")
                    .filter(|(at, _)| {
                        let before = code[..*at].trim_end_matches("desktop::").trim_end();
                        !before.ends_with("fn")
                    })
                    .map(|(at, m)| at + m.len() - 1),
            );
            if file == "desktop.rs" {
                calls.extend(code.match_indices("run(").filter_map(|(at, _)| {
                    let before = code[..at].trim_end();
                    let word = code[..at].chars().next_back();
                    let is_call = !word.is_some_and(|c| c.is_alphanumeric() || c == '_')
                        && !before.ends_with("fn")
                        && !before.ends_with('.')
                        && !before.ends_with("::");
                    is_call.then_some(at + 3)
                }));
            }
            for open in calls {
                let arg = argument(&code, open);
                let line = code[..open].lines().count();
                match literal(arg) {
                    Some(name) => found
                        .programs
                        .push((name.to_owned(), format!("{rel}:{line}"))),
                    None => {
                        let expr = arg.split(',').next().unwrap_or("").trim();
                        let checked = CHECKED_DYNAMIC
                            .iter()
                            .any(|(f, e, _)| *f == file && *e == expr);
                        if !checked {
                            found
                                .unchecked
                                .push(format!("{rel}:{line}: {}", arg.trim()));
                        }
                    }
                }
            }
        }
        found
    }

    /// The programs the app starts are all listed, and every listed one is still
    /// started. Before this list, packaging found the programs with a regex over every
    /// source line, test code included, so test fixtures hid their program names, and a
    /// program started through a variable went unseen.
    #[test]
    fn every_program_the_app_starts_is_listed() {
        let found = scan();
        assert!(
            found.unchecked.is_empty(),
            "a program started through a variable: check where it comes from and add it to \
             CHECKED_DYNAMIC (and its program to RUNTIME_PROGRAMS):\n{}",
            found.unchecked.join("\n")
        );
        let unlisted: Vec<String> = found
            .programs
            .iter()
            .filter(|(name, _)| !is_runtime_program(name))
            .map(|(name, at)| format!("{at}: {name}"))
            .collect();
        assert!(
            unlisted.is_empty(),
            "add these to RUNTIME_PROGRAMS (and their packages to Depends or Recommends):\n{}",
            unlisted.join("\n")
        );
        for p in RUNTIME_PROGRAMS {
            match p.via {
                None => assert!(
                    found.programs.iter().any(|(name, _)| name == p.name),
                    "{} is listed but no longer started: remove it",
                    p.name
                ),
                Some(lib) => assert!(
                    include_str!("../Cargo.toml").contains(&format!("\n{lib} = ")),
                    "{} is started by {lib}, which is no longer a dependency",
                    p.name
                ),
            }
        }
        // The fallback chooser's name is also what session_end looks for to end it.
        assert!(is_runtime_program(crate::session_end::FILE_CHOOSER));
    }

    /// Test fixtures name their programs plainly; the scan does not count them.
    #[test]
    fn test_fixtures_are_not_programs_the_app_starts() {
        let found = scan();
        for fixture in ["dbus-daemon", "sleep"] {
            assert!(
                !found.programs.iter().any(|(n, _)| n == fixture),
                "{fixture} is only started by tests"
            );
        }
        let session_end = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/session_end.rs"),
        )
        .unwrap();
        assert!(session_end.contains("Command::new(\"dbus-daemon\")"));
    }
}
