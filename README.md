# LensFace

An animated, "lensed" robot face for the **M5Stack StopWatch** (ESP32-S3R8, 1.75" 466×466 CO5300
AMOLED over QSPI, BMI270 IMU), with a phone-friendly setup page served by the device itself.

![renders](docs/renders.png)

*Frames rendered by the Rust renderer on a desktop (`face-sim`): the same code runs on the device.*

## What's here

| Path | What it is |
|---|---|
| `face-core/` | `no_std` + `alloc` renderer and animation: lens mapping, anti-aliased polygon rasteriser, eyes/iris/cut-outs, lids, dog-style expressions, viseme mouth, listening waveforms + glow, iOS-style loading/alert overlays. Config JSON is identical to the web page's. |
| `face-sim/` | Desktop simulator: renders scenes to PNG and prints the per-frame cost. |
| `firmware/` | ESP-IDF (std) firmware: board power-up, CO5300 driver, BMI270, Wi-Fi hotspot + captive portal, HTTP API, NVS storage, OpenRouter, updates from GitHub releases. |
| `flasher/` | LensFlash, a Mac app that writes released firmware to a face over USB with nothing else installed. |
| `flasher-rs/` | The same flasher for Windows and Linux, in Rust with GPUI. See [`flasher-rs/README.md`](flasher-rs/README.md). |
| `firmware/web/index.html` | The setup page (embedded in the firmware). Live preview + every face setting, Wi-Fi, OpenRouter key and model pickers. |

## Flash with the Mac app

