fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        winresource::WindowsResource::new()
            .set_icon("../assets/cc2-bed-mesh-icon.ico")
            .set("ProductName", "CC2 Bed Mesh")
            .set(
                "FileDescription",
                "Elegoo Centauri Carbon 2 bed mesh recorder and analyzer",
            )
            .set("LegalCopyright", "Sixth49")
            .compile()
            .expect("failed to embed Windows application resources");
    }
}
