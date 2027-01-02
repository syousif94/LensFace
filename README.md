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
| `wake/` | Trains the "lens" wake word on a Mac from synthetic speech and simulated rooms. See [`wake/README.md`](wake/README.md). |
| `tune/` | Tunes the wake word's last two layers to one voice. The setup page runs it as WebAssembly (`scripts/build-tune.sh` builds it). |
| `script/` | The engine for scripts the assistant writes (Rhai), with the board behind a trait so scripts run in tests and on a desktop too. |
| `icon/` | Turns the picture an image model sends into a script's small icon, a row at a time so it fits the face's memory. |
| `flasher/` | LensFlash, the Mac app for a face: pairs with it on the network, shows its chats, skills and scripts, approves what the assistant wants to do on the Mac, and writes released firmware over USB with nothing else installed. |
| `flasher/iOS/` | LensFace, the iPhone and iPad app: takes the Mac's pairing with a face, then shows the face's screen and works it from afar. Built from the same project as LensFlash. |
| `flasher-rs/` | The same flasher for Windows and Linux, in Rust with GPUI. See [`flasher-rs/README.md`](flasher-rs/README.md). |
| `firmware/web/` | The setup page, embedded in the firmware: the live preview, background colour, Wi-Fi, OpenRouter and the wake word, with every other face setting under *More settings*. Also the wake word tuner and the data it trains against. |

## LensFlash, the Mac app

LensFlash finds faces on the same network by themselves (a face announces itself over Bonjour as
`_lensface._tcp`). Press *Pair*: the face shows a four-digit code, which LensFlash shows too, and the right
button on the face says yes. After that the app has:

* **Chats**: every conversation, as it is kept on the face, and copied to the Mac so it is still there when
  the face has dropped its oldest ones (it keeps the last 60).
