use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use language_tags::LanguageTag;
use listen_config_core::{
    AttributePredicate, AttributeType, CompiledRule, CompiledRuleLifetime, CompiledRuleSource,
    CompiledTarget, ContextSlotHandle, GroupHandle, LanguageStrategy, RuleEffective, RuleHandle,
    TranscriptSpeaker, VocabularyOverflow,
};
use listen_config_deepgram::{
    ConversationRole, ProviderControlEvent, ProviderSignalEvent, ProviderSignalEventRef,
    RawFluxTurnEvent,
};
use listen_config_runtime::{
    ConnectionEpoch, ContextGeneration, EventOutcome, GeneratedTarget, GeneratedTargetExplanation,
    ListenTarget, RequestOutcome, RuntimeError, RuntimeOptions, RuntimeSession, SessionAction,
    SessionSnapshot, TimeoutOutcome, TransitionId, TransportFailure, TransportOutcome,
};
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

use crate::plan::{PatternRef, RuleMatcher};
use crate::{
    ApplicationEvent, AttributeValueRef, CommittedTranscript, ContextSnapshot,
    ContextUpdateOutcome, DecisionExplanation, DecisionOutcome, DecisionSource, DecisionStatus,
    EventAttribute, InputSequence, LanguageObservation, RuntimeTerm, SelectionSnapshot,
    TriggerDeadline, TriggerError, TriggerInput, TriggerPlan, TurnSignal,
};

const KEYTERM_LIMIT: usize = 100;
const KEYTERM_TOKEN_LIMIT: usize = 500;

#[derive(Clone)]
struct Activation {
    rule: RuleHandle,
    target: CompiledTarget,
    priority: u8,
    activated_at: InputSequence,
    generation: u64,
    expiration: ActivationExpiration,
}

#[derive(Clone)]
enum ActivationExpiration {
    Persistent,
    NextUserTurn,
    UntilEvent(listen_config_core::EventHandle),
    Deadline { at: Instant, duration: Duration },
}

#[derive(Clone, Default)]
struct ContextState {
    generation: u64,
    terms: Vec<RuntimeTerm>,
}

/// A validated context replacement that has not yet mutated the session.
pub struct ContextUpdatePreview {
    slot: ContextSlotHandle,
    expected_generation: u64,
    replacement: ContextState,
    composition: Composition,
    canonical: listen_config_core::CanonicalListenConfig,
    selection: crate::SelectionFingerprint,
}

impl ContextUpdatePreview {
    /// Returns the complete canonical configuration that would result from committing the update.
    pub fn canonical_config(&self) -> &listen_config_core::CanonicalListenConfig {
        &self.canonical
    }
}

pub struct AutomationSession {
    plan: Arc<TriggerPlan>,
    runtime: RuntimeSession,
    active: Vec<Option<Activation>>,
    deferred: Vec<Option<Activation>>,
    context: Vec<ContextState>,
    manual_override: Option<CompiledTarget>,
    selected_base: CompiledTarget,
    language_lock: Option<String>,
    language_candidate: Option<(String, u8)>,
    user_speaking: bool,
    last_sequence: Option<InputSequence>,
    next_activation_generation: u64,
    matched: Vec<bool>,
    match_buffer: Vec<RuleHandle>,
    batch_candidates: Vec<Option<RuleHandle>>,
    sensitive_matches: Vec<bool>,
    insensitive_matches: Vec<bool>,
    sensitive_text: String,
    insensitive_text: String,
    last_explanation: DecisionExplanation,
}

impl AutomationSession {
    pub fn new(
        policy: Arc<listen_config_core::CompiledPolicy>,
    ) -> Result<Self, crate::TriggerPlanError> {
        let plan = TriggerPlan::compile(policy)?;
        Ok(Self::with_plan(plan))
    }

    pub fn with_plan(plan: Arc<TriggerPlan>) -> Self {
        Self::with_plan_and_runtime_options(plan, RuntimeOptions::default())
            .expect("default runtime options are valid")
    }

    /// Builds a selector with explicit acknowledgement timing for its runtime session.
    pub fn with_plan_and_runtime_options(
        plan: Arc<TriggerPlan>,
        runtime_options: RuntimeOptions,
    ) -> Result<Self, RuntimeError> {
        let policy = Arc::clone(plan.policy());
        let selected_base = plan.policy.automation.fallback;
        let mut runtime = RuntimeSession::with_options(policy, runtime_options)?;
        let selected = listen_target(selected_base);
        if selected != ListenTarget::Baseline {
            runtime
                .request_target(selected)
                .expect("compiled automation fallback is a valid target");
        }
        let groups = plan.policy.automation.groups.len();
        let slots = plan.policy.automation.context_slots.len();
        let rules = plan.policy.automation.rules.len();
        let sensitive_patterns = plan.sensitive_patterns.len();
        let insensitive_patterns = plan.insensitive_patterns.len();
        let selected_target = runtime.desired();
        Ok(Self {
            plan,
            runtime,
            active: vec![None; groups],
            deferred: vec![None; groups],
            context: (0..slots).map(|_| ContextState::default()).collect(),
            manual_override: None,
            selected_base,
            language_lock: None,
            language_candidate: None,
            user_speaking: false,
            last_sequence: None,
            next_activation_generation: 1,
            matched: vec![false; rules],
            match_buffer: Vec::with_capacity(rules),
            batch_candidates: vec![None; groups],
            sensitive_matches: vec![false; sensitive_patterns],
            insensitive_matches: vec![false; insensitive_patterns],
            sensitive_text: String::new(),
            insensitive_text: String::new(),
            last_explanation: DecisionExplanation {
                sequence: None,
                status: DecisionStatus::Unchanged,
                source: DecisionSource::Fallback,
                winning_rule: None,
                group: None,
                priority: None,
                lifetime: None,
                base_target: selected_base,
                selected: selected_target,
                matched_rules: 0,
                conflicting_rules: None,
                runtime_outcome: None,
                language_lock: None,
                context_generations: Vec::new(),
            },
        })
    }

    pub fn plan(&self) -> &Arc<TriggerPlan> {
        &self.plan
    }

    pub fn runtime(&self) -> &RuntimeSession {
        &self.runtime
    }

    pub fn process(
        &mut self,
        sequence: InputSequence,
        now: Instant,
        input: TriggerInput<'_>,
    ) -> Result<DecisionOutcome, TriggerError> {
        self.process_batch(sequence, now, std::slice::from_ref(&input))
    }

