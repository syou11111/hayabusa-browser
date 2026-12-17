use flate2::Compression;
use flate2::write::DeflateEncoder;
use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest_dir.parent().unwrap();
    let exe_src = root.join("target").join("release").join("hayabusa-browser.exe");
    let ico_src = root.join("assets").join("hayabusa.ico");

    println!("cargo:rerun-if-changed={}", exe_src.display());
    println!("cargo:rerun-if-changed={}", ico_src.display());

    if !exe_src.exists() {
        panic!(
            "Release binary not found at {}. Build hayabusa-browser in release mode first.",
            exe_src.display()
        );
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let raw_exe = fs::read(&exe_src).expect("failed to read hayabusa-browser.exe");
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
    enc.write_all(&raw_exe).expect("deflate failed");
    let compressed = enc.finish().expect("deflate finish failed");

    let payload_out = out_dir.join("hayabusa-browser.exe.deflate");
    File::create(&payload_out)
        .expect("create payload")
        .write_all(&compressed)
        .expect("write payload");

    let raw_ico = fs::read(&ico_src).unwrap_or_default();
    let ico_out = out_dir.join("hayabusa.ico");
    fs::write(&ico_out, raw_ico).expect("write ico payload");

    if env::var_os("CARGO_CFG_WINDOWS").is_some() && ico_src.exists() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_src.to_str().unwrap());
        res.set("ProductName", "Hayabusa Browser Setup");
        res.set("FileDescription", "Hayabusa Browser Installer");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource skipped: {e}");
        }
    }
}
