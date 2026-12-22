# Image export, Stage 5

No dependency on slab generation is needed for image output. This slice adds
the pinned Rust PNG encoder, a separate optional-use Worker lane, and tests
for the offscreen readback contract and the opt-in viewer integration.
The worker never reads a page canvas or source coordinate file.

- Use 256-byte aligned WebGPU readback rows, including the final-row-span
  distinction. Drop padding and convert BGRA to RGBA without a vertical flip.
- PNG alpha is straight. Unorm display bytes were blended in byte-value
  space; divide by alpha there to preserve the opaque viewport look. For an
  sRGB attachment, decode channels to linear before unpremultiplying then
  encode back to sRGB. Fully transparent pixels have zero RGB.
- Preflight bytes for color, resolved color, depth, padded readback and CPU
  working buffers, separate from visible-canvas resources. At 224 MiB the
  estimate admits 3840×2160 with 1× samples but not 4×; do not silently allow a
  lower sample count as though it were the requested fidelity.
- Actual GPU setup must also check the selected device's dimension and
  buffer limit, and catch device loss/allocation failure.

`cargo test --locked image_export` decodes an asymmetric 1001×563 PNG and
checks odd stride, channel order, transparent zero and two-background
composition of an sRGB shell. Next: reuse the same scene passes in a
detached target, freeze the submitted view and layer state, hand off a
single readback asynchronously, and test the actual exported file against
known viewport pixels without touching camera, picking, or viewport size.

For the packaged Worker in Chrome headless (with the site served on local
loopback), run `node benchmarks/smoke_png_worker.mjs CHROME URL`. It checks
that no encoding assets were fetched during startup, then transfers an odd-width
buffer into the real encoding Worker and decodes its returned PNG in the
browser. This does not yet exercise GPU drawing or mapped-buffer acquisition.

## Shared-pass capture probe

Build a local development probe with `./build.sh --features png-capture-probe`.
Serve it on loopback and run the worker smoke with `ATOM3D_GPU_CAPTURE=1`.
The probe is not in default builds and should not be used to publish.
Both onscreen and capture targets now use the same pass encoder. The
capture uses the same uploaded camera and phase of the same submission;
1×/2× scaling preserves the exact aspect. It retains the current
single-sample or density-MSAA pass mode, never changes the live canvas,
and only maps one requested readback after submission.

The browser test decodes actual 1× transparent, 1× normal background and
2× transparent structure PNGs. It checks unchanged canvas, picking label
and cell visibility, transparent background, identical fully opaque
foreground between backgrounds, and consistent visible area across scale.
The UI for initiating a real export, GPU-error/cancellation plumbing and
the layer-rich density/occlusion acceptance remain separate milestones.

Chrome for Testing 159 SwiftShader in the cloud lost the viewer's
compositor-backed device before the capture request (buffer mapping on a
separate bare device succeeded). For this environment the same live
structure, camera and draw pass can be exercised with
`ATOM3D_GPU_CAPTURE_DETACHED=1 ATOM3D_GPU_CAPTURE=1`; the companion probe
then skips configuring/presenting the visible surface, not the structure
draw or actual GPU readback. A 485×511 and 970×1022 capture passed with
the original canvas dimensions, transparent background and unchanged
opaque foreground across clear colors. This does not prove compatibility
while the normal surface presents. Repeat on native Chrome/Metal using
`ATOM3D_NATIVE_CHROME=1 ATOM3D_GPU_CAPTURE=1` (no detached flag).

## Export controls preview

`ATOM3D_IMAGE_UI=1 ./build.sh` adds the **导出 PNG** control beside the view
tools. The default build still omits it until the expanded UI is accepted
within the startup-size budget and its size-selection UX is complete.
The initial page does not fetch the panel module, encoder Worker, or encoder
WASM. **准备 PNG** captures the next submitted view at 1×/2× with the chosen
background, then offers a separate **下载 PNG** action. Logical cancellation
discards late results and does not claim to undo submitted GPU work.

The live frame is submitted first. Export validates and submits separately
before subsequent scene writes and checks both export-local scopes before
mapping. This avoids offering a zero-initialized image when an export-only
copy was rejected. A clean scope and successful mapping are required; an
export-only failure does not update the ordinary viewer status.
`ATOM3D_GPU_PNG_UI=1` runs the actual browser download, rejection, cancel
and retry. Use a preview build with `--features png-capture-probe` to enable
deliberate validation failure injection; use its detached flag only on
headless environments whose presenting WebGPU path has lost the device.

The pinned build-only gzip optimizer compresses the unchanged preview
WASM from 223,975 to 212,995 bytes in the probe build. The helper checks
byte-for-byte equality after inflation, and the build enforces the
220,000-byte gzip limit. No Rust runtime optimization profile is changed
for this saving. `ATOM3D_PRECOMPRESSED_UI=1` verifies the browser receives
the precompressed WASM (serve with application/wasm + Content-Encoding gzip);
`ATOM3D_PNG_UI_NARROW=1` exercises the 390 px popover.


## Native compositor acceptance (2026-12-22)

On Apple M5/16 GiB, Chrome 159.0.8154.113 unified headless at DPR 1,
CDP reported ANGLE Metal on Apple M5 and enabled WebGPU; the WebGPU
adapter reported Apple `metal-3`, not fallback. The preview build used
`ATOM3D_IMAGE_UI=1 ./build.sh --features png-capture-probe`, and the
packaged entry was 204,726 gzip bytes on this Mac toolchain. Nothing was
opened in a foreground window or deployed.

Serve the build on loopback. With the pyRho silicon CHGCAR (60³), run:

