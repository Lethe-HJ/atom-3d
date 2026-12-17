# R3: selecting a visible density isosurface

The density panel adds an opt-in surface selection mode. Atom picking remains
the default and still resolves the original atom identity through a transparent
surface. An isosurface hit reports its threshold in electrons/Å³ and its
fractional coordinates in the unit cell. The latest successfully submitted view
and mesh revision are required. The analytic opaque atom spheres limit the ray
at the front surface, not the center. Cell lines remain visual guides (not pick
occluders); bonds are not present in the CHGCAR view. This is a geometric mouse
ray, not a per-MSAA-sample coverage query at silhouette pixels.

The Worker caches one index per mesh revision and builds it only on the first
eligible click. A mesh over 500,000 triangles remains drawable but cannot be
picked. Failed builds are also memoized for that revision, and malformed rays
cannot start a build.

## Tests

- Native Rust: 73 library, 3 BVH integration and 2 WGSL tests; 3 opt-in
  performance tests ignored. The GPU render path and shaders are unchanged.
- Cloud headless Chrome: a known skew cell gives fractional c = 0.875 at the
  nearest visible sheet. A sphere whose center is behind that sheet still
  blocks it at the sphere's front. Miss, atom default, hidden and zero opacity,
  unsubmitted view, latest of two clicks, and obsolete view/threshold/mode/file
  responses are covered by the user-facing controls.
- The protocol also exercises a 552,816-triangle synthetic mesh: two requests
  were rejected without constructing an index. Changing threshold produced
  15,356 triangles and a valid on-demand hit. The existing real-Si BVH probe
  cross-checks 32 rays against brute force and the density/atom stale-packet,
  FPS and malformed-file tests were rerun.

For no-window Chrome, set `ATOM3D_SURFACE_PICK=1 ATOM3D_SURFACE_BUDGET=1` when
running `benchmarks/smoke_chrome.mjs`. Add `ATOM3D_DENSITY_INDEX=1` with
`ATOM3D_DENSITY_FILE` pointing at the pinned silicon sample for the Worker
oracle check. Cloud execution used SwiftShader and is not a Mac performance
measurement.
