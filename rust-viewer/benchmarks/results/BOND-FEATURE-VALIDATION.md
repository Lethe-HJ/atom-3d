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
