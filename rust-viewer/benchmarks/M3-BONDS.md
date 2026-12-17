# M3: inferred-bond preview

Enable **显示推断键** to render distance-based bonds in the displayed
structure. The same path works for the built-in sample, local XYZ/ExtXYZ,
and each ready trajectory frame. It runs entirely locally; no file upload.
It is opt-in and does not run during progressive import.

Rust/WASM partitions original Cartesian Å coordinates into cells. It tests
only nearby cells and checks each unordered candidate at most once. Compact
bounded grids use direct indexing; dispersed structures use a sparse grid.
The cutoff is 1.2 times the sum of two representative covalent radii from
[Cordero et al.](https://doi.org/10.1039/B801115J), with a minimum separation
of 0.40 Å. Elements without a tabulated radius are skipped. This is a
visual heuristic, not bond order, valence, reactive chemistry, or a saved bond
topology. The result does not infer missing periodic images or minimum-image
bonds from PBC flags.

The current drawing works over the same bounded visible atom sample as the
viewer (up to 24,576 atoms); it does not claim a whole-file bond graph at
10M atoms. The inference caps each sample at 1.5M candidate checks or 49,152
edges, whichever comes first, with an explicit UI truncation flag. The
worker caches the previous unchanged geometry; only indices are sent with
the matching snapshot, and a single instanced WebGPU draw renders the bonds.

```sh
cargo test --locked
./build.sh
ATOM3D_BONDS=1 ATOM3D_TRAJECTORY=1 ATOM3D_EXTXYZ=1 \
  node benchmarks/smoke_chrome.mjs /path/to/chrome-headless-shell
```

Tests compare inference with brute force, cover dense and sparse grids and
candidate limits, check two O–H bonds in water, verify disappearing bonds on a
trajectory frame change, and test 24,576 carbon atoms in separated chains.
Use the Worker timing, not browser frame cadence, to compare inference cost.
