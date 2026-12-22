### Fixed

- **An unknown single-dash option is rejected as a flag.** `blk.probe -x` exits 1 with `blk.probe: unknown flag: -x` on stderr and nothing on stdout instead of treating `-x` as a path and exiting 2.
