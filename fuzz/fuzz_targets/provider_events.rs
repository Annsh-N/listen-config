#![no_main]
#![forbid(unsafe_code)]

use listen_config_core::ProviderKind;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = listen_config_deepgram::parse_control_event(ProviderKind::RawFluxV2, text);
        let _ = listen_config_deepgram::parse_control_event(ProviderKind::VoiceAgent, text);
        let _ = listen_config_deepgram::parse_inbound(ProviderKind::RawFluxV2, text);
        let _ = listen_config_deepgram::parse_inbound(ProviderKind::VoiceAgent, text);
        let _ = listen_config_deepgram::parse_inbound_ref(ProviderKind::RawFluxV2, text);
        let _ = listen_config_deepgram::parse_inbound_ref(ProviderKind::VoiceAgent, text);
    }
});
