### Added

- **LUKS volumes are recognised, and LUKS2 ones open read-only.**
  `luks::probe` reads a LUKS1 or LUKS2 header without a passphrase,
  recovering a LUKS2 header from its secondary copy when the primary is
  damaged or wiped. `luks::unlock` opens a LUKS2 volume with its
  passphrase (Argon2id, Argon2i or PBKDF2 keyslots, `aes-xts-plain64`
  data with 512 to 4096-byte sectors) and serves the decrypted data as a
  `BlockRead`, never writing to the source. LUKS1, other ciphers,
  integrity protection and volumes mid-reencryption are refused by name.
- **`container::detect` names LUKS volumes.** `Container::Luks1` and
  `Container::Luks2` carry the volume UUID; an `md` member or an LVM2
  physical volume still wins over a LUKS header in its data, and a LUKS
  header with no valid copy is `ContainerError::Luks`.
