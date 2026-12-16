# Rust/WebGPU viewer (R0)

This is the new atom-3d development entry point. It serves a static viewer, has no application server,
and uses **Rust/WASM + wgpu with the browser WebGPU backend only**. It does not ship React, Vue, Three.js,
or a WebGL fallback. The old viewer at the repository root is still a separate reference.

## Run in Chrome

With Rust, Python 3 and the matching wasm-bindgen CLI installed:

~~~sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.100 --locked
./build.sh
python3 -m http.server 8080 --bind 127.0.0.1 --directory dist
~~~

Open **http://localhost:8080/** in stable desktop Chrome with graphics acceleration. Python only serves
the static files; no structure data is sent to it. The whole dist directory can also be served over HTTPS.
Do not use a file: URL: both WebGPU availability and module workers depend on the browser origin.

## What is in R0

- The repository's LiFePO₄ structure (28 sites, original Cartesian coordinates and unit-cell edges).
- Local, UTF-8, single-frame XYZ import on a dedicated Rust/WASM Worker. Up to 24 MiB and 100,000 atoms
  are allowed as safety limits for this reference implementation, not a throughput claim.
- Drag to rotate, wheel to zoom, click to pick a real atom, reset the view. Focus the canvas for
  arrow keys, plus/minus and Escape.
- On-demand WebGPU rendering: one instanced billboard per atom and sphere depth in the shader.
  CPU picking uses the same sphere radius, projection and front depth. Source coordinates are unchanged.

The static HTML holds the controls; app state, browser events, structure parsing and graphics live in Rust.
The small worker module bridges a local File and transferable binary buffer. R0 reads a bounded file
as a whole in that worker; M0 replaces this bounded path with incremental blocks for the 10M-record test.
Multi-frame input, editing, the full 10M LOD pipeline, and GPU benchmarks on the M5 Mac are not part of R0.

## Checks

~~~sh
cargo fmt --check
cargo test --locked
./build.sh
~~~

Browser smoke: verify that LiFePO₄ shows 28 atoms and its cell; import a two-row XYZ such as
the example below via the picker; rotate, zoom, and click an atom. Then import a truncated file
to verify that the current structure remains visible. Load the LiFePO₄ sample again and reset.
For no-WebGPU validation, use a browser context with no adapter and confirm a clear startup message.

~~~text
2
test molecule
C 0 0 0
O 1.2 0 0
~~~

See [architecture](../docs/ARCHITECTURE.md) and [roadmap](../docs/ROADMAP.md). The roadmap's R0 and
updated M0 take precedence over the older milestone labels in the architecture document.

### R0 verification record

- Rust 1.85.1: six parser, transport and picking unit tests plus one Naga shader validation test.
- Chrome for Testing 159 Linux headless: the DOM/Worker flow, built-in crystal count, local XYZ,
  exact atom selection, malformed file handling, no-WebGPU message and no off-origin requests passed.
- WebGPU drew the WGSL sphere offscreen and its pixels read back correctly. Canvas presentation
  remains unverified: the cloud Chromium compositor failed to present even a minimal standalone
  WebGPU clear. Check visible atoms, drag rotation and wheel zoom in regular Chrome on the M5 Mac.
