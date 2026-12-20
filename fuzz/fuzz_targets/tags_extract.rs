#![no_main]

#[path = "../common.rs"]
mod common;

use std::{cell::RefCell, path::PathBuf};

use codemap::{
    lang::tags::{self, Configs, Worker},
    repo::Lang,
};
use libfuzzer_sys::fuzz_target;

const FILES: [(Lang, &str); 3] = [
    (Lang::Rust, "src/lib.rs"),
    (Lang::Python, "pkg/module.py"),
    (Lang::Go, "cmd/main.go"),
];

struct State {
    root: PathBuf,
    configs: Configs,
    worker: RefCell<Worker>,
}

thread_local! {
    static STATE: State = State {
        root: common::scratch_dir("tags-extract"),
        configs: common::or_exit(Configs::new(), "loading the tree-sitter configurations"),
        worker: RefCell::new(Worker::default()),
    };
}

fuzz_target!(|src: &str| {
    STATE.with(|state| {
        let mut worker = state.worker.borrow_mut();
        for (lang, file) in FILES {
            common::or_exit(
                tags::extract(
                    lang,
                    &state.root.join(file),
                    src,
                    &state.configs,
                    &mut worker,
                ),
                "extracting the fuzz input",
            );
        }
    });
});
