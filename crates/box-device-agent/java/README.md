# Java bootstrap

The only Java that remains: `Server.java` is the `app_process` entry point plus the
handles Rust cannot own directly (`UiAutomation`, `InputManager`, `ClipboardManager`,
`MediaCodec`/`AudioRecord`) and the `nativeUiEvent` callback.

Everything else (UI walk, BoxLens protocol, selector, event journal, delta cache, video
encoder) lives in Rust in `crates/box-device-agent/src/`.

It is compiled by `scripts/build-box-adb-release.sh` (javac against the Android
platform jar, then d8) and embedded into `box-adb` together with `libbox_agent.so`.
The package/class name `com.bizbox.boxagent.Server` is part of the JNI symbol names,
so do not rename it without updating the Rust exports.
