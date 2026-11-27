mod common;

use common::{decode, keys, merge, state, state_of};
use zcrdt::{HEADER_LEN, State};

#[test]
fn merging_two_empty_states_yields_an_empty_state() {
    let merged = merge(&State::empty().into_bytes(), &State::empty().into_bytes());
    assert_eq!(merged.len(), HEADER_LEN);
    assert!(decode(&merged).is_empty());
}

#[test]
fn an_empty_operand_leaves_the_other_side_byte_identical() {
    let left = state(&[("alpha", Some("1"), 5, 1), ("beta", Some("2"), 6, 1)]);
    let empty = State::empty().into_bytes();

    assert_eq!(merge(&left, &empty), left);
    assert_eq!(merge(&empty, &left), left);
}

#[test]
fn merging_a_state_with_itself_is_a_no_op_at_the_byte_level() {
    let left = state(&[
        ("alpha", Some("1"), 5, 1),
        ("beta", None, 7, 2),
        ("gamma", Some(""), 8, 1),
    ]);
    assert_eq!(merge(&left, &left), left);
}

#[test]
fn disjoint_keys_come_out_in_ascending_key_order() {
    let left = state(&[("a", Some("1"), 1, 1), ("c", Some("3"), 3, 1)]);
    let right = state(&[("b", Some("2"), 2, 1), ("d", Some("4"), 4, 1)]);

    let merged = merge(&left, &right);
    assert_eq!(keys(&merged), ["a", "b", "c", "d"]);
    assert_eq!(merged, merge(&right, &left));
}

#[test]
fn the_newer_version_wins_no_matter_which_side_it_is_on() {
    let older = state(&[("k", Some("old"), 10, 1)]);
    let newer = state(&[("k", Some("new"), 11, 1)]);

    for (a, b) in [(&older, &newer), (&newer, &older)] {
        let merged = merge(a, b);
        assert_eq!(
            decode(&merged),
            [("k".to_string(), Some("new".to_string()), 11, 1)]
        );
    }
}

#[test]
fn the_greater_actor_breaks_a_version_tie() {
    let low = state(&[("k", Some("low"), 7, 1)]);
    let high = state(&[("k", Some("high"), 7, 9)]);

    assert_eq!(decode(&merge(&low, &high))[0].1.as_deref(), Some("high"));
    assert_eq!(decode(&merge(&high, &low))[0].1.as_deref(), Some("high"));
}

#[test]
fn a_newer_tombstone_removes_the_value() {
    let live = state(&[("k", Some("value"), 4, 1)]);
    let deleted = state(&[("k", None, 5, 1)]);

    let merged = merge(&live, &deleted);
    assert_eq!(decode(&merged), [("k".to_string(), None, 5, 1)]);
    assert_eq!(merged, merge(&deleted, &live));
}

#[test]
fn an_older_tombstone_does_not_remove_a_newer_value() {
    let deleted = state(&[("k", None, 3, 1)]);
    let live = state(&[("k", Some("reborn"), 4, 1)]);

    let merged = merge(&deleted, &live);
    assert_eq!(decode(&merged)[0].1.as_deref(), Some("reborn"));
}

#[test]
fn a_stale_replica_cannot_resurrect_a_deleted_key() {
    let current = state(&[("k", None, 9, 1), ("kept", Some("v"), 2, 1)]);
    let stale = state(&[("k", Some("ghost"), 3, 1)]);

    let merged = merge(&current, &stale);
    assert_eq!(
        decode(&merged),
        [
            ("k".to_string(), None, 9, 1),
            ("kept".to_string(), Some("v".to_string()), 2, 1),
        ]
    );
}

#[test]
fn a_live_entry_with_an_empty_value_is_not_a_tombstone() {
    let empty_value = state(&[("k", Some(""), 1, 1)]);
    let merged = merge(&empty_value, &State::empty().into_bytes());
    assert_eq!(
        decode(&merged),
        [("k".to_string(), Some(String::new()), 1, 1)]
    );
}

#[test]
fn a_megabyte_value_survives_the_merge_unaltered() {
    let payload: Vec<u8> = (0..1 << 20).map(|i| (i % 251) as u8).collect();
    let mut builder = zcrdt::StateBuilder::new();
    builder.push(b"blob".to_vec(), payload.clone(), 1, 1);
    let left = builder.build().expect("state builds").into_bytes();

    let merged = merge(&left, &State::empty().into_bytes());
    let state = State::from_vec(merged).expect("valid");
    let entry = state.get(b"blob").expect("lookup works").expect("present");
    assert_eq!(entry.value, payload.as_slice());
}

#[test]
fn a_reused_output_buffer_keeps_its_capacity_and_its_result_is_exact() {
    let left = state(&[("a", Some("1"), 1, 1), ("b", Some("2"), 2, 1)]);
    let right = state(&[("c", Some("3"), 3, 1)]);

    let mut output = Vec::new();
    zcrdt::merge_into(&left, &right, &mut output).expect("merge");
    let capacity = output.capacity();
    let first = output.clone();

    zcrdt::merge_into(&right, &left, &mut output).expect("merge");
    assert_eq!(output, first);
    assert_eq!(output.capacity(), capacity, "capacity must be reused");
}

#[test]
fn conflicting_keys_are_counted() {
    let left = state(&[("a", Some("1"), 1, 1), ("b", Some("2"), 2, 1)]);
    let right = state(&[("b", Some("3"), 3, 1), ("c", Some("4"), 4, 1)]);

    let mut output = Vec::new();
    let stats = zcrdt::merge_into(&left, &right, &mut output).expect("merge");
    assert_eq!(stats.entries, 3);
    assert_eq!(stats.conflicts, 1);
}

#[test]
fn a_failed_merge_leaves_no_output_behind() {
    let left = state(&[("a", Some("1"), 1, 1)]);
    let mut corrupt = state(&[("b", Some("2"), 2, 1)]);
    let last = corrupt.len() - 1;
    corrupt[last] ^= 0xFF;

    let mut output = vec![0xAA; 64];
    let error = zcrdt::merge_into(&left, &corrupt, &mut output).expect_err("must reject");
    assert!(matches!(error, zcrdt::MergeError::Right(_)), "{error}");
    assert!(output.is_empty(), "no partial state may leak to the caller");
}

#[test]
fn stale_output_bytes_are_fully_overwritten() {
    let left = state(&[("a", Some("1"), 1, 1)]);
    let right = state(&[("b", Some("2"), 2, 1)]);
    let mut output = vec![0xAA; 4096];

    zcrdt::merge_into(&left, &right, &mut output).expect("merge");
    let expected = merge(&left, &right);
    assert_eq!(output, expected);
    assert!(!output.contains(&0xAA));
}

#[test]
fn a_maximum_length_key_merges() {
    let key = "k".repeat(u16::MAX as usize);
    let left = state(&[(&key, Some("left"), 1, 1)]);
    let right = state(&[(&key, Some("right"), 2, 1)]);

    let merged = state_of(merge(&left, &right));
    let entry = merged
        .get(key.as_bytes())
        .expect("lookup")
        .expect("present");
    assert_eq!(entry.value, b"right");
}

#[test]
fn merged_output_always_validates() {
    let left = state(&[("a", Some("1"), 1, 1), ("c", None, 3, 1)]);
    let right = state(&[("b", Some("2"), 2, 1), ("c", Some("4"), 2, 1)]);

    let merged = merge(&left, &right);
    let header = zcrdt::validate(&merged).expect("merged state must be canonical");
    assert_eq!(header.entry_count, 3);
}
