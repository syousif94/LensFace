"""Simulate what the face's microphone hears, and run it through the face's own code.

    .venv/bin/python sim.py train 3000      # data/sets/train.npz; add --listen to keep a few as WAV files
    .venv/bin/python sim.py eval 600        # data/sets/eval.npz, voices and speech the training never hears
    .venv/bin/python sim.py say 300         # the wake word from the macOS voices, for testing only

Each stream is 30 s in one room: someone at some distance saying the wake word, similar words and
ordinary sentences; perhaps other people talking, noise, clicks or music; and, in most streams, the face
itself talking through its small speaker, which the microphone hears far louder than the person. The
streams go through `face-sim --bin voice` (the firmware's echo canceller and feature code), and what
comes back is stored with where each wake word ended.
"""

import glob
import multiprocessing as mp
import os
import re
import subprocess
import sys
import tempfile

import numpy as np
import soundfile
from scipy.signal import butter, fftconvolve, lfilter, sosfilt

HERE = os.path.dirname(os.path.abspath(__file__))
RATE = 16000
SECS = 30
N = RATE * SECS
BLOCK = 256
MELS = 40
VOICE_BIN = os.path.join(HERE, "../target/release/voice")

SAME = re.compile(r"\b(lends|lens|lense|lensed|lenses|lensing|glens|glenn's|lent's|len's)\b")
# Events in a stream: the wake word, a word like it, a synthetic sentence, someone reading.
KINDS = ["pos", "hard", "sent", "real"]

_src = None


def db(x):
    return 10 ** (x / 20)


def rms(x):
    return float(np.sqrt(np.mean(np.square(x, dtype=np.float64)) + 1e-9))


class Sources:
    def __init__(self, split):
        tts = os.path.join(HERE, "data/tts")
        tag = "" if split == "train" else "-eval"

        def load(name):
            out = []
            for path in sorted(glob.glob(os.path.join(tts, name + ".npz"))):
                d = np.load(path, allow_pickle=True)
                # words a person couldn't tell from the wake word are left out: not it, but not wrong either
                out += [c for c, t in zip(d["clips"], d["texts"]) if "hard" not in name or not SAME.search(str(t).lower())]
            return out

        self.pos, self.hard, self.sent = load("pos" + tag), load("hard" + tag), load("sent" + tag)
        if split == "say":
            self.pos, self.hard = load("say-pos"), load("say-hard")
        elif split == "train":
            self.pos += load("kokoro-pos*")
            self.hard += load("kokoro-hard*")
            self.sent += load("kokoro-sent*")
        libri = os.path.join(HERE, "data/libri/LibriSpeech")
        sets = ["test-clean"] if split != "train" else ["dev-clean"] + (["train-clean-100"] if os.path.exists(os.path.join(HERE, "data/libri/train100.done")) else [])
        self.libri = sorted(f for s in sets for f in glob.glob(os.path.join(libri, s, "*/*/*.flac")))

    def real(self, r, secs=None):
        """A stretch of someone reading aloud."""
        x, _ = soundfile.read(self.libri[r.integers(len(self.libri))], dtype="float32")
        x = x * 32768
        if secs is not None:
            n = int(secs * RATE)
            while len(x) < n:
                more, _ = soundfile.read(self.libri[r.integers(len(self.libri))], dtype="float32")
                x = np.concatenate([x, more * 32768])
            at = r.integers(len(x) - n + 1)
            x = x[at : at + n]
        return x

    def clip(self, r, kind):
        if kind == "real":
            return self.real(r, r.uniform(1.0, 5.0))
        pool = getattr(self, kind)
        if not pool:
            return self.real(r, r.uniform(1.0, 5.0))
        c = pool[r.integers(len(pool))].astype(np.float32)
        # played a little fast or slow: another pitch, pace and size of throat
        k = r.uniform(0.84, 1.2)
        return np.interp(np.arange(0, len(c) - 1, k), np.arange(len(c)), c).astype(np.float32)


