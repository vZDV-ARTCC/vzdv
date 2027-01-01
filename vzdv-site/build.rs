fn main() {
    #[cfg(feature = "bundled")]
    {
        minijinja_embed::embed_templates!("templates");
        embed_route_rules();
    }
}

/// Write the rules in `ids_routes/`, the aircraft list, the SIDs and STARs, the
/// navigation data and the places of airports, all at the repository root, as constants
/// that `src/route_checker.rs` includes.
#[cfg(feature = "bundled")]
fn embed_route_rules() {
    use std::{env, fs, path::Path};

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let (rules, aircraft) = (root.join("ids_routes"), root.join("aircraft_types.json"));
    let procedures = root.join("procedures.json");
    let (navdata, airports) = (root.join("navdata.json"), root.join("airports.json"));
    println!("cargo:rerun-if-changed={}", rules.display());
    println!("cargo:rerun-if-changed={}", aircraft.display());
    println!("cargo:rerun-if-changed={}", procedures.display());
    println!("cargo:rerun-if-changed={}", navdata.display());
    println!("cargo:rerun-if-changed={}", airports.display());

    let mut files: Vec<_> = fs::read_dir(&rules)
        .expect("ids_routes/ can be read")
        .map(|entry| entry.expect("ids_routes/ can be read").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    let mut source = "pub const RULE_FILES: &[(&str, &str)] = &[\n".to_string();
    for path in &files {
        let name = path.file_stem().unwrap_or_default();
        source += &format!("    ({name:?}, include_str!({path:?})),\n");
    }
    source += "];\n";
    source += &format!("pub const AIRCRAFT_TYPES: &str = include_str!({aircraft:?});\n");
    source += &format!("pub const PROCEDURES: &str = include_str!({procedures:?});\n");
    source += &format!("pub const NAVDATA: &str = include_str!({navdata:?});\n");
    source += &format!("pub const AIRPORTS: &str = include_str!({airports:?});\n");
    let out = env::var_os("OUT_DIR").expect("cargo sets OUT_DIR");
    fs::write(Path::new(&out).join("route_rules.rs"), source).expect("OUT_DIR can be written");
}
