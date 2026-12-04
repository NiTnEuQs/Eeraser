fn main() {
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/app.rc");
    // build.rs is compiled for the host. The manifest is embedded when CI builds on Windows.
    #[cfg(target_os = "windows")]
    {
        embed_resource::compile("assets/app.rc", embed_resource::NONE);
    }
}
