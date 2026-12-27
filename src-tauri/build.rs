use std::fs;
use std::path::Path;

fn main() {
    // The app embeds the built frontend from `../dist`, and will not compile
    // without that folder. A checkout that has not run `pnpm build` has none,
    // so give it a stand-in page: `cargo check`, `clippy` and `test` then work
    // for the whole workspace without Node installed. A real build goes
    // through `pnpm tauri build`, which always builds the frontend first.
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../dist");
    if !dist.join("index.html").exists() {
        let page = "<!doctype html><meta charset=\"utf-8\"><title>RoxTheRipper</title>\
                    <p>The window's pages have not been built. Run <code>pnpm install</code> \
                    and <code>pnpm build</code>, then build the app again.</p>";
        let _ = fs::create_dir_all(&dist);
        let _ = fs::write(dist.join("index.html"), page);
    }
    // A release build is told its full version (with a release candidate's
    // suffix) by `scripts/release/build.sh`; see `updates::current_version`.
    println!("cargo:rerun-if-env-changed=ROX_RELEASE_VERSION");
    tauri_build::build();
}
