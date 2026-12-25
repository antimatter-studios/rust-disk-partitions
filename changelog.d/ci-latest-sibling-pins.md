### Changed

- **Release workflows resolve the newest sibling versions and record them.** A release resolves the latest stable `rust-fs-core` and image-reader releases at run time, rewrites every pin and lockfile consistently, and records the resolved versions in the release notes and attestation. `scripts/latest-pins.py` keeps the checked-in pins current and its `--check` mode fails on any stale pin.
