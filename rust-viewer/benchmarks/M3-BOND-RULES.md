# M3: molecular connectivity and crystal contacts

Turn on **显示推断键** and select **自动**, **分子**, or **晶体**.
Automatic selects molecular mode when the input has no evidence of a crystal,
and crystal mode for the built-in/replicated crystal, explicit periodic flags,
or an unqualified lattice. Explicitly nonperiodic PBC flags select molecular.
The two modes answer different questions.

- **Molecular:** Rust/WASM finds candidates in nearby cells using
  [covalent radii](https://doi.org/10.1039/B801115J). It ranks candidates by
  normalized separation and applies neighbor ceilings at both endpoints.
  For example H has one, neutral C four, N three, O two. Supported
  hypervalent geometries such as PF₅ and SF₆ are not capped at four.
  ExtXYZ can explicitly supply `formal_charge:I:1` for supported charged
  states such as ammonium. Partial `charge` is never treated as formal charge.
  Without that field, the supported rules use neutral assumptions.
  Arbitrary metal, radical, and unknown charged states are not assigned a
  fabricated molecular valence. For frames up to 24,576 atoms the Worker
  caches a full-frame molecular graph and projects it into each view; a
  hidden stronger edge cannot be replaced by a weaker visible contact
  solely because the camera moved. Larger structures keep a bounded sampled
  preview instead of claiming a global molecular graph.
- **Crystals:** display distance-based nearby contacts without organic
  valence limits. Five/six-fold metal coordination is possible; these
  lines do not assert covalent bonds or a nearest-neighbor coordination
  polyhedron. The viewer does not yet wrap periodic boundaries or run a
  method such as CrystalNN.

Reference behavior: [Open Babel separates connectivity and bond-order
perception](https://openbabel.org/api/3.0/classOpenBabel_1_1OBMol.shtml);
[RDKit documents allowed valence states](https://www.rdkit.org/docs/RDKit_Book.html#valence-calculation-and-allowed-valences)
and [uses charge during XYZ bond-order assignment](https://www.rdkit.org/docs/source/rdkit.Chem.rdDetermineBonds.html).
This is a documented **connectivity** subset, not a port of either toolkit.
The view does not claim single/double/triple order, aromaticity, formal
charge inference or stereochemistry. XYZ point positions and element
symbols alone cannot uniquely specify all of those; a structure with
explicit topology is the source of truth when order matters.

Run `ATOM3D_BONDS=1 ATOM3D_TRAJECTORY=1 ATOM3D_EXTXYZ=1 node benchmarks/smoke_chrome.mjs /path/to/chrome`
after building. The test covers carbon with five competing contacts, explicit
N⁺ versus neutral N, water, switching profile, preserving stronger contacts
off-screen, stale snapshots, and a 24,576-atom stress fixture. Native tests
also cover PF₅, SF₆ and five-fold Fe contacts.

For ionically annotated structures, crystal mode now excludes two sites
with the same known nonzero oxidation sign. The built-in LiFePO₄ has
explicit oxidation states; ExtXYZ can provide `oxidation_state:I:1`.
Unknown/zero states fall back to distance, and oxidation state is not
molecular formal charge. This is motivated by
[pymatgen CrystalNN's optional cation/anion filter](https://pymatgen.org/pymatgen.core.html#pymatgen.core.local_env.CrystalNN),
not a full CrystalNN implementation. The browser also checks that the
built-in sample does not report Li–P or Fe–P contacts and that a signed
oxide submitted as a local ExtXYZ file applies that same rule.
