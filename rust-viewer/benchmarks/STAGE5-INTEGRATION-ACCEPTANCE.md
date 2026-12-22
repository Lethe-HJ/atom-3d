# Stage 4/5 integration acceptance, 2026-12-22

Development only. Integrates the independently validated crystal branch
`7209e73df43976c4b592847f14facf7a550d494d` and PNG branch
`a00d0e339b53c5fab68bdb0222da611992c337e0` (common base
`90b6dee488ea8856a9db248d4f493fb968389212`). Both original histories are
preserved as merge parents. No tag, release, public deployment or public
server modification was performed. Feature acceptance covers the supported
scientific subsets, not unrestricted formats, arbitrary crystal chemistry,
energy relaxation, or a full-draw atom count guarantee.

## Exact release-toolchain build

On Mac M5 / 16 GiB, an isolated Rust 1.85.1 + wasm-bindgen 0.2.100 build
(the same pinned Rust version as the GitHub workflow) completed using the
pinned build-only dependencies. 162 Rust tests passed; four separately
requested benchmarks/oracles were ignored. The stable 1.93 Mac comparison
also compiled. Default PNG controls are now enabled in the integrated
development build. Explicit `ATOM3D_IMAGE_UI=0` still selects the omitted
UI build. The PNG GPU failure injection remains a probe-only feature.

| Gzip WASM asset | Final pinned bytes | Loaded at start? |
| --- | ---: | --- |
| Viewer | 218,484 | Yes |
| Structure | 200,632 | No |
| Trajectory | 69,860 | No |
| Density | 52,176 | No |
| Interface solver | 88,219 | No |
| Interface controller | 57,702 | No |
| PNG encoder | 73,151 | No |

Rust 1.93 production entry was 209,523 bytes. The 1.85.1 entry is smaller
than the 220,000-byte cap (unchanged); build-time Zopfli compresses plain
229,522-byte gzip encode to 218,484 and verifies byte-identical decoded
WASM, not a lower quality/precision runtime. Real Chrome HTTP gzip load
verified the exact pinned entry size. No optional interface/PNG module
requests before an explicit feature action. All required local packaging
assets and dependency notices verified; the release workflow now checks
the new modules before packaging. Linux Actions have not been executed
for the new integration branch.

The strict static frontend audit reported no findings. Global cargo fmt
check reports the same inherited formatting drift as the crystal parent
in atom_upload, cif/mod, lib and xyz_stream; no new formatting issue was
introduced in the optimized module. Git diff whitespace checks passed.

## Interface solver performance, actual final packaged WASM

The previously separate branch was tested with Rust 1.93 and took about
29 ms on the small oblique fixture. During integration the pinned 1.85.1
build was found to be much slower under the same bounded search. On the
same hardware, replace the two libm hypot calls by bounded square-root
norms (explicit numerical range validation, no fast-math) and delay polar
atan2 until candidates can enter the retained ranking. A 512-matrix
independent hypot reference confirms the principal strains within 1e-12
relative tolerance. The same exact determinant-2 negative / determinant-3
positive, rebase, asymmetric motif, provenance, and actual ExtXYZ reopen
tests still pass.

Native Chrome 159.0.8154.113 headless, pinned 1.85.1 both builds;
ABBA over four fresh Worker/browser sessions, seven searches per session
(the first reported separately, remaining six retained; n=12 warm per
path). Cap 16, tolerance 25%, 634,900 evaluated correspondences in every
run. Identical ordered candidate signature after quantization of principal
strain at 1e-10 and angle at 1e-8°:
`5eff04a1bebeb0c5eb1790ac083222a83c0c6aea287964e76e725372f1afc691`.

| Request-to-reply | Before (pinned original) | After (final packaged) |
| --- | ---: | ---: |
| First in each session | 145.8, 147.0 ms | 9.5, 9.6 ms |
| Warm median | 139.7 ms | 5.0 ms |
| Warm range | 139.3–140.8 ms | 4.9–5.2 ms |

About 28× lower warm latency for this fixture and explicit finite search,
not a new larger-file import or GPU performance result. Both paths use
the same determinant and evaluation limits, output count and matching
semantics. The final packaged solver also passed desktop/narrow UI and
actual download/reopen. No stage uses procedural atom coordinates.

## Native browser regressions

Pinned merged build, Chrome 159.0.8154.113, Apple Metal 3, no fallback.
All automated Chrome sessions were isolated and windowless. Standard
cell UI and raw Worker (Moyo #229), site/crystal revision checks, slab
UI and Worker reopens, interface UI and Worker reopens, malformed file
rollback, and original-source selection passed. The final optimized
solver was independently re-tested after packaging. All other WASM and
HTML assets were byte-identical before and after the optimization.

Actual local explicit 10,000,000-row XYZ, one merged-build smoke:
233.0 ms first preview, 1,500.2 ms complete, 1,518.5 ms first successful
source pick (row 9,361,871), 24,576 drawn under ordinary LOD. One run,
not an A/B baseline or full-draw FPS claim. The 1920×1080 rAF cadence
p95 16.7 ms measures callbacks, not GPU time/physical presentation.
The PNG 2× export reports the actual 24,576 / 10,000,000 coverage even
if the UI changes structure while the encoder reply is held. The virtual
71³ LiFePO4 case reports logical 10,021,508 atoms.

## PNG final enable gate

Pinned packaged default passed actual native density+lattice PNG
pixel-for-pixel opaque compositor oracle (769×620 resolution, DPR1,
35,756 Si CHGCAR triangles), with the known selected Si atom surviving
and density-off positive control (~31,347 differing pixels). Separate
transparent atom 2×, invalid stale options, canceled late reply / 1× retry,
odd-row BGRA/alpha Worker decoding, narrow panel, coprime/DPR change,
explicit same-aspect 2816×1584 density fallback and sampled-atom coverage
all passed. A development probe build separately validated actual invalid
GPU-copy failure. No automatic sample-count or quality reduction.

New layer-rich transparent test `PNG_TRANSPARENT_DENSITY=1` rotates near
axial/grazing and orthogonal orientations. Read actual resolved
premultiplied bytes in test-only interception, decode the real downloaded
transparent PNG and composite in the attachment's actual unorm color
arithmetic. Compare on dark background to the real compositor and on
white to the raw resolved reference. No source alpha mismatches, no
channel error above 3 units in either background, maximum dark error
1.59 units, white-reference maximum 0.45. 39,223 and 39,283 partial-alpha
pixels (3,390 and 3,376 edge pixels); negative control that deliberately
omits unpremultiplication produces >39,000 pixels with errors above 3
in each angle. Disabling the density layer changes >39,000 pixels;
restoration and post-export live scene match exactly. Both angles use
real 4× MSAA, picked Si identity unchanged. This is the explicit
near-edge/alpha acceptance, not a change or claim about the density
shader or physical monitor presentation.

Limits remain: full-draw all-JS-resident research benchmarks distinct
from normal LOD, supported CIF and ExtXYZ subsets only, no relaxation
or unrestricted twist/near-collision search. A release is a separate
user decision.
