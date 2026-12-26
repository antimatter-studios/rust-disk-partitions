### Fixed

- **The release publish job packages a committed pinned tree.** It commits
  the resolved pins and `resolved-versions.json` before `cargo package
  --locked` and `cargo publish --locked`, so a tag release is no longer
  refused for a dirty work tree and still publishes the graph the test job
  verified.
