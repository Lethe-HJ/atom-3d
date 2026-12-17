# M0 local-file benchmarks

Generate the exact-count control on the target machine; the generated file is
not tracked or uploaded. An M0-capable build is required: the R0 size limit is
intentional and is not expected to open this file.

```sh
cd rust-viewer/benchmarks
python3 generate_xyz.py /tmp/atom3d-m0-10000000.xyz
python3 generate_xyz.py --fixture /tmp/atom3d-m0-regression.xyz
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s . -p 'test_*.py'
```

The large-file default is **10,000,000 explicit atom rows** (not a unit-cell
instance count), one element and three decimal coordinates per row. The fixed
seed and integer-based sampler produce the same file every run. It interleaves
five dense clusters with a sparse background without allocating a whole
structure. It is synthetic, not an experimentally measured or physically
relaxed structure. A custom `--count` is useful for smoke tests but does not
replace the default benchmark.

Expected default output: 268,622,534 bytes and 10,000,002 lines (including
the count and comment headers); SHA-256:
`953f02d6e07aa3857ca6397da55e05e3c8d3ef34f437769a751a8c85ef9efbe9`.

## Small correctness gate

Open the six-row file first. Its zero-based source ID 0 (O at z=+0.75 Å) is in
front of ID 1 (H at z=−0.75 Å) when viewed from +Z; they project to the same
point in an orthographic view along −Z. ID 5 (Au) is a late, distant outlier.
Check that:

- With a small parser chunk size (e.g. 17 bytes, and 1 byte in unit tests),
  CRLF and coordinate tokens cross chunk boundaries. The final row deliberately
  has no newline. Six complete rows must be read.
- In a fixed +Z test view, click the overlap to get ID 0; from −Z, expect ID 1.
  In a freely rotated view, compare picks with a brute-force oracle for the
  actual camera. Do not infer picking from two circles merely looking aligned.
- Loading the last row does not silently recenter/rescale the already visible
  points, and rendering reorder or LOD does not change the source IDs.
- Switch files during a delayed load to check cancellation. A truncated copy
  must not be reported as complete.

## Large-file run

On the M5 / 32 GB Mac using stable Chrome, open the **generated on-disk file via
the viewer file chooser**. Use a native-headless 1920×1080 physical-pixel canvas and
a fixed camera path. Record selection → first rotatable preview, first valid
exact pick and full import separately. Record the verified row count, P50/P95/max
frame intervals, and memory/upload budgets. Browser animation intervals are a
pacing measurement, not a GPU elapsed-time measurement.

Repeat the large-file path using a published materials snapshot once validated:
[TU Hamburg’s CC0 nanoporous-gold simulation archive](https://doi.org/10.15480/336.2393),
candidate `200_35_449_120_0900.0504.txt.zip`. Verify the archive checksum,
declared versus actual occupied-row count, coordinates and units from the
original before converting to Au XYZ; its exact count is not asserted here.
Keep publisher metadata, original site IDs and lattice metadata outside the
plain XYZ, which cannot preserve them. Run the periodic-cell replication
benchmark separately after the true file ingestion measurements; do not
substitute it for the file test.

### Chrome smoke and native pacing

Run the isolated browser against a deployed build with `ATOM3D_TEST_URL` and its
HTTPS URL; omit it to serve the local `dist`. Set `ATOM3D_NATIVE_CHROME=1` to use
the native (non-fallback) adapter and measure a fixed camera turn at 1920×1080.
Mac automation is always headless and does not activate the user's workspace.
Record any separately initiated manual observation apart from automated results.
Before public A/B, check status and cache headers for the entry HTML, actual
module Worker scripts and their WASM URL on both builds. Report first navigation
separately from file selection in an already-loaded app. A fresh profile does
not prevent a Worker from reusing or revalidating resources fetched earlier in
the same navigation, and does not flush the OS file cache.
The script reports rAF cadence, not GPU or physical display time.

~~~sh
ATOM3D_TEST_URL='https://example.org/atom-3d/' ATOM3D_NATIVE_CHROME=1 \
  node benchmarks/smoke_chrome.mjs '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' /tmp/atom3d-m0-10000000.xyz
~~~

The preview also exposes cumulative read time, Rust ingestion time (parser and
spatial index), snapshot time and file read call count on the canvas data
attributes. Sampling and file reads may overlap in the Worker, so the counters
are not meant to add up to wall-clock time.

### Published nanoporous-gold file

The [TU Hamburg simulation snapshot](https://doi.org/10.15480/336.2393) is
CC0 and contains **11,222,395** unique occupied Au rows (type 2), verified
against the file header and publisher checksum. [Download the exact ZIP](https://tore.tuhh.de/dspace-cris-server/api/core/bitstreams/1143bccd-1f29-447d-ae5f-6b52e1fbac08/content).
The ZIP is 45,079,598 bytes and has SHA-256
`d94a959533972ff48f9be4654e23104e0cf5329b3889580628cb015d4d402305`.

~~~sh
python3 benchmarks/convert_tuhh_gold.py 200_35_449_120_0900.0504.txt.zip /tmp/au-11222395.xyz
node benchmarks/smoke_worker.mjs /tmp/au-11222395.xyz 11222395
ATOM3D_EXPECTED_ROWS=11222395 node benchmarks/smoke_chrome.mjs /path/to/chrome /tmp/au-11222395.xyz
~~~

The resulting XYZ is 254,992,270 bytes, SHA-256
`c77ab5e122a20e1a307e41b23313258ffd8f74eb0fb580085529b0efc85c294f`.
It preserves the coordinate text (Å). The original 816 Å box and simulation site
IDs stay in the source dump; XYZ pick ordinals are not the original site IDs.

### Frozen baseline for the layered refactor

See [the acceptance plan](../../docs/LAYERED-REFACTOR-PLAN.md). The browser
suite supports independent flags for trajectory, bonds, plain and extended
XYZ, static samples and charge density. Combine those flags for correctness
checks; keep the performance runs isolated by scenario. Use Node 24 and the
same Chrome, builds and inputs for the before/after runs.

```sh
node --test rust-viewer/benchmarks/baseline_metrics.test.mjs
ATOM3D_TEST_URL=https://example.org/atom-3d/versions/pinned/ \
ATOM3D_SOURCE_SHA=FULL_VIEWER_SOURCE_SHA ATOM3D_ARTIFACT_SHA=WASM_SHA256 \
sh rust-viewer/benchmarks/run_refactor_baseline.sh /tmp/atom3d-baseline \
  /tmp/au.xyz /tmp/exact10m.xyz /tmp/CHGCAR /tmp/cambridge-prepared.extxyz
```

Use a new output directory. The runner starts five clean Chrome profiles per
scenario, verifies data hashes and records raw frame intervals and sampled
Chrome process-tree RSS. Automated runs use native headless Chrome and open no desktop window.
For manual on-screen observation, enable 显示 FPS in the viewer while rotating.
The overlay counts submitted viewer draws, not rAF callbacks or display refresh. These are fresh-profile
repeats, not a controlled cold filesystem cache or a warm same-process run.
Per-run measurements report rAF and application milestones, not physical
presentation or GPU time. The first-pick metric includes CDP polling and
scripted selection after import, so it is not a lower bound on when the user
could first click successfully. The visual run saves six angles for each
sample entry and checks a density visibility toggle; manually review the
angles for crystal boundaries and grazing transparency. Do not commit the
large inputs or overwrite a frozen result in place.
