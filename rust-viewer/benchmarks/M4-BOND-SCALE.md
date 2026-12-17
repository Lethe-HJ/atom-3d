# Bounded bond inference and indexed instancing

For large displayed coordination samples the Rust Worker visits occupied
cells, scanning each within-cell pair and only the forward 13 neighboring
cells. Cell/atom bounding boxes prune impossible neighbors before exact
f64 Cartesian distance checks. Small and molecular cases retain the previous
path. The limits and separate chemistry modes are unchanged. Neither pass
claims to build an all-atom graph for a 10M-file; the visible-sample cap
is 24,576 atoms. Output remains view-dependent for large structures.

One instanced WebGPU draw consumes two packed u32 values per edge
(8 bytes instead of 28 bytes). The vertex shader gathers both endpoints
from the same position buffer used to render the atoms. Extra lanes for
explicit/inferred double/triple and aromatic bonds use the same instance,
not separate draw calls. Atom snapshot and edge index uploads are skipped
when safe: the Worker can acknowledge a byte-identical snapshot only if
the viewer confirms it already accepted that packet, in the same frame,
mode and selection. Changing frame/mode or geometry cannot reuse old slot
indices. The GPU also skips edge buffer writes when packed indices are
identical after a new atom snapshot.

Native comparison, 24,576 input atoms, medians of 24 single-thread runs on
the cloud CPU (not target-M5 or frame time). Exact untruncated edge sets
matched in all fixtures.

| Fixture | Prior checks | New checks | Prior → new |
|---|---:|---:|---:|
| Sparse | 0 | 0 | 22.30 → 12.81 ms |
| Dense Au FCC | 549,600 | 211,323 | 7.16 → 4.27 ms |
| Sampled Au FCC | 24,358 | 11,899 | 5.07 → 3.38 ms |
| Carbon chain | 32,250 | 28,412 | 4.00 → 2.57 ms |

```sh
./build.sh
ATOM3D_BONDS=1 ATOM3D_BOND_SCALE=1 ATOM3D_EXPECTED_ROWS=11222395 \
  node benchmarks/smoke_chrome.mjs /path/to/chrome /path/to/au-11222395.xyz
```

That smoke reports Worker inference and indexed instance payload separately.
It does not report screen presentation or GPU execution time. Follow-up for
an actual large whole-structure graph: neighbor halos across canonical
spatial blocks, bounded cache keyed by source/frame/chemistry, cached source
IDs rather than render slots, and graph generation off the interaction path.
Periodic boundary bonds and molecular global valence need distinct handling
before such a graph can be called complete.
