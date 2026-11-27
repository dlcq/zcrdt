mod common;

use common::{RawEntry, raw_state, rechecksum, state, wrap};
use zcrdt::{FormatError, HEADER_LEN, MergeError, State};

fn assert_rejected(bytes: &[u8]) -> FormatError {
    match zcrdt::validate(bytes) {
        Ok(_) => panic!("blob of {} bytes was accepted", bytes.len()),
        Err(error) => error,
    }
}

#[test]
fn a_blob_shorter_than_the_header_is_rejected() {
    for len in 0..HEADER_LEN {
        let blob = vec![0u8; len];
        assert_eq!(
            assert_rejected(&blob),
            FormatError::InsufficientHeader { len }
        );
    }
}

#[test]
fn a_wrong_magic_is_rejected() {
    let mut blob = state(&[("a", Some("1"), 1, 1)]);
    blob[0] = b"X"[0];
    assert_eq!(
        assert_rejected(&blob),
        FormatError::BadMagic { found: *b"XCRD" }
    );
}

#[test]
fn an_unknown_format_version_is_rejected() {
    let mut blob = state(&[("a", Some("1"), 1, 1)]);
    blob[4..6].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        assert_rejected(&blob),
        FormatError::UnsupportedVersion { found: 2 }
    );
}

#[test]
fn reserved_header_flags_are_rejected() {
    let mut blob = state(&[("a", Some("1"), 1, 1)]);
    blob[6..8].copy_from_slice(&0b1000u16.to_le_bytes());
    assert_eq!(
        assert_rejected(&blob),
        FormatError::UnsupportedFlags { found: 0b1000 }
    );
}

#[test]
fn an_entry_count_larger_than_the_body_is_rejected_before_any_loop() {
    let mut blob = state(&[("a", Some("1"), 1, 1)]);
    blob[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    let error = assert_rejected(&blob);
    assert!(
        matches!(error, FormatError::TooManyEntries { declared, .. } if declared == u32::MAX),
        "{error}"
    );
}

#[test]
fn a_truncated_body_is_rejected() {
    let blob = state(&[("a", Some("1"), 1, 1), ("b", Some("2"), 2, 1)]);
    // Two bytes, not three: the header pre-check requires room for 24 bytes per
    // declared entry, and a shorter body would be rejected there instead.
    let truncated = &blob[..blob.len() - 2];
    assert!(matches!(
        assert_rejected(truncated),
        FormatError::TruncatedEntry { .. }
    ));
}

#[test]
fn trailing_bytes_after_the_last_entry_are_rejected() {
    let mut blob = state(&[("a", Some("1"), 1, 1)]);
    blob.extend_from_slice(&[0, 1, 2, 3]);
    assert!(matches!(
        assert_rejected(&blob),
        FormatError::TrailingBytes { extra: 4, .. }
    ));
}

#[test]
fn a_flipped_value_byte_fails_the_checksum() {
    let mut blob = state(&[("a", Some("value"), 1, 1)]);
    let last = blob.len() - 1;
    blob[last] ^= 0x01;
    assert!(matches!(
        assert_rejected(&blob),
        FormatError::ChecksumMismatch { .. }
    ));
}

#[test]
fn an_empty_key_is_rejected() {
    let mut body = Vec::new();
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend_from_slice(&1u64.to_le_bytes());
    body.extend_from_slice(&1u64.to_le_bytes());
    body.push(0);
    body.extend_from_slice(&0u32.to_le_bytes());
    body.push(0); // keep the body at the 24 byte minimum one entry must occupy
    assert!(matches!(
        assert_rejected(&wrap(body, 1)),
        FormatError::EmptyKey { .. }
    ));
}

#[test]
fn descending_keys_are_rejected() {
    let blob = raw_state(&[RawEntry::live("b", "1", 1), RawEntry::live("a", "2", 2)]);
    assert!(matches!(
        assert_rejected(&blob),
        FormatError::KeyOrderViolation { .. }
    ));
}

#[test]
fn duplicate_keys_are_rejected() {
    let blob = raw_state(&[RawEntry::live("a", "1", 1), RawEntry::live("a", "2", 2)]);
    assert!(matches!(
        assert_rejected(&blob),
        FormatError::KeyOrderViolation { .. }
    ));
}

#[test]
fn an_unknown_entry_state_byte_is_rejected() {
    let mut body = Vec::new();
    body.extend_from_slice(&1u16.to_le_bytes());
    body.push(b'k');
    body.extend_from_slice(&1u64.to_le_bytes());
    body.extend_from_slice(&1u64.to_le_bytes());
    body.push(2);
    body.extend_from_slice(&0u32.to_le_bytes());
    assert!(matches!(
        assert_rejected(&wrap(body, 1)),
        FormatError::InvalidEntryState { found: 2, .. }
    ));
}

#[test]
fn a_tombstone_carrying_a_value_is_rejected() {
    let mut entry = RawEntry::tombstone("k", 3);
    entry.value = b"payload";
    assert!(matches!(
        assert_rejected(&raw_state(&[entry])),
        FormatError::TombstoneWithValue { .. }
    ));
}

#[test]
fn a_key_length_beyond_the_body_is_rejected() {
    let mut body = Vec::new();
    body.extend_from_slice(&u16::MAX.to_le_bytes());
    body.extend_from_slice(b"short");
    body.resize(24, 0);
    assert!(matches!(
        assert_rejected(&wrap(body, 1)),
        FormatError::TruncatedEntry { .. }
    ));
}

#[test]
fn a_value_length_beyond_the_body_is_rejected() {
    let mut body = Vec::new();
    body.extend_from_slice(&1u16.to_le_bytes());
    body.push(b'k');
    body.extend_from_slice(&1u64.to_le_bytes());
    body.extend_from_slice(&1u64.to_le_bytes());
    body.push(0);
    body.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        assert_rejected(&wrap(body, 1)),
        FormatError::TruncatedEntry { needed, .. } if needed == u32::MAX as usize
    ));
}

