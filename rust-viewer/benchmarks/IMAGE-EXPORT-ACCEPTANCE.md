# Image export, Stage 5

No dependency on slab generation is needed for image output. This slice adds
the pinned Rust PNG encoder, a separate optional-use Worker lane, and tests
for the offscreen readback contract. The onscreen renderer does not call it
yet. The worker never reads a page canvas or source coordinate file.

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
