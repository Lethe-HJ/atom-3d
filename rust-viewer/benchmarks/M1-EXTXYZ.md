# Single-frame ExtXYZ viewer subset

Choose a local file with the `.extxyz` extension. The Worker reads incrementally
and returns bounded view snapshots. Lattice basis vectors are interpreted in
file order, including skewed cells. The viewer shows the cell outline and any
explicit three-axis PBC flags. It does not silently wrap coordinates or infer
PBC; missing flags on a cell are marked as unspecified.

The [libAtoms specification](https://github.com/libAtoms/extxyz) permits more
variants than this first implementation. This subset requires
`species:S:1` and `pos:R:3` in any property order. Optional `id:I:1` is a
unique signed 64-bit ID, distinct from the 1-based source row shown by the UI.
Extra typed columns are validated and can be recovered from the original
local File using byte spans rather than being copied or dropped. A header with
a legacy double-quoted nine-number `Lattice` vector and double-quoted flags
is supported; no matrix syntax, Z-only input, metadata editing, export or
trajectory playback is claimed here. Invalid properties/rows, duplicate IDs,
and extra frames are rejected rather than silently interpreted.

Smoke, including core regressions and raw-column recovery:

```sh
./build.sh
ATOM3D_EXTXYZ=1 ATOM3D_PERIODIC=1 node benchmarks/smoke_chrome.mjs /path/to/chrome-headless-shell
```
