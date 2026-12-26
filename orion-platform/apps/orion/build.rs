fn main() {
    println!("cargo:rerun-if-changed=../../assets/brand/orion.ico");
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("../../assets/brand/orion.ico").set("ProductName", "Orion").set("FileDescription", "Orion runtime");
    resource.compile().expect("the icon resource could not be compiled");
}
