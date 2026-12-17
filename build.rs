fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/hayabusa.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/hayabusa.ico");
        res.set("ProductName", "Hayabusa Browser");
        res.set("FileDescription", "Hayabusa Browser — Ultra-lightweight Web Browser");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource skipped: {e}");
        }
    }
}
