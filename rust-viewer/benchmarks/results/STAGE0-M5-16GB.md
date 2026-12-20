# Stage 0 pre-CIF reference, M5 / 16 GiB

2026-12-20. Source: `8ba46fd8823a382a7871e7f1b4108f8638eca680`. Local artifact UI WASM SHA-256:
`3104571c558dec94538f2c0f8782c004bc231f88bd75e0f6a0cab02310df0bdc`. This predates the CIF lexer in `9df85ffc7201078c7be4a1b9c038a76ddb2fb48b`;
it is not a production release. Apple M5 / 16 GiB, macOS 26.1, Chrome
159.0.8154.112, native headless Apple Metal 3, no software fallback or foreground windows.
Fixed 1920×1080 pacing canvas, DPR 1. Use the same browser and artifact for a fair repeat;
the older M5/32 GiB matrix is not a directly paired control.

| Scenario (5 runs each) | Baseline median |
| --- | --- |
| TUHH Au: 11,222,395 explicit rows | First preview 239.2 ms; first verified scripted pick 789.7 ms; complete 724.2 ms; sampled file-phase Chrome tree RSS 1.46 GiB; 24,088 atoms in the measured snapshot |
| Synthetic XYZ: 10,000,000 explicit rows | First preview 239.6 ms; first verified scripted pick 1,663.9 ms; complete 1,633.5 ms; sampled file-phase Chrome tree RSS 1.43 GiB; 24,576 atoms in the measured snapshot |
| LiFePO₄, 71³ periodic cells | 10,021,508 virtual atoms, 24,576 in the preview; source IDs and image coordinates verified |
| Silicon CHGCAR | 60³ grid, total density integral 8 e, threshold and transparency exercised; median Worker mesh time 21.4 ms at 0.20 e/Å³ |
| Cambridge trajectory | 201 frames; median of per-run P95 uncached seek-to-ready 33.2 ms |

File and periodic turn scripts had rAF P95 33.4 ms. A separate blank-page
headless run with no WebGPU also reported P95 33.4 ms. The 30 Hz cadence
does not establish a GPU bottleneck or rendering maximum. These are normal
bounded-preview tests, not all-atoms-per-frame results. Do not compare these
timings to a visible/foreground window. Direct GPU elapsed time and isolated
CPU use were not sampled in this matrix. RSS sums process-tree resident
pages, can count shared pages more than once, and is not a physical-memory
high watermark.

Regression: 96 Rust checks passed and 3 ignored, on pinned cloud Rust
1.85.1 and on the Mac using Rust 1.93.0. Native browser smoke cases for
editing/undo/export/reopen, trajectory playback/seek, and chunked atom
upload were run separately and passed. Node baseline and Python
generator suites also passed. All test files were local and no public
deployment was made.

To repeat, see [benchmarks README](../README.md) and
[`run_refactor_baseline.sh`](../run_refactor_baseline.sh). This run used
`ATOM3D_TEST_DIST` and loopback instead of a hosted build. For each
case set `ATOM3D_NATIVE_CHROME=1`, `ATOM3D_SOURCE_SHA`,
`ATOM3D_ARTIFACT_SHA`, `ATOM3D_FIXTURE_SHA`, and a unique
`ATOM3D_BASELINE_RESULT` path; use a separate fresh browser per case.
Use the same source hashes and run real Au before the synthetic and
replica scenarios. Check upload bytes/calls and GPU elapsed separately
before attributing any performance change to a renderer or packing scheme.
