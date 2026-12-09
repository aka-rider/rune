use std::path::Path;

use rune_vfs::{Mem, VfsTestExt};

const SIBLINGS: &[(&str, &str)] = &[
    (
        "ideas.md",
        "# Ideas\n\nAnother note on the tea hat.\nthe tone\n",
    ),
    ("todo.md", "- [ ] tea at one\n- [ ] the hat\n"),
    ("sub/deep.md", "Nested note about another tea.\n"),
];

pub(super) fn seed_project(mem: &Mem, doc_path: &Path, content: &str) -> Result<(), String> {
    let dir = doc_path.parent().unwrap_or_else(|| Path::new("/"));
    let siblings = SIBLINGS
        .iter()
        .map(|(name, text)| (dir.join(name), text.as_bytes().to_vec()));
    let document = (
        doc_path.to_path_buf(),
        rune_core::codec::encode(content).into_owned(),
    );
    for (path, bytes) in siblings.chain([document]) {
        mem.save_atomic(&path, &bytes)
            .map_err(|e| format!("seed {}: {e}", path.display()))?;
    }
    Ok(())
}
