#!/usr/bin/env bash
# Run a XEX in Xenia Canary on a private virtual X display, so nothing appears
# on the desktop. Takes screenshots and keeps the log.
#
# Usage: tools/run-xenia.sh <xex> <out-dir> [step...] [-- xenia args]
#
# A step is a number of seconds after the start, to take a screenshot then, or
# @seconds:key,key,... to press keys then. The keys are a controller: arrows
# are the d-pad, a b x y the buttons, s is Start, q and e the bumpers.
#
# Environment:
#   XENIA_GPU=lvp|nvidia  Vulkan driver (default lvp, the CPU driver)
set -u

here=$(cd -- "$(dirname -- "$0")" && pwd)
xex=$(realpath -- "${1:?usage: run-xenia.sh <xex> <out-dir> [seconds...]}")
out=${2:?usage: run-xenia.sh <xex> <out-dir> [seconds...]}
shift 2
shots=()
extra=()
while [ $# -gt 0 ]; do
    if [ "$1" = -- ]; then shift; extra=("$@"); break; fi
    shots+=("$1")
    shift
done
[ ${#shots[@]} -eq 0 ] && shots=(15)

mkdir -p "$out" "$here/xenia/home"
out=$(realpath -- "$out")

display=:97
# The sticks and triggers default to keys used here for buttons: move them away.
unused=()
for stick in left right; do
    for way in up down left right; do unused+=("--keybind_${stick}_thumb_$way=0x87"); done
done
unused+=(--keybind_left_trigger=0x87 --keybind_right_trigger=0x87)
"$here/xvfb/root/usr/bin/Xvfb" $display -screen 0 1280x720x24 -nolisten tcp >"$out/xvfb.log" 2>&1 &
xvfb=$!
app=
cleanup() {
    [ -n "$app" ] && kill -- -"$app" 2>/dev/null
    sleep 1
    [ -n "$app" ] && kill -KILL -- -"$app" 2>/dev/null
    kill "$xvfb" 2>/dev/null
    wait 2>/dev/null
}
trap cleanup EXIT
sleep 1

icd=/usr/share/vulkan/icd.d/${XENIA_GPU:-lvp}_icd.x86_64.json
# setsid gives Xenia its own process group, so cleanup stops only what we started.
env -u WAYLAND_DISPLAY DISPLAY=$display GDK_BACKEND=x11 SDL_VIDEODRIVER=x11 \
    HOME="$here/xenia/home" XDG_DATA_HOME="$here/xenia/home/share" \
    XDG_CONFIG_HOME="$here/xenia/home/config" XDG_CACHE_HOME="$here/xenia/home/cache" \
    VK_ICD_FILENAMES="$icd" VK_DRIVER_FILES="$icd" \
    setsid "$here/xenia/squashfs-root/AppRun" \
    --gpu=vulkan --apu=nop --log_file=stdout --discord=false \
    --fullscreen=true --hid=keyboard --keyboard_mode=1 \
    --keybind_dpad_up=0x26 --keybind_dpad_down=0x28 --keybind_dpad_left=0x25 --keybind_dpad_right=0x27 \
    --keybind_a=A --keybind_b=B --keybind_x=X --keybind_y=Y --keybind_start=S \
    --keybind_left_shoulder=Q --keybind_right_shoulder=E --allow_game_relative_writes=true \
    "${unused[@]}" "${extra[@]}" "$xex" > >(python3 -I "$here/timestamp.py" >"$out/xenia.log") 2>&1 &
app=$!

elapsed=0
for step in "${shots[@]}"; do
    at=${step#@}
    at=${at%%:*}
    sleep $((at > elapsed ? at - elapsed : 0))
    elapsed=$((at > elapsed ? at : elapsed))
    if [ "${step#@}" != "$step" ]; then
        IFS=, read -r -a keys <<<"${step#*:}"
        started=$SECONDS
        python3 -I "$here/xkeys.py" $display "${keys[@]}"
        elapsed=$((elapsed + SECONDS - started))
        continue
    fi
    DISPLAY=$display import -window root "$out/shot-$at.png" 2>>"$out/xvfb.log"
    kill -0 "$app" 2>/dev/null || { echo "xenia exited before ${at}s"; break; }
done
echo "screenshots and log in $out"
