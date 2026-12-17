#!/bin/sh
# Used only on the serving host after pulling this exact repo revision.
set -eu
[ "$#" -eq 1 ] || { echo "usage: $0 ABSOLUTE_SAMPLE_DIRECTORY" >&2; exit 2; }
case "$1" in /*) ;; *) echo "expected an absolute path" >&2; exit 2;; esac
dest=$1
src=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
parent=$(dirname -- "$dest")
mkdir -p "$parent"
if [ -d "$dest" ]; then
  (cd "$dest" && sha256sum -c SHA256SUMS)
  exit
fi
work=$(mktemp -d "$parent/.sample-stage.XXXXXXXX")
trap 'rm -rf "$work"' EXIT HUP INT TERM
mkdir "$work/assets" "$work/cam"
tu='https://tore.tuhh.de/dspace-cris-server/api/core/bitstreams/1143bccd-1f29-447d-ae5f-6b52e1fbac08/content'
cam='https://api.repository.cam.ac.uk/server/api/core/bitstreams/41e233e0-5329-48bd-bc64-b832cdc5541c/content'
curl -fsSL --connect-timeout 10 --max-time 180 --max-filesize 80000000 --retry 2 "$tu" -o "$work/au.zip" &
pid_au=$!
curl -fsSL --connect-timeout 10 --max-time 180 --max-filesize 80000000 --retry 2 "$cam" -o "$work/cam.zip" &
pid_cam=$!
python3 "$src/generate_xyz.py" "$work/assets/ten-million.xyz" &
pid_synthetic=$!
wait "$pid_au"
python3 "$src/convert_tuhh_gold.py" "$work/au.zip" "$work/assets/au-11222395.xyz" &
pid_convert_au=$!
wait "$pid_cam"
python3 "$src/prepare_cambridge_gst.py" "$work/cam.zip" "$work/cam"
mv "$work/cam/glassGAP7K-no-quippy-prefix.extxyz" "$work/assets/"
wait "$pid_synthetic"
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
mv -T -n "$work/assets" "$dest"
(cd "$dest" && sha256sum -c SHA256SUMS)
