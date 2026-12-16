# myecs: pull-based deployment

Tag a commit that contains the Rust viewer and its release workflow. GitHub Actions tests and builds the viewer, and publishes atom-3d-site.zip and its SHA-256 manifest as Release assets. A source-branch push builds and tests but does not publish a release.

The VPS runs pull_release.py under its deployment account. It polls public GitHub Releases, verifies the archive and installs it into an immutable version directory. It switches the preview index only after the versioned page, Worker and WASM have passed the local HTTPS check. The existing page stays online when building, downloading or health checks fail.

The server has no GitHub or inbound SSH deployment credentials. The existing HTTPS URL is unchanged. Keep old version directories while tabs may still refer to them; manage disk retention separately. Do not move an existing tag. To deploy an older version again, make a new tag on the desired source commit.
