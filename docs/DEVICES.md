# Device Aliases & Multi-Device Configuration

Aliases let you target Android devices with memorable short names (such as `pixel5` or `zfold3`) instead of long hardware serials or dynamic Wi-Fi `host:port` endpoints.

Aliases are stored in `~/.config/box-adb/devices.conf` (`%USERPROFILE%\.config\box-adb\devices.conf` on Windows).

---

## Managing Aliases

```sh
# List connected devices
box-adb device devices

# Add or update an alias
box-adb device alias set pixel5 <DEVICE_SERIAL>
box-adb device alias set zfold3 <DEVICE_SERIAL>

# List saved aliases
box-adb device alias list

# Remove an alias
box-adb device alias remove pixel5
```

Once configured, an alias can be used in place of a serial across `box-adb`, `box-adb device`, `box-adb mirror`, and all `box_*` MCP tools (`serial` argument):

```sh
box-adb -s pixel5 device status
box-adb device launch com.android.settings pixel5
box-adb -s zfold3 shell getprop ro.product.model
box-adb mirror -s pixel5
```

---

## Target Resolution Rules

When multiple devices are connected, `box-adb` resolves the target in this order:

1. Explicit `-s <target>`, `--serial <target>`, or `--serial=<target>` (accepts either a raw serial or a saved alias).
2. `ANDROID_SERIAL=<target>` environment variable.
3. Trailing target argument on `box-adb device <cmd> ... [target]`.
4. Transport selectors: `-d` (single USB device) or `-e` (single TCP/IP device).
5. Automatic selection when exactly **one** online device is attached.

> [!NOTE]
> Mode-switching commands (`box-adb tcpip`, `box-adb usb`) require an explicit `-s <target>` when more than one device is connected so `adbd` is never restarted on the wrong device.

---

## Transport-Unstable Serials (USB, mDNS, Wi-Fi)

If a saved alias points to a serial whose transport changes between USB, mDNS, and `host:port`, `box-adb` prefers online entries, respects `-d` and `-e`, and warns on `stderr` when falling back to a matching transport-unstable entry.

For Wi-Fi debugging setup (Android 11+):

```sh
box-adb device pair 192.168.1.5:37123 123456
box-adb device connect 192.168.1.5:5555
box-adb device alias set pixel5-wifi 192.168.1.5:5555
```
