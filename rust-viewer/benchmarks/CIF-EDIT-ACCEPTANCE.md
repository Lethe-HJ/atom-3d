# CIF cell editor and supercell: Stage 2 acceptance

This development branch includes the Rust domain model, structure Worker,
and the browser lattice editor for imported CIF. Release v0.4.0 is the
separate Stage 1 read-only candidate.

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
- Browser smoke checks controls, retained exact mixed-site selection across
  edits, virtual repeats, stale export invalidation, successful new-file
  download/reopen and unchanged source and existing output sentinel. Current
  coverage uses synthetic positives and public Sn/In import/export refusal.
  A fresh real quartz export/reopen and Mac Metal smoke are separate checks.

## Structure Worker bridge

`benchmarks/smoke_cif_worker.mjs DIST [4003024.cif]` drives the shipped
Worker script and wasm-bindgen module through Node worker_threads.
For the browser entry point, run `ATOM3D_TEST_DIST=DIST ATOM3D_CIF=1
ATOM3D_CIF_EDIT=1 node benchmarks/smoke_chrome.mjs CHROME` on one line;
provide the pinned file as `ATOM3D_CIF_SN_IN` for the real refusal check.

- The original `cifProtocol: 1` probe keeps working. Gate editing on the
  extra `cifEditProtocol: 1` capability; send it also with the CIF open
  request to opt into the new inspector wording.
- Every edit/undo/redo/resize and export command includes `cifRevision`
  and `requestId`. The Worker returns the revision, history flags, base
  metrics, rendered-cell metrics, and admitted selection. Each actual
  mutation increments the revision and invalidates any export plan.
- Carry `cifRevision` on view and site requests. Reject late replies using
  document, geometry revision, and view sequence. One transition may keep
  the prior frame visible, but must not use its wire ID against the new
  document revision. Selection is remapped by base record and cell offset.
- Preflight yields `cif-export-ready` with a plan ID and byte count. Send
  `cif-export-next` once per consumed chunk, with the expected row offset.
  Overlapping preparations and edits invalidate old plan IDs. Cancel by
  plan ID. Do not wait for preflight inside a user-activation-only picker
  click, and do not overwrite the original file.
- The Worker smoke rotates through both small exact scenes and a virtual
  10,000,000-record scene: one unit-cell allocation, at most 24,576 submitted
  records in the sampled response, **not** a full-draw/FPS measurement.
  Untouched real 4003024 is an import/inspect and export-refusal control
  because its occupants have actual disorder assembly/group labels.