* **Mac Access**: what the assistant asked to run on this Mac. See [Your Mac](#your-mac).
* **Skills** and **Scripts**: what the assistant was taught and wrote, to read, change, add and remove, and
  scripts to start and stop. Scripts show their icons, and *New Icon* has the face draw another.
* **Firmware**: flashing over USB, as below.

With *Keep running in the menu bar* on, closing the window leaves LensFlash in the menu bar, where requests
for approval turn up; it can also open at login.

### Flash with the Mac app

LensFlash needs no toolchain. Connect the face with a USB-C data cable, pick a firmware version
(it lists this repository's releases, or takes a `lensface-full.bin` file) and press *Flash Firmware*.
It talks to the ESP32-S3's ROM bootloader itself, checks what it wrote and restarts the face. Saved settings
are kept unless *Also erase saved settings* is on.

Build it from `flasher/LensFlash.xcodeproj` (generated from `flasher/project.yml` by `xcodegen`), or
publish a signed, notarized `.dmg` with `scripts/release-flasher.sh`, which builds through
[SelfStore](https://syousif94.github.io/SelfStore/). `flasher/Tests/FlasherChecks.swift` flashes an image into
a pretend chip; the command to run it is at the top of the file.

### Your Mac

Once paired, the assistant has a `mac` tool that runs shell commands on the Mac through LensFlash, so you can
ask the face what is in a folder, what is using the processor or where a file went.

* **Looking is allowed.** A command the assistant sends as read-only runs at once, inside a macOS sandbox
  that refuses every file write, all network access, AppleScript and opening apps. So `ls`, `cat`, `grep`,
  `find`, `awk`, `sed` and pipelines of them work, and `sed -i`, `rm`, `curl` and `open` fail, whatever the
  command is called: the sandbox decides, not the command's name. Keys and passwords (`~/.ssh`, `~/.aws`,
  `~/.gnupg`, the keychains, browser cookies, `~/.netrc`, the GitHub CLI's token) can't be read either, nor
  folders you add to that list.
* **Changing needs you.** Anything else the assistant has to ask for with a reason. LensFlash shows the
  command and the reason, in its window, its menu bar item and a notification, and it runs only when you
  press *Approve*. The face says it is waiting. *Deny* tells the assistant no; a request nobody answers in
  five minutes lapses.
* Every command, allowed or not, is in the *Mac Access* log with what it printed. A switch turns Mac access
  off, and another asks before read-only commands too.

What a read-only command prints goes to the chat model, like everything else in a chat. The face and the Mac
talk over plain HTTP on your network, knowing each other by a token exchanged at pairing; pair on a network
you trust.

## LensFace, the iPhone app

LensFace shows the face's screen on an iPhone or iPad, a few times a second, and works it from there:

* **Face**: the screen, which can be touched. A tap, a swipe or a finger held down is sent when the finger
  lifts, and the face plays it as it was made. Under it are the face's two buttons; holding *Left* is holding
  the left button. A field at the bottom sends a typed question, which the face answers aloud. A sleeping
  face has a *Wake* button.
* **Settings** (the sliders button on the Face tab): the screen's brightness and the speaker's volume, as
  wide sliders that a finger drags sideways, the colour behind the face, in the system's colour picker, and
  the face's [name](#its-name). The face follows a slider as it moves and saves where it stops.
* **Chats**, **Scripts** and **Skills**: as in LensFlash. Chats are copied to the iPhone; scripts can be
  started, stopped, changed and added; skills changed and added.

A face knows one token, the one LensFlash made when the Mac paired with it. The iPhone doesn't pair with
the face: it is handed the Mac's pairing, in one of two ways, and then finds the face on the network by the
id in its Bonjour advertisement.

* **From the Mac, over the network.** With LensFlash open on a Mac on the same Wi-Fi network, LensFace lists
  the Mac (LensFlash announces itself as `_lensflash._tcp`). Press *Pair*: both show a four-digit code, and
  *Pair* in LensFlash lets the iPhone in. From then on the iPhone asks that Mac which face it is paired with,
  so pairing the Mac with another face, or again with the same one, reaches the iPhone too. The paired
  iPhones are listed in LensFlash under *Watch ▸ iPhone*, where each can be removed. An iPhone can only ask
  for the pairing; it can't run commands on the Mac or approve them.
* **Through iCloud.** With *Share the pairing through iCloud* on in LensFlash, the pairing is kept in
  iCloud's key-value store, and LensFace on an iPhone signed in to the same iCloud account picks it up by
  itself. This needs a LensFlash signed with a provisioning profile, because the iCloud entitlement does:
  a development-signed build has it, the notarized Developer ID build that `scripts/release-flasher.sh`
  makes does not, and says so in place of the switch. LensFace has a switch to leave iCloud out.

The token reaches the iPhone over plain HTTP on your network, or through your iCloud account. With it the
iPhone can do to the face what LensFlash can, except tell it where the Mac is.

Touching the screen and pressing the buttons from afar need firmware with `POST /api/input` (after 0.3.0);
on older firmware LensFace still shows the screen, the chats, the scripts and the skills, and says that the
firmware wants updating. Build the app from the `LensFace` scheme of `flasher/LensFlash.xcodeproj`.
`flasher/Tests/fake-watch.py --mac 47900` stands in for a face and for LensFlash, to try it in the simulator.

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

## Its name

A face is called `LensFace-` and the last four digits of its address until you rename it, in LensFace on
the iPhone (*Settings*) or under *More settings ▸ Device* on the setup page. The name can be up to 32
characters, with no dot. Three things take it:

* the setup hotspot, which is called exactly that;
* the name LensFlash and LensFace list it by (its Bonjour name);
* its address on your network, which is the name in lower case with a dash for each run of anything that
  isn't a letter or a digit, and `.local` after it: *Desk Buddy* answers at `http://desk-buddy.local`.

The face leaves the network for a moment to take the new name. Saving a blank name goes back to the one it
came with. The pairing with the Mac is not affected: the apps know a face by its id, not its name.

## Updates

The face never looks for updates by itself. Hold the left button for the menu, swipe to the second page
and tap *Update* (the face has to be on Wi-Fi), or press *Check for updates* under *More settings* on the setup page. It then looks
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

1. The face powers up and shows **"Set me up · Join Wi-Fi LensFace-XXXX"** (its name until you [give it another](#its-name)).
2. Join that open network from your phone. The captive portal should pop up the setup page. If it doesn't, browse to `http://192.168.71.1/`.
3. **Wi-Fi**: Scan, pick your network, enter the password, *Save & connect*. The face shows the new address (e.g. `http://192.168.1.42`). Open that from any device on your network.
4. **OpenRouter**: paste your key and press *Save & check key* (it's validated with `GET /api/v1/key`). Then *Load models*: the face fetches the chat (`output_modalities=text`), speech-to-text (`transcription`) and text-to-speech (`speech`) lists, and you pick one of each, plus a voice, and press *Save models*. Anything left unset uses a default, so a key is enough to start talking. *Icons* is the exception: it lists the image models (`image`), and until you pick one, scripts have no icons.

A saved network is joined on the channel it was last seen on, and rejoined as soon as the link drops (then
after 3, 5, 10, 15 and every 30 seconds). After a minute offline the hotspot comes back.

Everything else on the page (lens, eyes, iris, cut-out, expressions, overlays, listening, colours)
updates the face live and is saved in flash. *Download config* / *Load config* move settings between faces.

## Buttons

| Where | Right button | Left button |
|---|---|---|
| Face | press: start a chat | press: sleep · hold: menu |
| Chat: listening | press: send the question | press: end the chat |
| Chat: thinking / speaking | press: interrupt and listen | press: end the chat |
| Asleep | press: wake | press: wake |
| Menu / Wi-Fi | press: join (password entry) | press: back |
| Timers / notes | | press: back |
| Timer or reminder ringing | press: silence it | press: silence it |

The menu has large buttons on pages that follow your finger; swipe sideways to turn them. The first page has
*Scripts* (tap one to run it) and *History* (the last chats, to scroll through). The last page
shows the battery level, power source and voltage (the board has no current sensor, so not the draw), and
the Wi-Fi address.

The second page has *Brightness* and *Volume* as wide sliders, filled from the left: drag a finger sideways
along one, or tap where the level should be. The screen and the speaker follow as you drag, and the level is
saved when the finger lifts. (To turn the page from there, swipe beside the sliders or between them.)
*Background* opens a colour wheel, with the hue around it and paler colours towards the middle, over a slider
from black to that colour; the left button goes back to the menu.

Hold a finger on the face to see your notes and reminders, one to a page; swipe sideways to turn them, and up or down when a long one runs past its card.
While a timer runs, an orange pill under the clock counts down the one that ends first; tap it for the
list of timers, which scrolls. The cross on a card removes it. The setup page lists the notes and reminders
too, and `GET /api/notes` gives them as JSON.

### Sleep

A press of the left button puts the face to sleep to save the battery, while it stays on Wi-Fi: the setup
page still answers, and timers and reminders still ring. The screen, microphone, speaker codec, motion sensor
and touch are switched off, the setup hotspot goes away, the radio wakes only for every third beacon of the
router, and the chip dozes in between. Either button wakes it in about a quarter of a second, with Wi-Fi
already up. `POST /api/action` with `{"sleep":true}` or `{"sleep":false}` does the same.

The board can't measure its own current, so `/api/state` reports the share of the sleep the chip spent
dozing instead (`device.power`); on a quiet network it is over 90%. A lost network is looked for once a
minute while asleep. The chip doesn't doze while a computer is on the other end of the USB cable, because
dozing stops its USB port; on a charger or the battery it does.

Awake, the hotspot stays on by default (*Keep setup hotspot on* on the setup page), which keeps the radio on all
the time. Switching it off saves power while the face is awake too.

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

### "Lens"

Say **"lens"** and the face gives a short buzz and starts listening, as if the right button had been
pressed, but hands-free: the question is sent when you stop talking for about a second, and after
the answer it listens again. If you go on talking before the face starts to
speak, it drops the answer and listens again, with the new words joined to the earlier ones. The sound is
transcribed first, beside the answer being prepared, so a door or a cough changes nothing; words confirmed
just after the answer began to play stop it.
If you paused in the middle of a thought, the model can also choose to say nothing
and keep listening (its `keep_listening` tool); what you say next, including anything said while it was
deciding, is joined to what you said before. If nothing more comes within 5 seconds it answers what it has. The
chat ends when nobody says anything for 8 seconds, when you ask it to stop listening (the model has a
`stop_listening` tool for "that's all", "thanks, bye" and the like), or with the left button. Say "lens"
while it is thinking or speaking and it stops at once, buzzes and listens to you instead. The buzz is
next to the microphone, so the first quarter of a second after it is not heard. Chats started with the
button work as before, and the buttons work in a hands-free chat too.

* **Where it runs**: on the device. A small network (about 50,000 weights) scores the microphone 16 times a
  second; nothing leaves the device until the word is heard and a chat starts. *Listen for "lens"* on the
  setup page switches it off.
* **Hearing you over itself**: the microphone sits next to the speaker and hears the face about as loudly as
  the face is played. An echo canceller (an adaptive filter in the frequency domain, after Speex's) takes
  the face's own voice out of the microphone, so "lens" gets through and the transcript isn't the face
  talking to itself. The speaker and microphone run from one thread, a block out for every block in, which
  keeps the delay between them fixed; the canceller finds that delay (a fifth to a quarter of a second) by itself.
* **Teaching it your voice**: the setup page can tune the network to you. Record yourself saying "lens"
  thirty times or so through the face's own microphone, then some ordinary talk, and press *Train*. The
  browser trains the network's last two layers on those recordings (a few seconds, with the face's own
  code compiled to WebAssembly), together with samples of other voices and of the sounds the network
  finds hardest to reject, so that it doesn't forget everyone else or start waking at anything you say.
  It tests the result on recordings it held back and shows the figures before and after; *Save to face*
  keeps the tuned layers in flash, and *Reset to original* drops them. Tried on synthetic
  voices that the shipped network caught 2 to 5 times in 24, tuning on about 25 recordings raised that
  to 9 to 18, with no new false wakes and other voices nearly as before. A firmware update with a new
  network drops the tuning. The *Sensitivity* slider moves the score needed to wake, either way.
* **Asleep**: the microphone is off while the face sleeps, so "lens" doesn't wake it; a button does.
* **How good it is**: the network has only ever heard synthetic voices in simulated rooms (see
  [`wake/README.md`](wake/README.md)). On voices and rooms it wasn't trained on, it catches about 4 in 5
  "lens" when the face is quiet and about half while the face is talking (fewer the louder the face is
  compared with you, so say it firmly or turn the volume down), with about 4 false starts per hour of
  non-stop talk nearby. A voice from a different speech synthesiser does much worse, so real voices will
  vary. A false start ends by itself: the chat closes after 8 seconds without speech.
* **A noisy room**: what counts as speech is judged against the room's own level, and a level that holds
  steady for a second (a fan, a hum) is taken for the room, not a voice. Sounds that come and go, a television
  above all, can still pass for a question.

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
* **Privacy**: the wake word is recognised on the device and nothing is sent while it waits for it. During
  a chat, what the microphone hears once someone speaks goes to OpenRouter and the provider of the model,
  until the chat is ended. A false wake starts a chat like a real one. *Teach it your voice* records up to 20 seconds from the microphone for the setup page, which anyone on the same network can open; the face buzzes and shows *Recording* for as long as it does. The city, memories, notes, timers and reminders go to the
  chat model.

## Skills

A skill is a set of instructions the assistant keeps for a kind of task. Describe one ("learn how to make a
pour-over coffee and walk me through it when I ask", "when I say good night, set a timer for the laundry and
tell me tomorrow's weather") and it works out the steps, searching the web if it needs to, and saves them with
its `skill` tool. Only each skill's name and one-line description go with every question; the assistant reads
the whole skill when a question calls for it. Skills are listed, edited and removed in LensFlash. One comes
with the firmware, `scripting`, which is how the assistant knows how to write scripts.

## Scripts

Ask for something to see or touch ("make a counter I can tap", "a dice game", "show my Mac's processor load")
and the assistant writes a script, checks that it compiles, saves it and runs it when you ask. Scripts are
kept on the face: run them from the menu's *Scripts* page, by asking, or from LensFlash, where they can also
be written and changed by hand. Hold the left button to leave a script. Ask for a change ("make the dice
red") and the assistant reads the script and saves it again with the change.

With an image model chosen under *Models* on the setup page, each script gets an icon, which the *Scripts*
page and LensFlash show; without one a script shows its first letter. The assistant says what the icon
should show when it saves a script, and draws another when you ask ("give the dice game a new icon"). The
face asks the model (`POST /api/v1/images`) once the chat is over, since a picture takes up to a minute or
two, reads the PNG or JPEG that comes back a row at a time, and keeps it as a 96×96 PNG beside the script.

A script is a [Rhai](https://rhai.rs) program with the screen to itself: it draws a frame, calls `show()`
and loops. It can read the touch screen, both buttons, the motion sensor (raw acceleration and turning, for games that steer by tilting), the microphone's level and the
battery; draw shapes and text; buzz, play tones, speak, record and transcribe speech; switch the light and
the screen's brightness; make web requests, ask the chat model, and run read-only commands on the paired Mac;
keep values between runs; and read and write the I2C bus the board's chips are on. The whole list is in
[`script/src/guide.md`](script/src/guide.md), which is also what the assistant reads.

```
let count = 0;
loop {
    clear("black");
    if tap_button("Count", 153, 290, 160, 64, "orange") || pressed("b") { count += 1; }
    bold(`${count}`, 233, 220, 62, "white");
    show();
}
```

To try a script without a face, `cargo run -p face-sim --bin script-demo -- my.rhai out.png` runs it with
stand-ins for the hardware and saves the frame it drew.

Presses are felt and seen: a click of either button gives a short buzz while a script runs, and a button
drawn with `tap_button` dims under the finger and buzzes as it is pressed.

## HTTP API

| Method | Path | Body / query |
|---|---|---|
| GET | `/api/state` | → `{config, device:{name, host, net, has_key, key_hint, models, version, update:{phase, latest, percent, error}, free_heap, power:{asleep, now, last_sleep}}}` |
| POST | `/api/config` | face config object, merged into the saved one; with `?try=1` it is shown but not saved, until the next change that is |
| POST | `/api/name` | `{name}` → `{name, host}`: what the face is called (see [Its name](#its-name)); blank for the name it came with |
| POST | `/api/action` | any of `{"sleep":true}`, `{"expr":"happy"}`, `{"overlay":"loading"}`, `{"listen":true}`, `{"speak":"hi"}`, `{"stop":true}`, `{"loading":"text"}`, `{"alert":{"title","body","secs"}}` |
| GET | `/api/scan` | → `[{ssid, rssi, secure}]` |
| POST | `/api/wifi` · `/api/wifi/forget` | `{ssid, pass}` |
| POST | `/api/openrouter/key` | `{key}` (empty removes it) |
| GET / POST | `/api/openrouter/models` | `?kind=chat\|stt\|tts\|image` / `{chat, stt, tts, voice, image}` |
| GET | `/api/openrouter/voices` | `?model=` → `{voices}` |
| GET | `/api/notes` | → `{reminders:[{id, text, at, missed}], notes:[{id, text}]}`; `at` is local, like `2026-12-28T17:30` |
| POST | `/api/update` | look for a newer release and install it |
| POST | `/api/reboot` | |

For LensFlash. `POST /api/pair` with `{name, host, port, token}` asks the face to pair and returns the
`code` it shows; `GET /api/pair` says how that stands. Everything else needs the paired Mac's token as
`Authorization: Bearer …`:

| Method | Path | Body / query |
|---|---|---|
| POST | `/api/mac/hello` · `/api/unpair` | `{host, port, name}`: where the Mac is now |
| GET | `/api/chats` · `/api/chat?id=` | → `{chats:[{id, at, title, turns, bytes}]}` · `{turns:[{t, q, a, tools}]}` |
| POST | `/api/chat/remove` | `{id}` |
| GET | `/api/skills` · `/api/skill?name=` | → `{skills:[{name, description, builtin, bytes}]}` · `{name, description, instructions, builtin}` |
| POST | `/api/skill` · `/api/skill/remove` | `{name, description, instructions}` · `{name}` |
| GET | `/api/scripts` · `/api/script?name=` | → `{scripts:[{name, description, bytes, icon}], running, error, log, icons:{model, drawing, error}}` · `{name, description, code}` |
| POST | `/api/script` | `{name, description, code}`; 400 with the mistake and its line if it doesn't compile |
| POST | `/api/script/run` · `/stop` · `/remove` | `{name}` |
| GET / POST | `/api/script/icon` | `?name=` → the icon, a 96×96 PNG (404 without one) / `{name, text}` draws a new one, of `text` if given |
| GET | `/api/screen` | what is on the screen now: `LFS1`, width and height (16 bits, low byte first), then runs of a length (16 bits) and red, green, blue; 409 while asleep |
| POST | `/api/ask` | `{text}`: a typed question, answered aloud and kept in the chat history; 409 while busy |
| POST | `/api/input` | `{button}`: `left`, `right` or `hold` (the left one held), as if pressed on the face, so a sleeping face only wakes; or `{touch: [[x, y, ms], …]}`: one finger's way across the screen, at most 64 points with the milliseconds since it came down, played as it was made |
| GET | `/api/log` | the face's last log lines, as text |
| POST | `/api/firmware` | an app image as the body: written to the other slot, checked, then the face restarts into it |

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
cargo test -p lens-script               # the script engine, against a pretend board
cargo test -p lens-icon                 # a model's reply, PNG or JPEG, down to an icon
cargo run -p face-sim --release -- out  # PNGs of every expression/overlay/listening state
```

The echo canceller and the wake word are in `face-core` (`aec.rs`, `wake.rs`) with tests of their own, and
`face-sim --bin voice` runs recordings through them. A firmware built with `--features capture` adds
`GET /api/debug/record?secs=N` (what the microphone heard, what was played and what was left, interleaved
16-bit samples) `POST /api/debug/play` (16 kHz mono samples to play) and `POST /api/debug/hear` (samples added to the
microphone, as if someone had spoken) for measuring on the device; release builds leave them out.

## Status

* **Tested here**: `face-core` (unit tests, pixel-exact incremental rendering, renders match the
  browser prototype), the setup page (every flow against a mock of the API), the captive DNS responder.
* **Tested here, not yet on a face**: everything for LensFlash, the Mac, skills and scripts (firmware 0.3.0).
  The script engine and its drawing run against a pretend board (`cargo test -p lens-script`, `script-demo`);
  the Bonjour answers were checked against macOS's own browser (`face-sim --bin mdns-demo` with `dns-sd`);
  LensFlash's side (sandbox, approvals, pairing code) has checks in `flasher/Tests/ManagerChecks.swift` and a
  stand-in face, `flasher/Tests/fake-watch.py`. The firmware's part of it compiles and has not run on a device:
  the file volume, the pairing prompt, the script screen and the new menu pages want a first look there.
  So do the scripts' icons: reading a model's reply down to an icon is tested (`cargo test -p lens-icon`),
  but no request has gone to an image model from a face yet.
* **Tested here, not yet on a face or an iPhone**: LensFace. It ran in the simulator against the stand-in
  face and a stand-in for LensFlash (`fake-watch.py --mac`): finding the Mac, pairing, the screen, touches,
  buttons, sleep and wake, chats, scripts and skills. LensFlash's side of pairing an iPhone has checks in
  `ManagerChecks.swift`, over a real socket; its window for it has not been seen running. The firmware's
  `/api/input` compiles and has not run on a device. Sharing through iCloud has not been tried between two
  devices.
* **Check on the device**: panel offset (`X_OFF`) if
  there's a 1-px edge; drop `pclk_hz` to 40 MHz if you see noise. Serial log prints render ms/frame
  every 10 s.
* **Tried on the device with synthetic speech fed in place of the microphone**: the whole chat, including
  search, page fetch, memory across a restart, place and time.
