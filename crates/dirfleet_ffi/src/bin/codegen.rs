//! Writes the Swift types of the core's events and view model, and of the
//! effects shells handle (`dirfleet_ffi::Effect`, not the app's full list).
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use clap::Parser;
use crux_core::type_generation::facet::{Config, Export as _, TypeRegistry};
use dirfleet_core::app::{Event, ViewModel};

#[derive(Parser)]
struct Args {
    #[arg(short, long)]
    output_dir: PathBuf,
}

/// Swift keywords the generator writes as they are: a field or variant of
/// a core type named like one makes Swift that doesn't compile.
const SWIFT_KEYWORDS: &[&str] = &[
    "associatedtype",
    "case",
    "class",
    "default",
    "defer",
    "deinit",
    "do",
    "else",
    "enum",
    "extension",
    "fallthrough",
    "for",
    "func",
    "guard",
    "if",
    "import",
    "in",
    "init",
    "inout",
    "internal",
    "is",
    "let",
    "operator",
    "private",
    "protocol",
    "public",
    "repeat",
    "return",
    "self",
    "static",
    "struct",
    "subscript",
    "super",
    "switch",
    "throw",
    "throws",
    "try",
    "typealias",
    "var",
    "where",
    "while",
];

/// The declared fields (`public var x:`) and enum cases (`case x`) named
/// like a Swift keyword, as `line: name`.
fn keyword_names(swift: &str) -> Vec<String> {
    swift
        .lines()
        .enumerate()
        .filter_map(|(number, line)| {
            let line = line.trim_start();
            let name = line
                .strip_prefix("public var ")
                .and_then(|rest| rest.split(':').next())
                .or_else(|| {
                    line.strip_prefix("case ")
                        .and_then(|rest| rest.split(['(', ' ', ',']).next())
                })?;
            SWIFT_KEYWORDS
                .contains(&name)
                .then(|| format!("{}: {name}", number + 1))
        })
        .collect()
}

fn check_names(file: &Path) -> Result<()> {
    let found = keyword_names(&std::fs::read_to_string(file)?);
    if !found.is_empty() {
        bail!(
            "{} declares Swift keywords, so it won't compile; rename these in the core:\n  {}",
            file.display(),
            found.join("\n  ")
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    pretty_env_logger::init();
    let args = Args::parse();
    let mut registry = TypeRegistry::new();
    dirfleet_ffi::Effect::register_types(&mut registry)?;
    let registry = registry
        .register_type::<Event>()?
        .register_type::<ViewModel>()?
        .build()?;
    registry.swift(&Config::builder("App", &args.output_dir).build())?;
    check_names(&args.output_dir.join("App/Sources/App/App.swift"))
}

#[cfg(test)]
mod tests {
    use super::keyword_names;

    #[test]
    fn swift_keywords_are_found_as_fields_and_cases_only() {
        let swift = "    public var case: BatchCase\n    public var trim: Bool\n    case extension\n    case name\n        case .default:\n    case done(String)\n";
        assert_eq!(keyword_names(swift), ["1: case", "3: extension"]);
    }
}
