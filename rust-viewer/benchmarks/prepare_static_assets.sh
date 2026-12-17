#!/bin/sh
# Used only on the serving host after pulling this exact repo revision.
set -eu
[ "$#" -eq 1 ] || { echo "usage: $0 ABSOLUTE_SAMPLE_DIRECTORY" >&2; exit 2; }
case "$1" in /*) ;; *) echo "expected an absolute path" >&2; exit 2;; esac
dest=$1
src=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
parent=$(dirname -- "$dest")
mkdir -p "$parent"
if [ -s "$dest/SHA256SUMS" ] && (cd "$dest" && sha256sum -c SHA256SUMS); then exit; fi
work=$(mktemp -d "$parent/.sample-stage.XXXXXXXX")
trap 'rm -rf "$work"' EXIT HUP INT TERM
mkdir "$work/assets" "$work/cam"
if [ -n "${ATOM3D_AU_ZIP:-}" ] && [ -n "${ATOM3D_CAMBRIDGE_ZIP:-}" ]; then
  ln -s "$ATOM3D_AU_ZIP" "$work/au.zip"
  ln -s "$ATOM3D_CAMBRIDGE_ZIP" "$work/cam.zip"
else
  python3 "$src/fetch_sample_archive.py" au "$work/au.zip" &
  pid_au=$!
  python3 "$src/fetch_sample_archive.py" cambridge "$work/cam.zip" &
  pid_cam=$!
fi
if [ -f "$dest/ten-million.xyz" ]; then
  ln "$dest/ten-million.xyz" "$work/assets/ten-million.xyz"
else
  python3 "$src/generate_xyz.py" "$work/assets/ten-million.xyz" &
  pid_synthetic=$!
fi
if [ -n "${pid_au:-}" ]; then wait "$pid_au"; fi
python3 "$src/convert_tuhh_gold.py" "$work/au.zip" "$work/assets/au-11222395.xyz" &
pid_convert_au=$!
if [ -n "${pid_cam:-}" ]; then wait "$pid_cam"; fi
python3 "$src/prepare_cambridge_gst.py" "$work/cam.zip" "$work/cam"
mv "$work/cam/glassGAP7K-no-quippy-prefix.extxyz" "$work/assets/"
if [ -n "${pid_synthetic:-}" ]; then wait "$pid_synthetic"; fi
wait "$pid_convert_au"
cat > "$work/assets/SHA256SUMS" <<'SUMS'
953f02d6e07aa3857ca6397da55e05e3c8d3ef34f437769a751a8c85ef9efbe9  ten-million.xyz
c77ab5e122a20e1a307e41b23313258ffd8f74eb0fb580085529b0efc85c294f  au-11222395.xyz
8e98bac254c52ec9d939594490a5a29629c6818dd21a5bef0e836d3406cba638  glassGAP7K-no-quippy-prefix.extxyz
SUMS
cp "$src/../web/samples/ATTRIBUTION.md" "$work/assets/"
cp "$src/../web/samples/LICENSE-MIT.txt" "$work/assets/"
(cd "$work/assets" && sha256sum -c SHA256SUMS)
find "$work/assets" -type f -exec chmod 644 {} +
chmod 755 "$work/assets"
mkdir -p "$dest"
for file in ten-million.xyz au-11222395.xyz glassGAP7K-no-quippy-prefix.extxyz ATTRIBUTION.md LICENSE-MIT.txt SHA256SUMS; do
  mv -T "$work/assets/$file" "$dest/$file"
done
(cd "$dest" && sha256sum -c SHA256SUMS)
