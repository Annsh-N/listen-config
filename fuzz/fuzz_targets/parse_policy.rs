#![no_main]
#![forbid(unsafe_code)]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        if let Ok(document) = listen_config_schema::parse_json(text) {
            let _ = listen_config_core::Compiler::new().compile(&document);
        }
        if let Ok(document) = listen_config_schema::parse_yaml(text) {
            let _ = listen_config_core::Compiler::new().compile(&document);
        }
    }
});
