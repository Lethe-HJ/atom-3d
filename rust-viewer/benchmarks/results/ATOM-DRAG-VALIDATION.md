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
