# R2b: Drag one atom in the canvas

Enable **在画布拖动原子** in the editor for an editable single-frame XYZ or
compatible ExtXYZ. Drag an already visible atom in the current camera plane.
The toolbar's default camera orbit/pan and ordinary picking are unchanged.
Shift-drag and middle-button drag still pan. This is not a depth-axis gizmo,
a trajectory editor or a geometry optimizer.

One Rust gesture owner claims the primary pointer. The target is identified
from the last submitted frame and keeps its stable source key, not a draw
slot. Displacement uses the frozen projection, canvas rectangle and
rotation with f64 source coordinates. During a drag, a draw only writes 12
position bytes for the atom instance. The document, Worker, and undo history
are untouched; cancel restores the original slot. On release, one existing
row-edit command updates the scientific position and preserves the element.
Escape, pointer cancellation/loss, changed document, viewport or model and
camera movement clear the preview. Residue from a previous displayed preview
is not pickable before the next real frame is submitted.

## Cloud verification

- 79 Rust library tests, 2 shader validations, 3 BVH tests passed; three
  opt-in benchmark tests were not run as part of the suite.
- Native browser event path tested with headless Chrome/SwiftShader: live
  preview with no Worker edit, wrong-pointer filtering, Escape cancellation,
  pointer cancellation, changes to camera/viewport/file, one command per
  commit, undo/redo and export. After topology compaction, the edit still
  targets stable source key 2 rather than draw slot 1.
- The XYZ result matched an independent camera-plane calculation. For a
  skew/PBC-aware data path, existing ExtXYZ checks remain in the baseline;
  the new edit specifically verifies a charged ExtXYZ with PBC, 64-bit file
  ID, extra label, CRLF and no final newline. Only coordinates change.
- Existing atom and density picking, inferred and supplied bonds, XYZ batch
  edits and FPS controls were exercised in the same no-window smoke suite.
- For the drag suite set `ATOM3D_ATOM_DRAG=1`. Use `ATOM3D_DRAG_PIXELS=1`
  with native no-window Chrome on Apple Metal to compare preview and rollback
  pixels.

## M5 native-headless and preview results

[Independent R2b preview](https://81.71.84.163/atom-3d/versions/r2b-drag-7e6684f1/),
GitHub artifact `d9b1fccecb09f1499400f6c9c56afd7b8a6f2fc3`. The VPS fetched the pinned artifact directly
and verified the ZIP, WASM, glue, Worker and HTML. Only this preview path
changed. The default endpoint, main branch and release tag were not changed.
The public URL passed native-headless drag, actual preview/rollback pixels,
exact XYZ and ExtXYZ export, and static-silicon surface point selection.

On the M5, Apple Metal rendered a changed crop while dragging and restored
the original bytes after Escape. This pixel check captures a region wholly
inside the fixed canvas viewport. The earlier QA attempt captured beyond the
viewport during pointer capture and did not give a valid drag run; the
viewport-safe test in this branch reran the same deployed runtime bytes.

Five interleaved pairs used the same native Chrome runner, loopback cache
headers, exact input SHA, and view. A second, ten-pair periodic comparison
retains the first result rather than replacing it. These are milliseconds
unless marked otherwise; browser rAF is not physical FPS or GPU time.

| Scenario and metric | R4 | R2b |
| --- | ---: | ---: |
| Real Au (11,222,395 rows) first preview | 1230.1 | 1231.8 |
| Real Au complete import | 1918.8 | 1911.8 |
| Real Au tested source pick | 1954.7 | 1954.4 |
| Real Au rotation rAF P95 | 16.8 | 16.7 |
| Periodic 71³, first five: first preview | 34.1 | 45.2 |
| Periodic 71³, ten-pair repeat: first preview | 43.25 | 41.3 |
| Periodic 71³, pooled 15 pairs: first preview | 41.4 | 42.5 |
| Periodic 71³, pooled 15 pairs: worker metadata | 11.9 | 11.7 |
| Periodic 71³, pooled 15 pairs: tested replica pick | 54.9 | 55.2 |
| Periodic 71³ rotation rAF P95 | 16.7 | 16.7 |

In this batch both real Au builds spent about one second in the file-read
timing bucket, with one ~1.75-second read outlier on each side. This is a
matched comparison, not an absolute comparison with a prior batch running
at about 0.83 seconds complete. Both builds still drew the same 6,823 edges
in the reference view. Each periodic test reported 10,021,508 logical atoms,
24,576 actually drawn, and verified the exact source/replica coordinates.
The first five preview times flagged a cold-start difference that did not
reproduce in the larger paired repeat. No speedup claimed. A separate
10,000,000-record XYZ trial completed and verified coordinates for source
row 4,979,641.

[Performance samples and cadence](m5-r2b-atom-drag.json.gz),
SHA-256 `5b777c6a612a3f97af40eb0ccdebb6e579b74438c1ddae5eb62615e3d2a023ef`. The tested native harness
`smoke_chrome.mjs` SHA-256 is
`24dad45c20444877b2b5648ad86957ad7949bd345013ce3cea720bf021f5f0b5`.
