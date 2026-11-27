use zcrdt::{CODEC_BITMAP, CODEC_RLE, Codec, RleSet, RoaringBitmap, TombstoneError, TombstoneSet};

fn bitmap_of(ids: impl IntoIterator<Item = u32>) -> RoaringBitmap {
    ids.into_iter().collect()
}

fn ids(bitmap: &RoaringBitmap) -> Vec<u32> {
    bitmap.iter().collect()
}

#[test]
fn a_bitmap_spans_container_boundaries() {
    let boundaries = [
        0,
        1,
        65_535,
        65_536,
        65_537,
        1 << 20,
        u32::MAX - 1,
        u32::MAX,
    ];
    let bitmap = bitmap_of(boundaries);

    assert_eq!(bitmap.len(), boundaries.len() as u64);
    assert_eq!(bitmap.container_count(), 4);
    for id in boundaries {
        assert!(bitmap.contains(id), "{id}");
    }
    assert!(!bitmap.contains(2));
    assert_eq!(ids(&bitmap), boundaries);
}

#[test]
fn inserting_twice_reports_no_change() {
    let mut bitmap = RoaringBitmap::new();
    assert!(bitmap.insert(7));
    assert!(!bitmap.insert(7));
    assert_eq!(bitmap.len(), 1);
}

#[test]
fn an_array_container_becomes_a_bitset_above_4096_elements() {
    let mut bitmap = RoaringBitmap::new();
    for id in 0..4096 {
        assert!(bitmap.insert(id));
    }
    assert_eq!(bitmap.len(), 4096);
    assert!(bitmap.insert(4096));
    assert_eq!(bitmap.len(), 4097);
    assert_eq!(bitmap.container_count(), 1);

    let decoded = RoaringBitmap::decode(&encode(&bitmap)).expect("round trip");
    assert_eq!(decoded, bitmap);
    assert_eq!(decoded.len(), 4097);
    assert!(decoded.contains(4096));
    assert_eq!(ids(&decoded), (0..=4096).collect::<Vec<_>>());
}

fn encode(bitmap: &RoaringBitmap) -> Vec<u8> {
    let mut out = Vec::new();
    bitmap.encode(&mut out);
    assert_eq!(out.len(), bitmap.encoded_len(), "encoded_len must be exact");
    out
}

#[test]
fn union_covers_overlapping_and_disjoint_containers() {
    let left = bitmap_of([1, 2, 3, 65_536]);
    let right = bitmap_of([3, 4, 70_000]);
    let union = left.union(&right);

    assert_eq!(ids(&union), [1, 2, 3, 4, 65_536, 70_000]);
    assert_eq!(union, right.union(&left));
    assert_eq!(left.len(), 4, "union must not mutate its operands");
    assert_eq!(union.container_count(), 2);
}

#[test]
fn union_materializes_a_bitset_where_the_result_does_not_fit_an_array() {
    let low: RoaringBitmap = (0..3000).collect();
    let high: RoaringBitmap = (3000..5000).collect();
    let union = low.union(&high);

    assert_eq!(union.len(), 5000);
    assert_eq!(union.container_count(), 1);
    assert_eq!(ids(&union), (0..5000).collect::<Vec<_>>());
}

#[test]
fn a_decoded_bitmap_re_encodes_to_identical_bytes() {
    for source in [
        bitmap_of([0, 5, 9]),
        bitmap_of((0..5000).map(|id| id * 3)),
        bitmap_of([65_535, 65_536, u32::MAX]),
    ] {
        let bytes = encode(&source);
        let decoded = RoaringBitmap::decode(&bytes).expect("round trip");
        assert_eq!(decoded, source);
        assert_eq!(encode(&decoded), bytes);
    }
}

#[test]
fn a_truncated_bitmap_is_rejected() {
    let bytes = encode(&bitmap_of([1, 2, 3]));
    for len in 0..bytes.len() {
        assert!(
            RoaringBitmap::decode(&bytes[..len]).is_err(),
            "prefix of {len} bytes was accepted"
        );
    }
}

