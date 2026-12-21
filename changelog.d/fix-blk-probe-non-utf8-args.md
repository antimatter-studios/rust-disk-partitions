### Fixed

- **`blk.probe` rejects a non-UTF-8 path as an argument error.** A path argument that is not valid UTF-8 exits 1 with one `blk.probe:` diagnostic and no panic, and `--version` and help still answer with a non-UTF-8 argument on the line.
