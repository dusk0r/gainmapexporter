//! Desktop GUI entry point for `gainmapexporter`.

use std::path::PathBuf;

fn main() {
    let initial = std::env::args().nth(1).map(PathBuf::from);
    gainmapexporter::gui::run(initial);
}
