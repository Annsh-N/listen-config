#![forbid(unsafe_code)]

//! JSON/YAML parsing and JSON Schema generation for `listen-config/v1` policies.
//!
//! ```
//! let source = r#"
//! schema_version: listen-config/v1
//! session:
//!   provider: raw_flux_v2
//!   model: flux-general-en
//!   baseline: {}
//! "#;
//! let document = listen_config_schema::parse_yaml(source)?;
//! assert_eq!(document.schema_version, "listen-config/v1");
//! # Ok::<(), listen_config_schema::ParseError>(())
//! ```

use std::path::Path;

use listen_config_core::PolicyDocument;
use schemars::schema_for;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ParseError {
    #[error("invalid JSON policy: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid YAML policy: {0}")]
    Yaml(#[from] yaml_serde::Error),
}

#[derive(Debug, Error)]
pub enum SchemaWriteError {
    #[error("failed to serialize policy schema: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("failed to write schema to {path}: {source}")]
    Write {
        path: String,
        source: std::io::Error,
    },
}

pub fn parse_json(input: &str) -> Result<PolicyDocument, ParseError> {
    Ok(serde_json::from_str(input)?)
}

pub fn parse_yaml(input: &str) -> Result<PolicyDocument, ParseError> {
    Ok(yaml_serde::from_str(input)?)
}

pub fn policy_schema() -> schemars::Schema {
    schema_for!(PolicyDocument)
}

pub fn policy_schema_pretty() -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(&policy_schema()).map(|mut schema| {
        schema.push('\n');
        schema
    })
}

pub fn write_policy_schema(path: impl AsRef<Path>) -> Result<(), SchemaWriteError> {
    let path = path.as_ref();
    let schema = policy_schema_pretty()?;
    std::fs::write(path, schema).map_err(|source| SchemaWriteError::Write {
        path: path.display().to_string(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use listen_config_core::{
        Compiler, LanguagePolicy, Model, PhaseBuilder, PolicyBuilder, PrioritizedTerm,
        ProviderKind, TermDefinition, VocabularyBuilder, VocabularyPackDefinition,
    };

    use super::*;

    #[test]
    fn json_yaml_and_typed_builders_produce_identical_compiled_policy() {
        let yaml = include_str!("../../../examples/basic.yaml");
        let json = include_str!("../../../examples/basic.json");
        let yaml_policy = Compiler::new().compile(&parse_yaml(yaml).unwrap()).unwrap();
        let json_policy = Compiler::new().compile(&parse_json(json).unwrap()).unwrap();
        let typed = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralMulti)
            .baseline_vocabulary(VocabularyBuilder::new().use_pack("company").build())
            .baseline_languages(LanguagePolicy::Expected {
                hints: vec!["en".to_owned(), "es".to_owned()],
            })
            .vocabulary_pack(
                "company",
                VocabularyPackDefinition {
                    terms: vec![
                        TermDefinition::Simple("Acme".to_owned()),
                        TermDefinition::Detailed(PrioritizedTerm {
                            value: "Acme Premium".to_owned(),
                            priority: 80,
                        }),
                    ],
                },
            )
            .phase(
                "collect_account",
                PhaseBuilder::new()
                    .profile("deepgram/high-reliability")
                    .vocabulary(
                        VocabularyBuilder::new()
                            .add_term("account number")
                            .add_with_priority("verification code", 90)
                            .build(),
                    )
                    .build(),
            )
            .build();
        let typed_policy = Compiler::new().compile(&typed).unwrap();
        assert_eq!(
            serde_json::to_vec(&yaml_policy).unwrap(),
            serde_json::to_vec(&json_policy).unwrap()
        );
        assert_eq!(
            serde_json::to_vec(&yaml_policy).unwrap(),
            serde_json::to_vec(&typed_policy).unwrap()
        );
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let input = r#"{
          "schema_version":"listen-config/v1",
          "session":{"provider":"raw_flux_v2","model":"flux-general-en","baseline":{}},
          "unexpected":true
        }"#;
        assert!(parse_json(input).is_err());
    }

    #[test]
    fn schema_version_is_required() {
        let input = r#"{
          "session":{"provider":"raw_flux_v2","model":"flux-general-en","baseline":{}}
        }"#;
        assert!(parse_json(input).is_err());
    }

    #[test]
    fn every_example_policy_compiles() {
        for source in [
            include_str!("../../../examples/basic.yaml"),
            include_str!("../../../examples/voice-agent.yaml"),
            include_str!("../../../examples/automation.yaml"),
        ] {
            let document = parse_yaml(source).unwrap();
            Compiler::new().compile(&document).unwrap();
        }
    }
}
