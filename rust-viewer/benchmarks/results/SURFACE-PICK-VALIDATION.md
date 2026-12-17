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

## M5 / 32 GB, Chrome native headless and Apple Metal

Five interleaved loopback runs per build used the same 11,222,395-atom Au file
and the same runner. No visible window was opened or activated. These are
same-session comparisons, not numbers to mix with the original baseline; rAF
intervals are not physical screen presentation or GPU elapsed time.

| Metric | BVH without UI | Isosurface mode added |
|---|---:|---:|
| First submitted preview median | 223.9 ms | 224.0 ms |
| Complete import median | 874.9 ms | 864.0 ms |
| First validated atom pick metric median | 925.1 ms | 901.5 ms |
| Median per-run rAF P95 | 16.8 ms | 16.7 ms |

Candidate preview values were 337.9, 224.0, 228.7, 217.7, 219.9 ms;
baseline 223.3, 229.5, 227.2, 220.1, 223.9 ms. The slow candidate run is kept.
The samples do not establish a speedup. A distinct 10,000,000-row fixture
completed in 2040.8 ms (single run); selection resolved source row 4,940,263
and matched the scientific file coordinates.

All eight real-silicon screenshots had identical canvas interiors. Seven PNG
files were byte-identical; the last differed by at most three channel levels
in three pixels confined to the rounded exterior canvas border. The eight images
cover six angles at 58% opacity, the full-opacity view, and the hidden view.
Zero alpha matched hidden. The 35,756-triangle real-Si Worker index took 9.3 ms cold in this run
(6.6 ms after changing threshold); 22 hits out of 32 matched a scalar triangle
oracle, with the other 10 correctly missing.

The [independent preview](https://81.71.84.163/atom-3d/versions/r3-surface-pick-77a3a7ad/)
was served from GitHub artifact `0ba7a01a30874e63cbbe8dac2efa0a7a54202e69`.
The Nginx route was checked on the VPS with immutable cache and asset hashes,
and then the public HTTPS URL passed native-headless point selection and loading
the static silicon sample. The default URL and production tag were not changed.
