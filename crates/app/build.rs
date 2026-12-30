fn main() {
    println!("cargo::rerun-if-changed=assets/icon.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico");
        resource.set("ProductName", "Recordy").set("FileDescription", "Recordy");
        if let Err(e) = resource.compile() {
            println!("cargo::warning=The program gets no icon: {e}");
        }
    }
}
