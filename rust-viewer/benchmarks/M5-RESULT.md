# M0: 10M-row local-file smoke and pacing check

The fixture was generated locally on a 32 GB Apple M5, selected in the browser file picker,
and processed without sending its contents off-origin. It is synthetic but physically on
disk; it is not a periodic replication or a published materials dataset.

- Fixture: **10,000,000 rows**, 268,622,534 bytes, SHA-256
  `953f02d6e07aa3857ca6397da55e05e3c8d3ef34f437769a751a8c85ef9efbe9`.
- Viewer source: `1bcd562a2f7ff63d2e9c159b9f8a0cae5b2c825d`.
- Chrome 159.0.8154.59, Apple Metal-3, non-fallback WebGPU adapter, isolated headless profile.
- Physical canvas backing size for pacing test: 1920 × 1080, DPR 1; 180 samples after warm-up.

| Metric | Result |
| --- | ---: |
| First WebGPU preview frame submitted | 1,279.6 ms |
| Import complete | 2,848.8 ms |
| First scripted exact pick (after completed import) | 2,888.8 ms |
| Maximum drawn sample | 24,576 atoms |
| Fixed camera-turn rAF frame intervals, P50 / P95 / max | 16.7 / 16.8 / 16.8 ms |

The test compared the picked element and coordinates against source row 5,041,254,
and also checked cancel-on-switch, malformed-input rollback, and no off-origin request.
This is Chrome's animation callback cadence, not physical presentation timing or GPU duration.

The original repeated `Blob.slice().arrayBuffer()` path timed out on this Mac. A separate
I/O-only Chrome test measured roughly one second per 64 KiB or 512 KiB slice, versus
1,139 ms for the entire fixture through one persistent BYOB stream. The fixed viewer's
cumulative read/parse+index/snapshot counters were 1,015 / 1,745 / 35 ms. The counters
may overlap and do not have to sum to total wall-clock time.

Still separate: an ordinary foreground-Chrome presentation check; a genuine published-data
fixture; and the periodic-replication workload with source + image identity.
