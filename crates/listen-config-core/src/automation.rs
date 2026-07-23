use std::collections::{BTreeMap, BTreeSet};

use language_tags::LanguageTag;
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

use crate::{
    ApplicationEventRule, AttributePredicate, AttributeType, AttributeValue, AutomationDefinition,
    CanonicalListenConfig, CompiledAutomation, CompiledContextSlot, CompiledEvent, CompiledGroup,
    CompiledPhase, CompiledRule, CompiledRuleLifetime, CompiledRuleSource, CompiledTarget,
    ContextSlotHandle, Diagnostic, EventDefinition, EventHandle, GroupHandle, LanguageRuleSource,
    PhaseDefinition, PhaseHandle, RuleHandle, RuleLifetime, RuleLifetimeKeyword,
    RuleSourceDefinition, TranscriptMatcherDefinition, TranscriptRuleSource, TurnRuleSource,
};

const MAX_RULES: usize = 4_096;
const MAX_EVENTS: usize = 1_024;
const MAX_ATTRIBUTES: usize = 32;
const MAX_CONTEXT_SLOTS: usize = 32;
const MAX_LITERAL_PATTERNS: usize = 10_000;
const MAX_REGEX_PATTERNS: usize = 128;
const MAX_PATTERN_BYTES: usize = 256;
const MAX_DURATION_MS: u64 = 3_600_000;

pub(crate) struct AutomationCompilation {
    pub automation: CompiledAutomation,
    pub phase_slots: BTreeMap<PhaseHandle, Vec<ContextSlotHandle>>,
    pub event_index: BTreeMap<String, EventHandle>,
    pub rule_index: BTreeMap<String, RuleHandle>,
    pub group_index: BTreeMap<String, GroupHandle>,
    pub context_slot_index: BTreeMap<String, ContextSlotHandle>,
}

