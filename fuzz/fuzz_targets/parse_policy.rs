#![no_main]
#![forbid(unsafe_code)]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        if let Ok(document) = callphase_config::parse_json(text) {
            let _ = callphase_core::Compiler::new().compile(&document);
        }
        if let Ok(document) = callphase_config::parse_yaml(text) {
            let _ = callphase_core::Compiler::new().compile(&document);
        }
    }
});
