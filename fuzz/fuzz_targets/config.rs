#![no_main]

#[path = "../common.rs"]
mod common;

use std::{path::PathBuf, sync::OnceLock};

use codemap::repo::{CONFIG_FILE, Config};
use libfuzzer_sys::fuzz_target;

fn root() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| common::scratch_dir("config"))
}

fuzz_target!(|text: &str| {
    let root = root();
    common::or_exit(
        std::fs::write(root.join(CONFIG_FILE), text),
        "writing the config file",
    );
    if let Ok(config) = Config::load(root) {
        let _ = config.violated_rules("src/a.ts", "src/b.ts", false);
        let _ = config.author_excluded("Ada <ada@example.com>");
    }
});