pub(crate) fn compile_automation(
    definition: &AutomationDefinition,
    phases: &BTreeMap<String, PhaseHandle>,
    phase_definitions: &BTreeMap<String, PhaseDefinition>,
    baseline: &CanonicalListenConfig,
    compiled_phases: &[CompiledPhase],
    diagnostics: &mut Vec<Diagnostic>,
) -> AutomationCompilation {
    validate_limit(
        definition.rules.len(),
        MAX_RULES,
        "AUTOMATION_RULE_LIMIT_EXCEEDED",
        "$.automation.rules",
        diagnostics,
    );
    validate_limit(
        definition.events.len(),
        MAX_EVENTS,
        "AUTOMATION_EVENT_LIMIT_EXCEEDED",
        "$.automation.events",
        diagnostics,
    );
    validate_limit(
        definition.context_slots.len(),
        MAX_CONTEXT_SLOTS,
        "CONTEXT_SLOT_LIMIT_EXCEEDED",
        "$.automation.context_slots",
        diagnostics,
    );

    if !(1..=3).contains(&definition.language_confirmation_turns) {
        diagnostics.push(Diagnostic::error(
            "LANGUAGE_CONFIRMATION_TURNS_OUT_OF_RANGE",
            "$.automation.language_confirmation_turns",
            "language confirmation turns must be from 1 through 3",
            "choose one, two, or three consecutive committed turns",
        ));
    }

    let event_index: BTreeMap<_, _> = definition
        .events
        .keys()
        .enumerate()
        .map(|(index, id)| (id.clone(), EventHandle(index as u32)))
        .collect();
    let context_slot_index: BTreeMap<_, _> = definition
        .context_slots
        .keys()
        .enumerate()
        .map(|(index, id)| (id.clone(), ContextSlotHandle(index as u32)))
        .collect();
    let group_ids: BTreeSet<_> = definition
        .rules
        .values()
        .map(|rule| rule.group.clone())
        .collect();
    let group_index: BTreeMap<_, _> = group_ids
        .into_iter()
        .enumerate()
        .map(|(index, id)| (id, GroupHandle(index as u32)))
        .collect();
    let rule_index: BTreeMap<_, _> = definition
        .rules
        .keys()
        .enumerate()
        .map(|(index, id)| (id.clone(), RuleHandle(index as u32)))
        .collect();

    let events: Vec<_> = definition
        .events
        .iter()
        .enumerate()
        .map(|(index, (id, event))| {
            if event.attributes.len() > MAX_ATTRIBUTES {
                diagnostics.push(Diagnostic::error(
                    "EVENT_ATTRIBUTE_LIMIT_EXCEEDED",
                    format!("$.automation.events.{id}.attributes"),
                    format!(
                        "event declares {} attributes; maximum is {MAX_ATTRIBUTES}",
                        event.attributes.len()
                    ),
                    "remove attributes or split the event into more specific event IDs",
                ));
            }
            CompiledEvent {
                id: id.clone(),
                handle: EventHandle(index as u32),
                attributes: event.attributes.clone(),
            }
        })
        .collect();

    let context_slots = definition
        .context_slots
        .iter()
        .enumerate()
        .map(|(index, (id, slot))| {
            if slot.max_terms == 0 || slot.max_terms > 100 {
                diagnostics.push(Diagnostic::error(
                    "CONTEXT_SLOT_TERM_LIMIT_OUT_OF_RANGE",
                    format!("$.automation.context_slots.{id}.max_terms"),
                    "context slot max_terms must be from 1 through 100",
                    "choose a bounded size inside Deepgram's 100-keyterm limit",
                ));
            }
            if slot.default_priority > 100 {
                diagnostics.push(Diagnostic::error(
                    "KEYTERM_PRIORITY_OUT_OF_RANGE",
                    format!("$.automation.context_slots.{id}.default_priority"),
                    "context slot default priority must be from 0 through 100",
                    "choose a supported keyterm priority",
                ));
            }
            CompiledContextSlot {
                id: id.clone(),
                handle: ContextSlotHandle(index as u32),
                max_terms: slot.max_terms,
                default_priority: slot.default_priority,
            }
        })
        .collect();

    let fallback = resolve_target(
        &definition.fallback,
        "$.automation.fallback",
        phases,
        diagnostics,
    );
    let mut literal_count = 0;
    let mut regex_count = 0;
    let rules: Vec<_> = definition
        .rules
        .iter()
        .enumerate()
        .map(|(index, (id, rule))| {
            let path = format!("$.automation.rules.{id}");
            let source = compile_source(
                &rule.on,
                &path,
                definition,
                &event_index,
                &mut literal_count,
                &mut regex_count,
                diagnostics,
            );
            let lifetime = compile_lifetime(&rule.lifetime, &path, &event_index, diagnostics);
            CompiledRule {
                id: id.clone(),
                handle: RuleHandle(index as u32),
                source,
                target: resolve_target(
                    &rule.select,
                    &format!("{path}.select"),
                    phases,
                    diagnostics,
                ),
                group: *group_index
                    .get(&rule.group)
                    .expect("groups are collected from rules"),
                priority: rule.priority,
                lifetime,
                effective: rule.effective,
            }
        })
        .collect();

    if literal_count > MAX_LITERAL_PATTERNS {
        diagnostics.push(Diagnostic::error(
            "TRANSCRIPT_LITERAL_LIMIT_EXCEEDED",
            "$.automation.rules",
            format!(
                "rules declare {literal_count} literal patterns; maximum is {MAX_LITERAL_PATTERNS}"
            ),
            "reduce or consolidate transcript patterns",
        ));
    }
    if regex_count > MAX_REGEX_PATTERNS {
        diagnostics.push(Diagnostic::error(
            "TRANSCRIPT_REGEX_LIMIT_EXCEEDED",
            "$.automation.rules",
            format!("rules declare {regex_count} regex patterns; maximum is {MAX_REGEX_PATTERNS}"),
            "reduce regex use or replace patterns with literal phrases",
        ));
    }
    detect_static_conflicts(
        &rules,
        baseline,
        compiled_phases,
        phase_definitions,
        &definition.events,
        &events,
        diagnostics,
    );

    let mut phase_slots = BTreeMap::new();
    for (phase_id, phase) in phase_definitions {
        let mut handles = BTreeSet::new();
        for slot_id in &phase.runtime_context_slots {
            match context_slot_index.get(slot_id) {
                Some(handle) => {
                    handles.insert(*handle);
                }
                None => diagnostics.push(Diagnostic::error(
                    "UNKNOWN_CONTEXT_SLOT",
                    format!("$.phases.{phase_id}.runtime_context_slots"),
                    format!("context slot {slot_id:?} does not exist"),
                    "declare the slot under automation.context_slots or remove the reference",
                )),
            }
        }
        if let Some(handle) = phases.get(phase_id) {
            phase_slots.insert(*handle, handles.into_iter().collect());
        }
    }

    AutomationCompilation {
        automation: CompiledAutomation {
            fallback,
            context_overflow: definition.context_overflow,
            language_confirmation_turns: definition.language_confirmation_turns,
            events,
            context_slots,
            groups: group_index
                .iter()
                .map(|(id, handle)| CompiledGroup {
                    id: id.clone(),
                    handle: *handle,
                })
                .collect(),
            rules,
        },
        phase_slots,
        event_index,
        rule_index,
        group_index,
        context_slot_index,
    }
}

