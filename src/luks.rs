//! LUKS: recognising an encrypted volume, and reading a LUKS2 one with
//! its passphrase.
//!
//! A LUKS volume starts with a header that names the format and holds the
//! volume key, encrypted once per keyslot under a key derived from that
//! slot's passphrase. The data follows, encrypted with the volume key. This
//! module reads the header without any secret ([`probe`]), and, given a
//! passphrase, recovers the volume key and serves the decrypted data as a
//! [`BlockRead`] ([`unlock`]).
//!
//! # What is read
//!
//! * **LUKS1** is recognised by [`probe`] and refused by [`unlock`].
//! * **LUKS2** headers, the primary at byte 0 and the secondary copy after
//!   it. Each copy is a 4096-byte binary header followed by a JSON area,
//!   checked with its SHA-256 checksum; the valid copy with the higher
//!   sequence number is used, so a volume whose primary header was
//!   overwritten still opens from its secondary.
//! * **Keyslots** of type `luks2`: Argon2id, Argon2i or PBKDF2 (SHA-256 or
//!   SHA-512) to derive the slot key, AES-XTS for the keyslot area, and the
//!   LUKS1 anti-forensic splitter to merge the stripes back into a
//!   candidate key, which the `pbkdf2` digest confirms.
//! * **Segments** of type `crypt` encrypted with `aes-xts-plain64`, with
//!   512 to 4096-byte sectors, the `iv-large-sectors` flag, and several
//!   segments laid end to end.
//!
//! Anything else is refused by name with [`LuksError::Unsupported`]:
//! other ciphers, integrity protection, other segment and keyslot types,
//! and a volume whose header records mandatory requirements (a
//! reencryption in progress among them). A layout read with the wrong
//! parameters decrypts to plausible-looking garbage, so refusing is the
//! point.
//!
//! The layouts come from the published LUKS1 and LUKS2 on-disk format
//! specifications, and were checked against volumes `cryptsetup` made:
//! `tests/oracle_luks.rs` requires every byte [`unlock`] returns to equal
//! what the kernel's dm-crypt device returned for the same image.
//!
//! The volume is read-only. [`unlock`] takes the source by value and never
//! writes to it.

use std::collections::BTreeMap;
use std::fmt;

use aes::cipher::KeyInit;
use aes::{Aes128, Aes256};
use base64::Engine;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use sha2::{Digest, Sha256, Sha512};
use xts_mode::Xts128;
use zeroize::Zeroizing;

use crate::BlockRead;

/// The magic at the start of a LUKS1 header and a LUKS2 primary header.
pub const LUKS_MAGIC: [u8; 6] = *b"LUKS\xba\xbe";

/// The magic at the start of a LUKS2 secondary header.
const SECONDARY_MAGIC: [u8; 6] = *b"SKUL\xba\xbe";

/// Bytes in the binary part of a LUKS2 header, before its JSON area.
const BIN_HDR: usize = 4096;

/// Offsets of the binary header's fields.
mod off {
    pub const VERSION: usize = 6;
    pub const HDR_SIZE: usize = 8;
    pub const SEQID: usize = 16;
    pub const LABEL: usize = 24;
    pub const CSUM_ALG: usize = 72;
    pub const UUID: usize = 168;
    pub const HDR_OFFSET: usize = 256;
    pub const PADDING: usize = 264;
    pub const CSUM: usize = 448;
    pub const CSUM_END: usize = 512;
    pub const LABEL_LEN: usize = 48;
    pub const CSUM_ALG_LEN: usize = 32;
    pub const UUID_LEN: usize = 40;
}

/// The header sizes the specification allows, which are also the offsets
/// a secondary header can sit at.
const HDR_SIZES: [u64; 9] = [
    16384, 32768, 65536, 131072, 262144, 524288, 1048576, 2097152, 4194304,
];

/// Bytes the keyslot area and the data are encrypted in, and the unit the
/// `plain64` IV counts in unless `iv-large-sectors` says otherwise.
const SECTOR: u64 = 512;

/// The flag that makes a segment's IV count in its own sector size.
const IV_LARGE_SECTORS: &str = "iv-large-sectors";

/// The only cipher this module decrypts with.
const AES_XTS_PLAIN64: &str = "aes-xts-plain64";

/// Limits on what a header may ask for. A header is untrusted input, and a
/// KDF parameter is an allocation size or a loop count.
const MAX_ARGON2_MEMORY_KIB: u64 = 4 * 1024 * 1024;
const MAX_ARGON2_TIME: u64 = 1000;
const MAX_ARGON2_CPUS: u64 = 256;
const MAX_PBKDF2_ITERATIONS: u64 = 100_000_000;
const MAX_SALT: usize = 1024;
/// Largest keyslot area read into memory.
const MAX_AREA: u64 = 128 * 1024 * 1024;
/// Largest stretch of data decrypted in one go by a read.
const MAX_READ_CHUNK: u64 = 1024 * 1024;

/// A LUKS2 header, as [`probe`] reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuksHeaderInfo {
    /// The format version: always 2 here.
    pub version: u16,
    /// The volume UUID, as the header stores it (with dashes).
    pub uuid: String,
    /// The label, empty when none was set.
    pub label: String,
    /// The sequence number of the header copy that was used.
    pub seqid: u64,
    /// Bytes in one header copy, binary header and JSON area together.
    pub header_size: u64,
    /// Keyslots the metadata lists, of any type.
    pub keyslots: usize,
    /// Segments the metadata lists, of any type.
    pub segments: usize,
}

/// What [`probe`] found at the start of a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LuksProbe {
    /// A LUKS1 header. Recognised, not unlocked.
    Luks1 { uuid: String },
    /// A LUKS2 header with a valid checksum.
    Luks2(LuksHeaderInfo),
}

/// Why a LUKS volume could not be probed or unlocked.
#[derive(Debug)]
pub enum LuksError {
    /// The underlying device failed.
    Block(fs_core::Error),
    /// The header is there but no copy of it is valid, or what it
    /// describes is out of range or inconsistent.
    DamagedHeader(String),
    /// A format, cipher, KDF or layout this module does not read.
    Unsupported(String),
    /// No keyslot opens with the passphrase given.
    WrongPassphrase,
}

impl fmt::Display for LuksError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LuksError::Block(e) => write!(f, "{e}"),
            LuksError::DamagedHeader(s) => write!(f, "damaged LUKS header: {s}"),
            LuksError::Unsupported(s) => write!(f, "unsupported: {s}"),
            LuksError::WrongPassphrase => write!(f, "no keyslot opens with this passphrase"),
        }
    }
}

impl std::error::Error for LuksError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LuksError::Block(e) => Some(e),
            _ => None,
        }
    }
}

impl From<fs_core::Error> for LuksError {
    fn from(e: fs_core::Error) -> Self {
        LuksError::Block(e)
    }
}

fn damaged(s: impl Into<String>) -> LuksError {
    LuksError::DamagedHeader(s.into())
}

fn unsupported(s: impl Into<String>) -> LuksError {
    LuksError::Unsupported(s.into())
}

fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(b[at..at + 2].try_into().expect("2 bytes"))
}
fn be64(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

/// A fixed-size text field, up to its first NUL.
fn c_string(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// A LUKS2 "string-uint64": decimal digits only, no sign, no spaces, and
/// no larger than `u64::MAX`.
pub(crate) fn parse_u64_str(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// A number the metadata may write either as a JSON number or as a
/// string-uint64.
fn value_u64(v: &Value) -> Option<u64> {
    match v {
        Value::String(s) => parse_u64_str(s),
        Value::Number(n) => n.as_u64(),
        _ => None,
    }
}

fn de_u64<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let v = Value::deserialize(d)?;
    value_u64(&v).ok_or_else(|| serde::de::Error::custom(format!("not a uint64: {v}")))
}

fn de_opt_u64<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    match Option::<Value>::deserialize(d)? {
        None | Some(Value::Null) => Ok(None),
        Some(v) => value_u64(&v)
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom(format!("not a uint64: {v}"))),
    }
}

