//! Lensed robot face — shared by the ESP32-S3 firmware and the desktop simulator.
//!
//! * [`Face`] holds the animation state. Call [`Face::update`] with the frame time and IMU angles,
//!   then [`Face::render`] into a [`Frame`].
//! * [`FaceConfig`] is the same JSON the web setup page edits.
#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod aec;
pub mod anim;
pub mod audio;
pub mod canvas;
pub mod clock;
pub mod config;
pub mod face;
pub mod fft;
pub mod gaze;
pub mod gesture;
pub mod lists;
pub mod memory;
pub mod mdns;
pub mod menu;
pub mod pager;
pub mod planner;
pub mod raster;
pub mod scroll;
pub mod text;
pub mod ui;
pub mod wake;
pub mod wifi_ui;

pub use anim::{Expr, Viseme};
pub use config::{FaceConfig, Rgb};
pub use face::{Face, Imu, Overlay, NB};
pub use raster::Frame;
pub use ui::{AlertIcon, DeviceStatus};
