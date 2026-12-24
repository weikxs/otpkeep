# rqrr 0.11.0, patched

Copied from crates.io `rqrr` 0.11.0 (licenses: `LICENSE-MIT`, `LICENSE-APACHE`, `LICENSE-ISC`). Every change is
marked with an `OTPKeep patch` comment. A crafted picture must never make the QR reader panic (a panic aborts
the app in release builds), overflow, or run for a long time.

`src/geometry.rs`:

- `Perspective::map`: the four `assert!`s that panic when a degenerate perspective maps a point far outside the
  image (or to NaN) are replaced by clamping to the `i32` range. Every caller already bounds-checks the point
  before reading a pixel. Upstream issue: https://github.com/WanzenBug/rqrr/issues/54 (open).
- `line_intersect`: computed in `i128` (the products overflow `i32` on large images); returns `None` when the
  intersection does not fit in `i32`.

`src/identify/grid.rs`:

- `measure_timing_pattern` returns `None` instead of `assert!(scan >= 1)` when a degenerate group finds no
  timing pattern; `rotate_capstone` returns `None` instead of two `expect`s.
- `timing_scan` clamps both ends into the image before the Bresenham scan. Clamped perspective points near the
  `i32` limits made the scan overflow and run for billions of steps; every pixel it reads was clamped into the
  image already, so this bounds the scan by the image size without changing what it sees.
- `find_alignment_pattern`: the module size estimate is computed in `i128` and capped at the largest module a
  whole code (21 modules or more across) can have in the image; the spiral search stops once it reaches further
  than across the image, and moving the search point saturates instead of overflowing.

Regression tests are in `src/geometry.rs` (`test_line_intersect_far_points_do_not_overflow`) and in the
`otpkeep_tests` module of `src/identify/grid.rs`. This copy is not a workspace member, so they run with
`cargo test` on a copy of the directory outside the workspace; the `qr_image` fuzz target exercises the same
paths through the public API.

Remove this copy and the `[patch.crates-io]` entries once upstream ships fixes for these cases.