#[test]
fn a_bitmap_with_an_impossible_container_count_is_rejected() {
    let mut bytes = vec![u32::MAX.to_le_bytes()[0]; 4];
    bytes.extend_from_slice(&[0u8; 7]);
    assert!(matches!(
        RoaringBitmap::decode(&bytes),
        Err(TombstoneError::TooManyContainers { .. })
    ));
}

#[test]
fn a_bitmap_with_an_unknown_container_kind_is_rejected() {
    let mut bytes = 1u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.push(9);
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    assert!(matches!(
        RoaringBitmap::decode(&bytes),
        Err(TombstoneError::InvalidContainerKind { found: 9, .. })
    ));
}

#[test]
fn a_bitmap_with_descending_containers_is_rejected() {
    let mut bytes = 2u32.to_le_bytes().to_vec();
    for high in [2u16, 1] {
        bytes.extend_from_slice(&high.to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
    }
    assert!(matches!(
        RoaringBitmap::decode(&bytes),
        Err(TombstoneError::ContainersNotAscending { index: 1 })
    ));
}

#[test]
fn a_bitmap_with_descending_array_values_is_rejected() {
    let mut bytes = 1u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.push(0);
    bytes.extend_from_slice(&2u32.to_le_bytes());
    bytes.extend_from_slice(&5u16.to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    assert!(matches!(
        RoaringBitmap::decode(&bytes),
        Err(TombstoneError::ArrayNotAscending { index: 0 })
    ));
}

#[test]
fn a_bitmap_with_a_wrong_declared_cardinality_is_rejected() {
    let mut bytes = 1u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.push(1);
    bytes.extend_from_slice(&7u32.to_le_bytes());
    bytes.extend_from_slice(&[0u8; 8192]);
    assert!(matches!(
        RoaringBitmap::decode(&bytes),
        Err(TombstoneError::CardinalityMismatch {
            declared: 7,
            actual: 0,
            ..
        })
    ));
}

#[test]
fn an_array_container_above_the_limit_is_rejected() {
    let mut bytes = 1u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.push(0);
    bytes.extend_from_slice(&4097u32.to_le_bytes());
    bytes.extend_from_slice(&vec![0u8; 4097 * 2]);
    assert!(matches!(
        RoaringBitmap::decode(&bytes),
        Err(TombstoneError::ArrayTooLarge { card: 4097, .. })
    ));
}

#[test]
fn an_empty_container_is_rejected_as_non_canonical() {
    let mut bytes = 1u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.push(0);
    bytes.extend_from_slice(&0u32.to_le_bytes());
    assert!(matches!(
        RoaringBitmap::decode(&bytes),
        Err(TombstoneError::EmptyContainer { index: 0 })
    ));
}

#[test]
fn a_bitmap_with_trailing_bytes_is_rejected() {
    let mut bytes = encode(&bitmap_of([1]));
    bytes.push(0);
    assert!(matches!(
        RoaringBitmap::decode(&bytes),
        Err(TombstoneError::TrailingBytes { .. })
    ));
}

#[test]
fn rle_insert_extends_joins_and_splits_runs() {
    let mut set = RleSet::new();
    assert!(set.insert(5));
    assert_eq!(set.run_count(), 1);
    assert!(set.insert(6));
    assert_eq!(set.run_count(), 1, "appending to a run keeps one run");
    assert!(set.insert(4));
    assert_eq!(set.run_count(), 1, "prepending to a run keeps one run");
    assert!(set.insert(10));
    assert_eq!(set.run_count(), 2);
    assert!(set.insert(9));
    assert_eq!(set.run_count(), 2);
    assert!(set.insert(8));
    assert_eq!(set.run_count(), 2, "8 reaches 9 but leaves a gap at 7");
    assert!(set.insert(7));
    assert_eq!(set.run_count(), 1, "bridging two runs merges them");
    assert_eq!((set.runs()[0].start, set.runs()[0].end), (4, 10));
    assert_eq!(set.runs()[0].cardinality(), 7);
    assert_eq!(set.len(), 7);
    assert!(!set.insert(8));
    assert_eq!(set.len(), 7);
}

#[test]
fn rle_handles_the_extremes_of_the_id_space() {
    let mut set = RleSet::new();
    assert!(set.insert(u32::MAX));
    assert!(set.insert(0));
    assert!(set.insert(1));
    assert_eq!(set.len(), 3);
    assert_eq!(set.run_count(), 2);
    assert!(set.contains(0) && set.contains(1) && set.contains(u32::MAX));
    assert!(!set.contains(u32::MAX - 1));
}

#[test]
fn rle_union_merges_touching_runs() {
    let mut left = RleSet::new();
    for id in 1..=3 {
        left.insert(id);
    }
    let mut right = RleSet::new();
    for id in 4..=6 {
        right.insert(id);
    }
    right.insert(100);

    let union = left.union(&right);
    assert_eq!(union.len(), 7);
    assert_eq!(union.run_count(), 2);
    assert_eq!(union.iter().collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6, 100]);
    assert_eq!(union, right.union(&left));
}

#[test]
fn rle_round_trips_through_bytes() {
    let mut set = RleSet::new();
    for id in [0u32, 1, 2, 70_000, 70_001, u32::MAX] {
        set.insert(id);
    }
    let mut bytes = Vec::new();
    set.encode(&mut bytes);
    assert_eq!(bytes.len(), set.encoded_len());

    let decoded = RleSet::decode(&bytes).expect("round trip");
    assert_eq!(decoded, set);
    assert_eq!(
        decoded.iter().collect::<Vec<_>>(),
        set.iter().collect::<Vec<_>>()
    );
}

#[test]
fn malformed_rle_blobs_are_rejected() {
    assert!(matches!(
        RleSet::decode(&[1, 0]),
        Err(TombstoneError::Truncated { .. })
    ));

    // A run count that no payload could hold is rejected before allocating.
    assert!(matches!(
        RleSet::decode(&[1, 0, 0, 0]),
        Err(TombstoneError::TooManyRuns { declared: 1, .. })
    ));

    let mut impossible = 2u32.to_le_bytes().to_vec();
    impossible.extend_from_slice(&[0u8; 8]);
    assert!(matches!(
        RleSet::decode(&impossible),
        Err(TombstoneError::TooManyRuns { .. })
    ));

    let mut reversed = 1u32.to_le_bytes().to_vec();
    reversed.extend_from_slice(&9u32.to_le_bytes());
    reversed.extend_from_slice(&4u32.to_le_bytes());
    assert!(matches!(
        RleSet::decode(&reversed),
        Err(TombstoneError::InvalidRun {
            start: 9,
            end: 4,
            ..
        })
    ));

    let mut overlapping = 2u32.to_le_bytes().to_vec();
    for (start, end) in [(1u32, 5u32), (5, 9)] {
        overlapping.extend_from_slice(&start.to_le_bytes());
        overlapping.extend_from_slice(&end.to_le_bytes());
    }
    assert!(matches!(
        RleSet::decode(&overlapping),
        Err(TombstoneError::RunsNotDisjoint { index: 1 })
    ));

    let mut trailing = 0u32.to_le_bytes().to_vec();
    trailing.push(0);
    assert!(matches!(
        RleSet::decode(&trailing),
        Err(TombstoneError::TrailingBytes { .. })
    ));
}

#[test]
fn a_contiguous_id_range_costs_one_run() {
    let mut set = TombstoneSet::new();
    for id in 0..10_000 {
        set.insert(id);
    }
    assert_eq!(set.run_count(), 1);
    assert_eq!(set.codec(), Codec::Rle);
    assert_eq!(set.encoded_len(), 1 + 4 + 8);
    assert!(set.rle_encoded_len() < set.bitmap_encoded_len());
}

#[test]
fn scattered_ids_pick_the_bitmap_codec() {
    let mut set = TombstoneSet::new();
    for index in 0..2000 {
        set.insert(index * 1000);
    }
    assert_eq!(set.codec(), Codec::Bitmap);
    assert_eq!(set.encoded_len(), 1 + set.bitmap_encoded_len());
    assert!(set.bitmap_encoded_len() < set.rle_encoded_len());
}

#[test]
fn the_priced_bitmap_size_is_the_size_it_actually_encodes_to() {
    let mut dense = TombstoneSet::new();
    for id in 0..50_000 {
        dense.insert(id);
    }
    let mut sparse = TombstoneSet::new();
    for index in 0..3000 {
        sparse.insert(index * 7);
    }
    let mut crossing = TombstoneSet::new();
    for id in 65_530..=65_540 {
        crossing.insert(id);
    }

    for set in [&dense, &sparse, &crossing] {
        assert_eq!(
            set.to_bitmap().encoded_len(),
            set.bitmap_encoded_len(),
            "the estimator must match the encoder for {} ids",
            set.len()
        );
    }
    assert_eq!(crossing.to_bitmap().container_count(), 2);
}

#[test]
fn both_codecs_round_trip_membership() {
    let mut dense = TombstoneSet::new();
    for id in 0..5000 {
        dense.insert(id);
    }
    let mut sparse = TombstoneSet::new();
    for index in 0..500 {
        sparse.insert(index * 997 + 3);
    }

    for original in [&dense, &sparse] {
        let bytes = original.to_bytes();
        assert_eq!(bytes.len(), original.encoded_len());
        let decoded = TombstoneSet::decode(&bytes).expect("round trip");
        assert_eq!(decoded.len(), original.len());
        assert_eq!(
            decoded.iter().collect::<Vec<_>>(),
            original.iter().collect::<Vec<_>>()
        );
        assert_eq!(&decoded, original);
    }
    assert_eq!(dense.codec(), Codec::Rle);
    assert_eq!(sparse.codec(), Codec::Bitmap);
}

#[test]
fn the_codec_byte_names_the_payload_that_follows() {
    let mut dense = TombstoneSet::new();
    for id in 0..2000 {
        dense.insert(id);
    }
    let mut sparse = TombstoneSet::new();
    for id in 0..2000 {
        sparse.insert(id * 3);
    }

    assert_eq!(dense.to_bytes()[0], CODEC_RLE);
    assert_eq!(sparse.to_bytes()[0], CODEC_BITMAP);
    assert!(matches!(
        TombstoneSet::decode(&[7, 0, 0, 0, 0]),
        Err(TombstoneError::UnknownCodec { found: 7 })
    ));
}

#[test]
fn an_empty_set_round_trips() {
    let set = TombstoneSet::new();
    let bytes = set.to_bytes();
    assert_eq!(bytes.len(), 5);
    let decoded = TombstoneSet::decode(&bytes).expect("round trip");
    assert!(decoded.is_empty());
    assert_eq!(decoded, set);
}

#[test]
fn union_of_sets_with_different_shapes_holds_every_member() {
    let mut dense = TombstoneSet::new();
    for id in 0..1000 {
        dense.insert(id);
    }
    let mut scattered = TombstoneSet::new();
    for id in [999u32, 5000, 6_000_000, u32::MAX] {
        scattered.insert(id);
    }

    let union = dense.union(&scattered);
    assert_eq!(union.len(), 1003);
    assert!(union.contains(999) && union.contains(5000) && union.contains(u32::MAX));
    assert_eq!(union, scattered.union(&dense));
    assert_eq!(dense.len(), 1000, "union must not mutate its operands");
}

#[test]
fn a_bitmap_round_trips_through_the_set_view() {
    let bitmap = bitmap_of([4, 5, 6, 900_000]);
    let set = TombstoneSet::from_bitmap(&bitmap);
    assert_eq!(set.len(), 4);
    assert_eq!(set.to_bitmap(), bitmap);
}
