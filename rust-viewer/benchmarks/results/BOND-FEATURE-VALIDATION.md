# R4: file topology and optional bond inference

The Rust bond feature owns the presentation policy and validated draw edges,
while the Worker still holds the authoritative topology. "显示原子键" hides all
bonds. "推断没有自带键的结构" disables only inference; its value survives file
switches. A new MOL/SDF displays its own topology by default, as before. A file
with zero declared bonds, or with no bonded endpoints in view, never falls back
to inference. Inference controls are inapplicable for such documents.

Bond edges are decoded and installed only with the atom-slot snapshot they
belong to. Workers echo document and bond-policy revision even when there are
no edges or when reusing a snapshot. Existing frame/edit generations and view
sequence still apply. Before replacing draw slots, the receiver checks the
request scope; it discards an old completion without rewriting the desired
policy, and does not let packets from another owner retire the current request.
No changes to chemistry, WGSL, instancing layout (8 bytes per edge), sampling
limits, or periodic bond semantics.

## Initial gates

- Native Rust: 75 library tests, two WGSL checks, three BVH cross-checks.
  Opt-in native timing tests are not included in these counts.
- Cloud headless Chrome: source ethene double, declared-empty SDF, explicit
  nonempty topology projected to no edges, all-bonds hide/show, switch off
  inference and back on, and replayed obsolete mode/visibility/document/frame
  responses. Existing spatially constrained bonds, chemistry fixtures,
  XYZ/ExtXYZ trajectory and exact atom pick, file catalogue, density,
  isosurface selection and FPS are separate regression paths.
- Run `ATOM3D_BOND_FEATURE=1` for the new lifecycle matrix. The optional
  `ATOM3D_BOND_PIXELS=1` check compares hide/show with a real rendered canvas;
  use native no-window Chrome for GPU screenshots.

## M5 native-headless result

The independent [R4 preview](https://81.71.84.163/atom-3d/versions/r4-bonds-58b9d572/)
is backed by GitHub artifact `167eba6c8bf8f3cd4a1bf0388bca8a9f5ef48470`. Native Apple
Metal Chrome verified the local bond pixel test (hiding changes the canvas;
showing restores the original pixels), bond policy matrix, exact atom and
surface picking, and FPS. The public HTTPS release also passed the bond policy
matrix, static structure catalogue, silicon sample and surface-pick regression.
Nginx checked the asset SHA, content types and immutable cache for this isolated
path. No main branch, default endpoint or release tag was changed.

Five alternating R3/R4 pairs on M5 used the same loopback policy, local real Au
file (11,222,395 atoms), and fixed interactive path. Each renderer used native
headless Chrome with an isolated profile. Worker measurement excludes GPU time
and measures only current drawn-sample bonds. rAF intervals are not physical FPS.

| Real Au metric (median of five) | R3 | R4 |
|---|---:|---:|
| First submitted preview | 224.3 ms | 220.8 ms |
| Complete import | 829.2 ms | 825.9 ms |
| First scripted valid atom pick benchmark metric | 882.9 ms | 847.0 ms |
| Browser rAF P95 | 16.8 ms | 16.7 ms |
| First Worker bond pass | 17.1 ms | 16.9 ms |
| Last Worker pass while changing view | 7.5 ms | 7.5 ms |
| Visible bond edges, candidate checks | 6,823 / 7,355 | 6,823 / 7,355 |
| Bond instance bytes | 54,584 | 54,584 |

These are slice comparisons, not evidence of a speedup or a substitute for
the full B1 versus R4 report. Both validated source chemistry and topology.
A single separate 10,000,000-row exact-count pair completed in 1741.3 / 1716.5
ms respectively, and originally picked row 5,041,254 in both; the coordinate
check matched the actual file.

### Per-run real Au measurements

Each record gives preview, complete, first valid scripted pick, rAF P95, first
Worker bond pass, last Worker pass, edges, candidate checks, instance bytes.

```json
{"r3":[[218.8,828.6,882.9,16.7,16.3,7.5,6823,7355,54584],[219.8,846.6,883.4,16.8,17.1,7.5,6823,7355,54584],[231.3,829.2,881.1,16.8,18.8,7.8,6823,7355,54584],[224.3,817.6,845.6,16.8,17.9,7.7,6823,7355,54584],[227.6,832,883.3,16.8,16.2,7.3,6823,7355,54584]],"r4":[[219.8,816.4,847,16.8,15.7,7.4,6823,7355,54584],[220.8,805.1,846.7,16.7,17.6,7.5,6823,7355,54584],[216.2,842.4,880.8,16.8,16.3,7.7,6823,7355,54584],[224.5,825.9,830.5,16.7,18,7.7,6823,7355,54584],[223.7,832.4,882.7,16.7,16.9,7.4,6823,7355,54584]]}
```