    pub fn process_batch(
        &mut self,
        sequence: InputSequence,
        now: Instant,
        inputs: &[TriggerInput<'_>],
    ) -> Result<DecisionOutcome, TriggerError> {
        let previous = self.runtime.desired();
        if let Some(last) = self.last_sequence {
            if sequence == last {
                return Ok(self.ignored_outcome(DecisionStatus::IgnoredDuplicate));
            }
            if sequence < last {
                return Ok(self.ignored_outcome(DecisionStatus::IgnoredOutOfOrder));
            }
        }
        self.validate_inputs(inputs)?;
        self.last_sequence = Some(sequence);

        let previous_base = self.selected_base;
        let was_speaking = self.user_speaking;
        let ended = inputs
            .iter()
            .any(|input| matches!(input, TriggerInput::Turn(TurnSignal::UserEnded)));
        let started = inputs
            .iter()
            .any(|input| matches!(input, TriggerInput::Turn(TurnSignal::UserStarted)));

        self.expire_candidates(now, sequence, inputs, ended);
        if ended {
            self.user_speaking = false;
            self.activate_deferred(now)?;
        }
        if started && !ended {
            self.user_speaking = true;
        }

        self.collect_matches(inputs);
        let matched_rules = self.match_buffer.len();
        let mut conflict = self.resolve_batch_candidates();
        if conflict.is_none() {
            for index in 0..self.batch_candidates.len() {
                let Some(candidate) = self.batch_candidates[index] else {
                    continue;
                };
                let rule = self.rule(candidate);
                let group = rule.group;
                let effective = rule.effective;
                let activation = self.activation(
                    rule.handle,
                    rule.target,
                    rule.priority,
                    rule.lifetime,
                    sequence,
                    now,
                )?;
                if effective == RuleEffective::BeforeNextUserTurn && was_speaking && !ended {
                    self.deferred[group.0 as usize] = Some(activation);
                } else {
                    self.active[group.0 as usize] = Some(activation);
                }
            }
        }

        let winner = self.select_winner();
        if conflict.is_none() {
            conflict = winner.conflict;
        }
        if conflict.is_none() {
            self.selected_base = winner.target;
        }

        let committed_user_turn = inputs.iter().any(|input| {
            matches!(
                input,
                TriggerInput::Transcript(CommittedTranscript {
                    speaker: TranscriptSpeaker::User,
                    text,
                }) if !text.trim().is_empty()
            )
        });
        let language_state_before = (committed_user_turn
            && self.language_lock.is_none()
            && inputs
                .iter()
                .any(|input| matches!(input, TriggerInput::Language(_))))
        .then(|| (self.language_lock.clone(), self.language_candidate.clone()));
        let mut language_changed = false;
        if committed_user_turn {
            for input in inputs {
                if let TriggerInput::Language(observation) = input {
                    language_changed |= self.observe_language(*observation);
                }
            }
        }

        let reconciliation =
            if conflict.is_none() && (self.selected_base != previous_base || language_changed) {
                match self.reconcile_selected() {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        self.selected_base = previous_base;
                        if let Some((language_lock, language_candidate)) = language_state_before {
                            self.language_lock = language_lock;
                            self.language_candidate = language_candidate;
                        }
                        return Err(error);
                    }
                }
            } else {
                None
            };
        let selected = self.runtime.desired();
        let status = if conflict.is_some() {
            DecisionStatus::Conflict
        } else if selected != previous {
            DecisionStatus::Selected
        } else {
            DecisionStatus::Unchanged
        };
        let outcome = DecisionOutcome {
            status,
            previous,
            selected,
            winning_rule: winner.rule,
            conflicting_rules: conflict,
            matched_rules,
            runtime_outcome: reconciliation,
            late_for_current_turn: was_speaking && matched_rules > 0 && !ended,
        };
        self.record_explanation(Some(sequence), &outcome, winner.group);
        Ok(outcome)
    }

    pub fn process_provider_signal(
        &mut self,
        epoch: ConnectionEpoch,
        sequence: InputSequence,
        now: Instant,
        signal: &ProviderSignalEvent,
    ) -> Result<DecisionOutcome, TriggerError> {
        if epoch != self.runtime.connection_epoch() {
            return Ok(self.ignored_outcome(DecisionStatus::IgnoredStaleEpoch));
        }
        match signal {
            ProviderSignalEvent::RawFluxTurn(turn) => match turn.event {
                RawFluxTurnEvent::StartOfTurn => {
                    self.process(sequence, now, TriggerInput::Turn(TurnSignal::UserStarted))
                }
                RawFluxTurnEvent::EndOfTurn => {
                    let languages: Vec<_> = turn.languages.iter().map(String::as_str).collect();
                    let inputs = [
                        TriggerInput::Transcript(CommittedTranscript {
                            speaker: TranscriptSpeaker::User,
                            text: &turn.transcript,
                        }),
                        TriggerInput::Language(LanguageObservation {
                            languages: &languages,
                        }),
                        TriggerInput::Turn(TurnSignal::UserEnded),
                    ];
                    self.process_batch(sequence, now, &inputs)
                }
                RawFluxTurnEvent::Update
                | RawFluxTurnEvent::EagerEndOfTurn
                | RawFluxTurnEvent::TurnResumed => Ok(self.no_input_outcome()),
            },
            ProviderSignalEvent::VoiceAgentConversation(conversation) => {
                let speaker = match conversation.role {
                    ConversationRole::User => TranscriptSpeaker::User,
                    ConversationRole::Assistant => TranscriptSpeaker::Assistant,
                };
                if speaker == TranscriptSpeaker::User {
                    let languages: Vec<_> =
                        conversation.languages.iter().map(String::as_str).collect();
                    let inputs = [
                        TriggerInput::Transcript(CommittedTranscript {
                            speaker,
                            text: &conversation.content,
                        }),
                        TriggerInput::Language(LanguageObservation {
                            languages: &languages,
                        }),
                        TriggerInput::Turn(TurnSignal::UserEnded),
                    ];
                    self.process_batch(sequence, now, &inputs)
                } else {
                    self.process(
                        sequence,
                        now,
                        TriggerInput::Transcript(CommittedTranscript {
                            speaker,
                            text: &conversation.content,
                        }),
                    )
                }
            }
            ProviderSignalEvent::VoiceAgentUserStartedSpeaking => {
                self.process(sequence, now, TriggerInput::Turn(TurnSignal::UserStarted))
            }
            _ => Ok(self.no_input_outcome()),
        }
    }

