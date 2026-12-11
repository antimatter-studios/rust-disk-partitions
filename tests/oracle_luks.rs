//! LUKS volumes unlocked by this crate against the kernel's dm-crypt.
//!
//! `scripts/make-luks-oracle.sh` has `cryptsetup` format each volume, the
//! kernel open it and write an ext4 filesystem through `/dev/mapper`, and
//! dumps every byte the kernel's device returned. This test opens the same
//! image files with [`disk_partitions::luks::unlock`] and requires the
//! kernel's bytes back, and requires each image to be byte-for-byte what
//! it was before it was opened: unlocking is read-only.
//!
//! The fixtures need root, so they are built before this test runs. When
//! they are missing this test fails naming the script; it does not skip.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use disk_partitions::container::{self, Container};
use disk_partitions::luks::{self, LuksError, LuksProbe};
use disk_partitions::{BlockRead, FileBlock};
use sha2::{Digest, Sha256};

fn oracle_dir() -> PathBuf {
    let dir = std::env::var_os("LUKS_ORACLE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tmp/luks-oracle"));
    assert!(
        dir.join("manifest.txt").is_file(),
        "{} holds no manifest.txt. Build the fixtures first with \
         `sudo scripts/make-luks-oracle.sh {}` (needs cryptsetup, mkfs.ext4 \
         and dm-crypt). This test does not skip.",
        dir.display(),
        dir.display()
    );
    dir
}

/// `NAME -> (sha256, size)` from the script's manifest.
fn manifest(dir: &Path) -> BTreeMap<String, (String, u64)> {
    let text = fs::read_to_string(dir.join("manifest.txt")).unwrap();
    text.lines()
        .map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            assert_eq!(f.len(), 3, "manifest line {l:?}");
            (f[0].to_owned(), (f[1].to_owned(), f[2].parse().unwrap()))
        })
        .collect()
}

