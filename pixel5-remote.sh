#!/usr/bin/env zsh
set -euo pipefail

echo "pixel5-remote.sh is deprecated and will be removed after the next release." >&2
echo "Use 'box-adb device ...' or 'box-mirror' instead." >&2

SCRIPT_DIR="${0:A:h}"
export PATH="$SCRIPT_DIR/.tools/scrcpy-macos-x86_64-v5.1:/usr/local/bin:/opt/homebrew/bin:$PATH"

DEFAULT_SERIAL="08101FDD4000BP"
TCP_PORT="${ADB_TCP_PORT:-5555}"

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "Error: '$1' not found in PATH ($PATH)" >&2
    exit 1
  fi
}

find_usb_serial() {
  if [[ -n "${ADB_SERIAL:-}" ]]; then
    echo "$ADB_SERIAL"
    return 0
  fi

  local detected
  detected=$(adb devices -l | awk '/usb:/ && /model:Pixel_5/ {print $1; exit}')
  if [[ -n "$detected" ]]; then
    echo "$detected"
    return 0
  fi

  if adb devices | awk -v s="$DEFAULT_SERIAL" '$1 == s && $2 == "device" {found=1} END {exit !found}'; then
    echo "$DEFAULT_SERIAL"
    return 0
  fi

  echo "Error: Pixel 5 not detected over USB. Check cable, USB debugging, and 'adb devices -l'." >&2
  exit 1
}

get_wifi_ip() {
  local serial="$1"
  adb -s "$serial" shell ip -f inet addr show wlan0 2>/dev/null \
    | awk '/inet / {sub(/\/.*/, "", $2); print $2; exit}'
}

require_cmd adb
if [[ -x "$SCRIPT_DIR/target/release/box-adb" ]]; then
  BOX_MIRROR=("$SCRIPT_DIR/target/release/box-adb" mirror)
elif command -v box-adb >/dev/null 2>&1; then
  BOX_MIRROR=("$(command -v box-adb)" mirror)
elif [[ -x "$SCRIPT_DIR/target/release/box-mirror" ]]; then
  BOX_MIRROR=("$SCRIPT_DIR/target/release/box-mirror")
else
  echo "Error: install box-adb or run scripts/build-box-adb-release.sh." >&2
  exit 1
fi

mode="${1:-screen-off}"
if [[ $# -gt 0 ]]; then
  shift
fi

case "$mode" in
  usb)
    serial=$(find_usb_serial)
    echo "Connecting to Pixel 5 ($serial) over USB..."
    exec "${BOX_MIRROR[@]}" --stay-awake --serial "$serial" "$@"
    ;;
  screen-off|off)
    serial=$(find_usb_serial)
    echo "Connecting to Pixel 5 ($serial) over USB with physical screen OFF..."
    exec "${BOX_MIRROR[@]}" --screen-off --stay-awake --serial "$serial" "$@"
    ;;
  wifi)
    serial=$(find_usb_serial)
    ip=$(get_wifi_ip "$serial")
    if [[ -z "$ip" ]]; then
      echo "Error: Could not determine Pixel 5 Wi-Fi IP (is Wi-Fi connected?)." >&2
      exit 1
    fi
    echo "Enabling ADB over TCP/IP on port $TCP_PORT for $serial..."
    adb -s "$serial" tcpip "$TCP_PORT"
    sleep 1
    echo "Connecting to $ip:$TCP_PORT..."
    adb connect "$ip:$TCP_PORT"
    exec "${BOX_MIRROR[@]}" --stay-awake --screen-off --serial "$ip:$TCP_PORT" "$@"
    ;;
  status)
    adb devices -l
    if serial=$(find_usb_serial 2>/dev/null); then
      ip=$(get_wifi_ip "$serial" || true)
      echo "Pixel 5 USB serial: $serial"
      echo "Pixel 5 Wi-Fi IP:   ${ip:-unavailable}"
    fi
    ;;
  -h|--help|help)
    cat <<'EOF'
Usage: ./pixel5-remote.sh [usb|screen-off|wifi|status] [box-mirror args...]

Commands:
  screen-off  Mirror & control Pixel 5 over USB with physical screen turned off (default)
  usb         Mirror & control Pixel 5 over USB (screen on)
  wifi        Switch USB-connected Pixel 5 to ADB over Wi-Fi and launch box-mirror
  status      Show connected ADB devices and Pixel 5 Wi-Fi IP

Examples:
  ./pixel5-remote.sh
  ./pixel5-remote.sh usb
  ./pixel5-remote.sh wifi
EOF
    ;;
  *)
    # Allow passing box-mirror flags directly without specifying a mode
    serial=$(find_usb_serial)
    echo "Connecting to Pixel 5 ($serial) over USB..."
    exec "${BOX_MIRROR[@]}" --stay-awake --serial "$serial" "$mode" "$@"
    ;;
esac
