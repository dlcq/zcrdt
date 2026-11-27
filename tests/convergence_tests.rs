mod common;

use common::decode;
use zcrdt::State;

/// A replica that stamps writes like a real node would: a Lamport clock above
/// everything it has seen, and its own id as tie-breaker.
struct Replica {
    state: State,
    actor: u64,
    clock: u64,
}

impl Replica {
    fn new(actor: u64) -> Replica {
        Replica {
            state: State::empty(),
            actor,
            clock: 0,
        }
    }

    fn write(&mut self, key: &str, value: &str) {
        let version = self.tick();
        let mut builder = zcrdt::StateBuilder::new();
        builder.push(key.as_bytes(), value.as_bytes(), version, self.actor);
        let delta = builder.build().expect("delta builds");
        self.state = self.state.merge(&delta).expect("merge");
    }

    fn delete(&mut self, key: &str) {
        let version = self.tick();
        let mut builder = zcrdt::StateBuilder::new();
        builder.push_tombstone(key.as_bytes(), version, self.actor);
        let delta = builder.build().expect("delta builds");
        self.state = self.state.merge(&delta).expect("merge");
    }

    fn tick(&mut self) -> u64 {
        let seen = self
            .state
            .entries()
            .filter_map(Result::ok)
            .map(|entry| entry.version)
            .max()
            .unwrap_or(0);
        self.clock = seen.max(self.clock) + 1;
        self.clock
    }

    fn absorb(&mut self, other: &Replica) {
        self.state = self.state.merge(&other.state).expect("merge");
        let seen = other
            .state
            .entries()
            .filter_map(Result::ok)
            .map(|entry| entry.version)
            .max()
            .unwrap_or(0);
        self.clock = self.clock.max(seen);
    }

    fn value(&self, key: &str) -> Option<Option<String>> {
        self.state
            .get(key.as_bytes())
            .expect("lookup")
            .map(|entry| {
                (!entry.deleted).then(|| String::from_utf8_lossy(entry.value).into_owned())
            })
    }

    fn bytes(&self) -> Vec<u8> {
        self.state.as_bytes().to_vec()
    }
}

#[test]
fn replicas_converge_whatever_order_they_sync_in() {
    let mut a = Replica::new(1);
    let mut b = Replica::new(2);
    let mut c = Replica::new(3);

    a.write("account", "100");
    b.write("account", "150");
    c.write("region", "eu");
    a.absorb(&b);
    c.absorb(&a);
    c.absorb(&b);
    a.absorb(&c);
    b.absorb(&a);
    b.absorb(&c);

    assert_eq!(a.bytes(), b.bytes());
    assert_eq!(b.bytes(), c.bytes());
    assert_eq!(a.value("account"), Some(Some("150".to_string())));
    assert_eq!(a.value("region"), Some(Some("eu".to_string())));
    assert_eq!(decode(&a.bytes()).len(), 2);
}

#[test]
fn a_newer_delete_beats_an_older_update_on_every_replica() {
    let mut a = Replica::new(1);
    let mut b = Replica::new(2);
    a.write("k", "v1");
    b.absorb(&a);
    b.write("k", "v2");
    // The delete happens after a has seen b's update, so it carries a later
    // timestamp and outranks it causally rather than by tie-break.
    a.absorb(&b);
    a.delete("k");

    b.absorb(&a);
    a.absorb(&b);
    assert_eq!(a.value("k"), Some(None));
    assert_eq!(b.value("k"), Some(None));
    assert_eq!(a.bytes(), b.bytes());
}

#[test]
fn concurrent_delete_and_update_resolve_by_actor_without_coordination() {
    // Same Lamport version, different actors: the greater actor wins on every
    // replica, and both replicas reach it without talking to each other.
    let mut low = Replica::new(1);
    let mut high = Replica::new(2);
    low.write("k", "value");
    high.absorb(&low);

    low.write("k", "concurrent-update");
    high.delete("k");
    assert_eq!(low.state.entry_count(), 1);
    assert_eq!(high.state.entry_count(), 1);

    low.absorb(&high);
    high.absorb(&low);
    assert_eq!(low.value("k"), Some(None));
    assert_eq!(low.bytes(), high.bytes());
}

#[test]
fn a_replica_that_missed_the_delete_cannot_resurrect_the_value() {
    let mut writer = Replica::new(1);
    let mut stale = Replica::new(2);
    writer.write("k", "old");
    stale.absorb(&writer);
    writer.write("k", "final");
    writer.delete("k");

    stale.absorb(&writer);
    assert_eq!(stale.value("k"), Some(None));
    writer.absorb(&stale);
    assert_eq!(writer.value("k"), Some(None));
    assert_eq!(writer.bytes(), stale.bytes());
}

