//! Lets `cargo` build the GUI without the web frontend: when `../dist` is missing (the
//! frontend has not been built with `npm run build`), a placeholder page is generated so the
//! workspace quality gate does not depend on npm.

use std::fs;
use std::path::Path;

const PLACEHOLDER: &str = "<!doctype html><meta charset=\"utf-8\"><title>ufo</title>\
<p>The ufo interface was built without its web frontend. Run <code>npm run build</code> in \
apps/gui and rebuild.</p>";

fn main() {
    let dist = Path::new("../dist");
    if !dist.join("index.html").exists() {
        let _ = fs::create_dir_all(dist);
        let _ = fs::write(dist.join("index.html"), PLACEHOLDER);
    }
    tauri_build::build();
}
