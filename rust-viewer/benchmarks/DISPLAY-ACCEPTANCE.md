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

These display checks do not establish chemistry or replica dragging. The
atom editor excludes periodic identities. A periodic-edge geometry oracle uses an orthogonal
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

## Periodic geometry, before chemistry

`periodic_neighbors` operates on pairs of canonical fractional site records,
not drawn GPU slots. The orthogonal 20 Å seam must join one replica's x=19 Å
atom to the next replica's x=21 Å atom, never a same-cell 18 Å chord. An
oblique cell with columns (4,0,0), (20,5,0), (0,0,10) Å needs shift
(-2,0,0) for the pair (0,0,0) / (.30,.35,0); the Cartesian distance is
1.761391495 Å. A fixed 27-image stencil misses it. The half-cell pair at
2 Å in a 4 Å periodic direction has two distinct edge identities (one
without periodicity), and reversing endpoints does not duplicate an edge.

The pair oracle uses inverse-basis row lengths, conservative bounds and a
Cartesian distance check. Both its per-pair cap and shared work budget fail
without a partial pair result. Projection requires both image coordinates
to lie inside the finite display box; no wraparound or boundary stubs are
emitted. It does not materialize a supercell. Tests also compare against a
direct Cartesian search across five skews and all eight PBC masks.

The geometry kernel alone does not assert chemical bonding. The spatial index,
screening rules and visible-slot projection compose the opt-in contact preview.

The sparse broadphase bins the **base sites** at a width derived from the
same reciprocal bounds. It wraps only PBC axes and visits duplicate bins
once on one- and two-bin axes. Site masks do not renumber records. Its output
matches exhaustive pair queries in three bases (two sheared) across all
eight PBC masks. The 32³ distributed-site regression bounds pair queries
to 14 per site on average rather than visiting ~537 million unordered
pairs. This is a work-count assertion, not a frame-time claim. Dense
fixtures must hit explicit trial/output limits, never publish a partial
chemical graph.

The snapshot projector caches outgoing edges per base record and accepts
only replica IDs admitted to the current atom slots. A missing or clipped
endpoint does not fall back to another image; a reordered snapshot changes
slot numbers only. No browser changes are made by these two kernels.

## Opt-in ordered CIF coordination preview

Ordered CIF files may enable the existing bond visibility control to show
periodic **coordination contacts**, with no inferred bond order. The Worker
uses the existing radius threshold and declared same-sign ionic exclusion;
it does not infer oxidation states. Mixed/partial occupancy, modeled
disorder, non-tabulated positive sites, or a file-supplied CIF geometry-bond
category suppress the preview rather than replacing authority. Zero-occupied
unambiguous rows are ignored without renumbering. The topology and refusal
are cached per base geometry; camera and repeat changes only re-project.
A budget or positional refusal leaves the loaded CIF and its atom selection
intact. Finite view outer edges and LOD-missing endpoints are not drawn.

`ATOM3D_CIF_CONTACTS=1` verifies a numeric edge by reading the actual Worker
snapshot: nothing joins the 1×1×1 exterior; a 2×1×1 box draws an 8-byte
indexed contact at x=19.2→20.8 Å, then parameter edit/undo removes/restores
it. A file with declared CIF bonds declines inference rather than inventing
a replacement. Run the feature registry regression with real Si CHGCAR
for explicit SDF, density, unsupported CIF/rollback, and molecular inference.

## Ball-and-stick and space filling

The original ball radius and stick-width behavior remain the default.
Space filling uses neutral-atom display radii (Bondi references tabulated
in [Mantina et al., Table 9](https://doi.org/10.1021/jp8111556)) for H, C,
N, O, F, P, S, Cl, Br and I. Other elements have a disclosed constant
1.80 Å fallback. These are visualization values, not ionic radii, radii
in the chemistry engine, or edited site values. The 50–200% multiplier
continues to affect displayed spheres only. Element colors and a neutral
monochrome palette both preserve geometry and the selected-atom outline.

The 16-byte atom record uses the redundant opaque alpha byte for its
reference radius; the fragment output remains opaque. The submitted
radius function is shared with CPU atom/drag/density hit testing. A fixed
camera snapshot reserves the union of the two styles' visibility extents;
camera/zoom operations may still request a different LOD. Sticks disappear
in space filling but their edge buffer/orders and visibility choice stay
intact. Changing style or palette alone makes no atom or edge writes and
no new Worker view request. The browser smoke `ATOM3D_DISPLAY_STYLES=1`
asserts these invariants and carbon/oxygen hits at a 1.60 Å offset, and
`ATOM3D_STYLE_PIXELS=1` also samples the rendered native canvas. The
density smoke tests style-switch stale replies and clipping of the same
surface ray against the new sphere size.

CIF derived P1 preflight refuses files with declared bond geometry instead
of silently dropping an unsupported category during relabeling. The
periodic-contact smoke verifies no prepared download for that case and
actual download/reopen for a no-category control.
