//! Embeds the bundled language packs into the helper, so its few messages (the restore program's questions) are in
//! the owner's language without reading the install's files.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    out.extend(entries.into_iter().filter(|p| p.is_file()));
}

fn main() {
    let dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default())
        .join("..")
        .join("..")
        .join("ui")
        .join("locales");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut packs = Vec::new();
    files(&dir, &mut packs);
    let mut code = String::from(
        "/// The bundled language packs: tag and JSON text.\npub static LOCALES: &[(&str, &str)] = &[\n",
    );
    for p in packs
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
    {
        let tag = p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let _ = writeln!(
            code,
            "    ({tag:?}, include_str!({:?})),",
            p.display().to_string()
        );
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default()).join("locales.rs");
    if let Err(e) = fs::write(&out, code) {
        println!("cargo::error=cannot write the language pack list: {e}");
    }
}