    pub fn process_provider_signal_ref(
        &mut self,
        epoch: ConnectionEpoch,
        sequence: InputSequence,
        now: Instant,
        signal: &ProviderSignalEventRef<'_>,
    ) -> Result<DecisionOutcome, TriggerError> {
        if epoch != self.runtime.connection_epoch() {
            return Ok(self.ignored_outcome(DecisionStatus::IgnoredStaleEpoch));
        }
        match signal {
            ProviderSignalEventRef::RawFluxTurn(turn) => match turn.event {
                RawFluxTurnEvent::StartOfTurn => {
                    self.process(sequence, now, TriggerInput::Turn(TurnSignal::UserStarted))
                }
                RawFluxTurnEvent::EndOfTurn => self.process_batch(
                    sequence,
                    now,
                    &[
                        TriggerInput::Transcript(CommittedTranscript {
                            speaker: TranscriptSpeaker::User,
                            text: turn.transcript,
                        }),
                        TriggerInput::Language(LanguageObservation {
                            languages: &turn.languages,
                        }),
                        TriggerInput::Turn(TurnSignal::UserEnded),
                    ],
                ),
                RawFluxTurnEvent::Update
                | RawFluxTurnEvent::EagerEndOfTurn
                | RawFluxTurnEvent::TurnResumed => Ok(self.no_input_outcome()),
            },
            ProviderSignalEventRef::VoiceAgentConversation(conversation) => {
                let speaker = match conversation.role {
                    ConversationRole::User => TranscriptSpeaker::User,
                    ConversationRole::Assistant => TranscriptSpeaker::Assistant,
                };
                if speaker == TranscriptSpeaker::User {
                    self.process_batch(
                        sequence,
                        now,
                        &[
                            TriggerInput::Transcript(CommittedTranscript {
                                speaker,
                                text: conversation.content,
                            }),
                            TriggerInput::Language(LanguageObservation {
                                languages: &conversation.languages,
                            }),
                            TriggerInput::Turn(TurnSignal::UserEnded),
                        ],
                    )
                } else {
                    self.process(
                        sequence,
                        now,
                        TriggerInput::Transcript(CommittedTranscript {
                            speaker,
                            text: conversation.content,
                        }),
                    )
                }
            }
            ProviderSignalEventRef::VoiceAgentUserStartedSpeaking => {
                self.process(sequence, now, TriggerInput::Turn(TurnSignal::UserStarted))
            }
            _ => Ok(self.no_input_outcome()),
        }
    }

    pub fn set_manual_phase(&mut self, id: &str) -> Result<DecisionOutcome, TriggerError> {
        let handle = self
            .plan
            .policy
            .phase_handle(id)
            .ok_or_else(|| RuntimeError::UnknownPhase(id.to_owned()))?;
        self.update_manual_override(Some(CompiledTarget::Phase(handle)))
    }

    pub fn set_manual_baseline(&mut self) -> Result<DecisionOutcome, TriggerError> {
        self.update_manual_override(Some(CompiledTarget::Baseline))
    }

    pub fn clear_manual_override(&mut self) -> Result<DecisionOutcome, TriggerError> {
        self.update_manual_override(None)
    }

    fn update_manual_override(
        &mut self,
        target: Option<CompiledTarget>,
    ) -> Result<DecisionOutcome, TriggerError> {
        let previous = self.runtime.desired();
        self.manual_override = target;
        let winner = self.select_winner();
        let runtime_outcome = if winner.conflict.is_none() {
            self.selected_base = winner.target;
            self.reconcile_selected()?
        } else {
            None
        };
        let selected = self.runtime.desired();
        let outcome = DecisionOutcome {
            status: if winner.conflict.is_some() {
                DecisionStatus::Conflict
            } else if selected != previous {
                DecisionStatus::Selected
            } else {
                DecisionStatus::Unchanged
            },
            previous,
            selected,
            winning_rule: winner.rule,
            conflicting_rules: winner.conflict,
            matched_rules: 0,
            runtime_outcome,
            late_for_current_turn: false,
        };
        self.record_explanation(None, &outcome, winner.group);
        Ok(outcome)
    }

    pub fn clear_group(&mut self, group: GroupHandle) -> Result<DecisionOutcome, TriggerError> {
        let index = group.0 as usize;
        if index >= self.active.len() {
            return Err(TriggerError::InvalidGroup(group));
        }
        let previous = self.runtime.desired();
        self.active[index] = None;
        self.deferred[index] = None;
        let winner = self.select_winner();
        let runtime_outcome = if winner.conflict.is_none() {
            self.selected_base = winner.target;
            self.reconcile_selected()?
        } else {
            None
        };
        let selected = self.runtime.desired();
        let outcome = DecisionOutcome {
            status: if winner.conflict.is_some() {
                DecisionStatus::Conflict
            } else if selected != previous {
                DecisionStatus::Selected
            } else {
                DecisionStatus::Unchanged
            },
            previous,
            selected,
            winning_rule: winner.rule,
            conflicting_rules: winner.conflict,
            matched_rules: 0,
            runtime_outcome,
            late_for_current_turn: false,
        };
        self.record_explanation(None, &outcome, winner.group);
        Ok(outcome)
    }

    pub fn replace_context(
        &mut self,
        slot: ContextSlotHandle,
        terms: &[RuntimeTerm],
    ) -> Result<ContextUpdateOutcome, TriggerError> {
        let preview = self.preview_context(slot, terms)?;
        self.commit_context(preview)
    }

    /// Validates and composes a complete context update without changing selector or runtime state.
    pub fn preview_context(
        &self,
        slot: ContextSlotHandle,
        terms: &[RuntimeTerm],
    ) -> Result<ContextUpdatePreview, TriggerError> {
        let definition = self
            .plan
            .policy
            .automation
            .context_slots
            .get(slot.0 as usize)
            .ok_or(TriggerError::InvalidContextSlot(slot))?;
        let mut normalized = BTreeMap::new();
        for term in terms {
            let priority = term.priority.unwrap_or(definition.default_priority);
            if priority > 100 {
                return Err(TriggerError::InvalidContextPriority);
            }
            let value = normalize_term(&term.value)?;
            normalized
                .entry(value)
                .and_modify(|existing: &mut u8| *existing = (*existing).max(priority))
                .or_insert(priority);
        }
        if normalized.len() > definition.max_terms as usize {
            return Err(TriggerError::ContextSlotLimit {
                maximum: definition.max_terms,
            });
        }
        let next_generation = self.context[slot.0 as usize]
            .generation
            .checked_add(1)
            .ok_or(TriggerError::ContextGenerationExhausted)?;
        let replacement = ContextState {
            generation: next_generation,
            terms: normalized
                .into_iter()
                .map(|(value, priority)| RuntimeTerm {
                    value,
                    priority: Some(priority),
                })
                .collect(),
        };
        let composition = self.compose_selected_with_context(Some((slot, &replacement)))?;
        let canonical = match &composition.target {
            ComposedTarget::Static(target) => self.runtime.config_for_target(*target)?.clone(),
            ComposedTarget::Generated(target) => target.config.clone(),
        };
        Ok(ContextUpdatePreview {
            slot,
            expected_generation: self.context[slot.0 as usize].generation,
            replacement,
            composition,
            canonical,
            selection: self.selection_fingerprint(),
        })
    }

