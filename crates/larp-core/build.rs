//! Marks a packaged release build (`orion_packaged`): the packager sets
//! `ORION_BUILD_ID`, a developer build does not. A packaged program must not
//! carry the path of the checkout it was built from.

fn main() {
    println!("cargo:rerun-if-env-changed=ORION_BUILD_ID");
    println!("cargo:rustc-check-cfg=cfg(orion_packaged)");
    if std::env::var("ORION_BUILD_ID").is_ok_and(|id| !id.is_empty() && id != "dev") {
        println!("cargo:rustc-cfg=orion_packaged");
    }
}
