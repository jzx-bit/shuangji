fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=assets/plan.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set("ProductName", "爽记")
            .set("FileDescription", "爽记")
            .set_icon("assets/plan.ico")
            .compile()?;
    }
    Ok(())
}
