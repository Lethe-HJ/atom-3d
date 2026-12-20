# CIF 1.1 import acceptance

This branch adds read-only CIF 1.1 import in the structure Worker, with
the existing renderer, selection and lattice panel. Use the [IUCr CIF 1.1 syntax](https://www.iucr.org/what-we-do/digital-standards/cif/cif1/file-syntax).
Reuse the existing browser's file-stream transport, not the XYZ line grammar.
The tokenizer handles ASCII and intentionally discards semicolon text bodies.
That is a preview policy, not a promise of lossless CIF round trips.

| Fixture | Acceptance |
| --- | --- |
| `tests/fixtures/cif-stream-crlf.cif` | Same lexical tokens at every byte split and byte-at-a-time; data and loop keywords inside text are inert; apostrophe and hash in quotes are preserved. At the structural stage, read two atoms from a six-column loop with a row spanning lines. |
| Same fixture without the final occupancy token | Reject the incomplete loop, including at EOF. Retain the previous committed scene. |
| Same fixture without the closing text delimiter | Reject the lexical error. Retain the previous committed scene. |
| `tests/fixtures/cif-shifted-inversion.cif` | Explicit shifted inversion fixes the single site at fractional (0.25,0,0); substituting the conventional inversion would incorrectly create another site at (0.75,0,0). |
| [COD/Gemmi 4003024](https://github.com/project-gemmi/gemmi/blob/master/tests/4003024.cif#L1053-L1073), COD revision 220443 | 48 listed operations; Cs 1, Cl 3, Sn 1, In 1 expanded species records at 5 distinct positions. Preserve coincident Sn 0.9 and In 0.0672 without normalization; Cl site-symmetry order 16 yields multiplicity 3. Don't infer a microscopic disorder arrangement. |
| COD quartz 1011172 | Check SiO₂, Z=3, special-position deduplication and exact source-site mapping. Validate independently before marking supported. |

Do not publish a partially parsed scene. Staging can report progress, but
structure and selection replace the prior committed document only after
successful EOF, scientific checks and a valid render snapshot.

## Run

```sh
cargo test --locked --test cif
ATOM3D_CIF_SN_IN=/path/to/4003024.cif ATOM3D_CIF_QUARTZ=/path/to/1011172.cif \
  cargo test --locked --test cif -- --ignored
ATOM3D_CIF=1 ATOM3D_CIF_SN_IN=/path/to/4003024.cif ATOM3D_CIF_QUARTZ=/path/to/1011172.cif \
  node benchmarks/smoke_chrome.mjs "/path/to/headless-chrome"
```

Public acceptance file SHA-256:
- 4003024, revision 220443: `4d275080e6064c946f08d19b0f1fa21c630a82e4c8907f65ba6aed0097aaeb3b`
- 1011172, revision 130149: `6eefcfba00c5cfe57099af00a9c525e114f796a170ed420b59e1760f4a1d7e3f`

Quartz has Si typed as Si4+ and a special position written with rounded 0.3333.
Preserve that source value and type label; require the file's multiplicity to
agree with the deduplicated count, and disclose when the wider tolerance was
needed. A separate synthetic screw test checks mixed coordinate axes, rational
translations and loop closure. The incomplete body-centered control catches
valid-looking primitive-only operations in an I-centered declared cell.
