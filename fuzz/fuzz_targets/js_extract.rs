#![no_main]

#[path = "../common.rs"]
mod common;

use std::{collections::HashMap, path::PathBuf};

use codemap::lang::js::{self, Resolvers, WorkspacePkg};
use libfuzzer_sys::fuzz_target;

const FILES: [&str; 5] = [
    "src/module.ts",
    "src/component.tsx",
    "src/script.js",
    "src/module.mjs",
    "src/types.d.ts",
];

struct State {
    root: PathBuf,
    resolvers: Resolvers,
    workspaces: HashMap<String, WorkspacePkg>,
}

thread_local! {
    static STATE: State = State {
        root: common::scratch_dir("js-extract"),
        resolvers: Resolvers::default(),
        workspaces: HashMap::new(),
    };
}

fuzz_target!(|src: &str| {
    STATE.with(|state| {
        for file in FILES {
            common::or_exit(
                js::extract(
                    &state.root.join(file),
                    &state.root,
                    src,
                    &state.resolvers,
                    &state.workspaces,
                ),
                "extracting the fuzz input",
            );
        }
    });
});
