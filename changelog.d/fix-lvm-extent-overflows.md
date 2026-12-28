### Fixed

- **LVM extent and dm-raid offset arithmetic is checked.** Mapper segment
  sums, run ends, read offsets and the dm-raid data offset return an error
  instead of wrapping or panicking, and a data offset past its image is
  refused before any bytes are read.
