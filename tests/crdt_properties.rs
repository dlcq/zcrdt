//! Algebraic laws of the merge, checked over generated states.

use std::collections::BTreeMap;

use proptest::prelude::*;
use zcrdt::{State, StateBuilder};

fn entry_fields() -> impl Strategy<Value = (u64, u64, bool, Vec<u8>)> {
    (
        0u64..8,
        0u64..4,
        any::<bool>(),
        prop::collection::vec(any::<u8>(), 0..10),
    )
}

fn state_bytes() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::btree_map("[a-z]{1,4}", entry_fields(), 0..8).prop_map(|entries| {
        let mut builder = StateBuilder::new();
        for (key, (version, actor, deleted, value)) in entries {
            if deleted {
                builder.push_tombstone(key.into_bytes(), version, actor);
            } else {
                builder.push(key.into_bytes(), value, version, actor);
            }
        }
        builder
            .build()
            .expect("generated state builds")
            .into_bytes()
    })
}

fn merge(left: &[u8], right: &[u8]) -> Vec<u8> {
    zcrdt::merge_alloc(left, right).expect("merge")
}

/// Values stay raw bytes: generated states may hold any byte sequence, and the
/// merge must preserve them exactly.
type Decoded = (String, Option<Vec<u8>>, u64, u64);

fn decode(bytes: &[u8]) -> Vec<Decoded> {
    let mut decoder = zcrdt::Decoder::new(bytes).expect("valid header");
    let mut entries = Vec::new();
    while let Some(entry) = decoder.next_entry().expect("valid entry") {
        entries.push((
            String::from_utf8(entry.key.to_vec()).expect("utf8 key"),
            (!entry.deleted).then(|| entry.value.to_vec()),
            entry.version,
            entry.actor,
        ));
    }
    decoder.finish().expect("valid body");
    entries
}

/// Rank as specified: `(version, actor, value, deleted)`, tombstones last.
fn rank(entry: &Decoded) -> (u64, u64, Vec<u8>, u8) {
    (
        entry.2,
        entry.3,
        entry.1.clone().unwrap_or_default(),
        u8::from(entry.1.is_none()),
    )
}

fn fold(states: &[Vec<u8>]) -> Vec<u8> {
    states
        .iter()
        .fold(State::empty().into_bytes(), |acc, state| merge(&acc, state))
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 96, ..ProptestConfig::default() })]

    #[test]
    fn merge_is_commutative(left in state_bytes(), right in state_bytes()) {
        prop_assert_eq!(merge(&left, &right), merge(&right, &left));
    }

    #[test]
    fn merge_is_associative(
        a in state_bytes(),
        b in state_bytes(),
        c in state_bytes(),
    ) {
        prop_assert_eq!(merge(&merge(&a, &b), &c), merge(&a, &merge(&b, &c)));
    }

    #[test]
    fn merge_is_idempotent(state in state_bytes()) {
        prop_assert_eq!(merge(&state, &state), state.clone());
    }

    #[test]
    fn merged_states_are_canonical(left in state_bytes(), right in state_bytes()) {
        let merged = merge(&left, &right);
        let header = zcrdt::validate(&merged).expect("merged state validates");
        let entries = decode(&merged);
        prop_assert_eq!(header.entry_count as usize, entries.len());
        for window in entries.windows(2) {
            prop_assert!(window[0].0 < window[1].0, "{} then {}", window[0].0, window[1].0);
        }
    }

    #[test]
    fn merge_picks_the_highest_rank_for_every_key(
        left in state_bytes(),
        right in state_bytes(),
    ) {
        let mut expected: BTreeMap<String, Decoded> = BTreeMap::new();
        for entry in decode(&left).into_iter().chain(decode(&right)) {
            match expected.get(&entry.0) {
                Some(current) if rank(&entry) <= rank(current) => {}
                _ => {
                    expected.insert(entry.0.clone(), entry);
                }
            }
        }
        let actual = decode(&merge(&left, &right));
        prop_assert_eq!(
            actual,
            expected.into_values().collect::<Vec<_>>()
        );
    }

    #[test]
    fn every_key_of_every_input_survives(states in prop::collection::vec(state_bytes(), 2..5)) {
        let merged = fold(&states);
        let keys: Vec<String> = decode(&merged).into_iter().map(|entry| entry.0).collect();
        for state in &states {
            for entry in decode(state) {
                prop_assert!(keys.contains(&entry.0), "{} was dropped", entry.0);
            }
        }
    }

    #[test]
    fn every_merge_order_converges(states in prop::collection::vec(state_bytes(), 1..6)) {
        let forward = fold(&states);
        let mut reversed = states.clone();
        reversed.reverse();
        prop_assert_eq!(&forward, &fold(&reversed));

        // A tree reduction, i.e. a different parenthesisation of the same join.
        let mut layer = states.clone();
        while layer.len() > 1 {
            layer = layer
                .chunks(2)
                .map(|pair| match pair {
                    [one] => one.clone(),
                    [one, two] => merge(one, two),
                    _ => unreachable!("chunks(2) yields one or two items"),
                })
                .collect();
        }
        prop_assert_eq!(forward, layer.pop().expect("one state remains"));
    }
}
