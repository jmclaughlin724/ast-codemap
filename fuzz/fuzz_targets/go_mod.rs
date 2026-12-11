#![no_main]

use codemap::resolve::go;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    let _ = go::parse_go_mod("module", text);
});
