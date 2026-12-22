# atom-3d workbench

The canvas is the instrument; the sidebar is an inspector. Use the existing
neutral dark surfaces, tabular scientific numbers, compact labels, and clear
focus rings in `rust-viewer/web/viewer.css`, the canonical runtime styling.
Do not introduce extra fonts or raised visual chrome for individual extensions.

- Keep viewing and scientific metadata first. Put structure-specific editing
  next to the relevant metadata (cell actions in the lattice inspector).
- Keep Å and degrees beside their numeric inputs. Use native semantic fields,
  buttons and fieldsets, with compact three-column numeric groups.
- Separate base-cell parameters from virtual repetition. Explicitly label
  retained coordinate semantics and original symmetry provenance.
- Show pending, invalid, and unavailable states inline in the owning panel.
  Only confirm changes after their Worker reply; an old displayed frame is
  not selectable during a geometry transition.
- Original files are never rewritten. Export a named derived download after
  preparation succeeds. Keep viewport input and inspection accessible while
  preparing an export, and preserve edits on errors.
- New-cell drafting starts from the existing Open menu. Use a native modal
  with explicit dismissal, inline validation, and the same three-column
  quantities as the lattice inspector. Opening it never changes the scene.
- Atom size in Display is a visual zoom of the sphere symbols, not atomic
  radii data or a coordinate edit. Preserve bond thickness and use the rendered
  sphere size for picking and drag hit-testing.
- The same display control can show optional CIF periodic coordination
  contacts. Label them as inferred contacts without bond order, separate
  from file-supplied molecular bonds and molecular inference preferences.
  Stability of the atom/selection view takes precedence over a contact result.
- Display presets reuse the same canvas and compact inspector controls. Space
  filling uses a neutral-element reference radius and a disclosed fallback,
  hides sticks without clearing them, and does not affect source chemistry.
  Colour choice never changes coordinates, selection or radii.
- Read-only symmetry detection stays in the lattice inspector. Keep the
  explicit tolerance and computed group together, distinct from the file's
  space-group declaration. Keep Cancel alongside Detect; a geometry change
  invalidates pending and previous results without blocking the viewport.
- Preparing a refined standard cell is separate from detecting symmetry and
  from downloading. Label the two cell choices, reuse the lattice tolerance
  and cancel control, and show site-count and volume changes before the user
  downloads. Expire any prepared copy when its source revision changes.
- Crystal cutting uses signed Miller indices, complete translation repeats,
  and explicitly named added normal thickness, not an exact nuclear gap.
  Keep normal PBC independent of thickness. A prepared result shows actual
  area, height, nuclear gap and site count; only a separate download creates
  the ExtXYZ copy. Parameter edits, cancel or source changes expire the copy.
- Interface matching starts from the Open menu in the existing modal shell.
  Distinguish rigid substrate and film-only strain; present both principal
  strains, actual areas, rotation and integer matrices. Keep the visible native candidate list
  selector, nuclear contact gap and exterior padding separate. Search,
  prepare and download are distinct actions. The UI and calculation each
  load their own Rust/WASM lane only on explicit use. Changing input or
  closing/canceling ends the Worker and invalidates its results.
- Image export belongs beside the view tools. Keep the existing popover,
  explicit preparation and separate download. Preserve the view and the
  same scientific layers, and show captured dimensions before saving.
  Size options reflect the submitted drawable (including DPR), the current
  sample mode and device/budget limits. Smaller exact-aspect alternatives
  are explicit, not a silent quality change. Show captured atom coverage for
  partial or sampled views, not a count obtained from a later scene.