/// Standard base64, as the metadata writes every binary field.
pub(crate) fn decode_b64(s: &str, what: &str) -> Result<Vec<u8>, LuksError> {
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .map_err(|e| damaged(format!("{what}: not base64: {e}")))
}

/// The hashes a keyslot, splitter or digest may name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HashAlg {
    Sha256,
    Sha512,
}

impl HashAlg {
    fn named(name: &str, what: &str) -> Result<Self, LuksError> {
        match name {
            "sha256" => Ok(HashAlg::Sha256),
            "sha512" => Ok(HashAlg::Sha512),
            other => Err(unsupported(format!("{what} hash {other:?}"))),
        }
    }

    fn digest_size(self) -> usize {
        match self {
            HashAlg::Sha256 => 32,
            HashAlg::Sha512 => 64,
        }
    }

    /// `H(prefix || data)`.
    fn digest2(self, prefix: &[u8], data: &[u8]) -> Vec<u8> {
        match self {
            HashAlg::Sha256 => Sha256::new()
                .chain_update(prefix)
                .chain_update(data)
                .finalize()
                .to_vec(),
            HashAlg::Sha512 => Sha512::new()
                .chain_update(prefix)
                .chain_update(data)
                .finalize()
                .to_vec(),
        }
    }

    fn pbkdf2(self, password: &[u8], salt: &[u8], rounds: u32, out: &mut [u8]) {
        match self {
            HashAlg::Sha256 => pbkdf2::pbkdf2_hmac::<Sha256>(password, salt, rounds, out),
            HashAlg::Sha512 => pbkdf2::pbkdf2_hmac::<Sha512>(password, salt, rounds, out),
        }
    }
}

// ---------------------------------------------------------------------------
// Header
// ---------------------------------------------------------------------------

/// The JSON metadata, top level. Each object is kept as raw JSON and read
/// into its typed form only when it is used, so a header listing a keyslot
/// or token type this module does not know still probes.
#[derive(Debug, Clone, Deserialize)]
struct Metadata {
    keyslots: BTreeMap<String, Value>,
    digests: BTreeMap<String, Value>,
    segments: BTreeMap<String, Value>,
    config: Config,
}

#[derive(Debug, Clone, Deserialize)]
struct Config {
    #[serde(default, deserialize_with = "de_opt_u64")]
    json_size: Option<u64>,
    #[serde(default)]
    requirements: Option<Requirements>,
}

#[derive(Debug, Clone, Deserialize)]
struct Requirements {
    #[serde(default)]
    mandatory: Vec<String>,
}

/// One validated copy of a LUKS2 header.
#[derive(Debug, Clone)]
struct HeaderCopy {
    info: LuksHeaderInfo,
    meta: Metadata,
}

/// Read and validate the header copy at `offset`, which must start with
/// `magic`.
fn read_copy<R: BlockRead + ?Sized>(
    dev: &R,
    offset: u64,
    magic: &[u8; 6],
) -> Result<HeaderCopy, LuksError> {
    let size = dev.size_bytes();
    if offset.checked_add(BIN_HDR as u64).is_none_or(|e| e > size) {
        return Err(damaged(format!("no room for a header at {offset}")));
    }
    let mut bin = vec![0u8; BIN_HDR];
    dev.read_at(offset, &mut bin)?;
    if bin[..6] != magic[..] {
        return Err(damaged(format!("no header magic at {offset}")));
    }
    let version = be16(&bin, off::VERSION);
    if version != 2 {
        return Err(damaged(format!("version {version} at {offset}")));
    }
    let hdr_size = be64(&bin, off::HDR_SIZE);
    if !HDR_SIZES.contains(&hdr_size) {
        return Err(damaged(format!("header size {hdr_size} at {offset}")));
    }
    let hdr_offset = be64(&bin, off::HDR_OFFSET);
    if hdr_offset != offset {
        return Err(damaged(format!(
            "header at {offset} says it is at {hdr_offset}"
        )));
    }
    if bin[off::PADDING..off::CSUM].iter().any(|&b| b != 0)
        || bin[off::CSUM_END..].iter().any(|&b| b != 0)
    {
        return Err(damaged(format!(
            "non-zero padding in the header at {offset}"
        )));
    }
    let csum_alg = c_string(&bin[off::CSUM_ALG..off::CSUM_ALG + off::CSUM_ALG_LEN]);
    if csum_alg != "sha256" {
        return Err(unsupported(format!("header checksum {csum_alg:?}")));
    }
    if offset.checked_add(hdr_size).is_none_or(|e| e > size) {
        return Err(damaged(format!(
            "the header at {offset} runs past the end of the device"
        )));
    }
    let mut json = vec![0u8; (hdr_size - BIN_HDR as u64) as usize];
    dev.read_at(offset + BIN_HDR as u64, &mut json)?;

    let mut stored = [0u8; 32];
    stored.copy_from_slice(&bin[off::CSUM..off::CSUM + 32]);
    bin[off::CSUM..off::CSUM_END].fill(0);
    let computed = Sha256::new()
        .chain_update(&bin)
        .chain_update(&json)
        .finalize();
    if computed[..] != stored[..] {
        return Err(damaged(format!(
            "checksum mismatch in the header at {offset}"
        )));
    }

    let end = json.iter().position(|&b| b == 0).unwrap_or(json.len());
    if json[end..].iter().any(|&b| b != 0) {
        return Err(damaged(format!(
            "bytes after the JSON metadata at {offset} are not zero"
        )));
    }
    let meta: Metadata = serde_json::from_slice(&json[..end])
        .map_err(|e| damaged(format!("metadata at {offset}: {e}")))?;
    if let Some(js) = meta.config.json_size {
        if js != hdr_size - BIN_HDR as u64 {
            return Err(damaged(format!(
                "metadata at {offset} gives json_size {js} in a {hdr_size}-byte header"
            )));
        }
    }

    let info = LuksHeaderInfo {
        version,
        uuid: c_string(&bin[off::UUID..off::UUID + off::UUID_LEN]),
        label: c_string(&bin[off::LABEL..off::LABEL + off::LABEL_LEN]),
        seqid: be64(&bin, off::SEQID),
        header_size: hdr_size,
        keyslots: meta.keyslots.len(),
        segments: meta.segments.len(),
    };
    Ok(HeaderCopy { info, meta })
}

/// Whether `magic` is at `offset`, without failing on a short device.
fn has_magic<R: BlockRead + ?Sized>(
    dev: &R,
    offset: u64,
    magic: &[u8; 6],
) -> Result<bool, LuksError> {
    if offset
        .checked_add(BIN_HDR as u64)
        .is_none_or(|e| e > dev.size_bytes())
    {
        return Ok(false);
    }
    let mut m = [0u8; 6];
    dev.read_at(offset, &mut m)?;
    Ok(m == *magic)
}

