# M2 trajectory viewer prototype

Choose **打开轨迹** for a local multi-frame `.xyz` or `.extxyz` file. Use the
slider to seek or **播放** for up to four frames per second. A playback tick
does not enqueue work if the previous frame is still decoding. The separate
single-frame file button keeps the M0/M1 fast import path.

One sequential browser byte stream indexes complete frame ranges without
materializing atoms. The viewer can read frame 1 while indexing subsequent
frames. Only an actual seek reads a frame range. Each seek carries a generation
through frame metadata and snapshots; stale completions cannot replace the view.
The Worker caches up to two small decoded frames, with aggregate admission
limits of 256,000 atoms and 8 MiB of source range bytes (not total CPU/GPU memory).
The initial limits are 2 GiB per trajectory, 1 million indexed frames, and
1 million atoms / 32 MiB per decoded frame. Content beyond frame boundaries is
validated on decode, not during the scan. These are guardrails, not performance
targets, and initial playback is fixed-frequency, not simulation-time playback.

Explicit `id:I:1` is a signed 64-bit file ID. Across frames we track this ID
without JavaScript Number conversion. Order and schema may change between
frames. We distinguish an absent ID, a frame without IDs, and a present atom
omitted from the bounded viewport sample. Without an explicit ID the selection
clears on frame change. On-disk user structures are never transmitted.

```sh
./build.sh
ATOM3D_TRAJECTORY=1 ATOM3D_EXTXYZ=1 ATOM3D_PERIODIC=1 \
  node benchmarks/smoke_chrome.mjs /path/to/chrome-headless-shell
```

The deterministic trajectory includes multibyte UTF-8 and CRLF/LF, adjacent IDs
above JavaScript's safe integer range, changed row and property order, an absent
atom, a deliberately slow obsolete seek and a cache hit. Chrome smoke also uses
the real file chooser, playback button and slider, and checks a plain XYZ
trajectory clears row-only selection. Separate target-M5 cold and cached seek
latency and large trajectory memory acceptance are still required.
