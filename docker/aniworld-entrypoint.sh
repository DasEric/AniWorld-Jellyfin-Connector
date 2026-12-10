#!/bin/sh
# AniWorld Requests: serves Fliks' web client from a writable copy whose index.html loads
# aniworld-loader.js, then starts Fliks exactly like its image does.
set -eu

SOURCE="${ANIWORLD_CLIENT_SOURCE:-/app/client}"
TARGET="${ANIWORLD_CLIENT_TARGET:-/tmp/aniworld-client}"
LOADER="${ANIWORLD_LOADER:-/aniworld/aniworld-loader.js}"

if [ -f "$SOURCE/index.html" ] && [ -f "$LOADER" ]; then
  rm -rf "$TARGET"
  mkdir -p "$TARGET"
  cp -a "$SOURCE/." "$TARGET/"
  cp "$LOADER" "$TARGET/aniworld-loader.js"
  # Precompressed copies would be served instead of the patched page.
  rm -f "$TARGET/index.html.br" "$TARGET/index.html.gz"
  if ! grep -q 'aniworld-loader.js' "$TARGET/index.html"; then
    sed -i 's#</head>#<script src="aniworld-loader.js" defer></script></head>#' "$TARGET/index.html"
  fi
  export SERVE_STATIC_PATH="$TARGET"
  echo "[aniworld] request page loader installed into $TARGET"
else
  echo "[aniworld] $SOURCE/index.html or $LOADER missing, Fliks starts unchanged" >&2
fi

if [ "$#" -gt 0 ]; then
  exec "$@"
fi
exec sh -c 'exec fliks-engine --supervise --upstream http://127.0.0.1:4849 --public-listen 0.0.0.0:${PORT:-4848} -- fliks-server'