/// Combine two failed copies into one error: an unsupported header is
/// reported as such, otherwise both damages are named.
fn both_failed(primary: Option<LuksError>, secondary: Option<LuksError>) -> LuksError {
    for e in [&primary, &secondary].into_iter().flatten() {
        if let LuksError::Unsupported(s) = e {
            return unsupported(s.clone());
        }
    }
    let name = |e: &Option<LuksError>| match e {
        Some(LuksError::DamagedHeader(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => "not found".to_owned(),
    };
    damaged(format!(
        "primary: {}; secondary: {}",
        name(&primary),
        name(&secondary)
    ))
}

/// The LUKS2 header of `dev`, recovered from whichever copy is valid.
///
/// `None` when neither the primary magic nor a secondary header at any
/// offset the specification allows is present.
fn load_luks2<R: BlockRead + ?Sized>(dev: &R) -> Result<Option<HeaderCopy>, LuksError> {
    let mut primary = None;
    let mut candidates: Vec<u64> = Vec::new();
    if has_magic(dev, 0, &LUKS_MAGIC)? {
        let mut head = [0u8; 16];
        dev.read_at(0, &mut head)?;
        let hdr_size = be64(&head, off::HDR_SIZE);
        if HDR_SIZES.contains(&hdr_size) {
            candidates.push(hdr_size);
        }
        primary = Some(read_copy(dev, 0, &LUKS_MAGIC));
    }
    for o in HDR_SIZES {
        if !candidates.contains(&o) {
            candidates.push(o);
        }
    }

    let mut secondary: Option<Result<HeaderCopy, LuksError>> = None;
    for o in candidates {
        if !has_magic(dev, o, &SECONDARY_MAGIC)? {
            continue;
        }
        match read_copy(dev, o, &SECONDARY_MAGIC) {
            Ok(copy) => {
                secondary = Some(Ok(copy));
                break;
            }
            Err(LuksError::Block(e)) => return Err(LuksError::Block(e)),
            Err(e) => {
                if secondary.is_none() {
                    secondary = Some(Err(e));
                }
            }
        }
    }

    match (primary, secondary) {
        (None, None) => Ok(None),
        (Some(Err(LuksError::Block(e))), _) => Err(LuksError::Block(e)),
        (Some(Ok(p)), Some(Ok(s))) => Ok(Some(if s.info.seqid > p.info.seqid { s } else { p })),
        (Some(Ok(p)), _) => Ok(Some(p)),
        (_, Some(Ok(s))) => Ok(Some(s)),
        (p, s) => Err(both_failed(
            p.and_then(Result::err),
            s.and_then(Result::err),
        )),
    }
}

/// Which LUKS header, if any, `dev` holds.
///
/// Reads the header only; no passphrase, no cryptography beyond the
/// header checksum. `None` when there is no LUKS magic at byte 0 and no
/// valid LUKS2 secondary header at any of the offsets the specification
/// allows. A volume whose header lives elsewhere (a detached header)
/// shows neither, and is `None`.
///
/// A LUKS2 header whose primary copy is damaged or wiped is reported from
/// its secondary copy. A LUKS header present but with no valid copy is an
/// error rather than `None`, so a damaged volume is not taken for a blank
/// device.
pub fn probe<R: BlockRead + ?Sized>(dev: &R) -> Result<Option<LuksProbe>, LuksError> {
    if has_magic(dev, 0, &LUKS_MAGIC)? {
        let mut head = vec![0u8; off::UUID + off::UUID_LEN];
        dev.read_at(0, &mut head)?;
        match be16(&head, off::VERSION) {
            1 => {
                return Ok(Some(LuksProbe::Luks1 {
                    uuid: c_string(&head[off::UUID..off::UUID + off::UUID_LEN]),
                }))
            }
            2 => {}
            v => return Err(unsupported(format!("LUKS version {v}"))),
        }
    }
    Ok(load_luks2(dev)?.map(|h| LuksProbe::Luks2(h.info)))
}

// ---------------------------------------------------------------------------
// Segments
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct RawSegment {
    #[serde(rename = "type")]
    kind: String,
    #[serde(deserialize_with = "de_u64")]
    offset: u64,
    size: Value,
    #[serde(default, deserialize_with = "de_opt_u64")]
    iv_tweak: Option<u64>,
    #[serde(default)]
    encryption: Option<String>,
    #[serde(default, deserialize_with = "de_opt_u64")]
    sector_size: Option<u64>,
    #[serde(default)]
    flags: Vec<String>,
    #[serde(default)]
    integrity: Option<Value>,
}

/// One `crypt` segment, placed in the decrypted volume.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Segment {
    /// Where the segment starts in the decrypted volume.
    start: u64,
    /// Bytes it holds.
    len: u64,
    /// Where its ciphertext starts on the device.
    phys: u64,
    iv_tweak: u64,
    sector_size: u64,
    large_iv: bool,
}

/// The tweak of data unit `unit` (0-based within its segment).
///
/// `plain64` counts in 512-byte sectors: unit `n` of 4096-byte sectors is
/// tweak `8n`. With `iv-large-sectors` the count is in the segment's own
/// sector size, so unit `n` is tweak `n`. Either way it starts from the
/// segment's `iv_tweak`. The IV is 64 bits, so the sum wraps.
pub(crate) fn data_tweak(iv_tweak: u64, unit: u64, sector_size: u64, large_iv: bool) -> u64 {
    let step = if large_iv { 1 } else { sector_size / SECTOR };
    iv_tweak.wrapping_add(unit.wrapping_mul(step))
}

/// The segments of `meta`, in id order, laid end to end, on a device of
/// `dev_size` bytes. Returns them and the size of the decrypted volume.
fn segment_plan(
    meta: &Metadata,
    hdr_size: u64,
    dev_size: u64,
) -> Result<(Vec<(String, Segment)>, u64), LuksError> {
    if let Some(req) = &meta.config.requirements {
        if !req.mandatory.is_empty() {
            return Err(unsupported(format!(
                "mandatory requirements {:?}",
                req.mandatory
            )));
        }
    }
    let mut ids: Vec<(u64, &String)> = Vec::new();
    for id in meta.segments.keys() {
        let n = parse_u64_str(id).ok_or_else(|| damaged(format!("segment id {id:?}")))?;
        ids.push((n, id));
    }
    ids.sort();
    if ids.is_empty() {
        return Err(damaged("no segments"));
    }

    let mut out: Vec<(String, Segment)> = Vec::new();
    let mut logical = 0u64;
    let last = ids.len() - 1;
    for (i, (_, id)) in ids.iter().enumerate() {
        let raw: RawSegment = serde_json::from_value(meta.segments[*id].clone())
            .map_err(|e| damaged(format!("segment {id}: {e}")))?;
        if raw.kind != "crypt" {
            return Err(unsupported(format!("segment {id} of type {:?}", raw.kind)));
        }
        if raw.integrity.as_ref().is_some_and(|v| !v.is_null()) {
            return Err(unsupported(format!(
                "segment {id} with integrity protection"
            )));
        }
        let enc = raw.encryption.as_deref().unwrap_or("");
        if enc != AES_XTS_PLAIN64 {
            return Err(unsupported(format!("segment {id} encryption {enc:?}")));
        }
        let ss = raw
            .sector_size
            .ok_or_else(|| damaged(format!("segment {id} has no sector_size")))?;
        if !matches!(ss, 512 | 1024 | 2048 | 4096) {
            return Err(unsupported(format!("segment {id} sector_size {ss}")));
        }
        let mut large_iv = false;
        for flag in &raw.flags {
            if flag == IV_LARGE_SECTORS {
                large_iv = true;
            } else {
                return Err(unsupported(format!("segment {id} flag {flag:?}")));
            }
        }
        if !raw.offset.is_multiple_of(SECTOR) {
            return Err(damaged(format!(
                "segment {id} offset {} is not sector-aligned",
                raw.offset
            )));
        }
        if raw.offset < 2 * hdr_size {
            return Err(damaged(format!(
                "segment {id} at {} overlaps the headers",
                raw.offset
            )));
        }
        let len = match &raw.size {
            Value::String(s) if s == "dynamic" => {
                if i != last {
                    return Err(damaged(format!(
                        "segment {id} is dynamic but not the last segment"
                    )));
                }
                let avail = dev_size.checked_sub(raw.offset).ok_or_else(|| {
                    damaged(format!("segment {id} starts past the end of the device"))
                })?;
                avail - avail % ss
            }
            v => {
                let n = value_u64(v).ok_or_else(|| damaged(format!("segment {id} size {v}")))?;
                if !n.is_multiple_of(ss) {
                    return Err(damaged(format!(
                        "segment {id} size {n} is not a multiple of its sector size {ss}"
                    )));
                }
                n
            }
        };
        if len == 0 {
            return Err(damaged(format!("segment {id} is empty")));
        }
        if raw.offset.checked_add(len).is_none_or(|e| e > dev_size) {
            return Err(damaged(format!(
                "segment {id} runs past the end of the device"
            )));
        }
        for (other, seg) in &out {
            if raw.offset < seg.phys + seg.len && seg.phys < raw.offset + len {
                return Err(damaged(format!("segments {other} and {id} overlap")));
            }
        }
        let seg = Segment {
            start: logical,
            len,
            phys: raw.offset,
            iv_tweak: raw.iv_tweak.unwrap_or(0),
            sector_size: ss,
            large_iv,
        };
        logical = logical
            .checked_add(len)
            .ok_or_else(|| damaged("segments overflow"))?;
        out.push(((*id).clone(), seg));
    }
    Ok((out, logical))
}

// ---------------------------------------------------------------------------
// Keyslots
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct RawKeyslot {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default, deserialize_with = "de_opt_u64")]
    priority: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct Luks2Keyslot {
    #[serde(deserialize_with = "de_u64")]
    key_size: u64,
    af: Af,
    area: Area,
    kdf: Kdf,
}

