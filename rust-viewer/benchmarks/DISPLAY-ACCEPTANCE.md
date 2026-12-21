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
