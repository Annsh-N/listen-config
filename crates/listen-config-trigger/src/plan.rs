use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use aho_corasick::{AhoCorasick, AhoCorasickBuilder, MatchKind};
use listen_config_core::{
    CompiledPolicy, CompiledRuleLifetime, CompiledRuleSource, ContextSlotHandle, EventHandle,
    GroupHandle, RuleHandle, TranscriptSpeaker,
};
use regex::Regex;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TriggerPlanError {
    #[error("failed to compile transcript literal matcher: {0}")]
    Literal(#[from] aho_corasick::BuildError),
    #[error("failed to compile transcript regular expression {pattern:?}: {source}")]
    Regex {
        pattern: String,
        #[source]
        source: regex::Error,
    },
}

#[derive(Clone, Copy)]
pub(crate) struct PatternRef {
    pub sensitive: bool,
    pub index: usize,
}

pub(crate) struct RuleMatcher {
    pub speaker: TranscriptSpeaker,
    pub exact: Option<String>,
    pub case_sensitive: bool,
    pub any: Vec<PatternRef>,
    pub all: Vec<PatternRef>,
    pub none: Vec<PatternRef>,
    pub regex: Vec<Regex>,
}

pub struct TriggerPlan {
    pub(crate) policy: Arc<CompiledPolicy>,
    pub(crate) event_rules: Vec<Vec<RuleHandle>>,
    pub(crate) turn_started_rules: Vec<RuleHandle>,
    pub(crate) turn_ended_rules: Vec<RuleHandle>,
    pub(crate) language_rules: Vec<RuleHandle>,
    pub(crate) transcript_rules: Vec<RuleHandle>,
    pub(crate) next_turn_expiration_groups: Vec<GroupHandle>,
    pub(crate) deadline_expiration_groups: Vec<GroupHandle>,
    pub(crate) event_expiration_groups: Vec<Vec<GroupHandle>>,
    pub(crate) rule_matchers: Vec<Option<RuleMatcher>>,
    pub(crate) sensitive_patterns: Vec<String>,
    pub(crate) insensitive_patterns: Vec<String>,
    pub(crate) sensitive_automaton: Option<AhoCorasick>,
    pub(crate) insensitive_automaton: Option<AhoCorasick>,
}

impl TriggerPlan {
    pub fn compile(policy: Arc<CompiledPolicy>) -> Result<Arc<Self>, TriggerPlanError> {
        let mut event_rules = vec![Vec::new(); policy.automation.events.len()];
        let mut turn_started_rules = Vec::new();
        let mut turn_ended_rules = Vec::new();
        let mut language_rules = Vec::new();
        let mut transcript_rules = Vec::new();
        let mut next_turn_expiration_groups = BTreeSet::new();
        let mut deadline_expiration_groups = BTreeSet::new();
        let mut event_expiration_groups = vec![BTreeSet::new(); policy.automation.events.len()];
        let mut rule_matchers: Vec<Option<RuleMatcher>> =
            (0..policy.automation.rules.len()).map(|_| None).collect();
        let mut sensitive = PatternCatalog::default();
        let mut insensitive = PatternCatalog::default();

        for rule in &policy.automation.rules {
            match rule.lifetime {
                CompiledRuleLifetime::Persistent => {}
                CompiledRuleLifetime::NextUserTurn => {
                    next_turn_expiration_groups.insert(rule.group);
                }
                CompiledRuleLifetime::UntilEvent { event } => {
                    if let Some(groups) = event_expiration_groups.get_mut(event.0 as usize) {
                        groups.insert(rule.group);
                    }
                }
                CompiledRuleLifetime::DurationMs { .. } => {
                    deadline_expiration_groups.insert(rule.group);
                }
            }
            match &rule.source {
                CompiledRuleSource::ApplicationEvent { event, .. } => {
                    if let Some(rules) = event_rules.get_mut(event.0 as usize) {
                        rules.push(rule.handle);
                    }
                }
                CompiledRuleSource::Turn { signal } => match signal {
                    listen_config_core::TurnSignalKind::UserStarted => {
                        turn_started_rules.push(rule.handle)
                    }
                    listen_config_core::TurnSignalKind::UserEnded => {
                        turn_ended_rules.push(rule.handle)
                    }
                },
                CompiledRuleSource::Language { .. } => language_rules.push(rule.handle),
                CompiledRuleSource::Transcript { matcher } => {
                    transcript_rules.push(rule.handle);
                    let catalog = if matcher.case_sensitive {
                        &mut sensitive
                    } else {
                        &mut insensitive
                    };
                    let map = |patterns: &[String], catalog: &mut PatternCatalog, sensitive| {
                        patterns
                            .iter()
                            .map(|pattern| PatternRef {
                                sensitive,
                                index: catalog.insert(pattern),
                            })
                            .collect()
                    };
                    let mut regex = Vec::with_capacity(matcher.regex.len());
                    for pattern in &matcher.regex {
                        let expression = if matcher.case_sensitive {
                            pattern.clone()
                        } else {
                            format!("(?iu:{pattern})")
                        };
                        regex.push(Regex::new(&expression).map_err(|source| {
                            TriggerPlanError::Regex {
                                pattern: pattern.clone(),
                                source,
                            }
                        })?);
                    }
                    rule_matchers[rule.handle.0 as usize] = Some(RuleMatcher {
                        speaker: matcher.speaker,
                        exact: matcher.exact.clone(),
                        case_sensitive: matcher.case_sensitive,
                        any: map(&matcher.any_phrase, catalog, matcher.case_sensitive),
                        all: map(&matcher.all_phrases, catalog, matcher.case_sensitive),
                        none: map(&matcher.none_phrase, catalog, matcher.case_sensitive),
                        regex,
                    });
                }
            }
        }

        let sensitive_patterns = sensitive.patterns;
        let insensitive_patterns = insensitive.patterns;
        let sensitive_automaton = build_automaton(&sensitive_patterns)?;
        let insensitive_automaton = build_automaton(&insensitive_patterns)?;

        Ok(Arc::new(Self {
            policy,
            event_rules,
            turn_started_rules,
            turn_ended_rules,
            language_rules,
            transcript_rules,
            next_turn_expiration_groups: next_turn_expiration_groups.into_iter().collect(),
            deadline_expiration_groups: deadline_expiration_groups.into_iter().collect(),
            event_expiration_groups: event_expiration_groups
                .into_iter()
                .map(|groups| groups.into_iter().collect())
                .collect(),
            rule_matchers,
            sensitive_patterns,
            insensitive_patterns,
            sensitive_automaton,
            insensitive_automaton,
        }))
    }

    pub fn policy(&self) -> &Arc<CompiledPolicy> {
        &self.policy
    }

    pub fn event_handle(&self, id: &str) -> Option<EventHandle> {
        self.policy.event_handle(id)
    }

    pub fn rule_handle(&self, id: &str) -> Option<RuleHandle> {
        self.policy.rule_handle(id)
    }

    pub fn group_handle(&self, id: &str) -> Option<GroupHandle> {
        self.policy.group_handle(id)
    }

    pub fn context_slot_handle(&self, id: &str) -> Option<ContextSlotHandle> {
        self.policy.context_slot_handle(id)
    }
}

#[derive(Default)]
struct PatternCatalog {
    patterns: Vec<String>,
    index: BTreeMap<String, usize>,
}

impl PatternCatalog {
    fn insert(&mut self, pattern: &str) -> usize {
        if let Some(index) = self.index.get(pattern) {
            return *index;
        }
        let index = self.patterns.len();
        self.patterns.push(pattern.to_owned());
        self.index.insert(pattern.to_owned(), index);
        index
    }
}

fn build_automaton(patterns: &[String]) -> Result<Option<AhoCorasick>, aho_corasick::BuildError> {
    if patterns.is_empty() {
        return Ok(None);
    }
    AhoCorasickBuilder::new()
        .match_kind(MatchKind::Standard)
        .build(patterns)
        .map(Some)
}
