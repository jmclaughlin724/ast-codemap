pub mod cli;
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

pub mod lang {
    pub mod js;
    pub mod tags;
}

pub mod resolve {
    pub mod go;
    pub mod python;
    pub mod rust;
}