```sh
PNG_DENSITY_FIXTURE=/path/to/CHGCAR node benchmarks/smoke_png_native.mjs \
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
  http://127.0.0.1:PORT/atom-3d/
```

The `768×620` 1× opaque file matched all decoded RGBA pixels of the
aligned compositor crop in this run. Cell and density were visible,
the density mesh had 35,756 triangles, and the selected Si atom
(`#1`, at `1.3672, 1.3672, 1.3672 Å`) was unchanged after download
and picked again. Disabling density changed 31,352 pixels by more
than three channel levels; restoring density restored the original crop.
This is browser-compositor evidence, not physical display timing.
On an actual `1920×1080` drawable, the density scene refused a 2×
`3840×2160` request without launching the encoder or creating a download;
the original selection remained intact. The separate native UI smoke
passed the 2× atom-scene download, isolated validation rejection, cancel
and retry; the raw capture probe also passed 1× opaque/transparent and
2× transparent. Run `ATOM3D_GPU_PNG_UI=1` and `ATOM3D_GPU_CAPTURE=1`
in separate browser runs because the UI consumes capture result events.

Keep controls opt-in: the panel still needs preflight output dimensions,
an explicit same-aspect fallback where feasible, and a clear explanation
when the density sample count makes 2× unavailable. Do not silently change
sampling to admit a large export.


## Browser readback storage A/B (2026-12-22)

The pinned wgpu 24.0.5 browser backend initially copied a full mapped
frame into a Rust Vec before copying back to independent JS storage.
Use the direct JS mapped ArrayBuffer and make **one independent copy**
before destroying the one-shot readback buffer. This is not zero-copy.
On this pinned API the JS map range has no Rust BufferView drop token;
calling the usual `Buffer::unmap()` would leave a tracked range and trip
the map-context assertion. `destroy()` detaches the mapping; explicitly
verify that the independent typed array retained the full padded length
and the original mapping's length is zero. Never transfer mapped storage
itself. Live frame submission and the Worker protocol are unchanged.

An instrumented native headless Chrome 159.0.8154.113 / M5 16 GiB A/B
used the same 1920×1080 drawable and requested a 3840×2160 atom PNG
readback at single sampling (33,177,600 bytes). Rotate via animation-frame
key events and count normal `view commands` queue submissions during
the request-to-readback interval. The timing instrument surrounded the
map-callback copy and unmap/destroy only; encoder time and driver memory
are excluded. Both builds included the same timing hook.

| Scene | Per-path repetitions | Callback median, before → after | Largest observed normal submit gap, before → after |
| --- | ---: | ---: | ---: |
| Built-in 28 atoms (ABBA order) | 18 | 10.75 → 5.80 ms | 34.1 → 24.1 ms |
| Loaded 10M XYZ (24576 drawn under normal LOD) | 9 | 5.60 → 3.60 ms | 20.6 → 19.7 ms |

The small-scene median maximum per-request gap remained approximately
17.9 ms for both paths. These are not GPU timing, physical-present FPS,
or peak-RSS measurements. The change avoids a 31.64 MiB full-frame Rust
allocation/copy for this size; no measured peak memory saving is asserted.

Both 768×620 and 769×620 DPR 1 Si density captures matched the native
compositor exactly; the odd width exercises padded rows. Run the native
smoke with `PNG_ODD_WIDTH=1` for the latter. Selected Si identity, original
view, density toggle controls and oversized-density refusal remained
unchanged. The native transparent 2× atom download, rejection and
cancel/retry and the asymmetric encoder fixture passed separately.
Default UI remains off, and the preflight budget and MSAA quality policy
are unchanged. No deployment.

## Size preflight and captured geometry coverage (2026-12-22)

The preview loads its tiny panel module only when opened, not at startup;
the encoder Worker is still fetched only after an accepted capture.
Options are calculated by Rust from a successfully submitted drawable,
actual sample mode and device limits, including an exact-aspect bounded
fallback. The capture request carries actual pixel size plus drawable
size and sampling; stale requests are refused before allocation.
The panel polls DPR only while open and only schedules a frame on change,
including CDP DPR-only changes without a canvas ResizeObserver event.

Native Apple M5 / 16 GiB / Chrome 159.0.8154.113 Metal, headless:
- 1920×1080 drawable with visible Si density shows 1× and 2816×1584,
  not an unavailable 3840×2160 choice.
- 1537×865 drawable at DPR 1 offers 1× only. Same CSS box at emulated DPR 2
  is a 3074×1730 drawable; 1× now exceeds budget, so it offers an explicit
  1537×865 smaller export. Actual downloaded PNG dimensions and four
  samples verified, selection and live canvas retained. This is not a
  statement about the user's physical display.
- A simulated stale request is refused without an encoder or download.
  769×620 density plus cell and picked atom still matches the aligned
  compositor exactly. Narrow 390 px UI, normal 2× download and validation
  failure, cancel/retry, and independent encoder fixture passed.
- PNG coverage is frozen from the captured draw. A locally loaded 10M
  XYZ 2× capture showed 24,576 / 10,000,000; a delayed encoder reply after
  loading a different model retained that count. The virtual 71³
  LiFePO4 supercell displayed 10,021,508 as its logical denominator, and
  the initial complete small scene hid the sampled-view note.
  No atom metadata, source path or watermark is written into the PNG.
  Incomplete-import labeling separately distinguishes loaded count from
  declared count; no full-draw work is triggered by resolution changes.

All 146 Rust tests passed (four ignored), and default UI and probe-only
WASM checks passed. Native opt-in/probe UI entry 205,670 gzip bytes, below
220,000. No deployment. Controls remain opt-in until the broader release
decision and remaining layer-rich transparent-density acceptance.
