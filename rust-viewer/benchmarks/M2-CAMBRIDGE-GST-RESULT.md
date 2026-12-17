# Cambridge GST 7K trajectory on Apple M5

Dataset: [Cambridge Ge₂Sb₂Te₅ simulations, DOI 10.17863/CAM.26412](https://doi.org/10.17863/CAM.26412).
The [publisher archive](https://api.repository.cam.ac.uk/server/api/core/bitstreams/41e233e0-5329-48bd-bc64-b832cdc5541c/content)
contains `glassGAP7K.xyz`: 201 frames × 7,200 atoms, 97,014,459 bytes.
See `prepare_cambridge_gst.py` for checksums. The deployed strict ExtXYZ reader
rejects the original Quippy `Atoms. ` prefix. The private benchmark derivative
removes exactly those seven bytes from each header, keeps all remaining
metadata and coordinate bytes, and does not invent atom IDs. No dataset is
redistributed in this repository.

| M5 headless Chrome, Apple Metal-3 | Original M2 | Buffered experiment |
|---|---:|---:|
| Initial canvas sample ready | ~2.8 s in two interrupted runs | 1,030.4 ms |
| Full index ready | not captured in baseline run | 1,686.5 ms |
| Decoder cache miss → sample ready | ~1.0 s for four observed successful late misses; first run and repeat each timed out during some seeks | P50 12.2 ms, P95 19.7 ms (24/24) |
| Decoder cache hit → sample ready | no complete aggregated run | P50 11.3 ms, P95 19.6 ms (24/24) |
| Consecutive playback sample-ready intervals | not measured | P50 249.7 ms; P95 252.7 ms (10 intervals) |

Baseline deployed source: `1023ab85989fcee89f6a851af189308a5b052a98`.
Optimized source: `e06393e068de9e400a6a0d54cd63bf3fa2ffeabe`; ran the same harness against the locally
served, GitHub-pinned ZIP checksum `24fd16bffdb6268e19f434de944e1719e712d1ebc01e22b8444969f45707abb6`, not a public production promotion.
"Cache miss" means a decoded-frame miss after indexing, not a cold disk.
Canvas readiness means the viewer accepted the WebGPU sample, not a monitor
present or a GPU time. The full optimized sequence included 120 extra seeks,
close/reopen, no-ID safety, stale seek and strong-ID regression checks.

The bounded source buffer uses one encoded copy only for trajectories 4–128 MiB.
The 97 MB fixture used ~92.5 MiB of encoded source outside WASM. Worker WASM
linear capacity remained 4.8125 MiB across the 120-seek churn. Summed RSS for
the entire isolated Chrome tree was 927 MiB before opening, 1,180→1,191 MiB
during churn, 1,105 MiB after close and 1,129 MiB after reopen. This includes
the Chromium processes and shared pages; it is not app-exclusive memory or
proof a longer soak cannot leak. The two-frame decoded cache is separate.
Files above 128 MiB still use range reads and were not covered by this result.

Reproduce from the pinned source using the official archive and the
real-trajectory harness (do not include the dataset in a deployed site):

```sh
python3 rust-viewer/benchmarks/prepare_cambridge_gst.py 1_trajectories.zip ./local-data
ATOM3D_TEST_URL=https://your-pinned-preview/ ATOM3D_NATIVE_CHROME=1 \
ATOM3D_REAL_TRAJECTORY=./local-data/glassGAP7K-no-quippy-prefix.extxyz \
ATOM3D_ORIGINAL_TRAJECTORY=./local-data/glassGAP7K-original.extxyz \
node rust-viewer/benchmarks/smoke_chrome.mjs '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
```
