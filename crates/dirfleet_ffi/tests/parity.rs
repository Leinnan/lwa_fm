//! The parity ledger (`docs/crux-migration/parity.toml`) checked against the
//! code, so it can't drift into wishful thinking: every test it names must
//! exist, every feature marked done must name a core test and a Swift test,
//! and every core event must belong to some feature. The native Windows shell
//! has a status of its own per feature (`windows`), and the unit tests it
//! names must exist too. So does the egui app for the features it never had
//! (`egui`, on entries without an `egui_ref`).
//!
//! A feature the egui app had is on the core (`egui_on_core`) only when an
//! egui test drives it through the core and its old egui code is gone:
//! `egui_removed` names that code (a file, or `file::Symbol`), and the check
//! fails while any of it is still there.
//!
//! `just parity` runs it and prints how far the Mac and Windows apps have come.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use dirfleet_core::app::Event;
use facet::{Facet, Shape, Type, UserType};
use serde::Deserialize;

#[derive(Deserialize)]
struct Ledger {
    feature: Vec<Feature>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Feature {
    id: String,
    area: u32,
    #[allow(dead_code, reason = "for people reading the ledger")]
    summary: String,
    #[serde(default)]
    egui_ref: String,
    status: Status,
    na_mac: Option<String>,
    #[serde(default)]
    egui_on_core: bool,
    /// The egui app's status, for a feature it never had (no `egui_ref`).
    egui: Option<Status>,
    na_egui: Option<String>,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default)]
    core_test: Vec<String>,
    #[serde(default)]
    egui_test: Vec<String>,
    /// The egui code this feature replaced: a path that must not exist, or
    /// `path::Symbol`, a name that must no longer appear in that file.
    #[serde(default)]
    egui_removed: Vec<String>,
    #[serde(default)]
    swift_test: Vec<String>,
    #[serde(default = "open")]
    windows: Status,
    na_windows: Option<String>,
    #[serde(default)]
    windows_test: Vec<String>,
    #[allow(dead_code, reason = "for people reading the ledger")]
    notes: Option<String>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(rename_all = "lowercase")]
enum Status {
    Open,
    Done,
    Na,
}

/// The ledger's areas: 1–23 are `parity.md`'s, taken from the egui app; the
/// rest hold features that app never had (24 Archives, 25 Remote locations,
/// 26 Results, 27 Tags).
const AREAS: std::ops::RangeInclusive<u32> = 1..=27;

/// The Windows shell's status where the ledger does not say.
const fn open() -> Status {
    Status::Open
}

/// The enums whose every variant must belong to a feature, with the ledger
/// field that lists them. Add the core's modal and keymap command enums
/// here (with `modals` and `commands` fields on `Feature`) once they exist.
fn covered_enums() -> Vec<(&'static str, &'static Shape)> {
    vec![("events", Event::SHAPE)]
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn ledger() -> Ledger {
    let path = repo().join("docs/crux-migration/parity.toml");
    let text = std::fs::read_to_string(&path).expect("read the parity ledger");
    toml::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The variants of `shape`, leaving out internal ones (`#[facet(skip)]`).
fn variants(shape: &Shape) -> Vec<&'static str> {
    let Type::User(UserType::Enum(kind)) = shape.ty else {
        panic!("{} is not an enum", shape.type_identifier);
    };
    kind.variants
        .iter()
        .filter(|variant| !variant.has_builtin_attr("skip"))
        .map(|variant| variant.name)
        .collect()
}

/// Every file under `dir` with extension `ext`, skipping build output.
fn files(dir: &Path, ext: &str, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if matches!(
            name.to_str(),
            Some("target" | "build" | "generated" | "vendor" | ".git")
        ) {
            continue;
        }
        if path.is_dir() {
            files(&path, ext, found);
        } else if path.extension().is_some_and(|e| e == ext) {
            found.push(path);
        }
    }
}

/// Names of Rust functions marked `#[test]` (other attributes may sit between).
fn rust_tests() -> BTreeSet<String> {
    let mut sources = Vec::new();
    for dir in ["src", "crates", "tests", "examples", "windows"] {
        files(&repo().join(dir), "rs", &mut sources);
    }
    let mut names = BTreeSet::new();
    for path in sources {
        let text = std::fs::read_to_string(&path).expect("read a Rust source");
        let mut after_test = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with("#[test]") {
                after_test = true;
            } else if after_test && line.starts_with("#[") {
                // `#[ignore = …]` and the like.
            } else if after_test {
                if let Some(name) = function_name(line, "fn ") {
                    names.insert(name);
                }
                after_test = false;
            }
        }
    }
    names
}

