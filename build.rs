fn main() {
    println!("cargo::rerun-if-changed=assets/icon.ico");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("windows") => {
            let mut resource = winresource::WindowsResource::new();
            resource.set_icon("assets/icon.ico");
            if let Err(error) = resource.compile() {
                println!("cargo::warning=the program won't have an icon: {error}");
            }
        }
        Ok("linux") => {
            println!("cargo::rustc-link-arg-bins=-Wl,--disable-new-dtags,-rpath,$ORIGIN/../lib/iconnect");
        }
        _ => {}
    }
}
