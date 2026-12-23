#![no_main]

use codemap::owners::CodeOwners;
use libfuzzer_sys::fuzz_target;

const PATHS: [&str; 7] = [
    "",
    "README.md",
    "src/lib.rs",
    "docs/guide/intro.md",
    "a/b/c/d/e.ts",
    ".github/CODEOWNERS",
    "dir with space/file name.txt",
];

fuzz_target!(|text: &str| {
    let owners = CodeOwners::parse("CODEOWNERS", text);
    for path in PATHS {
        std::hint::black_box(owners.owners_of(path));
    }
});