    /// Atomically commits a context preview created from the current session state.
    pub fn commit_context(
        &mut self,
        preview: ContextUpdatePreview,
    ) -> Result<ContextUpdateOutcome, TriggerError> {
        if self.context[preview.slot.0 as usize].generation != preview.expected_generation
            || !self.selection_matches(&preview.selection)
        {
            return Err(TriggerError::ContextPreviewStale);
        }
        let ContextUpdatePreview {
            slot,
            replacement,
            composition,
            ..
        } = preview;
        let generation = replacement.generation;
        let old = std::mem::replace(&mut self.context[slot.0 as usize], replacement);
        let runtime_outcome = match self.request_composed(composition.target) {
            Ok(outcome) => outcome,
            Err(error) => {
                self.context[slot.0 as usize] = old;
                return Err(error);
            }
        };
        Ok(ContextUpdateOutcome {
            slot,
            generation,
            excluded_terms: composition.excluded_terms,
            estimated_tokens: composition.estimated_tokens,
            token_limit_warning: composition.estimated_tokens > KEYTERM_TOKEN_LIMIT,
            runtime_outcome,
        })
    }

    pub fn clear_context(
        &mut self,
        slot: ContextSlotHandle,
    ) -> Result<ContextUpdateOutcome, TriggerError> {
        self.replace_context(slot, &[])
    }

    pub fn context_snapshot(
        &self,
        slot: ContextSlotHandle,
    ) -> Result<ContextSnapshot, TriggerError> {
        let state = self
            .context
            .get(slot.0 as usize)
            .ok_or(TriggerError::InvalidContextSlot(slot))?;
        Ok(ContextSnapshot {
            slot,
            generation: state.generation,
            terms: state.terms.clone(),
        })
    }

    pub fn reset_language_lock(&mut self) -> Result<Option<RequestOutcome>, TriggerError> {
        self.language_lock = None;
        self.language_candidate = None;
        self.reconcile_selected()
    }

    pub fn next_trigger_deadline(&self) -> Option<TriggerDeadline> {
        self.plan
            .deadline_expiration_groups
            .iter()
            .filter_map(|group| {
                let activation = self.active[group.0 as usize].as_ref()?;
                let ActivationExpiration::Deadline { at, .. } = activation.expiration else {
                    return None;
                };
                Some(TriggerDeadline {
                    group: *group,
                    activation_generation: activation.generation,
                    at,
                })
            })
            .min_by_key(|deadline| deadline.at)
    }

    pub fn handle_trigger_deadline(
        &mut self,
        deadline: TriggerDeadline,
        now: Instant,
    ) -> Result<DecisionOutcome, TriggerError> {
        let previous = self.runtime.desired();
        let Some(Some(activation)) = self.active.get(deadline.group.0 as usize) else {
            return Ok(self.deadline_outcome(DecisionStatus::DeadlineStale, previous));
        };
        if activation.generation != deadline.activation_generation {
            return Ok(self.deadline_outcome(DecisionStatus::DeadlineStale, previous));
        }
        let ActivationExpiration::Deadline { at, .. } = activation.expiration else {
            return Ok(self.deadline_outcome(DecisionStatus::DeadlineStale, previous));
        };
        if at != deadline.at {
            return Ok(self.deadline_outcome(DecisionStatus::DeadlineStale, previous));
        }
        if now < at {
            return Ok(self.deadline_outcome(DecisionStatus::DeadlineNotDue, previous));
        }
        self.active[deadline.group.0 as usize] = None;
        let winner = self.select_winner();
        let runtime_outcome = if winner.conflict.is_none() {
            self.selected_base = winner.target;
            self.reconcile_selected()?
        } else {
            None
        };
        let selected = self.runtime.desired();
        let outcome = DecisionOutcome {
            status: if winner.conflict.is_some() {
                DecisionStatus::Conflict
            } else if selected == previous {
                DecisionStatus::Unchanged
            } else {
                DecisionStatus::Selected
            },
            previous,
            selected,
            winning_rule: winner.rule,
            conflicting_rules: winner.conflict,
            matched_rules: 0,
            runtime_outcome,
            late_for_current_turn: false,
        };
        self.record_explanation(None, &outcome, winner.group);
        Ok(outcome)
    }

    pub fn snapshot(&self) -> SelectionSnapshot {
        SelectionSnapshot {
            selected: self.runtime.desired(),
            manual_override: self.manual_override.map(listen_target),
            language_lock: self.language_lock.clone(),
            user_speaking: self.user_speaking,
            last_sequence: self.last_sequence,
            active_groups: self.active.iter().filter(|value| value.is_some()).count(),
            deferred_groups: self.deferred.iter().filter(|value| value.is_some()).count(),
        }
    }

    pub fn explain_last_decision(&self) -> &DecisionExplanation {
        &self.last_explanation
    }

    /// Returns whether a manual selection currently overrides automatic candidates.
    pub fn has_manual_override(&self) -> bool {
        self.manual_override.is_some()
    }

    /// Captures the workflow identity that produced the currently selected configuration.
    pub fn selection_fingerprint(&self) -> crate::SelectionFingerprint {
        let group = self.last_explanation.group;
        crate::SelectionFingerprint {
            manual_override: self.manual_override,
            base_target: self.selected_base,
            group,
            winning_rule: self.last_explanation.winning_rule,
            activation_generation: group
                .and_then(|group| self.active[group.0 as usize].as_ref())
                .map(|activation| activation.generation),
            language_lock: self.language_lock.clone(),
            context_generations: self
                .base_context_slots(self.selected_base)
                .iter()
                .map(|slot| (*slot, self.context[slot.0 as usize].generation))
                .collect(),
        }
    }

