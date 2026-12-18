# Full-atom, no-LOD draw probe

This is not a production configuration. Build with `rust-viewer/build.sh --features bench-full-draw`.
Run the headless test on macOS:

```sh
cd rust-viewer
ATOM3D_NATIVE_CHROME=1 ATOM3D_FULL_DRAW_RESULT=/tmp/full-draw.json \
  node benchmarks/smoke_chrome.mjs '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
```

The script writes deterministic plain XYZ files into a temporary directory:
carbon atoms on an XY square grid with integer positions, no crystal cell, no bonds.
It picks a file through the browser and waits for the real Worker and WebGPU preview.
The full-draw feature transfers a single complete snapshot after parsing and fits
the complete bounds. The normal wgpu atom shader, instance size, radii and draw pass
are unchanged. Camera movement never transfers the exact snapshot again. Every
frame is checked against the actual render-pass `draw(6, N)` instance count.
All instances are in the frustum; at high densities the projected circles can overlap.

After warm-up, each case rotates for four seconds. A passing case needs at least
58.8 FPS and P95 between submits no larger than 20.83 ms. Use GPU queue drain
where available to account for all submitted work; this is not physical
presentation FPS or per-frame GPU timing. The tester sweeps atom counts and
repeats both sides of the boundary. The benchmark ceiling is 4,194,304 atoms.
For an unmodified build, set `ATOM3D_FULL_DRAW_MODE=release-lod` and use small steps
to verify the separate shipping 24,576-atom preview cap.

## Offline regression check

Run `node benchmarks/full_draw_gate.mjs` from `rust-viewer` for the frozen M5
baseline, or pass a combined `{short, sustain}` results JSON as the first argument.
For a stable capacity, three 4-second repeats and at least one 12-second
confirmation at the same atom count must all hit the throughput and P95
targets. Each run must fence GPU completion and leave no more than 33.33 ms
of tail (two nominal 60 Hz periods). This tail budget is an explicit
engineering gate, not GPU frame time or input latency. A longer window
doesn't relax it. The original raw JSON and its `validatedGood` flags are
unchanged; those flags apply only to their own sweep and are not the stable
regression result. `node --test benchmarks/full_draw_gate.test.mjs` tests these
distinctions without launching Chrome.
