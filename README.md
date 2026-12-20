# Pixel 5 ADB Remote

Helper script for mirroring and controlling the Pixel 5 (`redfin`) via `adb` and `scrcpy`.

## Prerequisites

- **Pixel 5**: Developer options → **USB debugging** enabled, connected via USB, and RSA prompt accepted.
- **macOS tools**: `adb` and `scrcpy` installed (e.g. in `/usr/local/bin`).

## Usage

```zsh
# Check USB connection and Wi-Fi IP
./pixel5-remote.sh status

# Mirror & control Pixel 5 over USB (default)
./pixel5-remote.sh

# Mirror & control Pixel 5 over USB with the phone screen turned off
./pixel5-remote.sh screen-off

# Switch USB-connected Pixel 5 to Wi-Fi ADB and launch scrcpy
./pixel5-remote.sh wifi
```