    /// Compares a captured selection fingerprint without allocating.
    pub fn selection_matches(&self, fingerprint: &crate::SelectionFingerprint) -> bool {
        if self.manual_override != fingerprint.manual_override
            || self.selected_base != fingerprint.base_target
            || self.last_explanation.group != fingerprint.group
            || self.last_explanation.winning_rule != fingerprint.winning_rule
            || self.language_lock != fingerprint.language_lock
        {
            return false;
        }
        let activation_generation = fingerprint
            .group
            .and_then(|group| self.active[group.0 as usize].as_ref())
            .map(|activation| activation.generation);
        if activation_generation != fingerprint.activation_generation {
            return false;
        }
        let slots = self.base_context_slots(self.selected_base);
        slots.len() == fingerprint.context_generations.len()
            && slots.iter().zip(&fingerprint.context_generations).all(
                |(slot, (expected_slot, generation))| {
                    slot == expected_slot && self.context[slot.0 as usize].generation == *generation
                },
            )
    }

    pub fn next_action(&mut self, now: Instant) -> Result<Option<SessionAction>, RuntimeError> {
        self.runtime.next_action(now)
    }

    pub fn submit_next(
        &mut self,
        now: Instant,
        submit: impl FnOnce(
            listen_config_runtime::PreparedSessionAction<'_>,
        ) -> listen_config_runtime::SubmissionDisposition,
    ) -> Result<listen_config_runtime::SubmissionOutcome, RuntimeError> {
        self.runtime.submit_next(now, submit)
    }

    pub fn activate_pending_acknowledgement(
        &mut self,
        transition_id: TransitionId,
        now: Instant,
    ) -> Result<Instant, RuntimeError> {
        self.runtime
            .activate_pending_acknowledgement(transition_id, now)
    }

    pub fn restore_runtime_applied(&mut self) -> Option<RequestOutcome> {
        self.runtime.restore_applied()
    }

    pub fn request_runtime_baseline(&mut self) -> Result<RequestOutcome, RuntimeError> {
        self.runtime.request_baseline()
    }

    pub fn reconcile_current_selection(&mut self) -> Result<Option<RequestOutcome>, TriggerError> {
        self.reconcile_selected()
    }

    pub fn handle_provider_event(
        &mut self,
        epoch: ConnectionEpoch,
        event: ProviderControlEvent,
        now: Instant,
    ) -> EventOutcome {
        self.runtime.handle_provider_event(epoch, event, now)
    }

    pub fn handle_timeout(&mut self, transition: TransitionId, now: Instant) -> TimeoutOutcome {
        self.runtime.handle_timeout(transition, now)
    }

    pub fn transport_lost(
        &mut self,
        epoch: ConnectionEpoch,
        failure: TransportFailure,
    ) -> TransportOutcome {
        self.runtime.transport_lost(epoch, failure)
    }

    pub fn restart_connection(&mut self) -> Result<ConnectionEpoch, RuntimeError> {
        self.runtime.restart_connection()
    }

    pub fn runtime_snapshot(&self) -> SessionSnapshot {
        self.runtime.snapshot()
    }

