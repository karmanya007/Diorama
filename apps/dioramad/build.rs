use std::fmt::Write as _;
use std::path::Path;

#[path = "../winres.rs"]
mod winres;

fn main() -> std::io::Result<()> {
    winres::embed("Diorama wallpaper daemon");
    embed_locales()
}

/// `locales.rs`: the UI's translations, for `src/language.rs`.
fn embed_locales() -> std::io::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../diorama-ui/locales");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files: Vec<_> = std::fs::read_dir(&dir)?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter(|p| p.file_stem().is_some_and(|s| s != "template"))
        .collect();
    files.sort();
    let mut list = String::from("&[");
    for file in files {
        println!("cargo:rerun-if-changed={}", file.display());
        let tag = file.file_stem().unwrap_or_default().to_string_lossy();
        let _ = write!(
            list,
            "({tag:?}, include_str!({:?})),",
            file.display().to_string()
        );
    }
    list.push(']');
    let out = std::env::var_os("OUT_DIR").unwrap_or_default();
    std::fs::write(Path::new(&out).join("locales.rs"), list)
}
