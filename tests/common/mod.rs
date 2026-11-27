#![allow(dead_code)] // each integration test binary uses a different subset

use zcrdt::{State, StateBuilder};

/// Builds a canonical state; `None` as the value means a tombstone.
pub fn state(entries: &[(&str, Option<&str>, u64, u64)]) -> Vec<u8> {
    let mut builder = StateBuilder::new();
    for (key, value, version, actor) in entries {
        match value {
            Some(value) => builder.push(key.as_bytes(), value.as_bytes(), *version, *actor),
            None => builder.push_tombstone(key.as_bytes(), *version, *actor),
        }
    }
    builder.build().expect("test state builds").into_bytes()
}

/// `(key, value or None for a tombstone, version, actor)` for every entry.
pub fn decode(bytes: &[u8]) -> Vec<(String, Option<String>, u64, u64)> {
    let mut decoder = zcrdt::Decoder::new(bytes).expect("valid header");
    let mut entries = Vec::new();
    while let Some(entry) = decoder.next_entry().expect("valid entry") {
        entries.push((
            String::from_utf8(entry.key.to_vec()).expect("utf8 key"),
            (!entry.deleted).then(|| String::from_utf8(entry.value.to_vec()).expect("utf8 value")),
            entry.version,
            entry.actor,
        ));
    }
    decoder.finish().expect("valid body");
    entries
}

pub fn keys(bytes: &[u8]) -> Vec<String> {
    decode(bytes).into_iter().map(|(key, ..)| key).collect()
}

/// One entry written by hand, bypassing the builder, so tests can produce blobs
/// the builder refuses to make.
pub struct RawEntry<'a> {
    pub key: &'a [u8],
    pub version: u64,
    pub actor: u64,
    pub deleted: bool,
    pub value: &'a [u8],
}

impl<'a> RawEntry<'a> {
    pub fn live(key: &'a str, value: &'a str, version: u64) -> RawEntry<'a> {
        RawEntry {
            key: key.as_bytes(),
            version,
            actor: 1,
            deleted: false,
            value: value.as_bytes(),
        }
    }

    pub fn tombstone(key: &'a str, version: u64) -> RawEntry<'a> {
        RawEntry {
            key: key.as_bytes(),
            version,
            actor: 1,
            deleted: true,
            value: b"",
        }
    }
}

pub fn raw_state(entries: &[RawEntry<'_>]) -> Vec<u8> {
    let mut body = Vec::new();
    for entry in entries {
        body.extend_from_slice(&(entry.key.len() as u16).to_le_bytes());
        body.extend_from_slice(entry.key);
        body.extend_from_slice(&entry.version.to_le_bytes());
        body.extend_from_slice(&entry.actor.to_le_bytes());
        body.push(u8::from(entry.deleted));
        body.extend_from_slice(&(entry.value.len() as u32).to_le_bytes());
        body.extend_from_slice(entry.value);
    }
    wrap(body, entries.len() as u32)
}

/// Puts a 16 byte header in front of `body`, computing the checksum over it.
pub fn wrap(mut body: Vec<u8>, count: u32) -> Vec<u8> {
    let checksum = zcrdt::format::crc32c(&body);
    let mut out = Vec::with_capacity(zcrdt::HEADER_LEN + body.len());
    out.extend_from_slice(&zcrdt::MAGIC);
    out.extend_from_slice(&zcrdt::FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&checksum.to_le_bytes());
    out.append(&mut body);
    out
}

/// Repairs the header checksum after a test deliberately breaks the body.
pub fn rechecksum(bytes: &mut [u8]) {
    let checksum = zcrdt::format::crc32c(&bytes[zcrdt::HEADER_LEN..]);
    bytes[12..16].copy_from_slice(&checksum.to_le_bytes());
}

pub fn merge(left: &[u8], right: &[u8]) -> Vec<u8> {
    zcrdt::merge_alloc(left, right).expect("merge succeeds")
}

pub fn state_of(bytes: Vec<u8>) -> State {
    State::from_vec(bytes).expect("state is valid")
}