#[test]
fn a_header_that_undercounts_the_body_is_rejected() {
    let mut blob = state(&[("a", Some("1"), 1, 1), ("b", Some("2"), 2, 1)]);
    blob[8..12].copy_from_slice(&1u32.to_le_bytes());
    rechecksum(&mut blob);
    assert!(matches!(
        assert_rejected(&blob),
        FormatError::TrailingBytes { .. }
    ));
}

#[test]
fn merge_names_the_side_that_is_corrupt() {
    let good = state(&[("a", Some("1"), 1, 1)]);
    let mut bad = good.clone();
    let last = bad.len() - 1;
    bad[last] ^= 0xFF;

    let mut output = Vec::new();
    assert!(matches!(
        zcrdt::merge_into(&bad, &good, &mut output),
        Err(MergeError::Left(FormatError::ChecksumMismatch { .. }))
    ));
    assert!(matches!(
        zcrdt::merge_into(&good, &bad, &mut output),
        Err(MergeError::Right(FormatError::ChecksumMismatch { .. }))
    ));
}

#[test]
fn a_header_only_blob_with_count_zero_but_no_body_validates() {
    let empty = State::empty();
    assert_eq!(empty.entry_count(), 0);
    zcrdt::validate(empty.as_bytes()).expect("empty state is valid");
}

/// Deterministic mutation fuzzing. `cargo-fuzz` needs a nightly toolchain with
/// sanitizer support, which this environment does not have; this covers the same
/// surface — parser, decoder and merge — without coverage guidance.
#[test]
fn mutated_blobs_never_panic_and_valid_ones_stay_idempotent() {
    let mut rng = XorShift64(0x9E37_79B9_7F4A_7C15);
    let seed = state(&[
        ("alpha", Some("one"), 3, 1),
        ("beta", None, 4, 2),
        ("gamma", Some("three"), 5, 1),
    ]);

    for round in 0..3000 {
        let mut blob = seed.clone();
        match rng.below(4) {
            0 => {
                let index = rng.below(blob.len());
                blob[index] ^= 1 << rng.below(8);
            }
            1 => {
                let keep = rng.below(blob.len());
                blob.truncate(keep);
            }
            2 => {
                for _ in 0..rng.below(8) {
                    blob.push(rng.next() as u8);
                }
            }
            _ => {
                for _ in 0..1 + rng.below(4) {
                    let index = rng.below(blob.len());
                    blob[index] = rng.next() as u8;
                }
            }
        }

        if zcrdt::validate(&blob).is_ok() {
            let mut output = Vec::new();
            zcrdt::merge_into(&blob, &blob, &mut output)
                .unwrap_or_else(|error| panic!("round {round}: {error}"));
            assert_eq!(
                output, blob,
                "round {round}: a valid blob must be a fixed point"
            );
        }
        let _ = State::parse(&blob);
        let _ = zcrdt::merge_alloc(&blob, &seed);
        let _ = zcrdt::merge_alloc(&seed, &blob);
    }
}

struct XorShift64(u64);

impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}