/// Names of `XCTest` methods (`func test…`).
fn swift_tests() -> BTreeSet<String> {
    let mut sources = Vec::new();
    files(&repo().join("apple"), "swift", &mut sources);
    sources
        .iter()
        .flat_map(|path| {
            let text = std::fs::read_to_string(path).expect("read a Swift source");
            text.lines()
                .filter_map(|line| function_name(line.trim(), "func "))
                .filter(|name| name.starts_with("test"))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The identifier after `keyword` in `line`, which may start with modifiers.
fn function_name(line: &str, keyword: &str) -> Option<String> {
    let start = line.find(keyword)? + keyword.len();
    let name: String = line[start..]
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    (!name.is_empty()).then_some(name)
}

/// Whether the egui code `removed` names (`path` or `path::Symbol`) still
/// exists. A symbol counts as present when it appears as a whole word.
fn still_there(removed: &str) -> bool {
    let (path, symbol) = match removed.split_once("::") {
        Some((path, symbol)) => (path, Some(symbol)),
        None => (removed, None),
    };
    let path = repo().join(path);
    let Some(symbol) = symbol else {
        return path.exists();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return false;
    };
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(symbol).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + symbol.len()..].chars().next();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

/// What is wrong with the egui side of feature `f`.
fn egui_problems(f: &Feature, problems: &mut Vec<String>) {
    let id = &f.id;
    if f.egui_on_core && f.core_test.is_empty() {
        problems.push(format!("{id}: egui_on_core needs a core_test"));
    }
    if f.egui_on_core && !f.egui_ref.is_empty() && f.egui_test.is_empty() {
        problems.push(format!(
            "{id}: egui_on_core needs an egui_test that drives it through the core"
        ));
    }
    for removed in &f.egui_removed {
        if still_there(removed) {
            problems.push(format!(
                "{id}: egui_removed names {removed}, which is still there"
            ));
        }
    }
    match (f.egui_ref.is_empty(), f.egui, &f.na_egui) {
        (true, None, _) => problems.push(format!(
            "{id}: without an egui_ref, `egui` must say \"open\", \"done\" or \"na\""
        )),
        (false, Some(_), _) => problems.push(format!(
            "{id}: `egui` is for features the egui app never had; this one has an egui_ref"
        )),
        (_, Some(Status::Na), None) => {
            problems.push(format!("{id}: egui \"na\" needs na_egui saying why"));
        }
        (_, Some(Status::Open | Status::Done) | None, Some(_)) => {
            problems.push(format!("{id}: na_egui is only for egui \"na\""));
        }
        (_, Some(Status::Done), _) if !f.egui_on_core || f.egui_test.is_empty() => {
            problems.push(format!(
                "{id}: egui \"done\" needs egui_on_core and an egui_test"
            ));
        }
        _ => {}
    }
}

/// Everything wrong with `ledger`, given the tests that exist.
fn problems(ledger: &Ledger, rust: &BTreeSet<String>, swift: &BTreeSet<String>) -> Vec<String> {
    let mut problems = Vec::new();
    let mut ids = BTreeSet::new();
    let mut named: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for f in &ledger.feature {
        let id = &f.id;
        if !ids.insert(id.as_str()) {
            problems.push(format!("{id}: listed twice"));
        }
        if !AREAS.contains(&f.area) {
            problems.push(format!(
                "{id}: area {} is not one of the ledger's {}–{}",
                f.area,
                AREAS.start(),
                AREAS.end()
            ));
        }
        match (f.status, &f.na_mac) {
            (Status::Na, None) => problems.push(format!("{id}: \"na\" needs na_mac saying why")),
            (Status::Open | Status::Done, Some(_)) => {
                problems.push(format!("{id}: na_mac is only for \"na\" entries"));
            }
            _ => {}
        }
        if f.status == Status::Done && (f.core_test.is_empty() || f.swift_test.is_empty()) {
            problems.push(format!("{id}: \"done\" needs a core_test and a swift_test"));
        }
        egui_problems(f, &mut problems);
        match (f.windows, &f.na_windows) {
            (Status::Na, None) => {
                problems.push(format!("{id}: windows \"na\" needs na_windows saying why"));
            }
            (Status::Open | Status::Done, Some(_)) => {
                problems.push(format!("{id}: na_windows is only for windows \"na\""));
            }
            _ => {}
        }
        for test in f
            .core_test
            .iter()
            .chain(&f.egui_test)
            .chain(&f.windows_test)
        {
            if !rust.contains(test) {
                problems.push(format!("{id}: no Rust test named {test}"));
            }
        }
        for test in &f.swift_test {
            if !swift.contains(test) {
                problems.push(format!("{id}: no Swift test named {test}"));
            }
        }
        named
            .entry("events")
            .or_default()
            .extend(f.events.iter().map(String::as_str));
    }
    for (field, shape) in covered_enums() {
        let variants = variants(shape);
        let listed = named.remove(field).unwrap_or_default();
        for variant in &variants {
            if !listed.contains(variant) {
                problems.push(format!(
                    "{}::{variant} belongs to no feature: add it to the `{field}` of one",
                    shape.type_identifier
                ));
            }
        }
        for name in listed {
            if !variants.contains(&name) {
                problems.push(format!(
                    "`{field}` names {name}, which {} doesn't have",
                    shape.type_identifier
                ));
            }
        }
    }
    problems
}

#[test]
fn the_parity_ledger_matches_the_code() {
    let ledger = ledger();
    let problems = problems(&ledger, &rust_tests(), &swift_tests());
    assert!(
        problems.is_empty(),
        "docs/crux-migration/parity.toml is out of date:\n  {}",
        problems.join("\n  ")
    );

    let count = |status| ledger.feature.iter().filter(|f| f.status == status).count();
    let wanted = ledger.feature.len() - count(Status::Na);
    let on_core = ledger.feature.iter().filter(|f| f.egui_on_core).count();
    eprintln!(
        "parity: the Mac app has {} of {wanted} features ({} open, {} not wanted on the Mac); \
         the egui app uses the core for {on_core}",
        count(Status::Done),
        count(Status::Open),
        count(Status::Na),
    );
    let mut by_area: BTreeMap<u32, (usize, usize)> = BTreeMap::new();
    for f in ledger.feature.iter().filter(|f| !f.egui_ref.is_empty()) {
        let counts = by_area.entry(f.area).or_default();
        counts.0 += usize::from(f.egui_on_core);
        counts.1 += 1;
    }
    let areas: Vec<String> = by_area
        .iter()
        .map(|(area, (on_core, all))| format!("{area}: {on_core}/{all}"))
        .collect();
    eprintln!(
        "parity: egui features on the core, by area: {}",
        areas.join(", ")
    );
    let windows = |status| {
        ledger
            .feature
            .iter()
            .filter(|f| f.windows == status)
            .count()
    };
    let new = |status| {
        ledger
            .feature
            .iter()
            .filter(|f| f.egui == Some(status))
            .count()
    };
    eprintln!(
        "parity: of the {} features the egui app never had, it has {} ({} open, {} not wanted)",
        new(Status::Open) + new(Status::Done) + new(Status::Na),
        new(Status::Done),
        new(Status::Open),
        new(Status::Na),
    );
    eprintln!(
        "parity: the Windows app has {} of {} features ({} open, {} not wanted on Windows)",
        windows(Status::Done),
        ledger.feature.len() - windows(Status::Na),
        windows(Status::Open),
        windows(Status::Na),
    );
}

#[test]
fn the_check_catches_a_missing_test_and_an_uncovered_event() {
    let mut ledger = ledger();
    let rust = rust_tests();
    let swift = swift_tests();
    let navigate = ledger
        .feature
        .iter_mut()
        .find(|f| f.events.iter().any(|e| e == "Navigate"))
        .expect("some feature introduced Navigate");
    navigate.events.retain(|e| e != "Navigate");
    navigate.swift_test.push("testThatDoesNotExist".into());
    navigate
        .windows_test
        .push("a_windows_test_that_does_not_exist".into());
    navigate.na_windows = Some("a reason without the status".into());
    let new = ledger
        .feature
        .iter_mut()
        .find(|f| f.egui_ref.is_empty())
        .expect("some feature the egui app never had");
    new.egui = None;
    let new_id = new.id.clone();
    let old = ledger
        .feature
        .iter_mut()
        .find(|f| !f.egui_ref.is_empty() && !f.egui_on_core && !f.core_test.is_empty())
        .expect("some egui feature not yet on the core");
    old.egui_on_core = true;
    old.egui_test.clear();
    old.egui_removed = vec![
        "src/main.rs".into(),
        "src/main.rs::fn_that_is_not_there".into(),
    ];
    let old_id = old.id.clone();
    let problems = problems(&ledger, &rust, &swift);
    assert!(
        problems
            .iter()
            .any(|p| p.starts_with(&format!("{old_id}: egui_on_core needs an egui_test"))),
        "{problems:?}"
    );
    assert!(
        problems.iter().any(
            |p| *p == format!("{old_id}: egui_removed names src/main.rs, which is still there")
        ),
        "{problems:?}"
    );
    assert!(
        !problems.iter().any(|p| p.contains("fn_that_is_not_there")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.contains("Event::Navigate belongs to no feature")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.contains("no Swift test named testThatDoesNotExist")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.contains("no Rust test named a_windows_test_that_does_not_exist")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.contains("na_windows is only for windows")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.starts_with(&format!("{new_id}: without an egui_ref"))),
        "{problems:?}"
    );
}
