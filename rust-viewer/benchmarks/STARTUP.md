# Cold-start WebGPU benchmark

The benchmark measures the workbench shell's browser first contentful paint (FCP) and the first successful JavaScript call to `GPUQueue.submit()` that includes a render pass targeting the workbench canvas's swapchain. It tracks MSAA resolve targets too. Submission is **not** GPU completion or physical presentation.

```sh
ATOM3D_STARTUP_RUNS=5 \
ATOM3D_STARTUP_RESULTS=/tmp/atom3d-startup.json \
node rust-viewer/benchmarks/startup_bench.mjs "$CHROME" /path/to/baseline-dist /path/to/candidate-dist
```

Use Node 24+ and latest Chrome with a new, isolated headless profile for each run. On the M5 set `ATOM3D_NATIVE_CHROME=1` (always uses `--headless=new`; no focus or activation calls). Linux default uses SwiftShader and its timings are not M5 measurements. Use the same machine, Chrome build, 1440 × 900 viewport/DPR 1, transport, and workload for each comparison. Runs alternate A/B then B/A. Both builds are served in memory at the same local URL path `/atom-3d/`, through the same fixture server with no-store and Chrome HTTP cache disabled, to isolate startup behavior without production routing or variable WAN. The `slow` arm is Chrome network emulation, 150 ms added latency and 1.6 Mbps down / 0.75 Mbps up; it is not a live cellular measurement. `ATOM3D_STARTUP_NETWORK=normal` or `slow` selects a single arm. The server uses precompressed gzip at level 6 for compressible resources; set `ATOM3D_STARTUP_GZIP=0` for identity comparison. Set `ATOM3D_STARTUP_PACKAGED_GZIP=1` to prefer exact precompressed companions where provided; equal-transport A/B recompresses both at level 6 by default. Request counts and payload bytes come from the fixture HTTP server through first draw plus a 750 ms idle window; CDP records page and dedicated Worker Network events separately, including encoded bytes where available. The loopback measurement excludes DNS/TLS and origin CDN variations.

Run a separate functional network trace to verify explicit hosted sample, local XYZ, and local trajectory opening. Set `ATOM3D_STARTUP_DENSITY_FILE=/path/to/public/CHGCAR.uc.vasp` to additionally verify density; pass only public/synthetic fixtures. The attempt asserts a dedicated Worker was actually observed fetching the hosted ethene sample, not just a page target, as a positive control.

```sh
ATOM3D_STARTUP_ACTIONS=1 ATOM3D_STARTUP_NETWORK=normal ATOM3D_STARTUP_RUNS=1 \
ATOM3D_STARTUP_FORBID_IDLE='/(xyz|trajectory|density)-worker\\.js|/samples/catalog\\.' \
ATOM3D_STARTUP_RESULTS=/tmp/atom3d-startup-actions.json \
node rust-viewer/benchmarks/startup_bench.mjs "$CHROME" /path/to/candidate-dist
```

Adjust `ATOM3D_STARTUP_FORBID_IDLE` to match the build's lazy asset paths before accepting a lazy-load change. For the split implementation enable `ATOM3D_STARTUP_ASSERT_SPLIT=1` to require only the critical shell/glue/WASM resources (three with inline CSS, no duplicate preload), a catalog-only menu action, a legitimate hosted sample helper request, and a role-specific WASM for local XYZ/trajectory/density without downloading the renderer WASM or the hosted sample helper. Explicit-action traffic is separate from the startup totals. Action timers measure the explicit trigger through a validated model/readiness result in the harness, including polling resolution; use separate repeated runs if reporting interaction latency as a performance claim. The marker asserts a real canvas pass was submitted and the built-in 28-atom dataset is selected; use the native Mac screenshot smoke harness separately for visual acceptance if required.

## Pinned baseline

Official GitHub v0.1.0 ZIP SHA-256 `65e50858ea78a79c36f2d9a263d9ac1549028262d2fc1881a76d6efde8b57277`, source `386aaeb6ea38f1f5d2ea6aa01c87d2112516c2e1`, WASM SHA-256 `b7e0ff1d228ac57c4d9342a772713958e2c51ef2a3b45882e52be4519c1fcad8`. Cloud Chrome headless shell SwiftShader, local mirror:

| Arm | n | Startup compressed/uncompressed body | Requests | Median FCP | Median first submitted draw |
|---|---:|---:|---:|---:|---:|
| Unthrottled + gzip | 5 | 362,149 B | 4 | 124 ms | 200.3 ms |
| Throttled + gzip | 5 | 362,149 B | 4 | 600 ms | 2,583.3 ms |
| Throttled + identity | 3 | 1,028,228 B | 4 | 504 ms | 5,869.7 ms |

The four startup requests were HTML, CSS, WASM glue, and WASM. The WASM alone is 901,550 bytes raw or 337,536 bytes gzip; no optional Worker is requested while idle. Under intentionally disabled caching, each explicit local XYZ/trajectory/CHGCAR also refetches the same full WASM. The hosted ethene request is attributed to the XYZ Worker; the local-opening scenario does not fetch that sample.
