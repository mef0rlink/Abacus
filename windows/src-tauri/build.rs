use std::path::Path;

fn main() {
    // S01: Emit a clear build-order message when `web/dist` has not been built yet.
    let dist_index = Path::new("../web/dist/index.html");
    if !dist_index.exists() {
        println!(
            "cargo:warning=web/dist/index.html is missing; run `npm --prefix web run build` before building abacus-desktop (S01)."
        );
    }
    tauri_build::build();
}
