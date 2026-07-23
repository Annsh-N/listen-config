use std::hint::black_box;

use listen_config_core::ProviderKind;
use listen_config_deepgram::{DeepgramInboundRef, parse_inbound_ref};

const COMMITTED_TURN: &str = r#"{"type":"TurnInfo","event":"EndOfTurn","turn_index":42,"sequence_id":73,"transcript":"I need to update the shipping address for order alpha one two three","words":[{"word":"I"}],"languages":["en"]}"#;

fn main() {
    let mut classified = 0_u64;
    for _ in 0..100_000 {
        let parsed = parse_inbound_ref(ProviderKind::RawFluxV2, black_box(COMMITTED_TURN)).unwrap();
        classified += u64::from(matches!(parsed, DeepgramInboundRef::Signal(_)));
    }
    assert_eq!(classified, 100_000);
    black_box(classified);
}
