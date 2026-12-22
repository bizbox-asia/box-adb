# Kế hoạch video: "8 cỡ cảnh & góc máy" (từ bài Threads G2)

> Trạng thái: **ĐÃ SẢN XUẤT XONG bản video hoàn chỉnh 48s** (ChatGPT model `6.3 Astra Extra High` trên Pixel 5, 22/12/2026 ~15:29).
> File hoàn chỉnh: `/Users/vongthai/Downloads/8CoCanhVaGocMay.mp4` (30.2 MB, 1080×1920, 9:16, 24 fps, 48.0s, H.264 + AAC stereo). Trên máy: `/sdcard/Download/8CoCanhVaGocMay.mp4` (+ bản trùng `-1`, `-2`).
> Ngày lập plan: 22/12/2026. Bài gốc đã chia sẻ: Threads `@khanh.phamle.1694`, 22/12 ~12:16, topic **Filmmaking** — "8 cỡ cảnh & góc máy mình viết vào prompt để AI ra đúng khung (mẫu 2x4)".
> Clip gốc 5s dùng cho hook: `/Users/vongthai/Downloads/LuaDoHoangHon.mp4` (ChatGPT Astra tạo 15:01, 7.73 MB, 1080×1920, 24 fps).

## Kết quả đã dựng (22/12/2026 15:29)

- **Prompt đã gửi ChatGPT (6.3 Astra Extra High)**: yêu cầu "process lại full toàn bộ" từ `LuaDoHoangHon.mp4` + bài học "8 cỡ cảnh & góc máy" thành 1 video hoàn chỉnh 48s, 9:16 1080×1920 24fps, tiếng Việt, voiceover + phụ đề + nhạc nền nhẹ + tiếng gió: Hook 0–3s; 8 cảnh ~4s (Extreme wide → High angle); Recap 35–41s; CTA 41–48s.
- **ChatGPT đã tự làm**: tìm bảng 8 khung hình, tạo 8 cảnh AI mới, tải model Piper TTS tiếng Việt, tạo voiceover nữ AI + phụ đề đồng bộ + nhạc/gió stereo, dựng video bằng container tool và ghép lại với clip gốc.
- **Kết quả trả về**: "Video 8 cỡ cảnh và góc máy" — `Tải 8CoCanhVaGocMay.mp4 — 30,2 MB`; mô tả: "Thời lượng chính xác 48 giây; Full HD 1080×1920, 9:16, 24 fps; Đầy đủ Hook, 8 cảnh minh họa, Recap và CTA; Giọng nữ AI tiếng Việt, phụ đề đồng bộ, nhạc nền nhẹ và tiếng gió stereo; Video sử dụng lại đoạn phim gốc, kết hợp hình ảnh AI và chuyển động mô phỏng cho tám góc quay."
- **Kiểm tra file MP4 (box parser)**: `mvhd duration = 48.000s`; video track `tkhd 1080×1920`, codec `avc1` H.264, `stts` 1152 frames / 24 fps; audio track `mp4a` AAC 48 kHz stereo, 48.02s.
- **Xác nhận hình ảnh**: player hiển thị "01 — EXTREME WIDE / Đại toàn cảnh / 0:06 / 0:48" kèm phụ đề "Kiếm khách nhỏ bé giữa biển mây." (screenshot `gpt_relaunch2.png`), message kết quả + link tải (screenshot `gpt_relaunch4.png`).
- **Trạng thái đăng bài**: ĐÃ ĐĂNG Threads `@khanh.phamle.1694` lúc ~15:44 22/12/2026, topic **Filmmaking** + #Filmmaking #AIFilm; caption: "8 cỡ cảnh & góc máy mình viết vào prompt để AI ra đúng khung — giờ dựng thành video 48 giây cho dễ nhớ hơn: Extreme wide → Wide → Medium → Medium close-up → Close-up → Extreme close-up → Low angle → High angle. Một cảnh chỉ cần một cỡ cảnh. Ghi cỡ cảnh + góc máy thành câu riêng trước khi tả hành động. Bạn hay dùng góc máy nào nhất? #Filmmaking #AIFilm". Xác nhận trên profile: "khanh.phamle.1694 · Filmmaking · 2m" kèm video preview thumbnail "8 Cỡ cảnh & góc máy".

---

## 1. Chọn bài & lý do