#[derive(Debug, Deserialize)]
struct Af {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default, deserialize_with = "de_opt_u64")]
    stripes: Option<u64>,
    #[serde(default)]
    hash: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Area {
    #[serde(rename = "type")]
    kind: String,
    #[serde(deserialize_with = "de_u64")]
    offset: u64,
    #[serde(deserialize_with = "de_u64")]
    size: u64,
    #[serde(default)]
    encryption: Option<String>,
    #[serde(default, deserialize_with = "de_opt_u64")]
    key_size: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct Kdf {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    hash: Option<String>,
    #[serde(default, deserialize_with = "de_opt_u64")]
    iterations: Option<u64>,
    salt: String,
    #[serde(default, deserialize_with = "de_opt_u64")]
    time: Option<u64>,
    #[serde(default, deserialize_with = "de_opt_u64")]
    memory: Option<u64>,
    #[serde(default, deserialize_with = "de_opt_u64")]
    cpus: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct RawDigest {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    keyslots: Vec<String>,
    #[serde(default)]
    segments: Vec<String>,
    #[serde(default)]
    hash: Option<String>,
    #[serde(default, deserialize_with = "de_opt_u64")]
    iterations: Option<u64>,
    #[serde(default)]
    salt: Option<String>,
    #[serde(default)]
    digest: Option<String>,
}

fn salt_of(s: &str, what: &str) -> Result<Vec<u8>, LuksError> {
    let salt = decode_b64(s, what)?;
    if salt.len() > MAX_SALT {
        return Err(damaged(format!("{what} of {} bytes", salt.len())));
    }
    Ok(salt)
}

fn iterations_of(n: Option<u64>, what: &str) -> Result<u32, LuksError> {
    match n {
        Some(n) if (1..=MAX_PBKDF2_ITERATIONS).contains(&n) => Ok(n as u32),
        Some(n) => Err(damaged(format!("{what}: {n} iterations"))),
        None => Err(damaged(format!("{what}: no iteration count"))),
    }
}

/// The slot key `kdf` derives from `passphrase`, `len` bytes long.
fn derive(
    kdf: &Kdf,
    passphrase: &[u8],
    len: usize,
    slot: &str,
) -> Result<Zeroizing<Vec<u8>>, LuksError> {
    let what = format!("keyslot {slot} kdf");
    let salt = salt_of(&kdf.salt, &format!("{what} salt"))?;
    let mut out = Zeroizing::new(vec![0u8; len]);
    match kdf.kind.as_str() {
        "pbkdf2" => {
            let hash = HashAlg::named(kdf.hash.as_deref().unwrap_or(""), &what)?;
            let rounds = iterations_of(kdf.iterations, &what)?;
            hash.pbkdf2(passphrase, &salt, rounds, &mut out);
        }
        name @ ("argon2id" | "argon2i") => {
            let algorithm = if name == "argon2id" {
                argon2::Algorithm::Argon2id
            } else {
                argon2::Algorithm::Argon2i
            };
            let bounded = |v: Option<u64>, max: u64, field: &str| match v {
                Some(n) if (1..=max).contains(&n) => Ok(n as u32),
                Some(n) => Err(damaged(format!("{what}: {field} {n}"))),
                None => Err(damaged(format!("{what}: no {field}"))),
            };
            let memory = bounded(kdf.memory, MAX_ARGON2_MEMORY_KIB, "memory")?;
            let time = bounded(kdf.time, MAX_ARGON2_TIME, "time")?;
            let cpus = bounded(kdf.cpus, MAX_ARGON2_CPUS, "cpus")?;
            let params = argon2::Params::new(memory, time, cpus, Some(len))
                .map_err(|e| damaged(format!("{what}: {e}")))?;
            argon2::Argon2::new(algorithm, argon2::Version::V0x13, params)
                .hash_password_into(passphrase, &salt, &mut out)
                .map_err(|e| damaged(format!("{what}: {e}")))?;
        }
        other => return Err(unsupported(format!("{what} {other:?}"))),
    }
    Ok(out)
}

/// The anti-forensic splitter's diffusion: each digest-sized chunk `j` of
/// `buf` becomes `H(be32(j) || chunk)`, the last, partial chunk the digest
/// cut to its length.
fn af_diffuse(buf: &mut [u8], hash: HashAlg) {
    for (j, chunk) in buf.chunks_mut(hash.digest_size()).enumerate() {
        let d = hash.digest2(&(j as u32).to_be_bytes(), chunk);
        chunk.copy_from_slice(&d[..chunk.len()]);
    }
}

/// Merge `stripes` stripes of `key_size` bytes back into the key: XOR each
/// stripe but the last into an accumulator and diffuse it, then XOR in the
/// last stripe.
fn af_merge(material: &[u8], key_size: usize, stripes: usize, hash: HashAlg) -> Zeroizing<Vec<u8>> {
    let mut acc = Zeroizing::new(vec![0u8; key_size]);
    for (i, stripe) in material.chunks_exact(key_size).take(stripes).enumerate() {
        for (a, b) in acc.iter_mut().zip(stripe) {
            *a ^= b;
        }
        if i + 1 < stripes {
            af_diffuse(&mut acc, hash);
        }
    }
    acc
}

/// AES-XTS with a 256- or 512-bit key.
enum Xts {
    Aes128(Box<Xts128<Aes128>>),
    Aes256(Box<Xts128<Aes256>>),
}

impl Xts {
    fn new(key: &[u8], what: &str) -> Result<Self, LuksError> {
        let (a, b) = key.split_at(key.len() / 2);
        match key.len() {
            32 => Ok(Xts::Aes128(Box::new(Xts128::new(
                Aes128::new_from_slice(a).expect("16-byte key"),
                Aes128::new_from_slice(b).expect("16-byte key"),
            )))),
            64 => Ok(Xts::Aes256(Box::new(Xts128::new(
                Aes256::new_from_slice(a).expect("32-byte key"),
                Aes256::new_from_slice(b).expect("32-byte key"),
            )))),
            n => Err(unsupported(format!(
                "{what}: {AES_XTS_PLAIN64} with a {}-bit key",
                n * 8
            ))),
        }
    }

    /// Decrypt `buf`, whole units of `unit` bytes; unit `i` (counting from
    /// `first`) uses the 64-bit little-endian tweak `tweak(i)`.
    fn decrypt(&self, buf: &mut [u8], unit: usize, first: u64, tweak: impl Fn(u64) -> u64) {
        let t = |i: u128| u128::from(tweak(i as u64)).to_le_bytes();
        match self {
            Xts::Aes128(x) => x.decrypt_area(buf, unit, u128::from(first), t),
            Xts::Aes256(x) => x.decrypt_area(buf, unit, u128::from(first), t),
        }
    }
}

impl fmt::Debug for Xts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Xts::Aes128(_) => f.write_str("aes-xts-256"),
            Xts::Aes256(_) => f.write_str("aes-xts-512"),
        }
    }
}

