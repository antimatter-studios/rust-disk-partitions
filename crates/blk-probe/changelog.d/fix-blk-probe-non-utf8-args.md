### Fixed

- **A non-UTF-8 path argument is an argument error.** `blk.probe` exits 1 with one `blk.probe:` diagnostic instead of panicking and exiting 101, and `--version` and help still answer when another argument on the line is not valid UTF-8.
