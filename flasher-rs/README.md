# LensFlash for Windows and Linux

Writes released LensFace firmware to an M5Stack StopWatch over USB. It does the same job as the
Mac app in [`../flasher`](../flasher), written in Rust with [GPUI](https://www.gpui.rs) for the
window and [espflash](https://github.com/esp-rs/espflash) for the USB protocol. It also builds and
runs on macOS, which is how it is developed.

## Use

Download the file for your computer from the latest `flasher-rs-v…` release on the
[releases page](https://github.com/syousif94/LensFace/releases).

- **Windows:** unzip and run `lensflash.exe`. Windows may warn that the app is from an
  unknown publisher; it is not code-signed.
- **Linux:** unpack and run `./lensflash`. To use the face's USB port without being in
  the `dialout` (Debian, Ubuntu, Fedora) or `uucp` (Arch) group, install the rule once:

  ```bash
  sudo cp 70-lensface.rules /etc/udev/rules.d/ && sudo udevadm control --reload && sudo udevadm trigger
  ```

Plug the face in with a USB-C data cable, pick a firmware version (or a `lensface-full.bin` of
your own with Choose File…) and press Flash Firmware. Saved settings (Wi-Fi, API key, face) are kept
unless you tick the box to erase them.

## Build

```bash
cargo run --release
```

On Linux this needs the development packages for udev, xkbcommon, Wayland, X11/xcb and fontconfig
(on Debian or Ubuntu: `libudev-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev
libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev pkg-config cmake clang`).

`cargo test` checks the image layout and the release list. Set `LENSFACE_IMAGE` to a
`lensface-full.bin` to check a real image too.

## Release

`../scripts/release-flasher-rs.sh` tags `flasher-rs-v<version>` from `Cargo.toml` and pushes the
tag; the `flasher-rs` GitHub workflow then builds for Windows (x64) and Linux (x64 and arm64) and
attaches the files to a release of that name.
