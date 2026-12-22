# Crystal interface: bounded search and derived-copy acceptance

## Scientific scope

The interface workflow accepts two ordered local ExtXYZ slabs with explicit
PBC T T F. It projects the first two lattice vectors into a proper
right-handed surface frame. Only the film undergoes a coherent in-plane
affine deformation. Both source slabs remain immutable; neither energy
relaxation, an optimal atomic registry search, arbitrary twist angles nor
chemical/energetic stability is claimed. A user chooses a candidate, nuclear
plane contact distance and exterior padding, then separately prepares and
downloads a new structure. Normal coordinates within each source are
preserved. The output normal is explicitly nonperiodic.

Enumerate all two-dimensional HNF sublattices up to determinant 16 (220
at that cap), Gauss-reduce each via an exact integer unimodular
transformation, and consider 20 proper relative correspondences with
coefficients −1, 0, 1 in the reduced bases. Maximum 968,000 combinations
before the area/site-count pruning; capped at 16 returned matches. This
bounded method is not a proof of global optimality for arbitrary supercell
or twist. Rank by maximum absolute engineering principal strain, treating
differences below the 1e-10 numerical ranking resolution as ties, then
area and absolute rotation. Reject out-of-budget matches before ranking.
The strain principal values are the singular stretches of the actual
film→substrate map minus one; they are not just edge length or area
differences. Rotation is the proper polar rotation relative to the two
surface frames. A reflected or ill-conditioned basis is rejected.

The explicit asymmetric motif acceptance includes substrate I and film
F=[[1,1/3],[0,1]] (row notation). Equal area direct comparison has approximately
+18.046042% and −15.287291% principal strain. No zero-strain candidate exists
through determinant 2; determinant 3 gives an exact match using
H_f=[[1,-1],[0,3]], H_s=diag(1,3). Reexpress film with U=[[1,0],[1,1]],
H'_f=[[1,-1],[-1,4]]; test identical labelled Cartesian motif geometry in the
common cell, not literal integer transform entries. The builder enumerates
distinct cosets with adjugate(T)*v mod det(T), preserving every source row
and integer translation. The 12-site control has two unequal atom planes
per input, exact 2.5 Å separation and total 15.5 Å box height with exterior
padding 10 Å. A second anisotropic case confirms only film coordinates
are strained, normal distances remain unchanged, and the original files
are unchanged. No matching/placement based on a view snapshot.

## Supported data

Per input: 100,000 sites / 32 MiB, explicit lattice and PBC T T F. Recognize
the source slab generator's CIF type, oxidation, source IDs and bulk
translation columns and simple ordered elemental ExtXYZ. Reject unsupported
properties/metadata, invalid PBC, inconsistent CIF type/oxidation state,
exact coincident periodic sites and mixed known/unknown oxidation states.
No claim of tolerance-based collision detection or interface relaxation.
Provide all-known oxidation values or omit them consistently. The output
is capped at 100,000 sites/32 MiB, with new unique IDs, source side, source
row, optional original ID (exact decimal text `source_id_decimal:S:1`
and explicit `source_has_id:L:1`), bulk provenance (explicit presence flag),
and interface translations. Integer match matrices (column-major), actual
principal strains, relative rotation, gap and exterior padding are
derivation-time metadata. Opening the derived file is read-only with
respect to both inputs.

## Browser and performance acceptance

Two independent lazy Rust/WASM lanes: a controller only fetched on
**晶体界面匹配** in the Open menu; the computation Worker only instantiated
on **搜索匹配**. Slab source arrays and candidates stay inside the Worker;
the viewer receives only a selected report and an independent download
Blob. The Worker reuses parsed input after search parameter changes,
invalidates candidates by input revision + search/request ID; changing
files, cancel and modal close terminate the Worker. No backend.

M5 native headless Chrome 159.0.8154.113, Apple metal-3, fallback false:
155 Rust tests passed, 4 ignored, including 8 interface tests.
`ATOM3D_INTERFACE_WORKER=1`: real browser Worker computes determinant-2
no result / determinant-3 match; actual ExtXYZ Worker reopens all 12 rows
and exact metadata/IDs/chemistry. Invalid PBC and stale candidate/input
versions rejected. On the small skew-cell fixture, cap 16 and strain
25% evaluated 634,900 candidate correspondences in 28.9 ms request-to-reply
(one observed run; not a GPU measurement, not an end-to-end large-file time).
`ATOM3D_INTERFACE_UI=1`: lazy initialization, local file selectors,
no-result retry without reparsing, visible native listbox keyboard
selection, invalid gap focus, actual named ExtXYZ download and browser
reopen, original scene/source unchanged, cancel and retry. Also pass
`ATOM3D_INTERFACE_NARROW=1` at 390px with no modal horizontal overflow;
desktop and narrow screenshots inspected. Previous standard-cell and
slab UI/Worker smoke tests also passed. Strict static frontend audit
reported no findings.

Gzip WASM bytes: viewer 214,094 (<220,000), ordinary structure 193,110,
separate interface solver 83,492, separate controller 54,835. Neither
interface lane requested at first screen. No tag, deployment or release
triggered.

## External ExtXYZ reader: original signed-64 provenance IDs

The output's newly assigned `id:I:1` is bounded to 100,000. The opaque
original ID is different: `source_id_decimal:S:1` stores its canonical
signed decimal string, with `source_has_id:L:1` false and placeholder
`0` only for a missing original ID. The value never passes through
a JavaScript Number, and the new atom IDs and coordinates are unchanged.

The older development schema used `source_id:I:1`. Actual prior Rust
output containing original ID 2147483648 fails ASE 3.26.0 with NumPy
2.5.5: its ExtXYZ integer column is int32, even when the new ID is
small. The changed native five-site fixture reopens in the actual
atom-3d stream reader and ASE, preserving exact signed decimal IDs
2147483648, 9007199254740993, −9223372036854775808, 17 and the absent ID
flag. The independent ASE check compares all coordinates, cell, flags,
new integer IDs, source rows and chemistry, including the 2.5 Å gap.
See `benchmarks/check_interface_ase.py` for reproducible commands.
This checks the targeted original-ID portability issue; arbitrary other
wide numeric provenance fields and all external readers are not certified.

Cloud Linux Rust 1.85.1 full suite: 163 passed, four ignored; integrated
default entry gzip 218,556 bytes (<220,000). Chrome for Testing
159.0.8154.112 headless SwiftShader executed the actual Interface UI
download and the structure Worker reopen. The 12-site skew interface
download was independently reopened by ASE 3.26.0 / NumPy 2.5.5.
Both original source IDs above int32/JS precision and the missing-ID
flags, all output atom IDs, coordinates, chemistry, cell and PBC matched.
No M5 GPU performance claim or production deployment from this check.