#[test]
fn replaying_the_same_delta_changes_nothing() {
    let mut a = Replica::new(1);
    let mut b = Replica::new(2);
    a.write("k", "v");
    b.write("other", "w");

    let once = a.state.merge(&b.state).expect("merge");
    let twice = once.merge(&b.state).expect("merge");
    let thrice = twice.merge(&b.state).expect("merge");
    assert_eq!(once.as_bytes(), twice.as_bytes());
    assert_eq!(twice.as_bytes(), thrice.as_bytes());
}

#[test]
fn gc_removes_only_tombstones_at_or_below_the_floor() {
    let mut builder = zcrdt::StateBuilder::new();
    builder.push_tombstone(b"old-delete".to_vec(), 5, 1);
    builder.push_tombstone(b"recent-delete".to_vec(), 9, 1);
    builder.push(b"live".to_vec(), b"value".to_vec(), 3, 1);
    builder.push(b"live-after-delete".to_vec(), b"value".to_vec(), 12, 1);
    let state = builder.build().expect("state builds");

    let pruned = state.gc(5).expect("gc");
    let keys: Vec<String> = decode(pruned.as_bytes())
        .into_iter()
        .map(|(key, ..)| key)
        .collect();
    assert_eq!(keys, ["live", "live-after-delete", "recent-delete"]);
    zcrdt::validate(pruned.as_bytes()).expect("pruned state is canonical");
}

#[test]
fn the_gc_floor_is_inclusive() {
    let mut builder = zcrdt::StateBuilder::new();
    builder.push_tombstone(b"k".to_vec(), 5, 1);
    let state = builder.build().expect("state builds");

    assert_eq!(decode(state.gc(4).expect("gc").as_bytes()).len(), 1);
    assert!(decode(state.gc(5).expect("gc").as_bytes()).is_empty());
}

#[test]
fn gc_never_touches_live_entries() {
    let mut builder = zcrdt::StateBuilder::new();
    for index in 0..100 {
        builder.push(
            format!("key-{index:03}").into_bytes(),
            b"value".to_vec(),
            index as u64,
            1,
        );
    }
    let state = builder.build().expect("state builds");
    let pruned = state.gc(u64::MAX).expect("gc");
    assert_eq!(pruned.as_bytes(), state.as_bytes());
}

#[test]
fn gc_at_the_maximum_floor_leaves_only_live_keys() {
    let mut builder = zcrdt::StateBuilder::new();
    builder.push_tombstone(b"gone".to_vec(), 1, 1);
    builder.push(b"kept".to_vec(), b"v".to_vec(), 2, 1);
    let state = builder.build().expect("state builds");

    let pruned = state.gc(u64::MAX).expect("gc");
    let keys: Vec<String> = decode(pruned.as_bytes())
        .into_iter()
        .map(|(key, ..)| key)
        .collect();
    assert_eq!(keys, ["kept"]);
}

#[test]
fn gc_rejects_a_corrupt_state_instead_of_pruning_it() {
    let mut bytes = common::state(&[("a", None, 1, 1)]);
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    assert!(State::from_vec(bytes).is_err());
    assert!(zcrdt::collect_garbage(&state_with_bad_checksum(), 10).is_err());
}

fn state_with_bad_checksum() -> Vec<u8> {
    let mut bytes = common::state(&[("a", None, 1, 1), ("b", Some("v"), 2, 1)]);
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    bytes
}

/// The precondition is not decorative: pruning below a peer's watermark is what
/// resurrects a value. This pins the failure mode so the contract stays visible.
#[test]
fn pruning_below_the_watermark_is_what_resurrects_a_value() {
    let mut builder = zcrdt::StateBuilder::new();
    builder.push_tombstone(b"k".to_vec(), 5, 1);
    let deleted = builder.build().expect("state builds");

    let mut stale_builder = zcrdt::StateBuilder::new();
    stale_builder.push(b"k".to_vec(), b"ghost".to_vec(), 3, 1);
    let stale = stale_builder.build().expect("state builds");

    // Safe: without pruning, the tombstone still outranks the stale value.
    let safe = deleted.merge(&stale).expect("merge");
    assert!(safe.get(b"k").expect("lookup").expect("present").deleted);

    // Unsafe: the tombstone is gone, so the stale value wins the merge.
    let pruned = deleted.gc(5).expect("gc");
    let resurrected = pruned.merge(&stale).expect("merge");
    let entry = resurrected.get(b"k").expect("lookup").expect("present");
    assert!(!entry.deleted);
    assert_eq!(entry.value, b"ghost");
}
