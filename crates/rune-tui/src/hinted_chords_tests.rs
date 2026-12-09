#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::collections::BTreeSet;
use std::fmt::Debug;
use std::path::Path;

use crate::binding::Binding;
use crate::diff_view::keys::DIFF_BINDINGS;
use crate::find::bindings::{FIND_BINDINGS, chip_command};
use crate::global::GLOBAL_BINDINGS;
use crate::keymap::editor_bindings::EDITOR_BINDINGS;

const CHORD_CALLS: [&str; 2] = ["label_for", "hint_for"];
const HINT_ROW_CALLS: [&str; 4] = ["row", "row_as", "global_row", "global_row_as"];

fn variant_name(cmd: &impl Debug) -> String {
    let full = format!("{cmd:?}");
    full.split('(').next().unwrap_or_default().to_string()
}

fn rows<C: Copy + Debug>(table: &[Binding<C>]) -> Vec<(String, bool)> {
    table
        .iter()
        .map(|binding| (variant_name(&binding.cmd), !binding.secondary))
        .collect()
}

fn tables() -> [(&'static str, Vec<(String, bool)>); 4] {
    [
        ("GlobalCommand", rows(GLOBAL_BINDINGS)),
        ("FindCommand", rows(FIND_BINDINGS)),
        ("DiffCommand", rows(DIFF_BINDINGS)),
        ("Command", rows(EDITOR_BINDINGS)),
    ]
}

fn production_sources(dir: &Path, out: &mut Vec<(String, String)>) {
    let entries = std::fs::read_dir(dir).expect("source directory is readable");
    for entry in entries {
        let path = entry.expect("directory entry is readable").path();
        if path.is_dir() {
            production_sources(&path, out);
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.ends_with(".rs") || name.ends_with("tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("source file is readable");
        let production = text.split("#[cfg(test)]").next().unwrap_or_default();
        out.push((name.to_string(), production.to_string()));
    }
}

fn aliases_of(source: &str, call: &str) -> Vec<String> {
    let import = format!("{call} as ");
    source
        .match_indices(&import)
        .map(|(at, _)| {
            source[at + import.len()..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect()
        })
        .collect()
}

fn hinted_in(file: &str, source: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let row_calls: &[&str] = if file == "hints.rs" {
        &HINT_ROW_CALLS
    } else {
        &[]
    };
    let aliases: Vec<String> = CHORD_CALLS
        .iter()
        .flat_map(|call| aliases_of(source, call))
        .collect();
    let calls = CHORD_CALLS
        .iter()
        .copied()
        .chain(row_calls.iter().copied())
        .chain(aliases.iter().map(String::as_str));
    for call in calls {
        let head = format!("{call}(");
        for (at, _) in source.match_indices(&head) {
            let before = source[..at].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_')
                || source[..at].ends_with("fn ")
            {
                continue;
            }
            let rest = &source[at + head.len()..];
            let arg = rest.split([',', ')']).next().unwrap_or_default().trim();
            let segments: Vec<&str> = arg.split("::").collect();
            if let [.., ty, variant] = segments.as_slice()
                && ty.ends_with("Command")
                && variant.chars().all(|c| c.is_alphanumeric() || c == '_')
            {
                found.push(((*ty).to_string(), (*variant).to_string()));
            }
        }
    }
    found
}

fn assert_named(chord: String, what: &str) {
    assert!(
        !chord.is_empty(),
        "{what} is hinted but has no primary chord"
    );
}

#[test]
fn every_command_a_hint_or_message_names_has_a_primary_chord() {
    let mut sources = Vec::new();
    production_sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut sources,
    );
    let hinted: BTreeSet<(String, String)> = sources
        .iter()
        .flat_map(|(file, text)| hinted_in(file, text))
        .collect();
    assert!(
        !hinted.is_empty(),
        "the source scan found no hinted command"
    );
    let tables = tables();
    for (ty, variant) in &hinted {
        let table = tables.iter().find(|(name, _)| name == ty);
        assert!(
            table.is_some(),
            "{ty}::{variant} is hinted but {ty} has no binding table registered here"
        );
        let rows = table.map_or(&[][..], |(_, rows)| rows.as_slice());
        assert!(
            rows.iter()
                .any(|(name, primary)| name == variant && *primary),
            "{ty}::{variant} is hinted but its table has no primary chord for it"
        );
    }
}

#[test]
fn every_find_chip_maps_to_a_command_with_a_primary_chord() {
    use crate::find::ChipKind;
    for kind in [
        ChipKind::ThisFile,
        ChipKind::Case,
        ChipKind::Word,
        ChipKind::Regex,
        ChipKind::HistoryScope,
        ChipKind::ReplaceOne,
        ChipKind::ReplaceAll,
    ] {
        let chip = chip_command(kind);
        assert_named(crate::find::bindings::label_for(chip), &format!("{kind:?}"));
    }
}
