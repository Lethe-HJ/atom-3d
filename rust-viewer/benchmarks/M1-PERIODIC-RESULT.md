# M5 periodic benchmark, 2026-12-17 (UTC+08)

Source: c81f9ea28f1e2bb76750dd23e60965cd6731fca5.
[Versioned HTTPS preview](https://81.71.84.163/atom-3d/versions/m1-periodic-c81f9ea2/).
Chrome 159 (headless), WebGPU Apple Metal-3 nonfallback, Apple M5 / 32 GB,
1920 × 1080 physical canvas, DPR 1.

| LiFePO₄ repeat | Source atoms | Logical total | First drawn sample | First submit | First exact scripted pick |
|---|---:|---:|---:|---:|---:|
| 8³ | 28 | 14,336 | 14,336 | 48.9 ms | 55.3 ms |
| 71³ | 28 | 10,021,508 | 24,576 | 42.1 ms | 55.0 ms |

The 71³ first sample took 1.4 ms in the WASM Worker. The fixed camera path
recorded 180 frame intervals after 30 warm-up ticks: P50 and P95 16.7 ms,
max 16.8 ms; 208 Worker snapshots over 210 ticks. The picker found O, source
row 24, image [52,46,52], Cartesian (243.0326,276.1474,536.9467) Å; the test
independently recomputed the location from the pinned source cell.
A separate skewed cell checked all 12 translated records in a WASM Worker.

rAF cadence is not proof of visible foreground frame presentation or of
GPU execution time. This is virtual replication with bounded drawn samples,
not 10 million simultaneous sphere draws or a local-file parsing benchmark.
