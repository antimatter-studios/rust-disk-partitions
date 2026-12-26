### Fixed

- **blk.probe links the newest image-reader C ABI.** The four image-reader
  dependencies enable their `ffi` features, so the `*_open_on_device` symbols
  the probe calls are compiled and the release build links against the newest
  resolved crates.
