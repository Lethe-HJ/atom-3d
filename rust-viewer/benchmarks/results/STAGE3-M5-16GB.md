# Stage 3 closeout: native M5 / 16 GiB

Runtime source: [62672e0](https://github.com/Lethe-HJ/atom-3d/commit/62672e02ee9114ac53dde6ff0201e70087b48b05).
Mac-built UI WASM SHA-256: `089dbc7fa4b9db5bc6fc6c79df723af1fc1f5a17ef4118b7ff3691765c3fc54b`.
Baseline: [Stage 0](STAGE0-M5-16GB.md), source `8ba46fd8823a382a7871e7f1b4108f8638eca680`.

## Real large structure

TU Hamburg nanoporous gold, 11,222,395 explicit source rows, SHA-256 `c77ab5e122a20e1a307e41b23313258ffd8f74eb0fb580085529b0efc85c294f`. Five fresh native Chrome 159.0.8154.112 profiles per row set, Mac M5 / 16 GiB, macOS 26.1, Apple Metal 3, 1920×1080 DPR 1, ordinary ball-and-stick startup, same file/camera/picking workload. Baseline was previously captured, not interleaved; file system cache and browser callback cadence are not controlled. Exact source-file selection and cancellation/invalid-file rollback passed on every candidate run.

| Median | Stage 0 | Stage 3 |
| --- | ---: | ---: |
| First preview after file selection | 239.2 ms | 225.7 ms |
| File read/parse complete | 724.2 ms | 698.2 ms |
| File chooser to first independently checked scripted pick | 789.7 ms | 747.3 ms |
| File-phase sampled Chrome process-tree RSS | 1,497.4 MiB | 1,501.7 MiB |
| Currently drawn in the initial file snapshot | 24,088 | 24,047 |
| Drawn in follow-up bond snapshot | 23,873 | 23,873 |
| Inferred edges in the follow-up snapshot | 6,823 | 6,794 |

Candidate first preview runs (ms): 229.6, 225.9, 222.9, 225.2, 225.7. Import complete: 716.2, 694.7, 697.7, 698.2, 700.7. Verified pick: 746.9, 746.0, 747.3, 747.6, 749.2. The original element sizes and new conservative view padding can admit a different sampled subset. Equal snapshot counts do not establish equal membership. Edge counts are estimates for displayed sampled atoms, not authoritative full-file topology. Each indexed edge still uses 8 bytes. Sampled process-tree RSS can count shared pages and is not a physical memory high-water mark.

The browser rAF P95 was 33.4 ms in the historical baseline and 16.8 ms in these sessions. The historical blank-page control also showed 33.4 ms; neither result is an isolated GPU time or physical presentation rate. These checks do not establish an FPS improvement or all-atoms draw capacity.

## Behavior checked

- True native no-window pixel test: at a submitted 1.60 Å offset carbon covered the pixel and was picked; oxygen did not. Style and palette switches performed zero atom/edge buffer writes and sent no fresh Worker view on a stationary snapshot. Space fill kept the explicit double bond hidden without clearing it; returning to ball-and-stick restored the draw from the retained data.
- Native density ray and opaque sphere picked consistently through radius/style changes; stale ray/threshold/document replies rejected. True Si CHGCAR total-density integral remained 8; explicit file topology, unsupported CIF, and optional feature lifecycle changes passed in the same browser session.
- Local drag preview, cancel/commit/undo and export passed. Ordered CIF retained the correct 19.2→20.8 Å periodic endpoints across a finite two-cell view, removed/restored them on cell change/undo, and refused to silently export away declared CIF bond geometry. The no-category export/reopen control and the pinned COD quartz 36-row supercell oracle passed, with originals unchanged.
- Pinned cloud test suite: 131 Rust checks passed, 4 ignored, and browser/WASM build passed. This closeout does not publish a tag or change production.