fn sha256_file(path: &Path) -> String {
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A fixture file, checked against the manifest: what the script wrote.
fn fixture(name: &str) -> PathBuf {
    let dir = oracle_dir();
    let (sum, size) = manifest(&dir)
        .remove(name)
        .unwrap_or_else(|| panic!("{name} is not in the manifest; rebuild the fixtures"));
    let path = dir.join(name);
    assert_eq!(fs::metadata(&path).unwrap().len(), size, "{name}: size");
    assert_eq!(sha256_file(&path), sum, "{name}: changed since the script");
    path
}

fn passphrase(file: &str) -> Vec<u8> {
    fs::read(oracle_dir().join(file)).unwrap()
}

fn uuid_of(case: &str) -> String {
    fs::read_to_string(oracle_dir().join(format!("{case}.uuid")))
        .unwrap()
        .trim_end()
        .to_owned()
}

fn open(path: &Path) -> FileBlock {
    FileBlock::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Unlock `case` with the passphrase in `pass`, require every byte to be
/// the kernel's, and require the image to be unchanged afterwards.
fn same_as_kernel(case: &str, pass: &str) -> luks::LuksHeaderInfo {
    let image = fixture(&format!("{case}.img"));
    let before = sha256_file(&image);
    let plain = fs::read(fixture(&format!("{case}.plain"))).unwrap();

    let vol = luks::unlock(open(&image), passphrase(pass))
        .unwrap_or_else(|e| panic!("{case}: unlock: {e}"));
    assert_eq!(
        vol.size_bytes(),
        plain.len() as u64,
        "{case}: size, ours vs the kernel's"
    );

    // The whole volume, in 1 MiB reads.
    let mut got = vec![0u8; plain.len()];
    for (i, chunk) in got.chunks_mut(1 << 20).enumerate() {
        vol.read_at((i << 20) as u64, chunk).unwrap();
    }
    if got != plain {
        let at = got.iter().zip(&plain).position(|(a, b)| a != b).unwrap();
        panic!(
            "{case}: first differing byte at {at} (ours {:#04x}, kernel {:#04x})",
            got[at], plain[at]
        );
    }

    // Unaligned reads, across sectors of every size the cases use.
    for (off, len) in [
        (1usize, 7usize),
        (511, 2),
        (4095, 4099),
        (1_000_003, 70_001),
    ] {
        let mut b = vec![0u8; len];
        vol.read_at(off as u64, &mut b).unwrap();
        assert_eq!(b, plain[off..off + len], "{case}: {len} bytes at {off}");
    }

    // Past the end: refused, buffer untouched.
    let mut b = [0x5au8; 2];
    assert!(matches!(
        vol.read_at(plain.len() as u64 - 1, &mut b),
        Err(fs_core::Error::ShortRead { got: 0, .. })
    ));
    assert_eq!(b, [0x5a; 2]);

    let header = vol.header().clone();
    drop(vol);
    assert_eq!(sha256_file(&image), before, "{case}: the image changed");
    assert_eq!(header.uuid, uuid_of(case), "{case}: uuid");
    println!(
        "luks oracle: {case} matches the kernel ({} bytes)",
        plain.len()
    );
    header
}

#[test]
fn argon2id_with_a_512_bit_key_and_4096_byte_sectors() {
    let h = same_as_kernel("argon2id-512-s4096", "pass");
    assert_eq!((h.version, h.keyslots, h.segments), (2, 1, 1));
    assert_eq!(h.header_size, 16384);
}

#[test]
fn argon2i_with_a_256_bit_key_and_512_byte_sectors() {
    same_as_kernel("argon2i-256-s512", "pass");
}

#[test]
fn pbkdf2_sha256_with_a_512_bit_key() {
    same_as_kernel("pbkdf2-512-s512", "pass");
}

#[test]
fn pbkdf2_sha512_with_a_256_bit_key_and_4096_byte_sectors() {
    same_as_kernel("pbkdf2-sha512-256-s4096", "pass");
}

#[test]
fn either_of_two_keyslots_opens_the_volume() {
    let h = same_as_kernel("two-slots", "pass");
    assert_eq!(h.keyslots, 2);
    same_as_kernel("two-slots", "pass2");
    assert!(matches!(
        luks::unlock(
            open(&fixture("two-slots.img")),
            b"not the passphrase".as_slice()
        ),
        Err(LuksError::WrongPassphrase)
    ));
}

#[test]
fn a_killed_keyslot_no_longer_opens_the_volume() {
    assert!(matches!(
        luks::unlock(open(&fixture("killed-slot.img")), passphrase("pass")),
        Err(LuksError::WrongPassphrase)
    ));
    let h = same_as_kernel("killed-slot", "pass2");
    assert_eq!(h.keyslots, 1);
}

#[test]
fn a_zeroed_primary_header_is_recovered_from_the_secondary() {
    let path = fixture("primary-zeroed.img");
    match luks::probe(&open(&path)).unwrap() {
        Some(LuksProbe::Luks2(info)) => assert_eq!(info.uuid, uuid_of("primary-zeroed")),
        other => panic!("expected LUKS2 from the secondary, got {other:?}"),
    }
    same_as_kernel("primary-zeroed", "pass");
}

#[test]
fn both_headers_zeroed_is_no_luks_and_opens_nothing() {
    let path = fixture("both-zeroed.img");
    assert_eq!(luks::probe(&open(&path)).unwrap(), None);
    assert!(matches!(
        luks::unlock(open(&path), passphrase("pass")),
        Err(LuksError::DamagedHeader(_))
    ));
    println!("luks oracle: both-zeroed refused");
}

/// An image held in memory, to damage without touching the fixture.
struct Mem(Vec<u8>);

impl BlockRead for Mem {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> fs_core::Result<()> {
        let end = offset as usize + buf.len();
        if end > self.0.len() {
            return Err(fs_core::Error::ShortRead {
                offset,
                want: buf.len(),
                got: 0,
            });
        }
        buf.copy_from_slice(&self.0[offset as usize..end]);
        Ok(())
    }
    fn size_bytes(&self) -> u64 {
        self.0.len() as u64
    }
}

#[test]
fn both_header_copies_damaged_is_an_error_naming_both() {
    let mut image = fs::read(fixture("argon2id-512-s4096.img")).unwrap();
    // One byte of each copy's JSON area.
    image[4096 + 2] ^= 0x20;
    image[16384 + 4096 + 2] ^= 0x20;
    match luks::probe(&Mem(image)) {
        Err(LuksError::DamagedHeader(s)) => {
            assert!(s.contains("primary") && s.contains("secondary"), "{s}")
        }
        other => panic!("expected DamagedHeader, got {other:?}"),
    }
    println!("luks oracle: both copies damaged refused");
}

#[test]
fn luks1_is_recognised_and_refused() {
    let path = fixture("luks1.img");
    assert_eq!(
        luks::probe(&open(&path)).unwrap(),
        Some(LuksProbe::Luks1 {
            uuid: uuid_of("luks1")
        })
    );
    match luks::unlock(open(&path), passphrase("pass")) {
        Err(LuksError::Unsupported(s)) => assert!(s.contains("LUKS1"), "{s}"),
        other => panic!("expected Unsupported, got {:?}", other.err()),
    }
    println!("luks oracle: luks1 refused");
}

#[test]
fn aes_cbc_essiv_is_refused_by_name() {
    match luks::unlock(open(&fixture("cbc-essiv.img")), passphrase("pass")) {
        Err(LuksError::Unsupported(s)) => assert!(s.contains("aes-cbc-essiv:sha256"), "{s}"),
        other => panic!("expected Unsupported, got {:?}", other.err()),
    }
    println!("luks oracle: cbc-essiv refused");
}

#[test]
fn a_volume_with_a_detached_header_shows_no_luks() {
    assert_eq!(
        luks::probe(&open(&fixture("detached.img"))).unwrap(),
        None,
        "the data device carries no header"
    );
    match luks::probe(&open(&fixture("detached.hdr"))).unwrap() {
        Some(LuksProbe::Luks2(info)) => assert_eq!(info.uuid, uuid_of("detached")),
        other => panic!("expected the header file to be LUKS2, got {other:?}"),
    }
    println!("luks oracle: detached header probed");
}

#[test]
fn container_detect_names_luks_volumes() {
    assert_eq!(
        container::detect(&open(&fixture("argon2id-512-s4096.img"))).unwrap(),
        Some(Container::Luks2 {
            uuid: uuid_of("argon2id-512-s4096")
        })
    );
    assert_eq!(
        container::detect(&open(&fixture("luks1.img"))).unwrap(),
        Some(Container::Luks1 {
            uuid: uuid_of("luks1")
        })
    );
    println!("luks oracle: container::detect names LUKS1 and LUKS2");
}
