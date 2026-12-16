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

Next, send the viewport sampling request to a Rust/WASM Worker and return only the
real visible samples with source/image IDs. Match the pick to those IDs and
show original and translated coordinates separately. Validate small skewed cells
first, then the separate LiFePO₄ workload (28 × 71³ = 10,021,508 virtual atoms)
without copying the logical array. Native component tests do not establish an
interactive WebGPU or M5 periodic benchmark. The ExtXYZ header parser is isolated
until its row and lattice import can be validated together.
