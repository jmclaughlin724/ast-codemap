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

fuzz_target!(|text: &str| -> libfuzzer_sys::Corpus {
    let root = root();
    common::or_exit(
        std::fs::write(root.join(CONFIG_FILE), text),
        "writing the config file",
    );
    let input = common::or_exit(
        std::fs::read_to_string(root.join(CONFIG_FILE)),
        "reading the config file",
    );
    match Config::parse(&root.join(CONFIG_FILE), &input) {
        Ok(config) => {
            config.violated_rules("src/a.ts", "src/b.ts", false);
            config.author_excluded("Ada <ada@example.com>");
            libfuzzer_sys::Corpus::Keep
        }
        Err(error) => {
            std::hint::black_box(error);
            libfuzzer_sys::Corpus::Reject
        }
    }
});
