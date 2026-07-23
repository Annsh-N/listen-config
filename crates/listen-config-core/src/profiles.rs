use std::collections::BTreeMap;

use crate::{
    Evidence, ListenOverrides, OverrideValue, ProfileDefinition, Provenance, ProvenanceSource,
};

const EOT_GUIDE: &str = "https://developers.deepgram.com/docs/flux/configuration";
const CONFIGURE_GUIDE: &str = "https://developers.deepgram.com/docs/flux/configure";
const VERIFIED_ON: &str = "2026-07-21";

#[derive(Debug, Clone)]
pub(crate) struct CatalogProfile {
    pub parent: Option<String>,
    pub overrides: ListenOverrides,
    pub provenance: Provenance,
    pub experimental: bool,
}

pub fn builtin_profile_ids() -> &'static [&'static str] {
    &[
        "deepgram/default",
        "deepgram/low-latency",
        "deepgram/high-reliability",
        "deepgram/complex-pipeline",
        "listen-config/short-value",
        "listen-config/pause-tolerant",
        "listen-config/structured-sequence",
    ]
}

pub(crate) fn catalog(
    custom: &BTreeMap<String, ProfileDefinition>,
) -> BTreeMap<String, CatalogProfile> {
    let mut profiles = BTreeMap::new();

    insert_official(&mut profiles, "deepgram/default", None, Some(0.7), 5_000);
    insert_official(
        &mut profiles,
        "deepgram/low-latency",
        Some(0.4),
        Some(0.7),
        6_000,
    );
    insert_official(
        &mut profiles,
        "deepgram/high-reliability",
        None,
        Some(0.85),
        8_000,
    );
    insert_official(
        &mut profiles,
        "deepgram/complex-pipeline",
        Some(0.4),
        Some(0.85),
        7_000,
    );

    insert_experimental(
        &mut profiles,
        "listen-config/short-value",
        0.7,
        3_500,
        "Uses Deepgram's documented 3000-4000 ms range for rapid-response environments; workload-specific results require evaluation.",
    );
    insert_experimental(
        &mut profiles,
        "listen-config/pause-tolerant",
        0.7,
        10_000,
        "Uses the upper end of Deepgram's documented 7000-10000 ms range for speakers with frequent pauses.",
    );
    insert_experimental(
        &mut profiles,
        "listen-config/structured-sequence",
        0.85,
        8_000,
        "Combines Deepgram's OTP/account-number guidance with its documented high-reliability settings; sequence-specific results require evaluation.",
    );

    for (id, definition) in custom {
        profiles.insert(
            id.clone(),
            CatalogProfile {
                parent: definition.extends.clone(),
                overrides: definition.overrides.clone(),
                provenance: Provenance {
                    source: ProvenanceSource::Profile { id: id.clone() },
                    evidence: Some(Evidence::Custom),
                },
                experimental: false,
            },
        );
    }
    profiles
}

fn insert_official(
    profiles: &mut BTreeMap<String, CatalogProfile>,
    id: &str,
    eager: Option<f64>,
    eot: Option<f64>,
    timeout: u32,
) {
    profiles.insert(
        id.to_owned(),
        CatalogProfile {
            parent: None,
            overrides: ListenOverrides {
                eot_threshold: eot.map_or(OverrideValue::Inherit, OverrideValue::Value),
                eager_eot_threshold: eager.map_or(OverrideValue::Inherit, OverrideValue::Value),
                eot_timeout_ms: OverrideValue::Value(timeout),
            },
            provenance: Provenance {
                source: ProvenanceSource::Profile { id: id.to_owned() },
                evidence: Some(Evidence::Official {
                    source_url: EOT_GUIDE.to_owned(),
                    verified_on: VERIFIED_ON.to_owned(),
                }),
            },
            experimental: false,
        },
    );
}

fn insert_experimental(
    profiles: &mut BTreeMap<String, CatalogProfile>,
    id: &str,
    eot: f64,
    timeout: u32,
    rationale: &str,
) {
    profiles.insert(
        id.to_owned(),
        CatalogProfile {
            parent: None,
            overrides: ListenOverrides {
                eot_threshold: OverrideValue::Value(eot),
                eager_eot_threshold: OverrideValue::Inherit,
                eot_timeout_ms: OverrideValue::Value(timeout),
            },
            provenance: Provenance {
                source: ProvenanceSource::Profile { id: id.to_owned() },
                evidence: Some(Evidence::Experimental {
                    rationale: rationale.to_owned(),
                    source_urls: vec![EOT_GUIDE.to_owned(), CONFIGURE_GUIDE.to_owned()],
                }),
            },
            experimental: true,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(id: &str) -> (Option<f64>, Option<f64>, Option<u32>) {
        let profiles = catalog(&BTreeMap::new());
        let profile = &profiles[id];
        let eot = match profile.overrides.eot_threshold {
            OverrideValue::Value(value) => Some(value),
            _ => None,
        };
        let eager = match profile.overrides.eager_eot_threshold {
            OverrideValue::Value(value) => Some(value),
            _ => None,
        };
        let timeout = match profile.overrides.eot_timeout_ms {
            OverrideValue::Value(value) => Some(value),
            _ => None,
        };
        (eager, eot, timeout)
    }

    #[test]
    fn official_profiles_match_the_pinned_deepgram_guide() {
        assert_eq!(values("deepgram/default"), (None, Some(0.7), Some(5_000)));
        assert_eq!(
            values("deepgram/low-latency"),
            (Some(0.4), Some(0.7), Some(6_000))
        );
        assert_eq!(
            values("deepgram/high-reliability"),
            (None, Some(0.85), Some(8_000))
        );
        assert_eq!(
            values("deepgram/complex-pipeline"),
            (Some(0.4), Some(0.85), Some(7_000))
        );
    }

    #[test]
    fn experimental_profiles_match_the_pinned_policy_contract() {
        assert_eq!(
            values("listen-config/short-value"),
            (None, Some(0.7), Some(3_500))
        );
        assert_eq!(
            values("listen-config/pause-tolerant"),
            (None, Some(0.7), Some(10_000))
        );
        assert_eq!(
            values("listen-config/structured-sequence"),
            (None, Some(0.85), Some(8_000))
        );
    }
}
