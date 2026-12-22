# Stage 4: crystal analysis acceptance

The first commit contains a solver compatibility probe and plane geometry
tests only. No solver or extra initial-page asset is in the release build.

## Symmetry candidate

To repeat the development probe with Node 24:

```sh
scratch=$(mktemp -d)
npm pack --ignore-scripts --pack-destination "$scratch" @spglib/moyo-wasm@0.22.3
tar -xf "$scratch/spglib-moyo-wasm-0.22.3.tgz" -C "$scratch"
node benchmarks/check_moyo_candidate.mjs "$scratch/package"
```

Registry integrity for the pinned tarball:
`sha512-8NDqYFzoUwwSmI+FfhemYvWphNOnMQPnVCCIVDix/P6Gp1UNJNYxpSWJNrz6yTI0zTYxpI+GUDUYUSObCMgmEg==`.
Moyo's generated glue and WASM together occupy 798,185 bytes raw and 296,824
bytes when independently compressed with gzip -6. This is a development
measurement, not browser startup time. Before shipping, stage the pair and
third-party notices together and verify zero solver requests during first
render and ordinary CIF import. Use a dedicated on-demand Worker, bound the
expanded base-cell input, and reject results from old document revisions.

The probe checks a skew, shifted test case with identical and distinct
species classes. The primitive cell must be 32 Å³ for BCC and 64 Å³ for
the two-class control. The tolerance sweep finds #129 at 0.00001–0.001 Å
and #229 at 0.01 Å for the perturbed BCC fixture. The latter refines a
pair displacement by 0.004 Å. Never apply a symmetry result on detection;
refined standardization needs a separate explicit derived-copy action.
File-declared groups and computed results remain separate.

## Slab geometry

The signed gcd-reduced Miller tuple denotes orientation, not diffraction
order. The tested integer plane basis is unimodular, not merely coplanar.
For a=(4,0,0), b=(2,4,0), c=(0,0,6) Å, (235) gives a primitive area of
104.919016388832 Å² and adjacent-plane spacing of 0.914991421996 Å.
Check sites per area after export/reopen as well: the intentional doubled
in-plane cell requires two site cosets for a one-site bulk lattice.
An exact lower-face/upper-face control uses source fractional
(1/8,1/4,1/2) and the plane-coordinate interval [-1/2,1/2).
For the separate (100) control, verify the skew Cartesian normal,
half-open plane membership, and normal-axis PBC after reopening.
Vacuum alone does not imply nonperiodicity.

## Structure-Worker input

`ATOM3D_SYMMETRY_INPUT=1` adds a real-browser Structure Worker protocol
check to `benchmarks/smoke_chrome.mjs`. The Rust adapter supplies a bounded
snapshot of the **current, expanded base cell** (at most 8,192 images),
preserves distinct declared type/charge labels as identity classes, and
refuses partial occupancy, disorder, and exactly coincident occupied sites.
Vacant sites are skipped. It does not change the coordinates in the source
document. Replicas and draw selection may not affect the input. A request
with an outdated CIF revision receives an input error; the main application
must also discard any later solver result for a different revision/document.
The second, on-demand solver Worker is not wired into the application yet.

## Read-only detection panel

Install the pinned build tools with `npm ci --prefix tools --include=dev --ignore-scripts`
then build with `./build.sh`. The Moyo JS/WASM pair is versioned, verified
against two independent file hashes, shipped with supplemental notices based
on the pinned upstream Cargo dependency closure, and requested only when
the user explicitly starts **检测空间群** in the CIF lattice inspector.
No CDN, remote solver, or upload of local coordinates is used. Builds
without the optional package omit the detection controls and Worker entry.

`ATOM3D_SYMMETRY=1` exercises the real viewer entry and actual solver on a
BCC fixture whose file-declared group remains P1. It also checks invalid
tolerance, keyboard activation, cancellation, changing cell revision, and
module load failure with retry. Set `ATOM3D_SYMMETRY_NARROW=1` for the narrow
viewport check. The displayed result is computed metadata; it cannot
apply operations, move atoms, or write a standardized cell.

## Refined standard-cell copy (Worker protocol)

An explicit primitive or conventional request to the solver Worker returns
the corresponding refined cell and pre-refinement linear transform. The
Structure Worker accepts a copy preparation request only for the current
CIF revision. Rust reproduces the exact source type-class table, validates
class proportions and the transform/site-count ratio, and normalizes only
the right-handed orientation into CIF axes. Returned fractional sites are
not transformed again. The output is separate P1 CIF text with computed
group/tolerance as provenance; it never updates the active model. The
report carries both volumes and the volume-per-site change. Zero volume
change does **not** mean coordinates are unchanged.

`ATOM3D_STANDARD_COPY=1` runs both solvers for a perturbed body-centered
fixture and reopens each derived CIF in a new Structure Worker. The native
fixture also checks reordered ionic tokens, an arbitrary proper rotation,
signed displacement determinant, and rejection of a reflected basis. The
browser workflow below exposes the explicit choices and saves to a named
download without replacing the current structure.

## Standard-cell download workflow

In the CIF lattice panel, set the distance tolerance and explicitly choose
**准备精修原胞** or **准备精修常规晶胞**. Preparation shows both site counts and
volumes before enabling **下载新 CIF**. It does not replace or edit the active
document. The Structure Worker prepares the download Blob; the UI stores
only the scoped report and Blob. It invalidates them on a source revision
or document change and drops late replies after cancellation. Only the
separate download action creates a new file.

