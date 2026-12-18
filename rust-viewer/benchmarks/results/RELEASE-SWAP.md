# Single-live deployment: module request overlap

This is an offline, deterministic rehearsal, **not** a production incident or
an estimate of the chance of encountering a request overlap. A is the exact
official v0.1.0 archive (SHA-256
`65e50858ea78a79c36f2d9a263d9ac1549028262d2fc1881a76d6efde8b57277`);
B starts from `23932e0851f60640eb0938925bca3d4dbec3c8a2`. Tested in
Cloud Chromium headless using SwiftShader and an ordinary cache, on a loopback
server with ETag revalidation. The density sample has SHA-256
`9591e79afab3bac0e9d10b18b19890baf733e4ebd428fd5bfec8c7e0d9e2c427`.

```sh
node benchmarks/smoke_release_swap.mjs "$CHROME" "$V010_DIST" "$CANDIDATE_DIST" "$SI_CHGCAR" fixed-missing
node benchmarks/smoke_release_swap.mjs "$CHROME" "$V010_DIST" "$CANDIDATE_DIST" "$SI_CHGCAR" clean
```

- **clean:** A has an edited local XYZ. The server switches to B before the
  first density Worker request. The old editor can undo, redo and export before
  changing structures. An entirely B density Worker works from the existing A
  page. A freshly navigated B page can edit XYZ and load density.
- **race:** serves the still-in-flight A density Worker, then switches all
  subsequent requests to B. B's UI glue no longer exports A's `DensityVolume`.
  Chrome dispatches a plain Worker `Event`, not an `ErrorEvent`. The old shell
  stays in “reading” and its previous editor is unavailable. The synthetic edit
  was unsaved immediately before the test accepted the existing replace
  confirmation. A freshly navigated B page works. Test-only route ordering,
  not Nginx configuration, deliberately exposes this boundary.
- **candidate-missing** (on B before this fix): responding 404 for the lazy
  density glue causes the same plain event and leaves the editor unavailable.
- **fixed-missing:** the same fault reaches normal error handling and restores
  the active editable document. The test confirms a save-first hint, actual
  undo/redo and byte-identical exported XYZ, then checks a fresh successful
  import after removing the fault. No automatic refresh.

The callback fix does not retrofit the old v0.1.0 tab or make stable URLs
generation-consistent. Before promotion, test an A-to-B policy explicitly.
For future releases, prefer one live asset namespace per build, from HTML
preloads through all optional Worker imports and WASM, with no fallback from
an expired namespace to bytes from a different build. Keep sample assets
independent, and never replace an already-open dirty document automatically.
Standalone module error recovery adds no startup fetch. This rehearsal does
not resolve the separate M5 large-file performance gate.
