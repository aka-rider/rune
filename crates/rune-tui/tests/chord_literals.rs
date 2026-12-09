//! Every chord shown to the user is read from a binding table. A key
//! chord spelled by hand in a message rots the day its binding moves, so
//! production source may not contain one: no modifier glyph (⌘ ⌃ ⇧ ⌥) and
//! no `^X` control-key spelling and no bare `Esc` inside user-facing text.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

const MODIFIER_GLYPHS: [&str; 4] = ["\u{2318}", "\u{2303}", "\u{21e7}", "\u{2325}"];
const MODIFIER_ESCAPES: [&str; 4] = ["\\u{2318}", "\\u{2303}", "\\u{21e7}", "\\u{2325}"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("source directory is readable") {
        let path = entry.expect("directory entry is readable").path();
        if is_test_name(&path) {
            continue;
        }
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn is_test_name(path: &Path) -> bool {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| stem.contains("tests") || stem.contains("test_"))
}

fn production_lines(text: &str) -> Vec<(usize, &str)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut kept = Vec::new();
    let mut idx = 0;
    while let Some(&line) = lines.get(idx) {
        let opens_inline_test_mod = line.trim() == "#[cfg(test)]"
            && lines.get(idx + 1..).is_some_and(|rest| {
                rest.iter()
                    .find(|l| !l.trim_start().starts_with("#["))
                    .is_some_and(|l| l.starts_with("mod ") && l.trim_end().ends_with('{'))
            });
        if opens_inline_test_mod {
            while lines.get(idx).is_some_and(|l| *l != "}") {
                idx += 1;
            }
        } else if !line.trim_start().starts_with("//") {
            kept.push((idx + 1, line.split(" // ").next().unwrap_or(line)));
        }
        idx += 1;
    }
    kept
}

fn spells_the_escape_key(line: &str) -> bool {
    line.match_indices("Esc").any(|(at, word)| {
        let before = line.get(..at).and_then(|head| head.chars().next_back());
        let after = line
            .get(at + word.len()..)
            .and_then(|tail| tail.chars().next());
        ![before, after]
            .into_iter()
            .flatten()
            .any(|c| c.is_alphanumeric() || c == '_')
    })
}

fn spells_a_chord(line: &str) -> bool {
    if spells_the_escape_key(line) {
        return true;
    }
    if MODIFIER_GLYPHS
        .iter()
        .chain(&MODIFIER_ESCAPES)
        .any(|glyph| line.contains(glyph))
    {
        return true;
    }
    line.as_bytes()
        .windows(2)
        .any(|pair| matches!(pair, [b'^', next] if next.is_ascii_uppercase()))
}

#[test]
fn production_source_spells_no_chord_by_hand() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(!files.is_empty(), "the scan found no source files");

    let mut offenders = Vec::new();
    for file in files {
        if file.file_name().is_some_and(|name| name == "binding.rs") {
            continue;
        }
        let text = fs::read_to_string(&file).expect("source file is readable");
        for (line_no, line) in production_lines(&text) {
            if spells_a_chord(line) {
                offenders.push(format!(
                    "{}:{line_no}: {}",
                    file.strip_prefix(&src).unwrap_or(&file).display(),
                    line.trim()
                ));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "chords spelled by hand; derive them from the binding table:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn the_scanner_recognises_each_spelling_it_forbids() {
    assert!(spells_a_chord("\"press \u{2318}S\""));
    assert!(spells_a_chord("\"press \\u{21e7}\\u{2318}Y\""));
    assert!(spells_a_chord("\"^M to merge\""));
    assert!(spells_a_chord("\"all done \u{2014} Esc closes\""));
    assert!(!spells_a_chord("KeyCode::Escape => close()"));
    assert!(!spells_a_chord("let escaped = Escalate;"));
    assert!(!spells_a_chord("\"press {save_key}\""));
    assert!(!spells_a_chord("let mask = a ^ b;"));
}
