# Danh sách Thiết bị & Quản lý Kênh (`box-remote`)

> [!WARNING]
> `android-shim/` và `pixel5-remote.sh` đã ngừng dùng (deprecated) và sẽ bị xóa sau bản phát hành tiếp theo. Dùng `box-adb device ...` hoặc `box-mirror` thay thế.

Aliases được lưu tại `~/.config/box-remote/devices.conf` (quản lý qua `box-device-cli alias` / `box-device-cli devices`).

---

## 1. Samsung Galaxy Z Fold 3 (`zfold3`)

- **Alias**: `zfold3`
- **Serial**: `RFCRA0MGGGT`
- **Model / Codename**: `SM-F926B` (`q2q`)
- **OS**: Android 15
- **Màn hình (cover)**: Physical `832x2268` (Override `840x2289`)
- **Wi-Fi IP (đã ghi nhận)**: `192.168.1.4`
- **Vai trò quản lý**:
  - **Workspace nội dung**: `/Users/vongthai/workspace/bizbox-studio`
  - **Brand / Kênh âm nhạc**: **BizBox Studio** (`@bizboxasia`) — nghệ sĩ **Tiểu Vương (小王子 · Xiǎo Wángzǐ)** (`music-channel/`)
  - *(Lưu ý: `BizBox Studio` là kênh âm nhạc; không nhầm với `BizBox Creator Studio` là nền tảng video ở repo `fframes`.)*
- **Các app Social & Creator đã cài**:
  - **YouTube**: `com.google.android.youtube` *(app hệ thống)*
  - **YouTube Studio**: `com.google.android.apps.youtube.creator`
  - **TikTok**: `com.ss.android.ugc.trill`
  - **Facebook**: `com.facebook.katana`
  - **Instagram**: `com.instagram.android`
  - **Instagram Lite**: `com.instagram.lite`
  - **Threads**: `com.instagram.barcelona`
  - *(Audio/Podcast liên quan: `com.soundcloud.android`, `com.spotify.music`, `com.apple.android.music`, `fm.anchor.android`)*

### Lệnh nhanh cho `zfold3`
```zsh
box-device-cli status zfold3
box-device-cli launch com.google.android.apps.youtube.creator zfold3
box-device-cli launch com.google.android.youtube zfold3
box-device-cli type "Nội dung UTF-8" zfold3
```

---

## 2. Google Pixel 5 (`pixel5`)

- **Alias**: `pixel5`
- **Serial**: `08101FDD4000BP`
- **Model / Codename**: `Pixel_5` (`redfin`)
- **OS**: Android 14
- **Vai trò quản lý**: Tương tác Threads (`com.instagram.barcelona`) & giới thiệu **BizBox Creator Studio**, chạy test/benchmark `box-*`.

### Lệnh nhanh cho `pixel5`
```zsh
box-device-cli status pixel5
box-device-cli launch com.instagram.barcelona pixel5
box-device-cli type "Nội dung UTF-8" pixel5
```