def room(r, drr=None):
    """An impulse response: the direct sound, a few early echoes and a decaying tail."""
    rt60 = r.uniform(0.12, 0.8)
    n = int(rt60 * RATE)
    t = np.arange(n) / RATE
    tail = r.standard_normal(n) * np.exp(-6.9 * t / rt60)
    tail[: int(0.002 * RATE)] = 0
    for _ in range(r.integers(0, 5)):
        tail[r.integers(int(0.003 * RATE), int(0.03 * RATE))] += r.uniform(-3, 3)
    drr = r.uniform(-2, 20) if drr is None else drr
    tail *= db(-drr) / np.sqrt(np.sum(tail**2))
    h = tail
    h[0] = 1.0
    return h.astype(np.float32)


def colour(r, n):
    """Noise from hiss to rumble."""
    x = r.standard_normal(n).astype(np.float32)
    kind = r.integers(4)
    if kind == 1:  # pink-ish
        x = lfilter([0.05], [1, -0.95], x) + 0.3 * x
    elif kind == 2:  # rumble
        x = lfilter([0.01], [1, -0.99], x)
    elif kind == 3:  # a fan or a hiss: a band
        lo = r.uniform(100, 3000)
        x = sosfilt(butter(2, [lo, min(lo * r.uniform(1.5, 4), 7800)], "band", fs=RATE, output="sos"), x)
    return x


def music(r, n):
    """Notes with harmonics that start and fade, standing in for music."""
    x = np.zeros(n, dtype=np.float32)
    t = 0
    while t < n:
        dur = int(r.uniform(0.1, 1.2) * RATE)
        f = 110 * 2 ** (r.integers(0, 36) / 12)
        k = np.arange(min(dur, n - t)) / RATE
        note = sum(np.sin(2 * np.pi * f * h * k + r.uniform(0, 6)) / h ** r.uniform(0.7, 2) for h in range(1, 7) if f * h < 7500)
        x[t : t + len(k)] += (note * np.minimum(k * 80, 1) * np.exp(-k * r.uniform(1, 8))).astype(np.float32)
        t += int(dur * r.uniform(0.3, 1.2))
    return x


def clicks(r, n):
    x = np.zeros(n, dtype=np.float32)
    for _ in range(r.integers(3, 40)):
        at = r.integers(n - 400)
        k = r.integers(20, 400)
        x[at : at + k] += r.standard_normal(k) * np.exp(-np.arange(k) / r.uniform(5, 80)) * r.uniform(0.2, 1)
    return x


def speaker(r, far):
    """The face's speaker as the microphone next to it hears it: thin, slightly distorted, short."""
    x = far / 32768.0
    x = sosfilt(butter(2, r.uniform(250, 800), "high", fs=RATE, output="sos"), x)
    if r.random() < 0.7:
        x = sosfilt(butter(2, r.uniform(4500, 7700), "low", fs=RATE, output="sos"), x)
    kind = r.integers(3)
    if kind == 0:
        x = x + r.uniform(0, 0.4) * x**2 + r.uniform(-0.8, 0) * x**3
    elif kind == 1:
        g = r.uniform(1, 6)
        x = np.tanh(g * x) / g
    # the case and the board: a few milliseconds of ringing, then the room far below
    n = r.integers(16, 96)
    h = r.standard_normal(n) * np.exp(-np.arange(n) / r.uniform(3, 20))
    h[r.integers(0, 4)] += r.choice([-1, 1]) * r.uniform(2, 5)
    h = np.concatenate([h / np.sqrt(np.sum(h**2)), np.zeros(8)])
    tail = room(r, drr=r.uniform(10, 30))
    tail[0] = 0
    full = np.zeros(max(len(h), len(tail)), dtype=np.float32)
    full[: len(h)] += h
    full[: len(tail)] += tail
    return fftconvolve(x, full)[: len(far)].astype(np.float32)


