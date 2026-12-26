use std::process::Command;

/// The program carries a table of verified shader translations, valid only for
/// the exact translator sources it was made from: the translator crate, its
/// manifests, the toolchain file and the translator's entries in Cargo.lock.
/// Changing any of them without regenerating the table makes every install
/// translate its shaders again and lose its verified results, so the change
/// must be deliberate. `shader-key` fails when the table is stale.
#[test]
fn the_embedded_translation_table_matches_the_translator_sources() {
    let result = Command::new(env!("CARGO_BIN_EXE_orion"))
        .env("NO_COLOR", "1")
        .env_remove("LARP_LOG_FILE")
        .arg("shader-key")
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(
        result.status.success() && text.contains("key manifest "),
        "the embedded translation table is stale: a translator input changed (often a dependency \
         version in Cargo.lock). Revert that change, or regenerate the table with shader-manifest.\n{text}"
    );
}