LensFlash needs no toolchain. Connect the face with a USB-C data cable, pick a firmware version
(it lists this repository's releases, or takes a `lensface-full.bin` file) and press *Flash Firmware*.
It talks to the ESP32-S3's ROM bootloader itself, checks what it wrote and restarts the face. Saved settings
are kept unless *Also erase saved settings* is on.

Build it from `flasher/LensFlash.xcodeproj` (generated from `flasher/project.yml` by `xcodegen`), or
publish a signed, notarized `.dmg` with `scripts/release-flasher.sh`, which builds through
[SelfStore](https://syousif94.github.io/SelfStore/). `flasher/Tests/FlasherChecks.swift` flashes an image into
a pretend chip; the command to run it is at the top of the file.

## Flash from Windows or Linux

[`flasher-rs/`](flasher-rs/README.md) is the same flasher for Windows and Linux: one window, the same release
list, the same choice to keep or erase settings. Its builds are attached to the `flasher-rs-v…` releases.

## Build and flash from source

You need Espressif's Rust toolchain and two helpers:

```sh
cargo install espup ldproxy espflash
espup install            # Xtensa Rust + LLVM; then `. ~/export-esp.sh` in each shell
cd firmware
cargo run --release      # builds, flashes over USB-C and opens the serial monitor
```

The first build downloads and builds ESP-IDF v5.5, which takes a while. Use release builds, because
the renderer is too slow without optimisation.

A face flashed before version 0.2.0 has to be flashed over USB once more: updates over Wi-Fi need two
app partitions, and a partition table can only be changed over USB. Its settings are kept.

## Updates

The face never looks for updates by itself. Hold the left button for the menu, swipe to the second page
and tap *Update* (the face has to be on Wi-Fi), or press *Check for updates* on the setup page. It then looks
at this repository's [releases](https://github.com/syousif94/LensFace/releases). When the highest
`v<version>` release has a higher version than the running firmware, it downloads that release's
`lensface-fw.bin` into the spare app partition, checks it and restarts into it; settings are kept. The line
under *Update* shows the running version and how far the download is. If the new firmware fails to start,
the bootloader goes back to the previous one, provided the bootloader on the device was built with rollback
support.

To publish a release, raise `version` in `firmware/Cargo.toml`, commit, and run `scripts/release.sh`
(needs the `gh` CLI). It builds the firmware and creates the release `v<version>` with two files:
`lensface-fw.bin` for updates over Wi-Fi and `lensface-full.bin` for the flashers.
The repository in `firmware/src/ota.rs` (`REPO`) is where faces look, so change it in a fork.

## First boot

1. The face powers up and shows **"Set me up · Join Wi-Fi LensFace-XXXX"**.
2. Join that open network from your phone. The captive portal should pop up the setup page. If it doesn't, browse to `http://192.168.71.1/`.
3. **Wi-Fi**: Scan, pick your network, enter the password, *Save & connect*. The face shows the new address (e.g. `http://192.168.1.42`). Open that from any device on your network.
4. **OpenRouter**: paste your key and press *Save & check key* (it's validated with `GET /api/v1/key`). Then *Load models*: the face fetches the chat (`output_modalities=text`), speech-to-text (`transcription`) and text-to-speech (`speech`) lists, and you pick one of each, plus a voice, and press *Save models*. Anything left unset uses a default, so a key is enough to start talking.

Everything else on the page (lens, eyes, iris, cut-out, expressions, overlays, listening, colours)
updates the face live and is saved in flash. *Download config* / *Load config* move settings between faces.

## Buttons

| Where | Right button | Left button |
|---|---|---|
| Face | press: start a chat | press: sleep the screen · hold: menu |
| Chat: listening | press: send the question | press: end the chat |
| Chat: thinking / speaking | press: interrupt and listen | press: end the chat |
| Screen asleep | press: wake | press: wake |
| Menu / Wi-Fi | press: join (password entry) | press: back |
| Timers / notes | | press: back |
| Timer or reminder ringing | press: silence it | press: silence it |

The menu has large buttons on pages that follow your finger; swipe sideways to turn them. The last page
shows the battery level, power source and voltage (the board has no current sensor, so not the draw), and
the Wi-Fi address. Tap *Background* to step through the background colours; the choice is saved.

Hold a finger on the face to see your notes and reminders, one to a page; swipe sideways to turn them, and up or down when a long one runs past its card.
While a timer runs, an orange pill under the clock counts down the one that ends first; tap it for the
list of timers, which scrolls. The cross on a card removes it. The setup page lists the notes and reminders
too, and `GET /api/notes` gives them as JSON.

The green power LED is off, and blinks slowly when the battery is below 10%.

The time is shown at the top of the screen. It comes from the network and is kept in the RX8130CE clock
chip, so it is right before Wi-Fi connects. The time zone comes from the public IP address (see below) and
is remembered; until it has been looked up once, no time is shown.

## Talking to it

With an OpenRouter key saved and Wi-Fi connected, press the right button and talk. Your words appear under
the face. Press it again to send them: a spinner replaces them, with the current search, page or memory
change below it, then the face speaks the answer while its mouth follows the audio. After that it listens
for the next question, which again lasts until the right button is pressed. The left button ends the chat.
Audio is not stored on the device.

* **Transcript**: `/audio/transcriptions` takes whole clips, so the last few seconds are sent again about
  every second of speech, and closed off at a pause every 8 seconds or so. That bills more audio than
  you spoke, and some providers also bill a minimum per request.
* **Answer**: through `/responses`, with the last 24 messages of the chat. A new chat starts empty. The chat
  model has to support tool calls.
* **Web**: OpenRouter runs its `web_search` and `web_fetch` tools itself and bills them on top of the model.
* **Memory**: the model can add, update and remove short facts (3000 characters in all). They are kept in
  flash and sent with every question.
* **Notes, timers and reminders**: ask for them in a chat. At most 32 in all, with 1500 characters of text;
  they are kept in flash and sent with every question. A timer runs for up to 24 hours, and a reminder rings
  once at a local date and time. Either one chimes, buzzes and wakes the screen for up to a minute, until a
  tap or button silences it. A reminder nobody silenced stays in the list as missed. They only ring while
  the device is on; anything that ended while it was off rings at the next start.
* **Place and time**: the public IP address is looked up with ipwho.is (free, no key) for the city and time
  zone, and the clock is set over NTP. Both are given to the model. A VPN makes the location wrong.
* **Speech**: streamed as raw PCM and resampled to the codec's 16 kHz. Raw PCM doesn't state its rate, so
  24 kHz is assumed (44.1 kHz for HeyGen). If a model sounds too fast or slow, see `pcm_rate` in
  `openrouter.rs`.
* **Privacy**: during a chat, what the microphone hears once someone speaks goes to OpenRouter and the
  provider of the model, until the chat is ended. The city, memories, notes, timers and reminders go to the
  chat model.

## HTTP API

| Method | Path | Body / query |
|---|---|---|
| GET | `/api/state` | → `{config, device:{net, has_key, key_hint, models, version, update:{phase, latest, percent, error}, free_heap}}` |
| POST | `/api/config` | face config object, merged into the saved one |
| POST | `/api/action` | any of `{"expr":"happy"}`, `{"overlay":"loading"}`, `{"listen":true}`, `{"speak":"hi"}`, `{"stop":true}`, `{"loading":"text"}`, `{"alert":{"title","body","secs"}}` |
| GET | `/api/scan` | → `[{ssid, rssi, secure}]` |
| POST | `/api/wifi` · `/api/wifi/forget` | `{ssid, pass}` |
| POST | `/api/openrouter/key` | `{key}` (empty removes it) |
| GET / POST | `/api/openrouter/models` | `?kind=chat\|stt\|tts` / `{chat, stt, tts, voice}` |
| GET | `/api/openrouter/voices` | `?model=` → `{voices}` |
| GET | `/api/notes` | → `{reminders:[{id, text, at, missed}], notes:[{id, text}]}`; `at` is local, like `2026-12-28T17:30` |
| POST | `/api/update` | look for a newer release and install it |
| POST | `/api/reboot` | |

## How it renders

* **Lens**: every shape is a polygon in "face space"; each vertex is moved by
  `r' = atan(k·r)/atan(k)`. Chromatic fringe = the R, G and B channels each drawn at a slightly
  different lens scale. The cut-out is punched through all three, so the notch is clean.
* **Cheap frames**: background, vignette and glare are baked into a cached plate. Shapes are shaded
  per covered pixel, and only rows that changed are erased and sent to the panel. A test checks this
  matches a full redraw pixel for pixel.
* **Gaze**: there is no camera, so the viewer is assumed to be straight ahead when the device is
  touched or has been still for a few seconds. The gyro holds that spot fixed as the device turns, so
  the eyes stay on it, then ease back to centre. Gravity keeps the face upright. No calibration.

## Hardware notes

From M5Stack's docs and the StopWatch factory firmware (`m5stack/M5StopWatch-UserDemo`):

* AMOLED: CS G39, SCLK G40, D0–D3 G41/G42/G46/G45, columns offset by 6. The rail (PYG8) and reset (PYG5) are on the **M5IOE1** expander (I2C 0x4F, G47/G48).
* PMIC **M5PM1** at 0x6E: I2C sleep off, watchdog off, LDO hold on. The power LED is bit 4 of register 0x06, on or off only.
* BMI270 at 0x68 on the same bus (driver: `bmi2` crate with Bosch's config blob).
* ES8311 codec at 0x18, mic and speaker together on I2S0: MCLK G18, BCLK G17, WS G15, mic G16, speaker G21. The speaker amplifier is switched by PYG10 on the expander.
* RX8130CE clock chip at 0x32 on the same bus, holding UTC. Its backup supply is only a 10 µF capacitor, so it relies on the main battery.

## Testing without hardware

```sh
cargo test -p face-core                 # rasteriser, visemes, config parsing, incremental == full redraw
cargo run -p face-sim --release -- out  # PNGs of every expression/overlay/listening state
```

## Status

* **Tested here**: `face-core` (unit tests, pixel-exact incremental rendering, renders match the
  browser prototype), the setup page (every flow against a mock of the API), the captive DNS responder.
* **Check on the device**: panel offset (`X_OFF`) if
  there's a 1-px edge; drop `pclk_hz` to 40 MHz if you see noise. Serial log prints render ms/frame
  every 10 s.
* **Tried on the device with synthetic speech fed in place of the microphone**: the whole chat, including
  search, page fetch, memory across a restart, place and time.
