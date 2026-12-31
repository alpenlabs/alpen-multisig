//! A few old states must show the same outcome as watching every block.
use std::{
    future::{ready, Future},
    pin::pin,
    task::{Context, Poll, Waker},
};

use strata_predicate::{PredicateKey, PredicateTypeId};

use super::*;
use crate::{
    lookup::look_up,
    status::{Outcome, Status, FINAL_CONFIRMATIONS},
};

const NEWEST: u32 = 40;
const QUEUED_AT: u32 = 10;
const ACTIVATION: u32 = 15;

/// The states of these tests are in memory, so no lookup ever waits.
fn finish<Output>(future: impl Future<Output = Output>) -> Output {
    let Poll::Ready(output) = pin!(future).poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("the lookup waited");
    };

    output
}

fn look<'a>(
    bundle: &Bundle,
    newest: &AsmState,
    node: impl Fn(u32) -> Option<&'a AsmState>,
) -> Observation {
    let state_at = |height| ready(Ok(node(height).cloned()));

    finish(look_up(bundle, newest, NOW, state_at))
        .unwrap()
        .unwrap_or_else(|| see(None, bundle, newest))
}

/// One state per height. `change` edits the facts of a block and later blocks keep them.
fn chain(mut change: impl FnMut(u32, &mut AsmState)) -> Vec<AsmState> {
    let mut facts = state(0);
    let mut states = vec![];

    for height in 0..=NEWEST {
        facts.height = height;
        change(height, &mut facts);
        states.push(facts.clone());
    }

    states
}

fn outcome(bundle: &Bundle, states: &[AsmState]) -> Status {
    look(bundle, states.last().unwrap(), |height| {
        states.get(height as usize)
    })
    .status()
}

fn cancel_defcon_three() -> Bundle {
    let action = MultisigAction::Cancel(CancelAction::new(7, DEFCON_THREE));

    check(file(action, 2, &[])).bundle
}

#[test]
fn queued_update_ends_enacted() {
    let bundle = update(DEFCON_THREE, 1);
    let states = chain(|height, facts| match height {
        QUEUED_AT => enqueue(facts, &bundle, ACTIVATION),
        ACTIVATION => {
            facts.queue.clear();
            facts.safe_harbor_active = true;
        }
        _ => {}
    });

    assert_eq!(outcome(&bundle, &states), Enacted);
}

#[test]
fn canceled_update_and_its_cancel() {
    let target = update(DEFCON_THREE, 1);
    let cancel = cancel_defcon_three();
    let states = chain(|height, facts| match height {
        QUEUED_AT => enqueue(facts, &target, ACTIVATION),
        12 => {
            consume(facts, &cancel);
            facts.queue.clear();
        }
        _ => {}
    });

    assert_eq!(outcome(&target, &states), Canceled);
    assert_eq!(outcome(&cancel, &states), Enacted);
}

#[test]
fn immediate_action_ends_enacted_and_the_other_action_with_its_number_superseded() {
    let sent = update(DEFCON_ONE, 1);
    let states = chain(|height, facts| {
        if height == QUEUED_AT {
            consume(facts, &sent);
            facts.safe_harbor_active = true;
        }
    });

    assert_eq!(outcome(&sent, &states), Enacted);
    assert_eq!(outcome(&update(DEFCON_THREE, 1), &states), Superseded);
}

#[test]
fn no_old_state_is_read_if_the_newest_state_says_unused_or_queued() {
    let bundle = update(DEFCON_THREE, 1);
    let unused = state(NEWEST);
    let mut queued = state(NEWEST);
    enqueue(&mut queued, &bundle, NEWEST + 1);

    for (newest, expected) in [(unused, Pending), (queued, AwaitingEnactment)] {
        let seen = look(&bundle, &newest, |_| panic!("read an old state"));
        assert_eq!(seen.status(), expected);
    }
}

