fn main() {
    println!("cargo:rerun-if-changed=assets/skavurska.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/skavurska.ico")
        .set("FileDescription", "Skavurska")
        .set("ProductName", "Skavurska");
    r.compile().expect("recursos do Windows");
}
