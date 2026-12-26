//! Embeds the icon and the payload. The payload is the packed release
//! folder named by ORION_PAYLOAD; without it the setup builds empty and says
//! so when run.
fn main() {
    println!("cargo:rerun-if-env-changed=ORION_PAYLOAD");
    println!("cargo:rerun-if-changed=../../assets/brand/orion.ico");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("payload.bin");
    match std::env::var("ORION_PAYLOAD") {
        Ok(path) => {
            println!("cargo:rerun-if-changed={path}");
            std::fs::copy(&path, &out).expect("ORION_PAYLOAD could not be read");
        }
        Err(_) => std::fs::write(&out, []).expect("OUT_DIR is writable"),
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("../../assets/brand/orion.ico").set("ProductName", "Orion").set("FileDescription", "Orion Setup");
    resource.compile().expect("the icon resource could not be compiled");
}