/// The candidate volume key keyslot `id` yields for `passphrase`.
fn open_keyslot<R: BlockRead + ?Sized>(
    dev: &R,
    id: &str,
    raw: &Value,
    passphrase: &[u8],
) -> Result<Zeroizing<Vec<u8>>, LuksError> {
    let ks: Luks2Keyslot =
        serde_json::from_value(raw.clone()).map_err(|e| damaged(format!("keyslot {id}: {e}")))?;
    if !matches!(ks.key_size, 32 | 64) {
        return Err(unsupported(format!(
            "keyslot {id}: a {}-byte volume key",
            ks.key_size
        )));
    }
    let key_size = ks.key_size as usize;
    if ks.af.kind != "luks1" {
        return Err(unsupported(format!(
            "keyslot {id} anti-forensic splitter {:?}",
            ks.af.kind
        )));
    }
    let af_hash = HashAlg::named(
        ks.af.hash.as_deref().unwrap_or("sha256"),
        &format!("keyslot {id} splitter"),
    )?;
    if ks.area.kind != "raw" {
        return Err(unsupported(format!(
            "keyslot {id} area of type {:?}",
            ks.area.kind
        )));
    }
    let enc = ks.area.encryption.as_deref().unwrap_or("");
    if enc != AES_XTS_PLAIN64 {
        return Err(unsupported(format!("keyslot {id} area encryption {enc:?}")));
    }
    let area_key = ks
        .area
        .key_size
        .ok_or_else(|| damaged(format!("keyslot {id} area has no key_size")))?;
    if !matches!(area_key, 32 | 64) {
        return Err(unsupported(format!(
            "keyslot {id} area: {AES_XTS_PLAIN64} with a {}-bit key",
            area_key * 8
        )));
    }
    let stripes = ks
        .af
        .stripes
        .filter(|&s| s >= 1)
        .ok_or_else(|| damaged(format!("keyslot {id} has no stripes")))?;
    let material_len = stripes
        .checked_mul(ks.key_size)
        .filter(|&n| n <= ks.area.size && ks.area.size <= MAX_AREA)
        .ok_or_else(|| {
            damaged(format!(
                "keyslot {id}: {stripes} stripes do not fit an area of {} bytes",
                ks.area.size
            ))
        })?;
    let read_len = material_len.div_ceil(SECTOR) * SECTOR;
    if !ks.area.offset.is_multiple_of(SECTOR)
        || ks
            .area
            .offset
            .checked_add(read_len)
            .is_none_or(|e| e > dev.size_bytes())
    {
        return Err(damaged(format!(
            "keyslot {id} area at {} is out of range",
            ks.area.offset
        )));
    }

    let slot_key = derive(&ks.kdf, passphrase, area_key as usize, id)?;
    let cipher = Xts::new(&slot_key, &format!("keyslot {id}"))?;
    let mut material = Zeroizing::new(vec![0u8; read_len as usize]);
    dev.read_at(ks.area.offset, &mut material)?;
    // The keyslot area's tweak counts 512-byte sectors from the start of
    // the area, not from the start of the device.
    cipher.decrypt(&mut material, SECTOR as usize, 0, |i| i);
    Ok(af_merge(
        &material[..material_len as usize],
        key_size,
        stripes as usize,
        af_hash,
    ))
}

/// Whether `candidate` is the key digest `d` describes.
fn digest_matches(id: &str, d: &RawDigest, candidate: &[u8]) -> Result<bool, LuksError> {
    let what = format!("digest {id}");
    if d.kind != "pbkdf2" {
        return Err(unsupported(format!("{what} of type {:?}", d.kind)));
    }
    let hash = HashAlg::named(d.hash.as_deref().unwrap_or(""), &what)?;
    let rounds = iterations_of(d.iterations, &what)?;
    let salt = salt_of(d.salt.as_deref().unwrap_or(""), &format!("{what} salt"))?;
    let expect = decode_b64(d.digest.as_deref().unwrap_or(""), &what)?;
    if expect.is_empty() || expect.len() > 64 {
        return Err(damaged(format!("{what} of {} bytes", expect.len())));
    }
    let mut got = Zeroizing::new(vec![0u8; expect.len()]);
    hash.pbkdf2(candidate, &salt, rounds, &mut got);
    // Constant time: every byte is compared whatever the first difference.
    let diff = got
        .iter()
        .zip(&expect)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b));
    Ok(diff == 0)
}

/// The volume key `passphrase` opens, tried against each keyslot bound to
/// a digest, highest priority first.
fn volume_key<R: BlockRead + ?Sized>(
    dev: &R,
    meta: &Metadata,
    segment_ids: &[String],
    passphrase: &[u8],
) -> Result<Zeroizing<Vec<u8>>, LuksError> {
    let mut digests: Vec<(String, RawDigest)> = Vec::new();
    for (id, v) in &meta.digests {
        let d: RawDigest =
            serde_json::from_value(v.clone()).map_err(|e| damaged(format!("digest {id}: {e}")))?;
        digests.push((id.clone(), d));
    }

    struct Slot<'a> {
        priority: u64,
        number: u64,
        id: &'a String,
        value: &'a Value,
        kind: String,
    }
    let mut slots: Vec<Slot> = Vec::new();
    for (id, value) in &meta.keyslots {
        let n = parse_u64_str(id).ok_or_else(|| damaged(format!("keyslot id {id:?}")))?;
        let raw: RawKeyslot = serde_json::from_value(value.clone())
            .map_err(|e| damaged(format!("keyslot {id}: {e}")))?;
        let priority = raw.priority.unwrap_or(1);
        if priority > 2 {
            return Err(damaged(format!("keyslot {id} priority {priority}")));
        }
        slots.push(Slot {
            priority,
            number: n,
            id,
            value,
            kind: raw.kind,
        });
    }
    // Priority 2 (high) first, then 1 (normal), then 0; by id within each.
    slots.sort_by(|a, b| b.priority.cmp(&a.priority).then(a.number.cmp(&b.number)));

    let mut untried: Option<LuksError> = None;
    for Slot {
        id, value, kind, ..
    } in slots
    {
        let bound: Vec<&(String, RawDigest)> = digests
            .iter()
            .filter(|(_, d)| d.keyslots.contains(id) && !d.segments.is_empty())
            .collect();
        if bound.is_empty() {
            continue;
        }
        if kind != "luks2" {
            untried.get_or_insert(unsupported(format!("keyslot {id} of type {kind:?}")));
            continue;
        }
        let candidate = match open_keyslot(dev, id, value, passphrase) {
            Ok(k) => k,
            Err(LuksError::Block(e)) => return Err(LuksError::Block(e)),
            Err(e) => {
                untried.get_or_insert(e);
                continue;
            }
        };
        for (did, d) in bound {
            if digest_matches(did, d, &candidate)? {
                if let Some(missing) = segment_ids.iter().find(|s| !d.segments.contains(*s)) {
                    return Err(unsupported(format!(
                        "segment {missing} is not under the key keyslot {id} opens \
                         (a volume with several keys)"
                    )));
                }
                return Ok(candidate);
            }
        }
    }
    // A slot that could not be tried may be the one this passphrase opens,
    // so its reason is the answer rather than a wrong passphrase.
    Err(untried.unwrap_or(LuksError::WrongPassphrase))
}

// ---------------------------------------------------------------------------
// Unlocked volume
// ---------------------------------------------------------------------------

