#!/usr/bin/env bash
# Boot (or stop) the lightweight AOSP x86_64 emulator used for box-adb tests.
#
# The emulator runs headless with software rendering (SwiftShader) and no
# audio/camera/sdcard. A cold boot on an Intel Mac is slow, so system_server's
# watchdog is raised to 10x as soon as adbd is up: the default 60 s timeout
# kills system_server before the first boot finishes.
#
# Usage:
#   scripts/box-emulator.sh            # boot and wait until ready
#   scripts/box-emulator.sh stop       # shut the emulator down
#
# Environment:
#   BOX_ADB_AVD        AVD name (default: box-api31)
#   BOX_ADB_AVD_IMAGE  system image (default: system-images;android-31;default;x86_64)
#   BOX_ADB_EMU_PORT   console port (default: 5554)
#   BOX_ADB_EMU_LOG    emulator log file (default: $TMPDIR/box-adb-emulator.log)
set -euo pipefail

sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/usr/local/share/android-commandlinetools}}"
avd="${BOX_ADB_AVD:-box-api31}"
image="${BOX_ADB_AVD_IMAGE:-system-images;android-31;default;x86_64}"
port="${BOX_ADB_EMU_PORT:-5554}"
serial="emulator-$port"
adb="$sdk/platform-tools/adb"
emulator="$sdk/emulator/emulator"
log="${BOX_ADB_EMU_LOG:-${TMPDIR:-/tmp}/box-adb-emulator.log}"

if [ ! -x "$adb" ]; then
    adb="$(command -v adb)"
fi

if [ "${1:-}" = "stop" ]; then
    "$adb" -s "$serial" emu kill
    exit 0
fi

if [ ! -x "$emulator" ]; then
    echo "Android emulator not found at $emulator (install: sdkmanager 'emulator')" >&2
    exit 1
fi

if [ ! -f "$HOME/.android/avd/$avd.ini" ]; then
    echo "Creating AVD $avd ($image)"
    echo no | "$sdk/cmdline-tools/latest/bin/avdmanager" create avd -n "$avd" -k "$image" --force >/dev/null
fi

echo "Starting $avd on port $port (headless, swiftshader, log: $log)"
nohup "$emulator" -avd "$avd" -no-window -no-audio -no-boot-anim -no-snapshot \
    -gpu swiftshader_indirect -feature -Vulkan -cores 4 -memory 2048 \
    -port "$port" -no-metrics >"$log" 2>&1 &

echo "Waiting for adbd..."
until "$adb" -s "$serial" get-state >/dev/null 2>&1; do
    if ! kill -0 $! 2>/dev/null; then
        echo "Emulator exited early; see $log" >&2
        exit 1
    fi
    sleep 2
done

# SwiftShader is slow: raise system_server's watchdog before it starts.
if [ -z "$("$adb" -s "$serial" shell getprop ro.hw_timeout_multiplier 2>/dev/null | tr -d '\r')" ]; then
    "$adb" -s "$serial" root >/dev/null 2>&1 || true
    sleep 2
    "$adb" -s "$serial" wait-for-device
    "$adb" -s "$serial" shell setprop ro.hw_timeout_multiplier 10
    "$adb" -s "$serial" unroot >/dev/null 2>&1 || true
    sleep 2
    "$adb" -s "$serial" wait-for-device
fi

echo "Waiting for sys.boot_completed..."
until [ "$("$adb" -s "$serial" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" = "1" ]; do
    sleep 5
done

"$adb" -s "$serial" shell 'settings put global window_animation_scale 0; settings put global transition_animation_scale 0; settings put global animator_duration_scale 0; settings put secure show_ime_with_hard_keyboard 1' >/dev/null 2>&1 || true
echo "Booted: $serial"
