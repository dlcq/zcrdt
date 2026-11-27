# Memory layout

All integers are little endian. There is no padding, no pointer cast and no
alignment requirement: every field is read byte-wise, so a blob is valid at any
address.

## State blob

```text
offset  size  field
0       4     magic "ZCRD"
4       2     format version, currently 1
6       2     flags, must be 0
8       4     entry count
12      4     CRC-32C of bytes 16..len
16      ...   entries
```

The empty state is exactly these 16 bytes with a zero count and a zero checksum
(the CRC-32C of an empty body is 0).

## Entry

```text
size      field
2         key length, 1..=65535
key_len   key bytes
8         version
8         actor
1         state: 0 live, 1 tombstone
4         value length
val_len   value bytes
```

An entry therefore costs `23 + key_len + value_len` bytes, with a minimum of 24
(one byte of key). Tombstones pay the same 23 bytes with no value: the version
and actor are what make them mergeable, so they are not optional.

The header stores the total entry count, which lets `Header::parse` reject a blob
that claims more entries than `(len - 16) / 24`, so no reader ever loops over a
count that cannot be satisfied by the bytes it has.

## Density

| keys | value | bytes per entry | 100k entries |
| --- | --- | --- | --- |
| 8 | 8 | 39 | 3.9 MB |
| 16 | 16 | 55 | 5.5 MB |
| 36 | 1024 | 1083 | 108 MB |

The layout is dense on purpose: no per-entry object header, no length prefix
beyond the two the format needs, no alignment slack. The bytes are also
sequentially readable, which is what makes the single-pass merge memory bound
rather than latency bound.

## Output buffer

`merge_into` reserves `left.len() + right.len()` bytes, which is an upper bound
on the merged size (the merged entry count is at most the sum). The reservation
happens after clearing, so a warm buffer never reallocates and never copies the
bytes it already holds. `merge_alloc` allocates that bound once and shrinks
nothing, trading a bounded slack for zero growth copies.

## Tombstone set

A `TombstoneSet` is a byte string led by a codec byte:

```text
0       1     codec: 0 = RLE, 1 = Roaring bitmap
1       ...   payload
```

### RLE payload

```text
0       4     run count
4       ...   runs, 8 bytes each: start u32, end u32 (inclusive)
```

In memory the set is exactly this run vector, kept canonical: sorted, disjoint,
and no two runs touching, so a cluster of any length costs 8 bytes. Insert joins
the neighbours it bridges, which is why an insertion is `O(log runs)` for the
search plus one shift.

### Roaring payload

```text
0       4     container count
4       ...   containers, ascending by high 16 bits

container:
0       2     high 16 bits of the ids it holds
2       1     kind: 0 = array, 1 = bitset
3       4     cardinality
7       ...   payload: array = cardinality * u16, bitset = 1024 * u64
```

This follows the Roaring paper for the container split (array up to 4096 ids,
bitset above) but not the official `RoaringArray` byte layout, so blobs are not
interchangeable with other Roaring libraries. The custom layout is what makes the
size of both encodings computable from the runs alone, which the adaptive choice
depends on.

The decoder rejects non-canonical input: empty containers, descending container
keys or array values, a cardinality that disagrees with a bitset, an array above
the conversion threshold, and trailing bytes.

## Adaptive choice

Both sizes are computed exactly before anything is written:

```text
rle   = 4 + 8 * runs
bitmap = 4 + sum over containers (7 + payload),
         payload = 2 * cardinality below or at 4096, else 8192
```

The bitmap size walks the runs and splits them at 64K container boundaries
without building the bitmap, so choosing costs one pass over the runs and never
two encodes. RLE wins ties, which keeps the simpler form for small sets.

The two shapes that matter:

- 100k contiguous ids: one run, so RLE wins with `4 + 8 = 12` payload bytes; the
  bitmap form would spend `7 + 8192` on a single container.
- 100k ids spread over the 32 bit space: most containers hold a handful of ids,
  so each costs `7 + 2 * cardinality` bytes, and the bitmap form is chosen
  exactly when that sum undercuts `4 + 8 * runs`.