/// A LUKS2 volume opened with its passphrase: the decrypted data, read
/// on demand.
///
/// It holds the volume key for as long as it lives. The key is wiped when
/// the volume is dropped.
pub struct UnlockedVolume<R> {
    dev: R,
    header: LuksHeaderInfo,
    cipher: Xts,
    segments: Vec<Segment>,
    size: u64,
}

impl<R> fmt::Debug for UnlockedVolume<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnlockedVolume")
            .field("header", &self.header)
            .field("cipher", &self.cipher)
            .field("segments", &self.segments)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// Open the LUKS2 volume on `dev` with `passphrase`, read-only.
///
/// Every keyslot bound to the volume key is tried, highest priority
/// first; a passphrase none of them takes is
/// [`LuksError::WrongPassphrase`]. A LUKS1 volume, a layout this module
/// does not read, and a keyslot it cannot try are
/// [`LuksError::Unsupported`], named. The source is consumed and never
/// written to.
pub fn unlock<R: BlockRead>(
    dev: R,
    passphrase: impl AsRef<[u8]>,
) -> Result<UnlockedVolume<R>, LuksError> {
    match probe(&dev)? {
        Some(LuksProbe::Luks1 { .. }) => {
            return Err(unsupported("LUKS1 volumes; only LUKS2 is unlocked"))
        }
        Some(LuksProbe::Luks2(_)) => {}
        None => return Err(damaged("no LUKS2 header on the device")),
    }
    let header = load_luks2(&dev)?.ok_or_else(|| damaged("no LUKS2 header on the device"))?;
    let (segments, size) = segment_plan(&header.meta, header.info.header_size, dev.size_bytes())?;
    let ids: Vec<String> = segments.iter().map(|(id, _)| id.clone()).collect();
    let key = volume_key(&dev, &header.meta, &ids, passphrase.as_ref())?;
    let cipher = Xts::new(&key, "the volume key")?;
    Ok(UnlockedVolume {
        dev,
        header: header.info,
        cipher,
        segments: segments.into_iter().map(|(_, s)| s).collect(),
        size,
    })
}

impl<R: BlockRead> UnlockedVolume<R> {
    /// The header the volume was opened from.
    pub fn header(&self) -> &LuksHeaderInfo {
        &self.header
    }
}

impl<R: BlockRead> BlockRead for UnlockedVolume<R> {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> fs_core::Result<()> {
        let short = fs_core::Error::ShortRead {
            offset,
            want: buf.len(),
            got: 0,
        };
        let end = match offset.checked_add(buf.len() as u64) {
            Some(e) if e <= self.size => e,
            _ => return Err(short),
        };
        let mut pos = offset;
        let mut done = 0usize;
        while pos < end {
            let i = self.segments.partition_point(|s| s.start + s.len <= pos);
            let seg = &self.segments[i];
            let ss = seg.sector_size;
            let rel = pos - seg.start;
            let first = rel / ss;
            let rel_end = (end - seg.start).min(seg.len);
            let units = (rel_end.div_ceil(ss) - first).min((MAX_READ_CHUNK / ss).max(1));
            let mut scratch = Zeroizing::new(vec![0u8; (units * ss) as usize]);
            self.dev.read_at(seg.phys + first * ss, &mut scratch)?;
            self.cipher.decrypt(&mut scratch, ss as usize, first, |u| {
                data_tweak(seg.iv_tweak, u, ss, seg.large_iv)
            });
            let skip = (rel - first * ss) as usize;
            let take = (scratch.len() - skip).min((end - pos) as usize);
            buf[done..done + take].copy_from_slice(&scratch[skip..skip + take]);
            pos += take as u64;
            done += take;
        }
        Ok(())
    }

