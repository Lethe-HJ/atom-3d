# Workbench cold-start A/B: v0.1.0 versus split and lazy build

The baseline is the official v0.1.0 browser release. The candidate is identified by UI WASM SHA-256 `caed505b782556ca99251f49c20a55289cc74ea84a6f4ec8b40cf47eab21f1c6` and HTML SHA-256 `c86f63362a7e0193af14c78a27b80285c3c15ce3aeee7b4f80ffa94e815ba655`. See the [method and command](../STARTUP.md). These are reproducible **Cloud Linux headless Chrome/SwiftShader** timings under a loopback fixture, not a live-origin or M5 latency claim.

| Paired cold arm | Pairs | Transfer body, B | Requests | Shell FCP median, ms | First canvas render submission median, ms |
|---|---:|---:|---:|---:|---:|
| Unthrottled, both gzip-6 | 5 | 362,149 → 208,681 | 4 → 3 | 140 → 192 | 264.7 → 230.6 |
| 150 ms / 1.6 Mbps, both gzip-6 | 5 | 362,149 → 208,681 | 4 → 3 | 468 → 316 | 2,558.6 → 1,411.7 |
| 150 ms / 1.6 Mbps, both identity | 3 | 1,028,228 → 531,358 | 4 → 3 | 496 → 308 | 5,861.8 → 2,944.8 |

Equal gzip reduced startup payload by **42.4%** and bounded-link first submitted draw by **44.8%**. Normal first submitted draw improved in the measured median, but the small unthrottled shell-FCP sample varied and its median was worse. Do not claim a general shell-FCP speedup. First submitted draw means Chrome accepted a queue submission containing a canvas-targeted pass, not GPU completion or display scanout.

The candidate's exact release-ready gzip siblings total **204,614 B** (HTML 7,512, glue 13,447, WASM 183,655), distinct from recompressing both builds with the same profile (+4,067 B for the candidate). Raw UI WASM is 431,674 B (old 901,550 B); request reduction is due to inline critical CSS. Optional packs did not transfer during the fixed startup/idle window. The four/fewer counts are exact HTTP asset requests in the harness, not archive size.

In the separate final functional trace using packaged gzip, opening the sample menu fetched only the **912 B** catalog; selecting and explicitly opening hosted ethene was visible as a real sample fetch in the dedicated Worker. A local XYZ, trajectory, or Si CHGCAR fetched only its own WASM role, not the renderer WASM or hosted sample helper. After action, the total new HTTP payload with no cache was 149,440 B / 4 requests for XYZ, 86,683 B / 4 for trajectory, and 56,441 B / 3 for density.

WebGPU render-pipeline creation calls in every startup went from **10 → 2**, with only `atoms:1×` and `cell:1×` in the candidate. Rendering an explicitly loaded, bonded structure added just `indexed bond impostors:1×`. Neither local XYZ nor trajectory loaded any surface pipelines; opening public Si CHGCAR added the 4× atom, cell, shell depth and shell color pipelines. These are counts of actual browser API calls, not isolated pipeline compile time.
