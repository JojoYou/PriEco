#!/bin/sh
set -e

PORT=${DEV_PORT:-8485}
RUNTIME="$PWD/runtime"
SETTINGS="$RUNTIME/config/settings.conf"
CONFIG="$RUNTIME/dev/config"

[ -f "$SETTINGS" ] || { echo "✗ $SETTINGS is missing"; exit 1; }

path() {
    grep -oE "\"$1\": *\"[^\"]*\"" "$SETTINGS" | cut -d'"' -f4
}

podman rm -f prieco-dev >/dev/null 2>&1 || true

free=$(nvidia-smi --query-gpu=memory.free --format=csv,noheader,nounits | head -1)
[ "${free:-0}" -ge 2048 ] || { echo "✗ Only ${free:-0} MB of GPU memory is free, 2048 is needed"; exit 1; }

mkdir -p "$CONFIG/iroh"
cat > "$CONFIG/settings.conf" <<JSON
{
  "ip": "127.0.0.1",
  "port": $PORT,
  "tantivy_path": "$(path tantivy_path)",
  "meta_path": "$(path meta_path)",
  "vector_path": "$(path vector_path)",
  "blob_path": "$(path blob_path)",
  "worker_concurrent": 0,
  "enable_blob_storage": false,
  "enable_db_inserter": false,
  "enable_pagerank": false,
  "enable_mini_crawler": false,
  "enable_index_updater": false,
  "enable_web_server": true
}
JSON

set -- -v "$RUNTIME:/app/runtime:O" -v "$CONFIG:/app/runtime/config:z"
for key in tantivy_path meta_path vector_path blob_path; do
    dir=$(path $key)
    case "$dir" in
        /*) set -- "$@" -v "$dir:$dir:O" ;;
    esac
done
[ -f backend/.env ] && set -- "$@" -v "$PWD/backend/.env:/app/backend/.env:ro,z"

echo "🧪 http://127.0.0.1:$PORT, stop with Ctrl+C"
exec podman run --rm -it --name prieco-dev --network host \
    --userns=keep-id:uid=1001,gid=1001 \
    --read-only --cap-drop=all --security-opt=no-new-privileges \
    --memory 6g --ulimit nofile=65535 --tmpfs /tmp \
    --device nvidia.com/gpu=all "$@" prieco:new
