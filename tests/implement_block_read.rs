//! A crate that depends on this one alone can implement `BlockRead`: the error and the
//! result its methods name are reachable from here (#200). Nothing below names `fs_core`
//! but through this crate, because a crate of that name that a consumer adds itself may be
//! another version, whose types are other types.

use disk_partitions::fs_core::{Error, Result};
use disk_partitions::{probe, BlockDevice, BlockRead, SliceReader};

struct Disk(Vec<u8>);

impl BlockRead for Disk {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let short = Error::ShortRead {
            offset,
            want: buf.len(),
            got: 0,
        };
        let at = offset as usize;
        let from = self.0.get(at..at + buf.len()).ok_or(short)?;
        buf.copy_from_slice(from);
        Ok(())
    }

    fn size_bytes(&self) -> u64 {
        self.0.len() as u64
    }
}

impl BlockDevice for Disk {
    fn write_at(&self, _offset: u64, _buf: &[u8]) -> Result<()> {
        Err(Error::ReadOnly)
    }
}

/// A disk with one MBR partition of type 0x83, at sector 1 for two sectors.
fn disk() -> Disk {
    let mut bytes = vec![0; 8 * 512];
    bytes[446 + 4] = 0x83;
    bytes[446 + 8] = 1;
    bytes[446 + 12] = 2;
    bytes[510..512].copy_from_slice(&[0x55, 0xaa]);
    Disk(bytes)
}

#[test]
fn a_device_written_with_this_crate_alone_is_probed() {
    let (_, found) = probe(&disk()).unwrap();
    assert_eq!((found[0].start, found[0].length), (512, 1024));
}

#[test]
fn its_own_error_comes_back_as_it_was() {
    let end = disk();
    let read = SliceReader::new(&end, 4000, 512);
    let result: Result<()> = read.read_at(0, &mut [0; 512]);
    assert!(matches!(result, Err(Error::ShortRead { .. })));
    let failed = probe(&Disk(vec![0; 100]));
    assert!(
        matches!(
            failed,
            Err(disk_partitions::Error::Block(Error::ShortRead { .. }))
        ),
        "{failed:?}"
    );
    assert!(matches!(end.write_at(0, &[0]), Err(Error::ReadOnly)));
}
