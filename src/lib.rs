#[cfg(not(all(
    target_os = "macos",
    any(target_arch = "aarch64", target_arch = "x86_64")
)))]
compile_error!("ast-codemap supports macOS on Apple Silicon and Intel Macs only");

pub(crate) mod analysis;
pub mod cli;
pub mod facts;
pub mod generated;
pub mod graph;
pub mod history;
pub mod hooks;
pub mod inventory;
pub mod lsp;
pub mod mcp;
pub mod owners;
pub mod project;
pub mod render;
pub mod repo;
pub mod store;

pub mod lang;

pub mod resolve {
    pub mod go;
    pub mod python;
    pub mod rust;
}
