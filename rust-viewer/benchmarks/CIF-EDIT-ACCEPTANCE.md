# CIF cell editor and supercell: Stage 2 acceptance

This first pass tests the Rust domain model, not the browser editor. The
Stage 1 CIF picker remains read-only until Worker, controls, and export are
connected.

- Change a tetragonal 4 × 4 × 6 Å base cell with explicit fourfold operations to
  8 × 4 × 6 Å. Keep Cartesian preserves all four expanded sites and keep
  fractional doubles only the Cartesian x component. Neither re-runs the old
  operations. Edited geometry is exported as explicit P1 (not a symmetry
  determination); original operations and metadata are provenance only.
- Reject degenerate or nonfinite input and a keep-Cartesian result outside the
  base cell. Do not silently wrap to a different position when reopening.
  Undo/redo changes the cell and every expanded site together; rejected edits
  preserve the redo stack and do not alter the source.
- Preview uses one base cell and integer image offsets. Check 2 × 2 × 1
  → 3 × 2 × 1: flattened ID 2 changes meaning, but the old [0, 1, 0] selected
  replica retains its identity and position. Reject offsets removed by a
  smaller grid. Test a skew cell and overflow/limit handling independently
  of the number actually drawn.
- The Rust explicit-P1 serializer produces checked 512-row chunks. Tests
  reopen a skew-cell supercell with separate mixed compositions, zero occupancy,
  and preserved Cartesian coordinates. Explicit disorder assemblies/groups
  are rejected rather than dropped or given new correlations.
- Still to test at the real browser entry: imported CIF controls and exact
  picking across edits/resizes, safe export delivery and browser reopen,
  long operations kept off the UI thread, a quartz and Sn/In fixture, and
  cancel/failure leaving the input and existing output files untouched.
