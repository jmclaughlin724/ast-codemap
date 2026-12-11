use std::path::PathBuf;

pub fn or_exit<T, E: std::fmt::Display>(result: Result<T, E>, doing: &str) -> T {
    match result {
        Ok(value) => value,
        Err(error) => {
            eprintln!("fuzz setup failed while {doing}: {error}");
            std::process::exit(1)
        }
    }
}

pub fn scratch_dir(target: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("codemap-fuzz-{target}-{}", std::process::id()));
    or_exit(
        std::fs::create_dir_all(&dir),
        "creating the scratch directory",
    );
    dir
}
