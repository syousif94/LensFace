# Training the wake word

The face listens for "lens" with a small network in `face-core/src/wake.rs`; its weights are
`face-core/src/wake.bin`. Everything here makes that file on a Mac, from synthetic speech and simulated
rooms; no recordings of the device or of you are needed.

```sh
cd wake
python3.11 -m venv .venv && .venv/bin/pip install numpy scipy soundfile torch piper-tts
cargo build -p face-sim --release --bin voice   # the firmware's echo canceller and feature code, for the Mac

.venv/bin/python tts.py            # voices saying "lens", words like it and sentences (Piper, 904 speakers)
.venv/bin/python sim.py train 3000 # 25 hours of what the microphone would hear
.venv/bin/python sim.py eval 1200  # 10 hours with voices and speech the training never hears
.venv/bin/python sim.py say 300    # the macOS voices, for testing only
.venv/bin/python train.py 12000    # trains, reports, and replaces ../face-core/src/wake.bin
.venv/bin/python train.py 0        # measures and exports the network trained last, without training
```

`tts.py` downloads a Piper voice from Hugging Face, and `sim.py` expects LibriSpeech (`dev-clean`,
`train-clean-100`, `test-clean` from openslr.org) under `data/libri/` as the real speech that must not wake
the face. `kokoro_tts.py` adds a second speech engine for variety; it needs its own environment
(`.venv-kokoro`, with `kokoro` and torch 2.6), and `sim.py` uses its clips when they exist.

How it fits together:

* **`sim.py`** builds 30-second streams: a person at some distance in some room saying the wake word, similar
  words and ordinary sentences, with noise, music, clicks or other people, and in most streams the face
  itself talking through a model of its small speaker, louder than the person and delayed as the device's
  audio buffers delay it. Each stream goes through `face-sim --bin voice`, which is the firmware's own echo
  canceller and feature code, so the network trains on exactly what the device will give it.
* **`train.py`** trains the network in PyTorch, picks the lowest threshold that keeps false wakes under five
  per hour of the unseen data (which is nearly all talk; the firmware also wants two scores in a row), writes the weights, runs them through the Rust code and compares the scores
  with PyTorch's before replacing `wake.bin`.
* Words that sound the same ("lends", "lenses", "Len's") are left out of the look-alike set: nothing can
  tell them apart, and training against them only costs real wake words.

To use another word, change `WAKE`, `HARD` and `SAME` in `tts.py` and `sim.py`. Single short syllables
are the hardest case; a longer word needs less of everything.

The macOS voices are used only to test, never to train: their licence doesn't cover training models.

## Tuning to one voice

The setup page can train the network's last two layers further on its owner's voice (`../tune`, run in
the browser as WebAssembly). It trains against `../firmware/web/lens-bundle.bin.gz`, which belongs to one
network: `train.py` rewrites it whenever it writes a new `wake.bin`, and `bundle.py` does so on its own.
After changing `../tune` or the wake word code in `face-core`, run `../scripts/build-tune.sh` (once:
`rustup target add wasm32-unknown-unknown`). The same tuner runs on files:

```sh
gunzip -c ../firmware/web/lens-bundle.bin.gz > /tmp/bundle.bin
cargo run -p lens-tune --release -- ../face-core/src/wake.bin /tmp/bundle.bin out.tail word1.raw word2.raw -- talk1.raw
```

Each recording is 16-bit mono at 16 kHz: the word said every couple of seconds, or ordinary talk without
it. It prints what the tuning did to words it held back, and `out.tail` is what the page would send to
the face.
