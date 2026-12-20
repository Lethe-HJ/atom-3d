# Shared atom upload: first integration stage

The normal instanced renderer, atom colors, lighting and depth passes stay in
place. The Worker still emits the existing preview packet and default visible
atom limit; full-draw benchmark paths and packed XYZ are not enabled.

* Encode the existing 16-byte GPU atom record in blocks of up to 4,096 records
  (64 KiB of Rust-side conversion scratch). Coalesce the writes into one
  ordinary vertex/storage arena without changing draw-slot order, atom IDs, or
  the binding that bonds share with atoms.
* For large previews, grow the arena in 64 KiB steps rather than powers of two.
  The 24,576-atom preview needs 384 KiB instead of 512 KiB of allocated atom
  buffer capacity. This is a byte-size comparison, not a frame-rate measure.
* Admission bounds this single arena by the minimum of a 4 MiB application cap
  and the device's buffer and storage-binding limits. Reuse capacity on shrink
  and draw exactly the active prefix. The cap is not a free-memory reading or a
  global GPU residency budget.
* Keep snapshot packet, render preview, bond input and whole-frame chemistry
  eligibility as separate limits at the previous defaults. Rejection from
  sizing happens before mutation of the existing GPU state.

Try the standard Rust suite and `ATOM3D_ATOM_UPLOAD_CHUNKS=1
ATOM3D_NATIVE_CHROME=1 node benchmarks/smoke_chrome.mjs "<Chrome executable>"`.
That check observes real WebGPU calls for 8,193 atoms (two full writes and one
tail into the same buffer), then shrinks to one atom in the same arena and
checks the exact rendered instance count and coordinate pick.

Not included: multiple physical atom arenas, cross-arena bond bindings, scoped
asynchronous allocation rollback or total active/candidate/retired accounting,
compute compositing, automatic switching, and optional coordinate compression.
Do not increase the default visible budget before those relevant gates pass.
