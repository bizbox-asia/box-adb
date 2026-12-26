//! Shared binary protocol between host (`adb-remote`) and Android (`device-server`).

pub mod shm;

#[cfg(test)]
#[path = "../../../benchmarks/ui.rs"]
mod microbench;

mod box_lens;
mod codec;
mod consts;
mod framing;
mod hid;
mod mirror;
mod msg;

pub use box_lens::*;
pub use codec::{
    AudioPacket, ProtoError, UiNodeBin, UiSnapshot, VideoPacket, decode_ui_bin, decode_ui_snapshot,
    scale_for_max_size, scale_image_for_max_size, scale_video_for_max_size,
};
#[cfg(test)]
pub(crate) use codec::read_i32;
pub use consts::*;
pub use hid::*;
pub use mirror::*;
pub use msg::*;

#[cfg(test)]
mod tests;
