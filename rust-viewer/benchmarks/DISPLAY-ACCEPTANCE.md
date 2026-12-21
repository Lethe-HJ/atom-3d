# Stage 3: scaled atom symbols

The Display inspector's atom size is a local view preference (50–200%, 100%
default), not an element radius, coordinate edit or new bond interpretation.
The WebGPU sprite and submitted CPU hit test share the scaled radius. Drag
hit-testing uses the submitted geometry; changing size cancels any stale
drag or density click. Worker view bounds include the new radius, with the
existing snapshot budget. Keep the same 16-byte instance layout, bond stroke
and multiple-bond lane spacing, and independent density opacity.

Browser regression (`ATOM3D_ATOM_SIZE=1`) starts with a single atom and
inspects the camera uniform actually submitted. A click beyond the original
sphere but within its doubled display contour picks the same source atom
at 200%, and misses again at 50%. The bond radius uniform and source file are
unchanged. Run existing drag, feature-registry and density surface-pick smoke
as separate sessions. This test does not assert an FPS improvement or imply
a physical van der Waals display mode.

The same-session `ATOM3D_SURFACE_PICK=1` regression checks a fixed ray at
the atom rim: the surface behind it is visible at 50% and blocked at 200%.
It holds a valid ray reply across the size change and verifies it is rejected.
A front surface stays pickable at 200%, and the default atom mode still picks
the enlarged atom without issuing a surface ray.

These checks do not yet establish CIF bonding or periodic replica dragging.
CIF does not request inferred bonds, and the current editor excludes periodic
identities. A later periodic-edge geometry oracle should use an orthogonal
20 Å base cell, fractional x coordinates 0.05 and 0.95, and 2×1×1 repeats:
the interior cross-image edge connects x=19 to x=21 (2 Å), never an 18 Å
within-image chord. Keep chemistry eligibility separate from that geometry
test, including refusal to infer topology from modeled mixed disorder.

## CIF bond availability

Opening or creating a CIF disables the bond display and inference controls
for that document and explains why; it does not advertise a pending bond job
or reuse the previous structure's draw edges. The user's molecular inference
preferences apply again when switching back. A failed replacement restores the
CIF and its restriction together. The registry smoke checks those transitions
in the same browser session as explicit double-bond and density transitions.
This is an availability fix, not periodic bond inference.
