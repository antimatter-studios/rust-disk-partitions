### Fixed

- **`blk.probe` rejects an unknown single-dash option as a flag.** `blk.probe -x` exits 1 with `blk.probe: unknown flag: -x` on stderr and nothing on stdout instead of opening `-x` as a path and exiting 2.