#[test]
fn a_missing_state_does_not_hand_over_to_a_later_identical_update() {
    let canceled = update(DEFCON_THREE, 1);
    let cancel = cancel_defcon_three();
    let enacted = update(DEFCON_THREE, 3);
    let states = chain(|height, facts| match height {
        QUEUED_AT => enqueue(facts, &canceled, ACTIVATION),
        12 => {
            consume(facts, &cancel);
            facts.queue.clear();
        }
        21 => {
            consume(facts, &enacted);
            facts.queue.push(QueuedUpdate::new(8, DEFCON_THREE, 26));
        }
        26 => {
            facts.queue.clear();
            facts.safe_harbor_active = true;
        }
        _ => {}
    });
    assert_eq!(outcome(&canceled, &states), Canceled);
    assert_eq!(outcome(&enacted, &states), Enacted);

    let newest = &states[NEWEST as usize];
    let missing = |height: u32| states.get(height as usize).filter(|_| height != 20);
    assert_eq!(look(&canceled, newest, missing).status(), OutcomeUnknown);
}

#[test]
fn a_missing_state_leaves_the_outcome_unknown_and_a_failed_call_is_an_error() {
    let bundle = update(DEFCON_THREE, 1);
    let mut newest = state(NEWEST);
    consume(&mut newest, &bundle);

    assert_eq!(look(&bundle, &newest, |_| None).status(), OutcomeUnknown);
    let failed = finish(look_up(&bundle, &newest, NOW, |_| {
        ready(Err("offline".into()))
    }));
    assert_eq!(failed.unwrap_err(), "offline");
}

#[test]
fn an_outcome_is_final_with_six_confirmations() {
    let outcome = Outcome {
        status: Enacted,
        height: 100,
        is_final: false,
    };
    let counted = [99, 100, 102, 104, 105, 106].map(|newest| outcome.final_in(newest));
    assert_eq!(counted, [5, 5, 3, 1, 0, 0]);
}

/// The app replaces an old outcome only in the first case.
#[test]
fn states_that_do_not_tell_the_outcome_differ_from_missing_states() {
    let cancel = cancel_defcon_three();
    let states = chain(|height, facts| {
        if height == QUEUED_AT {
            consume(facts, &cancel);
        }
    });
    let look_with = |first_kept| {
        let state_at = |height: u32| {
            let state = states.get(height as usize).cloned();

            ready(Ok(state.filter(|_| first_kept <= height)))
        };

        finish(look_up(&cancel, states.last().unwrap(), NOW, state_at)).unwrap()
    };

    assert_eq!(look_with(0).unwrap().status(), OutcomeUnknown);
    assert!(look_with(QUEUED_AT).is_none());
}

const HISTORIES: u64 = 50;
const BLOCKS: u32 = 80;
const WAITING_TIME: u16 = 12;

/// Xorshift. The same seed always gives the same history.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;

        (self.0 % limit as u64) as usize
    }
}

/// `number` makes the new value unique.
fn random_action(random: &mut Random, number: u8, queued: &[QueuedUpdate]) -> MultisigAction {
    let key = PredicateKey::try_new(PredicateTypeId::Bip340Schnorr, vec![number; 32]).unwrap();
    let update = match random.below(5) {
        // The target can have left the queue already.
        0 | 1 if !queued.is_empty() => {
            let recent = queued.len().min(3);
            let target = &queued[queued.len() - 1 - random.below(recent)];

            return MultisigAction::Cancel(CancelAction::new(
                *target.id(),
                target.action().clone(),
            ));
        }
        2 => UpdateAction::AsmStfVk(AsmStfVkUpdate::new(key)),
        3 => UpdateAction::Sequencer(SequencerUpdate::new([number; 32].into())),
        _ => UpdateAction::OlStfVk(OlStfVkUpdate::new(key)),
    };

    MultisigAction::Update(update)
}