def stream(job):
    """One stream: (mic, far, events, delay hint). `events` rows are (end sample, echo level in dB while
    it was said or -99, its level in dB, its kind as an index into KINDS, start sample)."""
    global _src
    split, seed = job
    if _src is None or _src[0] != split:
        _src = (split, Sources(split))
    src = _src[1]
    r = np.random.default_rng(seed)
    full = 32768.0

    # --- the face talking
    far = np.zeros(N, dtype=np.float32)
    echoing = r.random() < 0.65
    if echoing:
        t = int(r.uniform(0, 6) * RATE)
        level = full * db(r.uniform(-26, -13))
        real = r.random() < 0.3
        while t < N:
            end = min(t + int(r.uniform(2, 10) * RATE), N)
            while t < end:
                kind = "real" if real else ("sent" if r.random() < 0.9 else r.choice(["pos", "hard"]))
                c = src.clip(r, kind)[: end - t]
                far[t : t + len(c)] = c * (level / rms(c))
                t += len(c) + int(r.uniform(0.05, 0.4) * RATE)
            t = end + int(r.uniform(0.5, 7) * RATE)
        far = np.clip(far, -32768, 32767)
    echo = np.zeros(N, dtype=np.float32)
    delay = int(r.uniform(800, 5000))
    if echoing:
        e = speaker(r, far)
        active = np.abs(far) > 50
        e *= full * db(r.uniform(-38, -8)) / rms(e[active])
        echo[delay:] = e[: N - delay]
        if r.random() < 0.06:  # the audio stalled: later sound arrives with another delay
            at, d2 = int(r.uniform(5, 25) * RATE), int(r.uniform(800, 5000))
            echo[at:] = 0
            echo[max(at, d2) :] = e[max(at, d2) - d2 : N - d2]

    # --- the person
    near = np.zeros(N + RATE, dtype=np.float32)
    base = r.uniform(-46, -16)
    weights = np.array([0.38, 0.2, 0.12, 0.3]) if r.random() < 0.85 else np.array([0, 0.3, 0.2, 0.5])
    positives = []
    t = int(r.uniform(0.2, 3) * RATE)
    while t < N - 3 * RATE:
        kind = r.choice(["pos", "hard", "sent", "real"], p=weights)
        c = src.clip(r, kind)[: len(near) - t]
        gain = full * db(base + r.uniform(-5, 5)) / rms(c)
        near[t : t + len(c)] += c * gain
        t += len(c)
        positives.append([t, 0.0, 20 * np.log10(gain * rms(c) / full), KINDS.index(kind), t - len(c)])
        if kind == "pos":
            if r.random() < 0.5:  # straight on with the question
                t += int(r.uniform(0.03, 0.5) * RATE)
                c = src.clip(r, "sent" if r.random() < 0.5 else "real")[: len(near) - t]
                near[t : t + len(c)] += c * (full * db(base + r.uniform(-5, 5)) / rms(c))
                t += len(c)
                positives.append([t, 0.0, base, 3, t - len(c)])
        t += int((r.uniform(0.03, 0.4) if r.random() < 0.25 else r.uniform(0.4, 5)) * RATE)
    near = fftconvolve(near, room(r))[:N]
    for p in positives:
        a, b = max(p[0] - RATE // 2, 0), p[0]
        p[1] = 20 * np.log10(rms(echo[a:b]) / full) if rms(echo[a:b]) > 1 else -99.0

    # --- the room
    noise = colour(r, N)
    noise *= full * db(r.uniform(-74, -46)) / rms(noise)
    if r.random() < 0.3:
        b = fftconvolve(src.real(r, SECS), room(r, drr=r.uniform(-6, 6)))[:N]
        noise += b * (full * db(base - r.uniform(4, 25)) / rms(b))
    if r.random() < 0.25:
        m = fftconvolve(music(r, N), room(r, drr=r.uniform(-6, 10)))[:N]
        noise += m * (full * db(r.uniform(-58, -30)) / rms(m))
    if r.random() < 0.25:
        k = clicks(r, N)
        noise += k * (full * db(r.uniform(-45, -12)) / max(np.abs(k).max(), 1e-6))

    mic = near + echo + noise
    # the microphone: no rumble, and a tilt one way or the other
    mic = sosfilt(butter(1, r.uniform(40, 150), "high", fs=RATE, output="sos"), mic)
    tilt = r.uniform(-0.5, 0.5)
    mic = lfilter([1 + tilt, -tilt], [1], mic) if tilt > 0 else lfilter([1], [1 + tilt, -tilt], mic)
    mic = np.clip(mic, -32768, 32767).astype(np.int16)
    hint = max(delay - 96, 0) if r.random() < 0.6 else 0
    return mic, far.astype(np.int16), np.array(positives, dtype=np.float32).reshape(-1, 5), hint


def build(split, count, seed0, model=None, keep_audio=None):
    """Simulate `count` streams and return (features [count, frames, MELS] float16, scores, events with the stream first)."""
    frames = N // BLOCK
    feats = np.zeros((count, frames, MELS), dtype=np.float16)
    scores = np.zeros((count, frames), dtype=np.float32)
    positives = []
    with mp.Pool(max(mp.cpu_count() - 1, 2)) as pool, tempfile.TemporaryDirectory(dir=os.path.join(HERE, "data")) as tmp:
        batch = 200
        for start in range(0, count, batch):
            ids = range(start, min(start + batch, count))
            jobs = []
            for i, (mic, far, pos, hint) in zip(ids, pool.imap(stream, [(split, seed0 + i) for i in ids], chunksize=4)):
                mic.tofile(f"{tmp}/{i}.mic")
                far.tofile(f"{tmp}/{i}.far")
                jobs.append(f"{tmp}/{i}.mic\t{tmp}/{i}.far\t{tmp}/{i}\t{hint}")
                positives += [[i, *p] for p in pos]
                if keep_audio and i < 8:
                    os.makedirs(keep_audio, exist_ok=True)
                    soundfile.write(f"{keep_audio}/{split}{i}.wav", np.stack([mic, far], 1), RATE)
            open(f"{tmp}/jobs.tsv", "w").write("\n".join(jobs) + "\n")
            cmd = [VOICE_BIN] + (["--model", model] if model else []) + (["--audio"] if keep_audio and start == 0 else []) + [f"{tmp}/jobs.tsv"]
            subprocess.run(cmd, check=True, stderr=subprocess.DEVNULL)
            for i in ids:
                feats[i] = np.fromfile(f"{tmp}/{i}.feat", dtype="<f4").reshape(frames, MELS)
                scores[i] = np.fromfile(f"{tmp}/{i}.score", dtype="<f4")
                if keep_audio and i < 8:
                    out = np.fromfile(f"{tmp}/{i}.raw", dtype="<i2")
                    soundfile.write(f"{keep_audio}/{split}{i}-clean.wav", out, RATE)
                for ext in ("mic", "far", "feat", "score"):
                    os.remove(f"{tmp}/{i}.{ext}")
            print(f"{split}: {ids[-1] + 1}/{count}", flush=True)
    return feats, scores, np.array(positives, dtype=np.float32).reshape(-1, 6)


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    split, count = args[0], int(args[1])
    # a third argument makes another set of the same kind: `sim.py train 3000 2` writes train2.npz
    seed0 = {"train": 0, "eval": 10_000_000, "say": 20_000_000}[split] + (int(args[2]) * 100_000 if len(args) > 2 else 0)
    name = split + (args[2] if len(args) > 2 else "")
    os.makedirs(os.path.join(HERE, "data/sets"), exist_ok=True)
    feats, _, positives = build(split, count, seed0, keep_audio=os.path.join(HERE, "data/listen") if "--listen" in sys.argv else None)
    np.savez(os.path.join(HERE, f"data/sets/{name}.npz"), feats=feats, events=positives)
    words = positives[positives[:, 4] == 0]
    print(f"{name}: {count} streams, {len(words)} wake words, {np.mean(words[:, 2] > -90) * 100:.0f}% while the face talks")
