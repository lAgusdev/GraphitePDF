fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("resources/icons/icon.ico");
        res.set_manifest_file("resources/app.manifest");
        res.set("FileDescription", "GraphitePDF");
        res.set("ProductName", "GraphitePDF");
        res.set("OriginalFilename", "GraphitePDF.exe");
        if let Err(e) = res.compile() {
            println!("cargo:warning=No se pudo incrustar icon.ico/manifest: {e}");
        }
    }
    println!("cargo:rerun-if-changed=resources/icons/icon.ico");
    println!("cargo:rerun-if-changed=resources/app.manifest");
}
