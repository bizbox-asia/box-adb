# Bản đăng mạng xã hội

Bản nháp cho Facebook / LinkedIn / Threads. Chỉnh theo giọng kênh trước khi đăng.

---

**Team em vừa viết lại adb bằng Rust. Và con số gây tranh cãi là: nhanh hơn tới 483 lần.**

Không phải nhanh hơn 10%. Đo trên Pixel 5 qua USB, cùng một thao tác:

| Thao tác | adb / scrcpy | box-adb |
| :--- | ---: | ---: |
| Đọc cây UI | 3,035.4 ms | 9.14 ms |
| Chụp màn hình | 1,004.8 ms | 19.07 ms |
| Shell `getprop` | 370.7 ms | 8.79 ms |
| Gửi phím | 417.2 ms | 13.21 ms |
| Kết nối lại phiên | 4,170.9 ms | 8.63 ms |

Chắc chắn sẽ có người nói: "Không công bằng, adb phải khởi động tiến trình mỗi lệnh." Đúng, một phần. Nhưng người dùng có thấy sự công bằng đó đâu — họ chỉ thấy chờ 3 giây hay 9 mili-giây.

box-adb không thay ADB Server. Nó là lớp điều khiển nhanh hơn ở trên: đọc UI theo node, gõ tiếng Việt trực tiếp, chụp màn hình, quản lý app, truyền file hai chiều, logcat, pair Wi-Fi.

Repo: `git@github.com:bizbox-asia/box-adb.git`

#Rust #Android #ADB #DevTools