    fn size_bytes(&self) -> u64 {
        self.size
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::md::tests::Mem;

    pub(crate) const PASS: &[u8] = b"correct horse battery staple";
    const HDR: u64 = 16384;
    const AREA_OFF: u64 = 32768;
    const DATA_OFF: u64 = 65536;
    const STRIPES: usize = 4;
    const KS: usize = 64;

    fn volume_key_bytes() -> Vec<u8> {
        (0..KS as u8)
            .map(|i| i.wrapping_mul(7).wrapping_add(3))
            .collect()
    }

    fn b64(b: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(b)
    }

    fn xts256(key: &[u8]) -> Xts128<Aes256> {
        Xts128::new(
            Aes256::new_from_slice(&key[..32]).unwrap(),
            Aes256::new_from_slice(&key[32..]).unwrap(),
        )
    }

    /// One header copy: the binary header, then `json` zero-padded to the
    /// JSON area, checksummed.
    pub(crate) fn header_copy(json: &str, seqid: u64, at: u64, label: &str, alg: &str) -> Vec<u8> {
        let mut h = vec![0u8; HDR as usize];
        h[..6].copy_from_slice(if at == 0 {
            &LUKS_MAGIC
        } else {
            &SECONDARY_MAGIC
        });
        h[6..8].copy_from_slice(&2u16.to_be_bytes());
        h[8..16].copy_from_slice(&HDR.to_be_bytes());
        h[16..24].copy_from_slice(&seqid.to_be_bytes());
        h[24..24 + label.len()].copy_from_slice(label.as_bytes());
        h[72..72 + alg.len()].copy_from_slice(alg.as_bytes());
        h[104..168].fill(0x5a);
        let uuid = b"0f8e5d3c-1111-4222-8333-944455556666";
        h[168..168 + uuid.len()].copy_from_slice(uuid);
        h[256..264].copy_from_slice(&at.to_be_bytes());
        h[BIN_HDR..BIN_HDR + json.len()].copy_from_slice(json.as_bytes());
        let sum = Sha256::digest(&h);
        h[448..480].copy_from_slice(&sum);
        h
    }

    pub(crate) struct Vol {
        pub(crate) image: Vec<u8>,
        pub(crate) plain: Vec<u8>,
    }

    /// A LUKS2 volume built by hand: one pbkdf2 keyslot, and one dynamic
    /// segment of 16 KiB at `sector_size`, its IVs counted in 512-byte
    /// sectors or, with `large_iv`, in its own.
    fn build(sector_size: u64, large_iv: bool) -> Vol {
        let data_len: u64 = 16384;
        let mut image = vec![0u8; (DATA_OFF + data_len) as usize];
        let vk = volume_key_bytes();

        // Keyslot: pbkdf2 → area key; AF split of the volume key.
        let kdf_salt = [0x11u8; 32];
        let mut area_key = vec![0u8; 64];
        pbkdf2::pbkdf2_hmac::<Sha256>(PASS, &kdf_salt, 1000, &mut area_key);
        let mut material = vec![0u8; KS * STRIPES];
        for (i, b) in material.iter_mut().enumerate().take(KS * (STRIPES - 1)) {
            *b = (i as u8).wrapping_mul(31) ^ 0xa5;
        }
        let mut acc = vec![0u8; KS];
        for stripe in material.chunks_exact(KS).take(STRIPES - 1) {
            for (a, b) in acc.iter_mut().zip(stripe) {
                *a ^= b;
            }
            af_diffuse(&mut acc, HashAlg::Sha256);
        }
        for ((m, a), k) in material[(STRIPES - 1) * KS..].iter_mut().zip(&acc).zip(&vk) {
            *m = a ^ k;
        }
        let area_len = material.len().div_ceil(512) * 512;
        material.resize(area_len, 0);
        xts256(&area_key).encrypt_area(&mut material, 512, 0, xts_mode::get_tweak_default);
        image[AREA_OFF as usize..AREA_OFF as usize + area_len].copy_from_slice(&material);

        // Data.
        let plain: Vec<u8> = (0..data_len)
            .map(|i| (i % 251) as u8 ^ (i / 4096) as u8)
            .collect();
        let mut cipher = plain.clone();
        let x = xts256(&vk);
        for (u, unit) in cipher.chunks_mut(sector_size as usize).enumerate() {
            let t = data_tweak(0, u as u64, sector_size, large_iv);
            x.encrypt_sector(unit, u128::from(t).to_le_bytes());
        }
        image[DATA_OFF as usize..].copy_from_slice(&cipher);

        // Digest of the volume key.
        let dsalt = [0x22u8; 32];
        let mut digest = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<Sha256>(&vk, &dsalt, 1000, &mut digest);

        let flags = if large_iv {
            r#","flags":["iv-large-sectors"]"#
        } else {
            ""
        };
        let json = format!(
            r#"{{"keyslots":{{"0":{{"type":"luks2","key_size":64,"af":{{"type":"luks1","stripes":{STRIPES},"hash":"sha256"}},"area":{{"type":"raw","offset":"{AREA_OFF}","size":"{area_size}","encryption":"aes-xts-plain64","key_size":64}},"kdf":{{"type":"pbkdf2","hash":"sha256","iterations":1000,"salt":"{ksalt}"}}}}}},"tokens":{{}},"segments":{{"0":{{"type":"crypt","offset":"{DATA_OFF}","size":"dynamic","iv_tweak":"0","encryption":"aes-xts-plain64","sector_size":{sector_size}{flags}}}}},"digests":{{"0":{{"type":"pbkdf2","keyslots":["0"],"segments":["0"],"hash":"sha256","iterations":1000,"salt":"{dsalt}","digest":"{digest}"}}}},"config":{{"json_size":"12288","keyslots_size":"32768"}}}}"#,
            area_size = 32768,
            ksalt = b64(&kdf_salt),
            dsalt = b64(&dsalt),
            digest = b64(&digest),
        );
        image[..HDR as usize].copy_from_slice(&header_copy(&json, 3, 0, "vol", "sha256"));
        image[HDR as usize..2 * HDR as usize]
            .copy_from_slice(&header_copy(&json, 3, HDR, "vol", "sha256"));
        Vol { image, plain }
    }

    pub(crate) fn sample() -> Vol {
        build(512, false)
    }

    fn info(v: &[u8]) -> LuksHeaderInfo {
        match probe(&Mem(v.to_vec())).unwrap() {
            Some(LuksProbe::Luks2(i)) => i,
            other => panic!("expected LUKS2, got {other:?}"),
        }
    }

    fn unsupported_text(r: Result<UnlockedVolume<Mem>, LuksError>) -> String {
        match r {
            Err(LuksError::Unsupported(s)) => s,
            Err(e) => panic!("expected Unsupported, got {e}"),
            Ok(_) => panic!("expected Unsupported, got a volume"),
        }
    }

    #[test]
    fn a_header_is_read_with_its_checksum() {
        let v = sample();
        let i = info(&v.image);
        assert_eq!(i.version, 2);
        assert_eq!(i.uuid, "0f8e5d3c-1111-4222-8333-944455556666");
        assert_eq!(i.label, "vol");
        assert_eq!(i.seqid, 3);
        assert_eq!(i.header_size, HDR);
        assert_eq!((i.keyslots, i.segments), (1, 1));
    }

    #[test]
    fn a_blank_device_is_not_luks() {
        assert_eq!(probe(&Mem(vec![0u8; 1 << 20])).unwrap(), None);
        assert_eq!(probe(&Mem(vec![0u8; 3])).unwrap(), None);
        assert!(matches!(
            unlock(Mem(vec![0u8; 1 << 20]), PASS),
            Err(LuksError::DamagedHeader(_))
        ));
    }

    #[test]
    fn a_damaged_primary_is_recovered_from_the_secondary() {
        let mut v = sample();
        v.image[BIN_HDR + 10] ^= 1;
        assert_eq!(info(&v.image).seqid, 3);
        let vol = unlock(Mem(v.image.clone()), PASS).unwrap();
        let mut got = vec![0u8; v.plain.len()];
        vol.read_at(0, &mut got).unwrap();
        assert_eq!(got, v.plain);

        // And with the primary wiped altogether, magic included.
        v.image[..HDR as usize].fill(0);
        assert_eq!(info(&v.image).seqid, 3);
        assert!(unlock(Mem(v.image), PASS).is_ok());
    }

    #[test]
    fn both_copies_damaged_is_an_error_naming_both() {
        let mut v = sample();
        v.image[BIN_HDR + 10] ^= 1;
        v.image[HDR as usize + BIN_HDR + 10] ^= 1;
        match probe(&Mem(v.image)) {
            Err(LuksError::DamagedHeader(s)) => {
                assert!(s.contains("primary") && s.contains("secondary"), "{s}");
                assert!(s.contains("checksum"), "{s}");
            }
            other => panic!("expected DamagedHeader, got {other:?}"),
        }
    }

    #[test]
    fn the_copy_with_the_higher_seqid_wins() {
        let mut v = sample();
        let json_end = v.image[BIN_HDR..HDR as usize]
            .iter()
            .position(|&b| b == 0)
            .unwrap();
        let json = String::from_utf8(v.image[BIN_HDR..BIN_HDR + json_end].to_vec()).unwrap();
        v.image[HDR as usize..2 * HDR as usize]
            .copy_from_slice(&header_copy(&json, 9, HDR, "newer", "sha256"));
        let i = info(&v.image);
        assert_eq!((i.seqid, i.label.as_str()), (9, "newer"));
    }

    #[test]
    fn a_header_copy_that_names_the_wrong_offset_is_refused() {
        let mut v = sample();
        // A primary whose hdr_offset says 4096: checksummed, but misplaced.
        let mut h = v.image[..HDR as usize].to_vec();
        h[256..264].copy_from_slice(&4096u64.to_be_bytes());
        h[448..512].fill(0);
        let sum = Sha256::digest(&h);
        h[448..480].copy_from_slice(&sum);
        v.image[..HDR as usize].copy_from_slice(&h);
        v.image[HDR as usize..2 * HDR as usize].fill(0);
        assert!(matches!(
            probe(&Mem(v.image)),
            Err(LuksError::DamagedHeader(_))
        ));
    }

    #[test]
    fn another_header_checksum_is_refused_by_name() {
        let v = sample();
        let json_end = v.image[BIN_HDR..HDR as usize]
            .iter()
            .position(|&b| b == 0)
            .unwrap();
        let json = String::from_utf8(v.image[BIN_HDR..BIN_HDR + json_end].to_vec()).unwrap();
        let mut image = v.image.clone();
        image[..HDR as usize].copy_from_slice(&header_copy(&json, 3, 0, "vol", "blake2b-512"));
        image[HDR as usize..2 * HDR as usize].copy_from_slice(&header_copy(
            &json,
            3,
            HDR,
            "vol",
            "blake2b-512",
        ));
        match probe(&Mem(image)) {
            Err(LuksError::Unsupported(s)) => assert!(s.contains("blake2b-512"), "{s}"),
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn string_uint64_is_decimal_digits_only() {
        assert_eq!(parse_u64_str("0"), Some(0));
        assert_eq!(parse_u64_str("16384"), Some(16384));
        assert_eq!(parse_u64_str("18446744073709551615"), Some(u64::MAX));
        for bad in [
            "",
            "-1",
            "+1",
            " 1",
            "1 ",
            "1e3",
            "0x10",
            "18446744073709551616",
        ] {
            assert_eq!(parse_u64_str(bad), None, "{bad:?}");
        }
        assert_eq!(value_u64(&serde_json::json!(512)), Some(512));
        assert_eq!(value_u64(&serde_json::json!("512")), Some(512));
        assert_eq!(value_u64(&serde_json::json!(-1)), None);
        assert_eq!(value_u64(&serde_json::json!(1.5)), None);
    }

    #[test]
    fn base64_is_the_standard_alphabet_with_padding() {
        assert_eq!(decode_b64("AAEC/w==", "x").unwrap(), vec![0, 1, 2, 255]);
        assert!(decode_b64("AAEC_w==", "x").is_err(), "URL-safe alphabet");
        assert!(decode_b64("not base64!", "x").is_err());
    }

    /// The merge is not a plain XOR of the stripes: every stripe but the
    /// last is diffused, chunk by chunk, with the chunk index hashed in.
    #[test]
    fn the_af_merge_diffuses_between_stripes() {
        let s0: Vec<u8> = (0..40u8).collect();
        let s1: Vec<u8> = (100..140u8).collect();
        let material = [s0.clone(), s1.clone()].concat();
        let merged = af_merge(&material, 40, 2, HashAlg::Sha256);

        // H(be32(0) || s0[..32]) and H(be32(1) || s0[32..]) cut to 8.
        let d0 = Sha256::new()
            .chain_update([0, 0, 0, 0])
            .chain_update(&s0[..32])
            .finalize();
        let d1 = Sha256::new()
            .chain_update([0, 0, 0, 1])
            .chain_update(&s0[32..])
            .finalize();
        let diffused: Vec<u8> = d0.iter().chain(d1[..8].iter()).copied().collect();
        let expect: Vec<u8> = diffused.iter().zip(&s1).map(|(a, b)| a ^ b).collect();
        assert_eq!(&merged[..], &expect[..]);
        let plain_xor: Vec<u8> = s0.iter().zip(&s1).map(|(a, b)| a ^ b).collect();
        assert_ne!(&merged[..], &plain_xor[..]);

        // One stripe is the key itself.
        assert_eq!(&af_merge(&s0, 40, 1, HashAlg::Sha256)[..], &s0[..]);
    }

    #[test]
    fn the_tweak_counts_512_byte_sectors_unless_told_otherwise() {
        assert_eq!(data_tweak(0, 1, 4096, false), 8);
        assert_eq!(data_tweak(0, 1, 4096, true), 1);
        assert_eq!(data_tweak(0, 3, 512, false), 3);
        assert_eq!(data_tweak(100, 2, 2048, false), 108);
        assert_eq!(data_tweak(100, 2, 2048, true), 102);
        assert_eq!(data_tweak(u64::MAX, 1, 512, false), 0, "64-bit IV wraps");
    }

    fn reads_back(v: &Vol) {
        let vol = unlock(Mem(v.image.clone()), PASS).unwrap();
        assert_eq!(vol.size_bytes(), v.plain.len() as u64);
        let mut all = vec![0u8; v.plain.len()];
        vol.read_at(0, &mut all).unwrap();
        assert_eq!(all, v.plain);
        // Unaligned reads, across data units.
        for (off, len) in [
            (1u64, 3usize),
            (511, 2),
            (4095, 4098),
            (7000, 1),
            (16383, 1),
        ] {
            let mut b = vec![0u8; len];
            vol.read_at(off, &mut b).unwrap();
            assert_eq!(b, v.plain[off as usize..off as usize + len], "{off}+{len}");
        }
    }

    #[test]
    fn a_volume_unlocks_and_reads_back_at_512_byte_sectors() {
        reads_back(&build(512, false));
    }

    #[test]
    fn a_volume_unlocks_and_reads_back_at_4096_byte_sectors() {
        reads_back(&build(4096, false));
    }

    #[test]
    fn a_volume_unlocks_and_reads_back_with_large_sector_ivs() {
        reads_back(&build(4096, true));
    }

    #[test]
    fn the_wrong_passphrase_opens_nothing() {
        assert!(matches!(
            unlock(Mem(sample().image), b"Tr0ub4dor&3"),
            Err(LuksError::WrongPassphrase)
        ));
    }

    #[test]
    fn a_read_outside_the_volume_is_short_and_leaves_the_buffer() {
        let v = sample();
        let vol = unlock(Mem(v.image), PASS).unwrap();
        let size = vol.size_bytes();
        for (off, len) in [(size, 1usize), (size - 1, 2), (u64::MAX, 1)] {
            let mut b = vec![0xaau8; len];
            match vol.read_at(off, &mut b) {
                Err(fs_core::Error::ShortRead { offset, want, got }) => {
                    assert_eq!((offset, want, got), (off, len, 0));
                }
                other => panic!("expected ShortRead, got {other:?}"),
            }
            assert!(b.iter().all(|&x| x == 0xaa));
        }
        let mut empty: [u8; 0] = [];
        vol.read_at(size, &mut empty).unwrap();
    }

    /// Rewrite the sample's segment object and re-checksum both copies.
    fn with_segment(from: &str, to: &str) -> Vec<u8> {
        let v = sample();
        let json_end = v.image[BIN_HDR..HDR as usize]
            .iter()
            .position(|&b| b == 0)
            .unwrap();
        let json = String::from_utf8(v.image[BIN_HDR..BIN_HDR + json_end].to_vec()).unwrap();
        assert!(json.contains(from), "{from}");
        let json = json.replace(from, to);
        let mut image = v.image;
        image[..HDR as usize].copy_from_slice(&header_copy(&json, 3, 0, "vol", "sha256"));
        image[HDR as usize..2 * HDR as usize]
            .copy_from_slice(&header_copy(&json, 3, HDR, "vol", "sha256"));
        image
    }

    #[test]
    fn layouts_not_read_are_refused_by_name() {
        let cases = [
            (r#""type":"crypt""#, r#""type":"linear""#, "linear"),
            (
                r#""encryption":"aes-xts-plain64","sector_size""#,
                r#""encryption":"aes-cbc-essiv:sha256","sector_size""#,
                "aes-cbc-essiv:sha256",
            ),
            (r#""sector_size":512"#, r#""sector_size":8192"#, "8192"),
            (
                r#""sector_size":512"#,
                r#""sector_size":512,"integrity":{"type":"hmac(sha256)"}"#,
                "integrity",
            ),
            (
                r#""sector_size":512"#,
                r#""sector_size":512,"flags":["backup-previous"]"#,
                "backup-previous",
            ),
            (
                r#""keyslots_size":"32768""#,
                r#""keyslots_size":"32768","requirements":{"mandatory":["online-reencrypt"]}"#,
                "online-reencrypt",
            ),
            (
                r#""type":"pbkdf2","hash":"sha256","iterations":1000,"salt":"ERER"#,
                r#""type":"scrypt","hash":"sha256","iterations":1000,"salt":"ERER"#,
                "scrypt",
            ),
        ];
        for (from, to, name) in cases {
            let text = unsupported_text(unlock(Mem(with_segment(from, to)), PASS));
            assert!(text.contains(name), "{name}: {text}");
        }
    }

    #[test]
    fn absurd_kdf_parameters_are_refused_not_attempted() {
        let image = with_segment(
            r#""type":"pbkdf2","hash":"sha256","iterations":1000,"salt":"ERER"#,
            r#""type":"argon2id","time":4,"memory":999999999999,"cpus":2,"salt":"ERER"#,
        );
        match unlock(Mem(image), PASS) {
            Err(LuksError::DamagedHeader(s)) => assert!(s.contains("memory"), "{s}"),
            other => panic!("expected DamagedHeader, got {:?}", other.err()),
        }
    }

    #[test]
    fn luks1_is_recognised_and_refused() {
        let mut h = vec![0u8; 1 << 20];
        h[..6].copy_from_slice(&LUKS_MAGIC);
        h[6..8].copy_from_slice(&1u16.to_be_bytes());
        h[168..172].copy_from_slice(b"abcd");
        assert_eq!(
            probe(&Mem(h.clone())).unwrap(),
            Some(LuksProbe::Luks1 {
                uuid: "abcd".into()
            })
        );
        let text = unsupported_text(unlock(Mem(h), PASS));
        assert!(text.contains("LUKS1"), "{text}");
    }
}
