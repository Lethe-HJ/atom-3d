# File bond order and static regression catalogue

The local single-structure chooser accepts the first record of V2000
MOL/SDF. The [BIOVIA CTfile specification](https://www.3ds.com/assets/invest/2026-01/biovia_chemistry_2026_ctfile_formats.pdf)
gives the one-based endpoint columns and bond type codes 1–4.
File bonds are authoritative, even if the bond table is empty. Rendering
uses one, two or three parallel lanes, or solid plus dashed for aromatic
order 4. The prototype does not read V3000/CIF/SMILES or additional SDF records.
For bondless XYZ/ExtXYZ, only sufficiently clear geometry upgrades an
inferred edge to a double. Ambiguous rings, charged components and partial
LOD samples stay untyped. This is not a general bond-order assignment engine.

The drop-down loads files from the same origin on demand. Small controls are
co-located with the preview bundle. Big benchmark files are served from
`/atom-3d/sample-data/v1/`, downloaded/generated on the serving host by
`prepare_static_assets.sh` after it retrieves pinned code from GitHub.
The individual public input files are not sent through the Mac. See
`web/samples/ATTRIBUTION.md` and the SHA256SUMS file for licensing and integrity.
The archive/publisher originals are linked from the notices; derived files
are explicitly labeled. The invalid tests are regression-only, not examples.
No user input is uploaded; regular file selection bypasses all HTTP fetches.
Large single-frame samples stream with Content-Length; a remote trajectory
first downloads one immutable Blob to allow exact seeks.

```sh
./build.sh
ATOM3D_SAMPLES=1 ATOM3D_BONDS=1 ATOM3D_TRAJECTORY=1 ATOM3D_EXTXYZ=1 \
 node benchmarks/smoke_chrome.mjs /path/to/chrome
```

`ATOM3D_VERIFY_BIG=1` additionally checks public size/Range responses. Set
`ATOM3D_TEST_URL` to the deployed preview to test real Nginx endpoints.
