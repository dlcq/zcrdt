mod common;

use std::sync::Arc;

use common::state;
use zcrdt::State;

fn merge(left: &[u8], right: &[u8]) -> Vec<u8> {
    zcrdt::merge_alloc(left, right).expect("merge")
}

#[test]
fn a_state_can_be_shared_across_threads() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<State>();
    assert_send_sync::<Arc<State>>();
}

#[test]
fn parallel_merges_in_different_orders_converge_to_the_same_bytes() {
    let states = [
        state(&[("a", Some("1"), 1, 1), ("d", None, 4, 2)]),
        state(&[("b", Some("2"), 2, 1)]),
        state(&[("c", Some("3"), 3, 3), ("a", Some("9"), 9, 1)]),
        state(&[("d", Some("4"), 2, 1)]),
    ];

    let sequential = states
        .iter()
        .fold(State::empty().into_bytes(), |acc, state| merge(&acc, state));

    let results: Vec<Vec<u8>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|thread| {
                let states = &states;
                scope.spawn(move || {
                    let mut order: Vec<usize> = (0..states.len()).collect();
                    order.rotate_left(thread % states.len());
                    order
                        .into_iter()
                        .fold(State::empty().into_bytes(), |acc, index| {
                            merge(&acc, &states[index])
                        })
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("worker"))
            .collect()
    });

    for result in results {
        assert_eq!(result, sequential);
    }
}

#[test]
fn concurrent_readers_always_see_a_consistent_state() {
    let mut builder = zcrdt::StateBuilder::new();
    for index in 0..200u64 {
        builder.push(
            format!("key-{index:03}").into_bytes(),
            format!("value-{index}").into_bytes(),
            index + 1,
            1,
        );
    }
    let shared = Arc::new(builder.build().expect("state builds"));

    std::thread::scope(|scope| {
        for _ in 0..4 {
            let shared = Arc::clone(&shared);
            scope.spawn(move || {
                for _ in 0..20 {
                    for index in 0..200u64 {
                        let key = format!("key-{index:03}");
                        let entry = shared
                            .get(key.as_bytes())
                            .expect("lookup")
                            .unwrap_or_else(|| panic!("{key} disappeared"));
                        assert_eq!(entry.value, format!("value-{index}").as_bytes());
                    }
                    assert_eq!(shared.entries().count(), 200);
                }
            });
        }
    });
}

#[test]
fn threads_merging_disjoint_pairs_do_not_interfere() {
    let left = state(&[("a", Some("1"), 1, 1), ("c", Some("3"), 3, 1)]);
    let right = state(&[("b", Some("2"), 2, 1)]);
    let expected = merge(&left, &right);

    std::thread::scope(|scope| {
        for _ in 0..8 {
            let left = &left;
            let right = &right;
            let expected = &expected;
            scope.spawn(move || {
                let mut buffer = Vec::new();
                for _ in 0..100 {
                    zcrdt::merge_into(left, right, &mut buffer).expect("merge");
                    assert_eq!(&buffer, expected);
                }
            });
        }
    });
}
