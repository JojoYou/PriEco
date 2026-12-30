#!/bin/sh
set -e

RUNTIME="$PWD/runtime"

mounts() {
    echo "-v $RUNTIME:/app/runtime:z"
    for dir in $(grep -oE '"[a-z]+_path": *"/[^"]*"' "$RUNTIME/config/settings.conf" | cut -d'"' -f4) \
               /tmp/res_imp /mnt/hdd/imp_blob; do
        [ -d "$dir" ] && echo "-v $dir:$dir:z"
        [ -d "${dir%/}2" ] && echo "-v ${dir%/}2:${dir%/}2:z"
    done
    [ -f backend/.env ] && echo "-v $PWD/backend/.env:/app/backend/.env:ro,z"
}

start() {
    name=$1
    shift
    podman run -d --name "$name" --network host --restart=always \
        --userns=keep-id:uid=1001,gid=1001 \
        --read-only --cap-drop=all --security-opt=no-new-privileges \
        --memory 8g --ulimit nofile=65535 --tmpfs /tmp \
        --device nvidia.com/gpu=all $(mounts) "$@" prieco:new
}

rm -f "$RUNTIME/handover_warm.txt" "$RUNTIME/handover_go.txt"

if ! podman container exists prieco; then
    start prieco
    podman tag prieco:new prieco:live
    echo "✓ Started"
    exit 0
fi

podman rm -f prieco-next >/dev/null 2>&1 || true
free=$(nvidia-smi --query-gpu=memory.free --format=csv,noheader,nounits | head -1)
gpu=early
[ "${free:-0}" -lt 2048 ] && gpu=late
start prieco-next -e PRIECO_HANDOVER=1 -e PRIECO_HANDOVER_GPU=$gpu
echo "⏳ New version is loading, old one keeps serving"

waited=0
until [ -f "$RUNTIME/handover_warm.txt" ]; do
    if [ "$(podman inspect -f '{{.State.Running}}' prieco-next)" != true ] || [ $waited -ge 600 ]; then
        echo "✗ New version failed to load, old one keeps serving"
        podman logs --tail 50 prieco-next
        podman rm -f prieco-next
        exit 1
    fi
    waited=$((waited + 1))
    sleep 1
done

echo "🔁 Old version finishes background work"
touch "$RUNTIME/stop.txt"
sleep 15

echo "🔁 Swapping"
podman stop -t 60 prieco
rm -f "$RUNTIME/stop.txt"
touch "$RUNTIME/handover_go.txt"
podman rm prieco
podman rename prieco-next prieco
podman tag prieco:live prieco:previous
podman tag prieco:new prieco:live
podman image prune -f --filter until=1h >/dev/null || true
echo "✓ Swapped, follow it with: make podman-logs"