    fn validate_inputs(&self, inputs: &[TriggerInput<'_>]) -> Result<(), TriggerError> {
        for input in inputs {
            match input {
                TriggerInput::ApplicationEvent(event) => {
                    let definition = self
                        .plan
                        .policy
                        .automation
                        .events
                        .get(event.event.0 as usize)
                        .ok_or(TriggerError::InvalidEvent(event.event))?;
                    for (index, attribute) in event.attributes.iter().enumerate() {
                        if event.attributes[..index]
                            .iter()
                            .any(|previous| previous.name == attribute.name)
                        {
                            return Err(TriggerError::DuplicateEventAttribute(
                                attribute.name.to_owned(),
                            ));
                        }
                        let valid = definition
                            .attributes
                            .get(attribute.name)
                            .is_some_and(|kind| attribute_type_matches(*kind, attribute.value));
                        if !valid {
                            return Err(TriggerError::InvalidEventAttribute {
                                name: attribute.name.to_owned(),
                            });
                        }
                    }
                }
                TriggerInput::Language(observation) => {
                    for language in observation.languages {
                        let canonical = language
                            .parse::<LanguageTag>()
                            .is_ok_and(|tag| tag.to_string() == *language);
                        if !canonical {
                            return Err(TriggerError::InvalidLanguageObservation(
                                (*language).to_owned(),
                            ));
                        }
                    }
                }
                TriggerInput::Transcript(_) | TriggerInput::Turn(_) => {}
            }
        }
        Ok(())
    }

    fn expire_candidates(
        &mut self,
        now: Instant,
        sequence: InputSequence,
        inputs: &[TriggerInput<'_>],
        user_ended: bool,
    ) {
        if user_ended {
            for group in &self.plan.next_turn_expiration_groups {
                let activation = &mut self.active[group.0 as usize];
                if activation.as_ref().is_some_and(|activation| {
                    matches!(activation.expiration, ActivationExpiration::NextUserTurn)
                        && sequence > activation.activated_at
                }) {
                    *activation = None;
                }
            }
        }
        for input in inputs {
            let TriggerInput::ApplicationEvent(event) = input else {
                continue;
            };
            let Some(groups) = self
                .plan
                .event_expiration_groups
                .get(event.event.0 as usize)
            else {
                continue;
            };
            for group in groups {
                let activation = &mut self.active[group.0 as usize];
                if activation.as_ref().is_some_and(|activation| {
                    matches!(
                        activation.expiration,
                        ActivationExpiration::UntilEvent(expected) if expected == event.event
                    )
                }) {
                    *activation = None;
                }
            }
        }
        for group in &self.plan.deadline_expiration_groups {
            let activation = &mut self.active[group.0 as usize];
            if activation.as_ref().is_some_and(|activation| {
                matches!(
                    activation.expiration,
                    ActivationExpiration::Deadline { at, .. } if now >= at
                )
            }) {
                *activation = None;
            }
        }
    }

    fn activate_deferred(&mut self, now: Instant) -> Result<(), TriggerError> {
        for deferred in &self.deferred {
            if let Some(Activation {
                expiration: ActivationExpiration::Deadline { duration, .. },
                ..
            }) = deferred
            {
                now.checked_add(*duration)
                    .ok_or(TriggerError::DeadlineOverflow)?;
            }
        }
        for (active, deferred) in self.active.iter_mut().zip(&mut self.deferred) {
            if let Some(mut value) = deferred.take() {
                if let ActivationExpiration::Deadline { duration, .. } = value.expiration {
                    value.expiration = ActivationExpiration::Deadline {
                        at: now
                            .checked_add(duration)
                            .expect("deferred deadlines are prevalidated"),
                        duration,
                    };
                }
                *active = Some(value);
            }
        }
        Ok(())
    }

    fn collect_matches(&mut self, inputs: &[TriggerInput<'_>]) {
        self.matched.fill(false);
        self.match_buffer.clear();
        for input in inputs {
            match input {
                TriggerInput::ApplicationEvent(event) => self.match_event(*event),
                TriggerInput::Transcript(transcript) => self.match_transcript(*transcript),
                TriggerInput::Turn(TurnSignal::UserStarted) => {
                    for handle in &self.plan.turn_started_rules {
                        self.matched[handle.0 as usize] = true;
                    }
                }
                TriggerInput::Turn(TurnSignal::UserEnded) => {
                    for handle in &self.plan.turn_ended_rules {
                        self.matched[handle.0 as usize] = true;
                    }
                }
                TriggerInput::Language(observation) => self.match_language(*observation),
            }
        }
        for (index, matched) in self.matched.iter().copied().enumerate() {
            if matched {
                self.match_buffer.push(RuleHandle(index as u32));
            }
        }
    }

    fn match_event(&mut self, input: ApplicationEvent<'_>) {
        let Some(rules) = self.plan.event_rules.get(input.event.0 as usize) else {
            return;
        };
        for &handle in rules {
            let matches = match &self.rule(handle).source {
                CompiledRuleSource::ApplicationEvent { predicates, .. } => predicates
                    .iter()
                    .all(|(name, predicate)| predicate_matches(predicate, name, input.attributes)),
                _ => false,
            };
            if matches {
                self.matched[handle.0 as usize] = true;
            }
        }
    }

    fn match_transcript(&mut self, input: CommittedTranscript<'_>) {
        self.sensitive_text.clear();
        self.sensitive_text.extend(input.text.trim().nfc());
        self.insensitive_text.clear();
        self.insensitive_text
            .extend(self.sensitive_text.case_fold());
        self.sensitive_matches.fill(false);
        self.insensitive_matches.fill(false);
        if let Some(automaton) = &self.plan.sensitive_automaton {
            for found in automaton.find_overlapping_iter(&self.sensitive_text) {
                let index = found.pattern().as_usize();
                if phrase_boundary(
                    &self.sensitive_text,
                    found.start(),
                    found.end(),
                    &self.plan.sensitive_patterns[index],
                ) {
                    self.sensitive_matches[index] = true;
                }
            }
        }
        if let Some(automaton) = &self.plan.insensitive_automaton {
            for found in automaton.find_overlapping_iter(&self.insensitive_text) {
                let index = found.pattern().as_usize();
                if phrase_boundary(
                    &self.insensitive_text,
                    found.start(),
                    found.end(),
                    &self.plan.insensitive_patterns[index],
                ) {
                    self.insensitive_matches[index] = true;
                }
            }
        }
        for index in 0..self.plan.transcript_rules.len() {
            let handle = self.plan.transcript_rules[index];
            let Some(matcher) = self.plan.rule_matchers[handle.0 as usize].as_ref() else {
                continue;
            };
            if matcher.speaker == input.speaker && self.transcript_rule_matches(matcher) {
                self.matched[handle.0 as usize] = true;
            }
        }
    }

    fn transcript_rule_matches(&self, matcher: &RuleMatcher) -> bool {
        let text = if matcher.case_sensitive {
            &self.sensitive_text
        } else {
            &self.insensitive_text
        };
        matcher.exact.as_ref().is_none_or(|exact| text == exact)
            && (matcher.any.is_empty()
                || matcher
                    .any
                    .iter()
                    .any(|pattern| self.pattern_matched(*pattern)))
            && matcher
                .all
                .iter()
                .all(|pattern| self.pattern_matched(*pattern))
            && matcher
                .none
                .iter()
                .all(|pattern| !self.pattern_matched(*pattern))
            && (matcher.regex.is_empty() || matcher.regex.iter().any(|regex| regex.is_match(text)))
    }

    fn pattern_matched(&self, pattern: PatternRef) -> bool {
        if pattern.sensitive {
            self.sensitive_matches[pattern.index]
        } else {
            self.insensitive_matches[pattern.index]
        }
    }

    fn match_language(&mut self, observation: LanguageObservation<'_>) {
        for index in 0..self.plan.language_rules.len() {
            let handle = self.plan.language_rules[index];
            let matches = match &self.rule(handle).source {
                CompiledRuleSource::Language { any_of } => observation
                    .languages
                    .iter()
                    .any(|language| any_of.iter().any(|expected| expected == language)),
                _ => false,
            };
            if matches {
                self.matched[handle.0 as usize] = true;
            }
        }
    }

    fn resolve_batch_candidates(&mut self) -> Option<(RuleHandle, RuleHandle)> {
        self.batch_candidates.fill(None);
        let mut conflict = None;
        for handle in &self.match_buffer {
            let rule = self.rule(*handle);
            let group = rule.group.0 as usize;
            match self.batch_candidates[group] {
                None => self.batch_candidates[group] = Some(*handle),
                Some(current) => {
                    let current_rule = self.rule(current);
                    if rule.priority > current_rule.priority {
                        self.batch_candidates[group] = Some(*handle);
                    } else if rule.priority == current_rule.priority {
                        if !self.targets_equivalent(rule.target, current_rule.target) {
                            conflict.get_or_insert((current, *handle));
                        } else if handle < &current {
                            self.batch_candidates[group] = Some(*handle);
                        }
                    }
                }
            }
        }
        conflict
    }

    fn activation(
        &mut self,
        rule: RuleHandle,
        target: CompiledTarget,
        priority: u8,
        lifetime: CompiledRuleLifetime,
        sequence: InputSequence,
        now: Instant,
    ) -> Result<Activation, TriggerError> {
        let generation = self.next_activation_generation;
        self.next_activation_generation = self.next_activation_generation.wrapping_add(1).max(1);
        let expiration = match lifetime {
            CompiledRuleLifetime::Persistent => ActivationExpiration::Persistent,
            CompiledRuleLifetime::NextUserTurn => ActivationExpiration::NextUserTurn,
            CompiledRuleLifetime::UntilEvent { event } => ActivationExpiration::UntilEvent(event),
            CompiledRuleLifetime::DurationMs { duration_ms } => {
                let duration = Duration::from_millis(duration_ms);
                ActivationExpiration::Deadline {
                    at: now
                        .checked_add(duration)
                        .ok_or(TriggerError::DeadlineOverflow)?,
                    duration,
                }
            }
        };
        Ok(Activation {
            rule,
            target,
            priority,
            activated_at: sequence,
            generation,
            expiration,
        })
    }

    fn select_winner(&self) -> Winner {
        if let Some(target) = self.manual_override {
            return Winner {
                target,
                rule: None,
                group: None,
                conflict: None,
            };
        }
        let mut winner: Option<(GroupHandle, &Activation)> = None;
        let mut conflict = None;
        for (index, activation) in self.active.iter().enumerate() {
            let Some(activation) = activation.as_ref() else {
                continue;
            };
            match winner {
                None => winner = Some((GroupHandle(index as u32), activation)),
                Some((_, current)) if activation.priority > current.priority => {
                    winner = Some((GroupHandle(index as u32), activation));
                    conflict = None;
                }
                Some((_, current))
                    if activation.priority == current.priority
                        && !self.targets_equivalent(activation.target, current.target) =>
                {
                    conflict.get_or_insert((current.rule, activation.rule));
                }
                _ => {}
            }
        }
        if let Some((group, activation)) = winner {
            Winner {
                target: if conflict.is_some() {
                    self.selected_base
                } else {
                    activation.target
                },
                rule: Some(activation.rule),
                group: Some(group),
                conflict,
            }
        } else {
            Winner {
                target: self.plan.policy.automation.fallback,
                rule: None,
                group: None,
                conflict: None,
            }
        }
    }

    fn observe_language(&mut self, observation: LanguageObservation<'_>) -> bool {
        if self.language_lock.is_some() {
            return false;
        }
        let config = self.base_config(self.selected_base);
        let LanguageStrategy::DetectThenLock { candidates } = &config.language_strategy else {
            self.language_candidate = None;
            return false;
        };
        let selected = observation.languages.iter().find(|language| {
            candidates.is_empty() || candidates.iter().any(|candidate| candidate == **language)
        });
        let Some(selected) = selected else {
            self.language_candidate = None;
            return false;
        };
        let required = self.plan.policy.automation.language_confirmation_turns;
        match &mut self.language_candidate {
            Some((candidate, count)) if candidate == selected => *count = count.saturating_add(1),
            candidate => *candidate = Some(((*selected).to_owned(), 1)),
        }
        if self
            .language_candidate
            .as_ref()
            .is_some_and(|(_, count)| *count >= required)
        {
            self.language_lock = self.language_candidate.take().map(|(language, _)| language);
            return true;
        }
        false
    }

    fn reconcile_selected(&mut self) -> Result<Option<RequestOutcome>, TriggerError> {
        let composed = self.compose_selected()?;
        self.request_composed(composed.target)
    }

    fn request_composed(
        &mut self,
        target: ComposedTarget,
    ) -> Result<Option<RequestOutcome>, TriggerError> {
        let current = self.runtime.desired();
        let outcome = match target {
            ComposedTarget::Static(target) if current == target => return Ok(None),
            ComposedTarget::Static(target) => self.runtime.request_target(target)?,
            ComposedTarget::Generated(target) => self.runtime.request_generated(target)?,
        };
        Ok(Some(outcome))
    }

    fn compose_selected(&self) -> Result<Composition, TriggerError> {
        self.compose_selected_with_context(None)
    }

    fn compose_selected_with_context(
        &self,
        replacement: Option<(ContextSlotHandle, &ContextState)>,
    ) -> Result<Composition, TriggerError> {
        let base = listen_target(self.selected_base);
        let mut config = self.base_config(self.selected_base).clone();
        let static_terms = self.base_keyterms(self.selected_base);
        let slots = self.base_context_slots(self.selected_base);
        let mut terms: BTreeMap<String, u8> = static_terms
            .iter()
            .map(|term| (term.value.clone(), term.priority))
            .collect();
        let mut generations = Vec::new();
        let mut has_runtime_terms = false;
        for slot in slots {
            let state = replacement
                .filter(|(replacement_slot, _)| replacement_slot == slot)
                .map_or(&self.context[slot.0 as usize], |(_, state)| state);
            generations.push(ContextGeneration {
                slot: *slot,
                generation: state.generation,
            });
            for term in &state.terms {
                has_runtime_terms = true;
                let priority = term.priority.unwrap_or(50);
                terms
                    .entry(term.value.clone())
                    .and_modify(|current| *current = (*current).max(priority))
                    .or_insert(priority);
            }
        }
        let mut ranked: Vec<_> = terms.into_iter().collect();
        ranked.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        let mut excluded_terms = Vec::new();
        if ranked.len() > KEYTERM_LIMIT {
            match self.plan.policy.automation.context_overflow {
                VocabularyOverflow::Error => return Err(TriggerError::KeytermLimit),
                VocabularyOverflow::TruncateLowestPriority => {
                    excluded_terms = ranked
                        .drain(KEYTERM_LIMIT..)
                        .map(|(value, _)| value)
                        .collect();
                }
            }
        }
        config.keyterms = ranked.into_iter().map(|(value, _)| value).collect();
        let estimated_tokens = config
            .keyterms
            .iter()
            .map(|term| term.split_whitespace().count())
            .sum();

        let mut applied_language = None;
        if let (Some(language), LanguageStrategy::DetectThenLock { candidates }) =
            (&self.language_lock, &config.language_strategy)
            && (candidates.is_empty() || candidates.contains(language))
        {
            config.language_hints = vec![language.clone()];
            applied_language = Some(language.clone());
        }
        let dynamic = has_runtime_terms || applied_language.is_some();
        let target = if dynamic {
            ComposedTarget::Generated(GeneratedTarget {
                config,
                explanation: GeneratedTargetExplanation {
                    base,
                    context: generations,
                    language_lock: applied_language,
                    excluded_terms: excluded_terms.clone(),
                },
            })
        } else {
            ComposedTarget::Static(base)
        };
        Ok(Composition {
            target,
            excluded_terms,
            estimated_tokens,
        })
    }

    fn base_config(&self, target: CompiledTarget) -> &listen_config_core::CanonicalListenConfig {
        match target {
            CompiledTarget::Baseline => &self.plan.policy.baseline,
            CompiledTarget::Phase(handle) => {
                &self
                    .plan
                    .policy
                    .phase_by_handle(handle)
                    .expect("compiled automation targets are valid")
                    .desired
            }
        }
    }

    fn base_keyterms(&self, target: CompiledTarget) -> &[listen_config_core::CompiledKeyterm] {
        match target {
            CompiledTarget::Baseline => &self.plan.policy.baseline_keyterms,
            CompiledTarget::Phase(handle) => {
                &self
                    .plan
                    .policy
                    .phase_by_handle(handle)
                    .expect("compiled automation targets are valid")
                    .keyterms
            }
        }
    }

    fn base_context_slots(&self, target: CompiledTarget) -> &[ContextSlotHandle] {
        match target {
            CompiledTarget::Baseline => &[],
            CompiledTarget::Phase(handle) => {
                &self
                    .plan
                    .policy
                    .phase_by_handle(handle)
                    .expect("compiled automation targets are valid")
                    .context_slots
            }
        }
    }

    fn targets_equivalent(&self, left: CompiledTarget, right: CompiledTarget) -> bool {
        self.base_config(left) == self.base_config(right)
            && self.base_context_slots(left) == self.base_context_slots(right)
    }

    fn rule(&self, handle: RuleHandle) -> &CompiledRule {
        &self.plan.policy.automation.rules[handle.0 as usize]
    }

    fn record_explanation(
        &mut self,
        sequence: Option<InputSequence>,
        outcome: &DecisionOutcome,
        group: Option<GroupHandle>,
    ) {
        let (source, priority, lifetime) = if self.manual_override.is_some() {
            (DecisionSource::ManualOverride, None, None)
        } else if let Some(handle) = outcome.winning_rule {
            let rule = self.rule(handle);
            let source = match &rule.source {
                CompiledRuleSource::ApplicationEvent { .. } => DecisionSource::ApplicationEvent,
                CompiledRuleSource::Transcript { .. } => DecisionSource::Transcript,
                CompiledRuleSource::Turn { .. } => DecisionSource::Turn,
                CompiledRuleSource::Language { .. } => DecisionSource::Language,
            };
            (source, Some(rule.priority), Some(rule.lifetime))
        } else {
            (DecisionSource::Fallback, None, None)
        };
        self.last_explanation.sequence = sequence;
        self.last_explanation.status = outcome.status;
        self.last_explanation.source = source;
        self.last_explanation.winning_rule = outcome.winning_rule;
        self.last_explanation.group = group;
        self.last_explanation.priority = priority;
        self.last_explanation.lifetime = lifetime;
        self.last_explanation.base_target = self.selected_base;
        self.last_explanation.selected = outcome.selected;
        self.last_explanation.matched_rules = outcome.matched_rules;
        self.last_explanation.conflicting_rules = outcome.conflicting_rules;
        self.last_explanation.runtime_outcome = outcome.runtime_outcome;
        self.last_explanation
            .language_lock
            .clone_from(&self.language_lock);
        self.last_explanation.context_generations.clear();
        match self.selected_base {
            CompiledTarget::Baseline => {}
            CompiledTarget::Phase(handle) => {
                let slots = &self
                    .plan
                    .policy
                    .phase_by_handle(handle)
                    .expect("compiled automation targets are valid")
                    .context_slots;
                for slot in slots {
                    self.last_explanation
                        .context_generations
                        .push((*slot, self.context[slot.0 as usize].generation));
                }
            }
        }
    }

    fn ignored_outcome(&self, status: DecisionStatus) -> DecisionOutcome {
        DecisionOutcome {
            status,
            previous: self.runtime.desired(),
            selected: self.runtime.desired(),
            winning_rule: None,
            conflicting_rules: None,
            matched_rules: 0,
            runtime_outcome: None,
            late_for_current_turn: false,
        }
    }

    fn no_input_outcome(&self) -> DecisionOutcome {
        self.ignored_outcome(DecisionStatus::Unchanged)
    }

    fn deadline_outcome(&self, status: DecisionStatus, target: ListenTarget) -> DecisionOutcome {
        DecisionOutcome {
            status,
            previous: target,
            selected: target,
            winning_rule: None,
            conflicting_rules: None,
            matched_rules: 0,
            runtime_outcome: None,
            late_for_current_turn: false,
        }
    }
}

struct Winner {
    target: CompiledTarget,
    rule: Option<RuleHandle>,
    group: Option<GroupHandle>,
    conflict: Option<(RuleHandle, RuleHandle)>,
}

enum ComposedTarget {
    Static(ListenTarget),
    Generated(GeneratedTarget),
}

struct Composition {
    target: ComposedTarget,
    excluded_terms: Vec<String>,
    estimated_tokens: usize,
}

fn listen_target(target: CompiledTarget) -> ListenTarget {
    match target {
        CompiledTarget::Baseline => ListenTarget::Baseline,
        CompiledTarget::Phase(handle) => ListenTarget::Phase(handle),
    }
}

fn attribute_type_matches(expected: AttributeType, value: AttributeValueRef<'_>) -> bool {
    matches!(
        (expected, value),
        (AttributeType::String, AttributeValueRef::String(_))
            | (AttributeType::Integer, AttributeValueRef::Integer(_))
            | (AttributeType::Boolean, AttributeValueRef::Boolean(_))
    )
}

fn predicate_matches(
    predicate: &AttributePredicate,
    name: &str,
    attributes: &[EventAttribute<'_>],
) -> bool {
    let value = attributes
        .iter()
        .find(|attribute| attribute.name == name)
        .map(|attribute| attribute.value);
    if let Some(expected) = &predicate.equals {
        return value.is_some_and(|value| value.equals_owned(expected));
    }
    if let Some(expected) = &predicate.not_equals {
        return value.is_some_and(|value| !value.equals_owned(expected));
    }
    predicate
        .present
        .is_some_and(|expected| expected == value.is_some())
}

fn normalize_term(value: &str) -> Result<String, TriggerError> {
    let normalized: String = value.trim().nfc().collect();
    if normalized.is_empty() {
        return Err(TriggerError::InvalidContextTerm(
            "term cannot be empty".to_owned(),
        ));
    }
    if normalized.chars().any(char::is_control) {
        return Err(TriggerError::InvalidContextTerm(format!(
            "term {normalized:?} contains a control character"
        )));
    }
    Ok(normalized)
}

fn phrase_boundary(text: &str, start: usize, end: usize, pattern: &str) -> bool {
    let first = pattern.chars().next().is_some_and(char::is_alphanumeric);
    let last = pattern
        .chars()
        .next_back()
        .is_some_and(char::is_alphanumeric);
    let before_ok = !first
        || text[..start]
            .chars()
            .next_back()
            .is_none_or(|character| !character.is_alphanumeric());
    let after_ok = !last
        || text[end..]
            .chars()
            .next()
            .is_none_or(|character| !character.is_alphanumeric());
    before_ok && after_ok
}