fn compile_source(
    source: &RuleSourceDefinition,
    path: &str,
    definition: &AutomationDefinition,
    events: &BTreeMap<String, EventHandle>,
    literal_count: &mut usize,
    regex_count: &mut usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledRuleSource {
    match source {
        RuleSourceDefinition::ApplicationEvent(source) => {
            compile_event_source(source, path, definition, events, diagnostics)
        }
        RuleSourceDefinition::Transcript(TranscriptRuleSource { transcript }) => {
            let mut matcher = transcript.clone();
            normalize_matcher(&mut matcher, path, literal_count, regex_count, diagnostics);
            CompiledRuleSource::Transcript { matcher }
        }
        RuleSourceDefinition::Turn(TurnRuleSource { turn }) => {
            CompiledRuleSource::Turn { signal: *turn }
        }
        RuleSourceDefinition::Language(LanguageRuleSource { language }) => {
            let mut canonical = BTreeSet::new();
            for tag in &language.any_of {
                match tag.parse::<LanguageTag>() {
                    Ok(tag) => {
                        canonical.insert(tag.to_string());
                    }
                    Err(_) => diagnostics.push(Diagnostic::error(
                        "INVALID_LANGUAGE_TAG",
                        format!("{path}.on.language.any_of"),
                        format!("language tag {tag:?} is not valid BCP-47"),
                        "use a valid BCP-47 language tag",
                    )),
                }
            }
            if canonical.is_empty() {
                diagnostics.push(Diagnostic::error(
                    "EMPTY_LANGUAGE_MATCHER",
                    format!("{path}.on.language.any_of"),
                    "language matcher must contain at least one language",
                    "add one or more BCP-47 language tags",
                ));
            }
            CompiledRuleSource::Language {
                any_of: canonical.into_iter().collect(),
            }
        }
    }
}

fn compile_event_source(
    source: &ApplicationEventRule,
    path: &str,
    definition: &AutomationDefinition,
    events: &BTreeMap<String, EventHandle>,
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledRuleSource {
    let event = events.get(&source.event).copied().unwrap_or_else(|| {
        diagnostics.push(Diagnostic::error(
            "UNKNOWN_AUTOMATION_EVENT",
            format!("{path}.on.event"),
            format!("event {:?} is not declared", source.event),
            "declare the event under automation.events or correct the reference",
        ));
        EventHandle(u32::MAX)
    });
    if let Some(event_definition) = definition.events.get(&source.event) {
        for (name, predicate) in &source.predicates {
            let predicate_path = format!("{path}.on.where.{name}");
            let Some(attribute_type) = event_definition.attributes.get(name) else {
                diagnostics.push(Diagnostic::error(
                    "UNKNOWN_EVENT_ATTRIBUTE",
                    &predicate_path,
                    format!(
                        "attribute {name:?} is not declared for event {:?}",
                        source.event
                    ),
                    "declare the attribute or remove the predicate",
                ));
                continue;
            };
            validate_predicate(predicate, *attribute_type, &predicate_path, diagnostics);
        }
    }
    CompiledRuleSource::ApplicationEvent {
        event,
        predicates: source.predicates.clone(),
    }
}

fn validate_predicate(
    predicate: &AttributePredicate,
    attribute_type: AttributeType,
    path: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let count = usize::from(predicate.equals.is_some())
        + usize::from(predicate.not_equals.is_some())
        + usize::from(predicate.present.is_some());
    if count != 1 {
        diagnostics.push(Diagnostic::error(
            "INVALID_ATTRIBUTE_PREDICATE",
            path,
            "attribute predicate must set exactly one of equals, not_equals, or present",
            "remove the extra predicate operation or add the missing one",
        ));
    }
    for value in [predicate.equals.as_ref(), predicate.not_equals.as_ref()]
        .into_iter()
        .flatten()
    {
        let matches = matches!(
            (attribute_type, value),
            (AttributeType::String, AttributeValue::String(_))
                | (AttributeType::Integer, AttributeValue::Integer(_))
                | (AttributeType::Boolean, AttributeValue::Boolean(_))
        );
        if !matches {
            diagnostics.push(Diagnostic::error(
                "EVENT_ATTRIBUTE_TYPE_MISMATCH",
                path,
                "predicate value does not match the declared event attribute type",
                "use a value with the declared string, integer, or boolean type",
            ));
        }
    }
}

fn normalize_matcher(
    matcher: &mut TranscriptMatcherDefinition,
    path: &str,
    literal_count: &mut usize,
    regex_count: &mut usize,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let matcher_count = usize::from(matcher.exact.is_some())
        + usize::from(!matcher.any_phrase.is_empty())
        + usize::from(!matcher.all_phrases.is_empty())
        + usize::from(!matcher.regex.is_empty());
    if matcher_count == 0 {
        diagnostics.push(Diagnostic::error(
            "EMPTY_TRANSCRIPT_MATCHER",
            format!("{path}.on.transcript"),
            "transcript matcher needs exact, any_phrase, all_phrases, or regex",
            "add at least one positive transcript condition",
        ));
    }
    if let Some(exact) = &mut matcher.exact {
        normalize_pattern(exact, matcher.case_sensitive, path, false, diagnostics);
        *literal_count += 1;
    }
    for pattern in matcher
        .any_phrase
        .iter_mut()
        .chain(matcher.all_phrases.iter_mut())
        .chain(matcher.none_phrase.iter_mut())
    {
        normalize_pattern(pattern, matcher.case_sensitive, path, false, diagnostics);
        *literal_count += 1;
    }
    for pattern in &mut matcher.regex {
        normalize_pattern(pattern, true, path, true, diagnostics);
        let expression = if matcher.case_sensitive {
            pattern.clone()
        } else {
            format!("(?iu:{pattern})")
        };
        if let Err(error) = regex::Regex::new(&expression) {
            diagnostics.push(Diagnostic::error(
                "INVALID_TRANSCRIPT_REGEX",
                format!("{path}.on.transcript.regex"),
                format!("regex {pattern:?} is invalid: {error}"),
                "use syntax supported by Rust's linear-time regex engine",
            ));
        }
        *regex_count += 1;
    }
}

fn normalize_pattern(
    value: &mut String,
    case_sensitive: bool,
    path: &str,
    regex: bool,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let normalized: String = value.trim().nfc().collect();
    let normalized = if case_sensitive || regex {
        normalized
    } else {
        normalized.case_fold().collect()
    };
    if normalized.is_empty()
        || normalized.len() > MAX_PATTERN_BYTES
        || normalized.chars().any(char::is_control)
    {
        diagnostics.push(Diagnostic::error(
            "INVALID_TRANSCRIPT_PATTERN",
            path,
            format!("transcript pattern must contain 1-{MAX_PATTERN_BYTES} bytes and no control characters"),
            "replace the pattern with bounded printable text",
        ));
    }
    *value = normalized;
}

fn compile_lifetime(
    lifetime: &RuleLifetime,
    path: &str,
    events: &BTreeMap<String, EventHandle>,
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledRuleLifetime {
    match lifetime {
        RuleLifetime::Keyword(RuleLifetimeKeyword::Persistent) => CompiledRuleLifetime::Persistent,
        RuleLifetime::Keyword(RuleLifetimeKeyword::NextUserTurn) => {
            CompiledRuleLifetime::NextUserTurn
        }
        RuleLifetime::UntilEvent(value) => match events.get(&value.until_event) {
            Some(event) => CompiledRuleLifetime::UntilEvent { event: *event },
            None => {
                diagnostics.push(Diagnostic::error(
                    "UNKNOWN_AUTOMATION_EVENT",
                    format!("{path}.lifetime.until_event"),
                    format!("event {:?} is not declared", value.until_event),
                    "declare the event or correct the lifetime reference",
                ));
                CompiledRuleLifetime::Persistent
            }
        },
        RuleLifetime::Duration(value) => {
            if !(1..=MAX_DURATION_MS).contains(&value.duration_ms) {
                diagnostics.push(Diagnostic::error(
                    "TRIGGER_DURATION_OUT_OF_RANGE",
                    format!("{path}.lifetime.duration_ms"),
                    format!("duration must be from 1 through {MAX_DURATION_MS} milliseconds"),
                    "choose a positive duration no longer than one hour",
                ));
            }
            CompiledRuleLifetime::DurationMs {
                duration_ms: value.duration_ms,
            }
        }
    }
}

fn resolve_target(
    id: &str,
    path: &str,
    phases: &BTreeMap<String, PhaseHandle>,
    diagnostics: &mut Vec<Diagnostic>,
) -> CompiledTarget {
    if id == "baseline" {
        CompiledTarget::Baseline
    } else if let Some(handle) = phases.get(id) {
        CompiledTarget::Phase(*handle)
    } else {
        diagnostics.push(Diagnostic::error(
            "UNKNOWN_AUTOMATION_TARGET",
            path,
            format!("automation target {id:?} is not baseline or a declared phase"),
            "declare the phase or correct the target",
        ));
        CompiledTarget::Baseline
    }
}

fn detect_static_conflicts(
    rules: &[CompiledRule],
    baseline: &CanonicalListenConfig,
    phases: &[CompiledPhase],
    definitions: &BTreeMap<String, PhaseDefinition>,
    event_definitions: &BTreeMap<String, EventDefinition>,
    events: &[CompiledEvent],
    diagnostics: &mut Vec<Diagnostic>,
) {
    for (index, left) in rules.iter().enumerate() {
        for right in &rules[index + 1..] {
            let overlapping_event = matches!(
                (&left.source, &right.source),
                (
                    CompiledRuleSource::ApplicationEvent { event: left_event, predicates: left_predicates },
                    CompiledRuleSource::ApplicationEvent { event: right_event, predicates: right_predicates }
                ) if left_event == right_event
                    && events.get(left_event.0 as usize).is_some_and(|event| {
                        event_definitions.get(&event.id).is_some_and(|definition| {
                            event_predicates_overlap(
                                left_predicates,
                                right_predicates,
                                &definition.attributes,
                            )
                        })
                    })
            );
            if overlapping_event
                && left.priority == right.priority
                && !static_targets_equivalent(
                    left.target,
                    right.target,
                    baseline,
                    phases,
                    definitions,
                )
            {
                diagnostics.push(Diagnostic::error(
                    "STATIC_TRIGGER_CONFLICT",
                    "$.automation.rules",
                    format!("rules {:?} and {:?} match the same event at equal priority but select different targets", left.id, right.id),
                    "change a priority, group, predicate, or target so the winner is unambiguous",
                ));
            }
        }
    }
}

fn event_predicates_overlap(
    left: &BTreeMap<String, AttributePredicate>,
    right: &BTreeMap<String, AttributePredicate>,
    attributes: &BTreeMap<String, AttributeType>,
) -> bool {
    left.keys().chain(right.keys()).all(|name| {
        let Some(left) = left.get(name) else {
            return true;
        };
        let Some(right) = right.get(name) else {
            return true;
        };
        let Some(attribute_type) = attributes.get(name) else {
            return true;
        };
        predicate_constraints_overlap(left, right, *attribute_type)
    })
}

fn predicate_constraints_overlap(
    left: &AttributePredicate,
    right: &AttributePredicate,
    attribute_type: AttributeType,
) -> bool {
    enum Constraint<'a> {
        Equals(&'a AttributeValue),
        NotEquals(&'a AttributeValue),
        Present,
        Absent,
        Invalid,
    }

    fn constraint(predicate: &AttributePredicate) -> Constraint<'_> {
        match (
            predicate.equals.as_ref(),
            predicate.not_equals.as_ref(),
            predicate.present,
        ) {
            (Some(value), None, None) => Constraint::Equals(value),
            (None, Some(value), None) => Constraint::NotEquals(value),
            (None, None, Some(true)) => Constraint::Present,
            (None, None, Some(false)) => Constraint::Absent,
            _ => Constraint::Invalid,
        }
    }
    match (constraint(left), constraint(right)) {
        (Constraint::Absent, Constraint::Absent) => true,
        (Constraint::Absent, _) | (_, Constraint::Absent) => false,
        (Constraint::Equals(left), Constraint::Equals(right)) => left == right,
        (Constraint::Equals(left), Constraint::NotEquals(right))
        | (Constraint::NotEquals(right), Constraint::Equals(left)) => left != right,
        (Constraint::NotEquals(left), Constraint::NotEquals(right)) => {
            attribute_type != AttributeType::Boolean || left == right
        }
        (Constraint::Invalid, _) | (_, Constraint::Invalid) => true,
        _ => true,
    }
}

fn static_targets_equivalent(
    left: CompiledTarget,
    right: CompiledTarget,
    baseline: &CanonicalListenConfig,
    phases: &[CompiledPhase],
    definitions: &BTreeMap<String, PhaseDefinition>,
) -> bool {
    let resolve = |target| match target {
        CompiledTarget::Baseline => (baseline, &[][..]),
        CompiledTarget::Phase(handle) => {
            let phase = &phases[handle.0 as usize];
            (
                &phase.desired,
                definitions[&phase.id].runtime_context_slots.as_slice(),
            )
        }
    };
    let (left_config, left_slots) = resolve(left);
    let (right_config, right_slots) = resolve(right);
    left_config == right_config && left_slots == right_slots
}

fn validate_limit(
    actual: usize,
    maximum: usize,
    code: &str,
    path: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if actual > maximum {
        diagnostics.push(Diagnostic::error(
            code,
            path,
            format!("declares {actual} entries; maximum is {maximum}"),
            "reduce the policy size or split it into separate session policies",
        ));
    }
}

pub(crate) fn validate_automation_ids(
    definition: &AutomationDefinition,
    validate: impl Fn(&str, &str, &mut Vec<Diagnostic>),
    diagnostics: &mut Vec<Diagnostic>,
) {
    for id in definition.events.keys() {
        validate(id, &format!("$.automation.events.{id}"), diagnostics);
        for attribute in definition.events[id].attributes.keys() {
            validate(
                attribute,
                &format!("$.automation.events.{id}.attributes.{attribute}"),
                diagnostics,
            );
        }
    }
    for id in definition.context_slots.keys() {
        validate(id, &format!("$.automation.context_slots.{id}"), diagnostics);
    }
    for (id, rule) in &definition.rules {
        validate(id, &format!("$.automation.rules.{id}"), diagnostics);
        validate(
            &rule.group,
            &format!("$.automation.rules.{id}.group"),
            diagnostics,
        );
    }
}
