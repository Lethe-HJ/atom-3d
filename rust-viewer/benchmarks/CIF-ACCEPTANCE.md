# CIF 1.1 import acceptance

This branch first adds the bounded Rust tokenizer and fixtures; it does **not**
yet make CIF available in the browser. The display/worker path is unchanged.
Use the [IUCr CIF 1.1 syntax](https://www.iucr.org/what-we-do/digital-standards/cif/cif1/file-syntax).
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
