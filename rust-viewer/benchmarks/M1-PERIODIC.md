# Periodic replication foundation

The periodic model borrows the unit cell and retains repeat factors only. A
virtual atom is addressed by the original site index plus a three-index image.
The exact displayed position is the original f64 Cartesian coordinate plus
the three lattice offsets, including skewed cells. The same address is
reversible to a checked flat virtual index.

The native preview sampler maps the rotated view volume into conservative
fractional bounds, prunes image ranges and probes at most three virtual atoms
per sample slot. Samples are spread across disjoint strata, not just the
earliest contiguous fraction. It does not materialize a supercell.

The browser sends its current viewport to a Rust/WASM Worker, and receives
only real visible samples with source/image IDs. Exact picks identify the
source row and replica and report the translated Cartesian coordinate. The
ExtXYZ header parser remains isolated pending validated row and lattice import.

## Browser gate

Build with `cd rust-viewer && ./build.sh`, then run:
`ATOM3D_PERIODIC=1 node benchmarks/smoke_chrome.mjs /path/to/chrome-headless-shell`.
For the M5 benchmark use `ATOM3D_NATIVE_CHROME=1`, an actual Chrome executable,
and `ATOM3D_TEST_URL` for the pinned HTTPS preview if not serving locally.
`ATOM3D_CELL_JSON` can point to a separately fetched copy of the source fixture.

The two presets are 8³ and 71³ (14,336 and 10,021,508 logical atoms from one
28-atom cell). The Worker transfers up to 24,576 *real* visible replicas per
snapshot, not a materialized supercell. A snapshot record stores a compact
ordinal that reversibly encodes the source row and zero-based [i,j,k] lattice
offset. Picking checks actual drawn points; it does not invent positions for
unsampled atoms. The status distinguishes the logical total and the draw count.
This benchmark is separate from reading a 10M-record local file.

The smoke checks 12 replicas of a skewed test cell in a WASM Worker, both
built-in presets in the actual viewer, exact picked coordinate against the
source cell, viewport-driven refresh and the existing local XYZ flow. For
the 71³ case it reports first submitted preview, draw count, updated
snapshots across the fixed camera path, and rAF pacing. rAF is not physical
presentation, per-frame GPU time, or the rate of fresh LOD packets. Only
the built-in crystal is supported by these buttons; uploaded periodic
formats are not yet wired to this viewer.