fn random_history(random: &mut Random) -> (Vec<AsmState>, Vec<Bundle>) {
    let mut facts = state(0);
    facts.waiting_times = [
        (UpdateTxType::OlStfVkUpdate, WAITING_TIME),
        (UpdateTxType::AsmStfVkUpdate, WAITING_TIME),
    ]
    .into();
    let mut states = vec![facts.clone()];
    let mut bundles = vec![];
    let mut queued = vec![];

    for height in 1..=BLOCKS {
        facts.height = height;

        for entry in std::mem::take(&mut facts.queue) {
            if height < entry.activation_height() {
                facts.queue.push(entry);
            } else if let UpdateAction::OlStfVk(update) = entry.action() {
                facts.checkpoint_predicates = vec![update.key().clone()];
            }
        }

        // Up to two transactions per block.
        for _ in 0..random.below(3) {
            if random.below(4) != 0 {
                continue;
            }

            // One action in four repeats a recent one, with a new number.
            let action = match bundles.len() {
                0 => random_action(random, 1, &queued),
                count if random.below(4) == 0 => {
                    let recent: &Bundle = &bundles[count - 1 - random.below(count.min(3))];

                    recent.action().clone()
                }
                count => random_action(random, count as u8 + 1, &queued),
            };
            let last = facts.authorities[&action.required_role()].last_seqno;
            let bundle = check(file(action, last + 1 + random.below(2) as u64, &[])).bundle;
            consume(&mut facts, &bundle);

            // One number in six goes to an action that is not among the bundles.
            if random.below(6) != 0 {
                match bundle.action() {
                    MultisigAction::Cancel(cancel) => {
                        facts.queue.retain(|entry| entry.id() != cancel.target_id())
                    }
                    MultisigAction::Update(UpdateAction::Sequencer(update)) => {
                        facts.sequencer_key = *update.pub_key()
                    }
                    MultisigAction::Update(update) => {
                        let id = queued.len() as u32;
                        let activation = height + u32::from(WAITING_TIME);
                        queued.push(QueuedUpdate::new(id, update.clone(), activation));
                        facts.queue.extend(queued.last().cloned());
                    }
                }
            }

            bundles.push(bundle);
        }

        states.push(facts.clone());
    }

    (states, bundles)
}

const OUTCOMES: [Status; 3] = [Enacted, Canceled, Superseded];

/// If an incomplete source shows an outcome, then watching every block shows the same one. It can
/// always leave the outcome unknown. Anything else comes from the newest state alone.
fn check_incomplete(seen: Status, watched: Status, newest_alone: Status) {
    if OUTCOMES.contains(&seen) {
        assert_eq!(seen, watched);
    } else if seen != OutcomeUnknown {
        assert_eq!(seen, newest_alone);
    }
}

#[test]
fn a_few_old_states_decide_like_every_block() {
    let mut from_complete_node = vec![];
    let mut from_node_with_deleted_states = vec![];
    let mut blocks_until_final = vec![];

    for seed in 1..=HISTORIES {
        let mut random = Random(seed);
        let (states, bundles) = random_history(&mut random);
        let newest = states.last().unwrap();
        // The operator deleted the oldest states, and one in eight of the others is unreadable.
        let first_kept = random.below(states.len());
        let kept: Vec<_> = (0..states.len())
            .map(|height| first_kept <= height && random.below(8) != 0)
            .collect();

        for bundle in &bundles {
            let every_block = states
                .iter()
                .fold(None, |seen, state| Some(see(seen.as_ref(), bundle, state)))
                .unwrap();
            let watched = every_block.status();
            let newest_alone = look(bundle, newest, |_| None).status();
            let looked_up = look(bundle, newest, |height| states.get(height as usize));

            // A later identical update can be queued now. The newest state alone decides then.
            if newest_alone == AwaitingEnactment {
                assert_eq!(looked_up.status(), AwaitingEnactment);
                continue;
            }

            assert_eq!(looked_up.status(), watched, "seed {seed}");
            let [expected, count] = [&every_block, &looked_up]
                .map(|seen| seen.outcome().map(|outcome| outcome.final_in(BLOCKS)));
            assert_eq!(count, expected, "seed {seed}");
            assert_eq!(looked_up.needs_lookup(), count != Some(0));
            blocks_until_final.extend(count);
            from_complete_node.push(watched);

            let seen = look(bundle, newest, |height| {
                states
                    .get(height as usize)
                    .filter(|_| kept[height as usize])
            })
            .status();
            check_incomplete(seen, watched, newest_alone);
            from_node_with_deleted_states.push(seen);
        }
    }

    for outcome in OUTCOMES {
        assert!(from_complete_node.contains(&outcome));
        assert!(from_node_with_deleted_states.contains(&outcome));
    }

    for count in 0..FINAL_CONFIRMATIONS {
        assert!(blocks_until_final.contains(&count));
    }
}
