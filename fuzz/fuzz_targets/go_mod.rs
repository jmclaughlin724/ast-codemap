#![no_main]

use codemap::resolve::go;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| -> libfuzzer_sys::Corpus {
    match go::parse_go_mod("module", text) {
        Ok(_) => libfuzzer_sys::Corpus::Keep,
        Err(error) => {
            std::hint::black_box(error);
            libfuzzer_sys::Corpus::Reject
        }
    }
});