| Phương án | Ưu điểm | Nhược điểm | Chọn |
|---|---|---|---|
| **G2 — 8 cỡ cảnh & góc máy (2x4)** | 8 khung đã có sẵn, visual rõ, mỗi khung là 1 khái niệm độc lập, dễ animate zoom/pan, người xem học được ngay | Cần giữ nhất quán nhân vật giữa 8 khung | ✅ **Chọn** |
| G3 — 9 kiểu ánh sáng (3x3) | Ảnh đẹp, kiến thức sâu | 9 khung, khó nhìn khác biệt sáng trên màn hình điện thoại | Dự phòng (video #2) |
| G1 — Quy trình 9 bước | Nhiều nội dung | Ít chuyển động, dạng list | Để dạng carousel/thread, không làm video trước |

**Định dạng mục tiêu:** video dọc 9:16, 1080×1920, 30fps, **48 giây (±3s)**, tiếng Việt có voiceover + phụ đề burn-in, nhịp nhanh cho Threads/Reels/Shorts.

**Mục tiêu video:** dạy người mới cách viết cỡ cảnh + góc máy vào prompt; khuyến khích lưu bài & comment trải nghiệm.

---

## 2. Pipeline sản xuất (ChatGPT-first)

```
[1] ChatGPT viết script + shot list (30–45s)
        ↓
[2] ChatGPT tạo 8 frame 9:16 (cùng nhân vật, đổi cỡ cảnh/góc máy)
        ↓
[3] Voiceover tiếng Việt (ChatGPT voice / CapCut TTS)
        ↓
[4] CapCut: mỗi frame animate zoom/pan (Ken Burns) hoặc AI image-to-video 3–5s
        ↓
[5] Dựng: hook → 8 shot → recap → CTA; phụ đề + SFX + nhạc nền
        ↓
[6] Xuất 1080×1920 MP4 (H.264/AAC) → QC trên điện thoại → đăng Threads (video + caption)
```

**Thiết bị & tool**
- Pixel 5 `08101FDD4000BP`: ChatGPT app (`com.openai.chatgpt`) tạo script, ảnh; CapCut mobile dựng nếu dựng trên điện thoại.
- Mac: CapCut/ffmpeg để dựng thay thế, lưu file gốc `/Users/vongthai/Downloads/`.
- Không cần quay phim thật — 100% từ ảnh ChatGPT + chuyển động đơn giản.

---

## 3. Script chi tiết (48 giây)

**Giọng:** nữ hoặc nam, tiếng Việt, tốc độ ~2.6–3 chữ/giây, giọng gần gũi kiểu creator.
**Nhân vật xuyên suốt:** nữ kiếm khách áo trắng, ribbon đỏ, vách núi sương hoàng hôn (giữ nguyên như ảnh G2).

| Giờ | Shot | Hình ảnh / chuyển động | On-screen text | Voiceover |
|---|---|---|---|---|
| 0:00–0:03 | **Hook** (dùng khung low-angle làm teaser, giật nhanh theo nhịp) | Low-angle nhân vật nhìn xuống camera, zoom gấp vào mặt | "8 CỠ CẢNH, 1 NHÂN VẬT" | "Cùng một nhân vật, chỉ đổi cỡ cảnh là thành 8 shot khác nhau." |
| 0:03–0:07 | **1. Extreme wide** | Khung 1: toàn cảnh, nhân vật bé xíu trên vách đá; **slow pan trái → phải** | "1 • EXTREME WIDE — mở phim, lấy không gian" | "Extreme wide: nhân vật bé xíu giữa núi rừng, dùng để mở phim." |
| 0:07–0:11 | **2. Wide** | Khung 2: toàn thân trên mỏm đá; **slow tilt up nhẹ** | "2 • WIDE — toàn thân, thấy bối cảnh" | "Wide: toàn thân, thấy cả bối cảnh và vị trí nhân vật." |
| 0:11–0:15 | **3. Medium** | Khung 3: từ hông lên; **slow push-in 5%** | "3 • MEDIUM — từ hông lên, rõ hành động" | "Medium: từ hông lên, tập trung vào hành động." |
| 0:15–0:19 | **4. Medium close-up** | Khung 4: từ ngực lên, tóc bay; **push-in 8%** | "4 • MEDIUM CLOSE-UP — ngực lên, cảm xúc" | "Medium close-up: từ ngực lên, cảm xúc bắt đầu lộ rõ." |
| 0:19–0:23 | **5. Close-up** | Khung 5: gương mặt; **static + zoom 3%** (nhẹ) | "5 • CLOSE-UP — gương mặt, khoảnh khắc quan trọng" | "Close-up: gương mặt chiếm khung, dành cho khoảnh khắc quan trọng." |
| 0:23–0:27 | **6. Extreme close-up** | Khung 6: mắt + tay cầm kiếm; **macro slow push** | "6 • EXTREME CLOSE-UP — chi tiết: mắt, tay, kiếm" | "Extreme close-up: mắt, tay, mũi kiếm — chỗ khán giả phải nín thở." |
| 0:27–0:31 | **7. Low angle** | Khung 7: nhìn từ dưới lên; **tilt up chậm** | "7 • LOW ANGLE — từ dưới lên, tăng uy lực" | "Low angle: máy nhìn từ dưới lên, nhân vật bỗng to lớn, có uy lực." |
| 0:31–0:35 | **8. High angle** | Khung 8: nhìn từ trên xuống; **slow zoom-out** | "8 • HIGH ANGLE — từ trên xuống, nhấn cô đơn" | "High angle: nhìn từ trên xuống, nhân vật nhỏ bé, cô đơn giữa núi rừng." |
| 0:35–0:41 | **Recap** | Cắt nhanh 8 frame, mỗi frame ~0.7s, dùng nhịp beat | "8 CỠ CẢNH = 8 CẢM GIÁC" | "Một cảnh chỉ cần một cỡ cảnh. Ghi cỡ cảnh và góc máy thành câu riêng trước khi tả hành động." |
| 0:41–0:48 | **CTA** | Quay lại khung extreme wide làm nền mờ, chữ lớn ở giữa | "BẠN HAY DÙNG GÓC MÁY NÀO NHẤT? \n Lưu để làm prompt" | "Bạn hay dùng góc máy nào nhất? Comment cho mình biết nhé." |

**Tổng chữ voiceover:** ~140–160 từ tiếng Việt (đọc 48s vừa vặn).

---

## 4. Prompt ChatGPT để tạo tài nguyên (dán sẵn)

### 4.1. Prompt viết script + shot list (ChatGPT)
```
Bạn là scriptwriter video ngắn làm phim AI. Dựa trên bài học "8 cỡ cảnh & góc máy viết vào prompt":
- Extreme wide, Wide, Medium, Medium close-up, Close-up, Extreme close-up, Low angle, High angle.
Hãy viết script video 9:16 dài 48 giây tiếng Việt: có hook 3s, 8 đoạn mỗi cỡ cảnh 3-5s, recap 5s, CTA 6s.
Mỗi dòng gồm: timecode | hình | chữ trên màn hình (≤6 từ) | voiceover (≤20 từ).
Giữ giọng thực tế, không quảng cáo, không link. Xuất bảng markdown.
```

### 4.2. Prompt ảnh ChatGPT cho 8 frame (dùng chung nhân vật)
```
Generate one vertical 9:16 cinematic film still, no text, no watermark.
Same character consistency: young Vietnamese-looking wuxia swordswoman, white silk robe, long black hair tied with a red ribbon, holding a jian sword, standing on a misty mountain cliff at golden sunset, 35mm anamorphic film look, warm orange sky, teal-orange grade.
Shot: [DÁN CỠ CẢNH BÊN DƯỚI] — [mô tả hành động].
```
Thay dòng `[DÁN CỠ CẢNH]` lần lượt:
1. `extreme wide establishing shot, tiny figure in vast mountain landscape`
2. `wide full-body shot, full figure on the cliff edge`
3. `medium shot from the waist up`
4. `medium close-up from the chest up`
5. `close-up of her face, wind in hair`
6. `extreme close-up of her eyes and hand gripping the sword guard`
7. `low-angle hero shot looking up at her, hair and red ribbon blowing`
8. `high-angle wide shot looking down at her, small and alone on the cliff`

> Có thể tận dụng 2x4 gốc làm reference style; nếu ChatGPT ra khung chưa đúng tỉ lệ, yêu cầu "separate single 9:16 frame, no grid".

### 4.3. Prompt tạo voiceover (ChatGPT)
```
Đọc chậm, rõ, biểu cảm nhẹ, phong cách YouTuber kể chuyện điện ảnh. Đọc đúng script sau:
[dán phần voiceover 9 dòng]
```
> Nếu không tải được audio từ ChatGPT: dùng Read aloud để thu màn hình/audio, hoặc dùng tính năng Text-to-speech tiếng Việt trong CapCut với đúng script.

### 4.4. Tạo chuyển động (CapCut / AI image-to-video)
- **Mặc định tiết kiệm:** CapCut keyframe zoom/pan từng ảnh (Ken Burns) theo cột "chuyển động" ở bảng trên — đủ đẹp cho video kiến thức.
- **Nếu muốn nâng cấp:** image-to-video (Seedance 2.6 / Veo / Kling) cho 3–5 khung khó (low angle, high angle, extreme close-up), prompt: `slow cinematic push-in/pan, wind moves hair and red ribbon, subtle mist drifting, no morphing, 3-5s`.
- **Âm thanh:** tiếng gió núi + vải phất + tiếng kiếm khẽ + nhạc nền cinematic không lời (volume ~18–22%), SFX ở hook/recap.
- **Phụ đề burn-in:** font sans-serif đậm, chữ trắng + viền/đổ bóng đen, đặt trong safe zone dọc (cách đáy ≥ 320px), cỡ ≥ 40px để đọc trên mobile.

---

## 5. Caption & đăng bài (dự kiến)

- **Caption Threads:** "8 cỡ cảnh mình ghi thẳng vào prompt để AI ra đúng khung — làm video 48s để dễ nhớ hơn. Bạn hay dùng góc máy nào nhất? #Filmmaking #AIFilm"
- **Topic tag:** Filmmaking (hoặc Film Threads).
- **Tái sử dụng:** cắt cùng video đăng Reels/Shorts/TikTok (9:16 sẵn), bìa thumbnail lấy frame low-angle + chữ "8 CỠ CẢNH".
- **Link chéo:** ghim comment bài G2 gốc (hoặc link Threads nếu lấy được sau).

---

## 6. Timeline & khối lượng

| Bước | Thời gian dự kiến | Ghi chú |
|---|---|---|
| Chốt script + shot list (ChatGPT) | 10–15 phút | Dùng prompt 4.1 |
| Tạo 8 frame ChatGPT trên Pixel 5 | 25–40 phút | Có thể gộp 4 frame/ lệnh hoặc tạo lẻ; mỗi ảnh 3–7 phút |
| Voiceover tiếng Việt | 10–15 phút | ChatGPT voice hoặc CapCut TTS |
| Dựng CapCut (8 shot + recap + CTA) | 45–60 phút | keyframe, phụ đề, SFX, nhạc |
| Xuất + QC trên điện thoại | 15 phút | check chữ, âm lượng, nhịp |
| **Tổng** | **~2–2.5 giờ** | Có thể chia 2 phiên |

---

## 7. Rủi ro & dự phòng

| Rủi ro | Dự phòng |
|---|---|
| ChatGPT tạo nhầm lưới thay vì 1 frame | Yêu cầu rõ `single vertical 9:16 frame, no grid`, tạo lại từng frame |
| Nhân vật không khớp giữa 8 frame (mặt/áo/ribbon) | Dùng 2x4 gốc làm style reference + copy nguyên khối mô tả nhân vật; chấp nhận crop từng ô từ ảnh 2x4 nếu cần |
| Không tải được audio từ ChatGPT | Ghi màn hình Read aloud hoặc dùng TTS CapCut tiếng Việt |
| Video chỉ có ảnh tĩnh nhàm | Bắt buộc keyframe zoom/pan mỗi cảnh + cắt nhanh recap 0.7s/frame + SFX |
| Chữ bị che trên Threads/Reels | Đặt caption trong safe zone, tránh đáy 320px và mép phải 120px |
| Bản quyền nhạc | Chỉ dùng thư viện âm thanh CapCut/YouTube Audio Library |

---

## 8. Chờ duyệt trước khi làm

1. Chốt bài học: **G2 — 8 cỡ cảnh & góc máy** (mặc định) hay đổi sang **G3 — 9 kiểu ánh sáng**?
2. Giọng voice: **nam / nữ**, giọng trẻ hay trầm?
3. Độ dài: **48s** (mặc định) hay 60–75s kể kỹ hơn?
4. Chuyển động: **chỉ keyframe ảnh + CapCut** (nhanh) hay đầu tư AI image-to-video vài shot?
5. Nền tảng đăng: **Threads + Reels/Shorts/TikTok** hay chỉ Threads?
6. Ngôn ngữ phụ đề: tiếng Việt thuần (mặc định) hay Việt + Anh?
```
