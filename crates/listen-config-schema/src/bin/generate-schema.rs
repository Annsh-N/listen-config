#![forbid(unsafe_code)]

use std::path::PathBuf;

fn main() {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("schemas/listen-config-policy-v1.schema.json"));
    if let Err(error) = listen_config_schema::write_policy_schema(&path) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
