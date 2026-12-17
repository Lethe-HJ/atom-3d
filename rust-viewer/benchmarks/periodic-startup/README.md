# Periodic startup phase probes (QA only)

Use a Mac and native Chrome `--headless=new` through the existing
`smoke_chrome.mjs` runner. Keep applications, windows and production static
files untouched. Only one Chrome benchmark session should run at a time.

1. In a new temporary directory, stage known builds at `site/b1`, `site/r1`,
   `site/r3`, `site/r4`. Check their pinned artifact hashes against the
   results report. Copy `server.py` here to give the four builds identical
   loopback and immutable-cache treatment.
2. Copy the R4 harness into `runner/rust-viewer/benchmarks`, including
   `baseline_metrics.mjs`, and the pinned crystal into
   `runner/public/structures/LiFePO4.json`. Use `prepare_probe.py runner`
   to generate the instrumented **copy** of `smoke_chrome.mjs` in that folder.
   Do not modify the original and retain its path for the product repeat.
3. Copy each site to its sibling `site/<build>-trace`. Generate a fresh deep
   `xyz-worker.js` copy for that sibling using
   `prepare_probe.py deep-worker ORIGINAL NEW_FILE`, then put that copy
   in the sibling root. Do not deploy it. The outer phase uses the untouched
   Worker and the deep phase uses the test-only one.
4. Run `sh serial-period.sh` from the temporary directory. It runs six
   interleaved sessions per build for each probe mode and keeps raw Chrome logs.
   `python3 analyze_period.py` reads those logs and summarizes app metrics
   and the correlated main-thread/Worker timestamps.
5. Once the probe exits, run `sh verify-product.sh` from the temporary
   directory with `ATOM3D_PRODUCT_RUNNER` pointing to the untouched runner
   and `ATOM3D_AU_FIXTURE` to the fixed real Au file. It repeats the periodic
   A/B with no probe and verifies large-file import and selections.

The two probe modes are latency attribution aids, not timings of physical frame
presentation: the outer probe observes Worker messages and queue submission,
and the deep probe adds timing fields only to the periodic metadata packet.

Pinned WASM SHA-256 on the comparison host:

```text
0178d9ea85e8139bc65b38e3184b02220dc1fd777d20f0942fa04d26fd58894e  site/b1/pkg/atom3d_bg.wasm
8b5af404bce7ea1784af0332fd67b59bbe8ce9c6cefef81ad05a7921b05b474a  site/r1/pkg/atom3d_bg.wasm
3a5e0a26dddf04381327c53927b254f64f98eb437b7860fe0ef18f1ede3e3647  site/r3/pkg/atom3d_bg.wasm
ef2b3231eb2c4753cd8e796463a1e42896e283b7232fbc2a3ae7b4c48b391f8f  site/r4/pkg/atom3d_bg.wasm
```