`ATOM3D_STANDARD_UI=1` uses the browser's download flow, verifies two named
CIFs and opens both again; it also checks cancellation, replacement, and
unchanged input. Add `ATOM3D_STANDARD_NARROW=1` for the 390px check.

## Bounded slab site geometry (native Rust prototype)

The geometry layer now accepts wrapped expanded base-cell fractions, signed
Miller orientation, integer repeats along both in-plane directions and the
third translation, a lower-inclusive termination, added normal padding, and an
explicit normal PBC flag. It returns Cartesian positions and source-image /
integer bulk-translation provenance, not the asymmetric-unit or viewport
sample. Generation is capped at 100,000 sites before allocation. Source
chemistry, declared bonds and disorder semantics are the responsibility of
the later document-to-slab adapter; no download or active-model mutation is
exposed by this prototype.

The third lattice vector is the complete tilted bulk translation multiplied
by its repeat count plus the requested padding along the signed normal. In
the skew (100) example, the one-period volume is 96 Å³. Projecting its third
vector onto the normal would invent two neighbors inside a 3.8 Å geometric
cutoff, although the original periodic bulk has none. The native test verifies
the original registry and uses the projected vector as a deliberately wrong
control. A separate two-site case verifies 10 Å of added padding, actual
nuclear-plane gap 10 + 4/√5 Å, and nonperiodic normal PBC. Added cell height
and nuclear-plane gap must remain distinct in the UI.

The high-index (235) fixture includes one lower-face site, excludes its upper
periodic image, and yields two distinct source-translation cosets when the
in-plane area is doubled. Native bounded-generation tests also check the
signed opposite normal, provenance, in-plane fractional wrapping with a tilted
padded lattice, finite coordinates, and over-budget inputs. All seven
`slab_basis` tests passed on the M5 Mac using Rust and the pinned glam build,
without opening a browser window. This is core geometry acceptance only.
Worker revision/cancellation, chemistry, export/reopen with explicit PBC and
browser integration remain gates before interface matching. No release/tag.

## Ordered CIF to ExtXYZ slab copy (native parser integration)

The current CIF cell history now supplies the full expanded base-cell sites to
the geometry prototype. The bounded adapter skips explicitly vacant sites and
refuses partial occupancy, disorder, coincident sites, declared bond geometry,
and mixtures of explicit and unknown oxidation states (the current ExtXYZ
oxidation column has no missing-value representation). Derived rows retain
element, exact CIF type token, unique output ID, full source image/site/operation
indices and original-cell integer translation; all-declared ionic types keep
their explicit oxidation values. The source coordinate data remains untouched.

Both normal-axis PBC choices pass actual chunked ExtXYZ reader round-trip tests
for all eight generated Fe²⁺/O²⁻ positions, exact lattice columns, IDs and
oxidation signs. The independent high-index replay compares primitive versus
doubled surface density after reopen; the skew one-repeat lattice retains its
third translation and no false short neighbor at 3.8 Å. Cell edit and undo
change and restore the derived text exactly. The generated header is validated
by the real ExtXYZ reader before output, with 100,000-site and 32 MiB limits.
Ten slab-related Rust tests passed on the Mac without opening a window.
This is still a native-only prototype; Worker/UI download, stale result
invalidation, actual browser reopening and interface integration are pending.

## Slab Worker and browser download

CIF lattice inspector now has a separate slab section. The signed Miller
indices, integer repeats, lower-inclusive termination, added normal thickness
and normal PBC are explicit inputs. The structure Worker alone links the
generator. It returns a small JSON report and an independent Uint8Array which
is wrapped in a Blob in the Worker; the main UI retains the report/Blob only,
not the full atom array. Preparation is explicit, revision-scoped, bounded to
100,000 sites/32 MiB, and separate from download. Cancel invalidates the result
instead of claiming to interrupt a synchronous Rust call. Parameter edits and
source replacement expire prepared copies; no source mutation or network
transfer occurs.

On M5/16 GiB Chrome native headless (Apple metal-3, no fallback),
`ATOM3D_SLAB_WORKER=1` verifies actual Worker ExtXYZ reopen with both PBC
choices, exact rows/ions/source IDs and tilted lattice, source and repeat
invariance, invalid and oversized requests and stale revisions.
`ATOM3D_SLAB_UI=1` verifies Enter-key preparation, accessible validation,
download of a named extxyz file, source/snapshot unchanged, canceled late
reply versus immediate periodic retry, invalidation upon parameter change
and replacement, and actual browser reopen. The same UI smoke passes with
`ATOM3D_SLAB_NARROW=1` (390 px, including fieldset overflow check). A narrow
overflow was traced to a shared numeric input width rule applying to the
checkbox; it is now restricted to non-checkbox inputs.

Exact branch native tests: 147 passed, 4 ignored (including 10 slab tests).
Default entry WASM is 214,083 gzip bytes, below the 220,000-byte budget;
structure WASM is 193,520 gzip bytes. A generic main-lane JSON serializer
initially pushed the entry to 221,016 bytes; validated finite numeric/boolean
request formatting avoids that dependency. Geometry and export computation
remain Rust/WASM in the structure Worker. No tag or public deployment.
