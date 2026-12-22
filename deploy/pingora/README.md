# Pingora-based public frontend migration

Use [Pingap v0.16.0](https://github.com/vicanso/pingap/releases/tag/v0.16.0),
the runnable server built on Cloudflare Pingora, for TLS and static files.
Pingora itself is a Rust library, not an Nginx-compatible executable.
This branch is for preflight and does not change a release or the server.

## Rehearse on loopback

The verified Linux x86_64 GNU/rustls full archive is
`pingap-linux-gnu-x86-rustls-full.tar.gz`, with SHA-256:
`e8dd38201ef573923695d3e0a221d444fa3c2793c76deb6c8c926f9f1303715f`.
Download from the pinned release above, verify the digest before unpacking,
and choose the target ABI only after checking the server architecture/libc.
The rehearsal deliberately does not require root or install a service.

```sh
deploy/pingora/rehearse.sh /path/to/pingap /path/to/dist/pkg/atom3d_bg.wasm
```

The WASM must have its normal adjacent gzip artifact. The script uses a
temporary document root and its own loopback TLS certificate; it never uses
a production domain, private key, hostname or remote directory. It checks
that the compressed payload decodes exactly to the original WASM, correctly
serves its media type and encoding, returns an identity range for a sample,
handles missing files and HEAD, serves the challenge path without directory
listing, switches an in-root release symlink without restart, and sees a
certificate renewal from the running file-backed TLS configuration.

## Verify the GitHub release contract

The single-live puller checks exact response bytes and media types for nine
routes. Pingap's default static response is valid browser JavaScript but
uses `text/javascript`, which the existing puller rejects. The template
explicitly serves app script paths as `application/javascript`; the puller
does not need to change.

With Python 3.11+, OpenSSL and curl on Linux, exercise the read-only
`healthy()` and real `RENAME_EXCHANGE` functions from a trusted copy of the
[pinned puller](https://github.com/Lethe-HJ/atom-3d/blob/d16cbff954f972e83cb49cc6ea5f52da980e5113/deploy/myecs/pull_release.py):

```sh
python3 deploy/pingora/rehearse-release-contract.py /path/to/pingap /path/to/pull_release.py
```

The fixture uses a reserved documentation IP for TLS identity, and curl
connects only to loopback through `--connect-to`. It checks the original,
exchanged, and restored real directories, including a chunked script and
a bounded sample range. It does not run the release fetch or deploy a tag.
On the actual host, repeat the exact check with the installed puller and
existing HTTPS origin against the loopback shadow, then on port 443 after
cutover. Check HTTP redirect, ACME method and hooks, and the route allowlist
separately; this fixture does not cover those production behaviors.

## Before any public cutover

1. Inventory the actual bind addresses, hostnames, redirects, document roots,
   aliases, certificates, renewal method, read permissions, HTTP/2, firewall
   and any other virtual hosts or proxied services. Read only paths and
   configuration needed for the change; never copy private key bytes.
2. Trace the existing GitHub tag deployment on the server: health URL,
   current-generation destination, permissions, post-publish hook, any
   Nginx-specific reload or Docker dependency. Preserve the publication
   trigger, checksums and stable public URLs. Do not generate a tag merely
   to test the migration.
3. Use the actual read-only document root and existing certificate paths in a
   separate Pingap process on loopback high ports. Add the discovered routes,
   including HTTP-to-HTTPS and ACME behavior, rather than assuming the
   template describes the whole host. Keep administration unconfigured.
   The template expects the current release link to resolve **inside** its
   served root and will refuse an outside symlink. Choose a safe document
   boundary or explicit scoped mappings if the real layout differs.
4. Compare shadow and incumbent: root and app routes, real release asset
   hashes, content type, gzip/identity variants, range, redirects,
   404s, cache rules, HTTPS verification and the existing puller's health
   checks. Keep the web process unprivileged where the host permits it,
   granting bounded port access and only the required read access.
5. Save original service settings unchanged. Bind the replacement on 80/443
   only at cutover and run the same health checks immediately. If bind or
   verification fails, stop the replacement and restore the incumbent,
   including the renewal/deployment hooks. Keep Nginx installed and ready
   for rollback until the replacement's live health and next normal publish
   are confirmed.

The template is deliberately not a production service definition. It does
not guess any host's filesystem layout, disable Nginx, modify firewall or
renewal settings, or change how GitHub artifacts reach the server.
