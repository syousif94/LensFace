"""Speak the wake word, words that sound like it, and ordinary sentences in many synthetic voices.

    .venv/bin/python tts.py

Writes data/tts/<kind>.npz for kind in pos, hard, sent (train voices) and the same with `-eval`
(voices the training never hears), each an array of 16 kHz int16 clips trimmed to the speech. The
macOS `say` voices are a second, unrelated synthesiser, used for testing only: data/tts/say-pos.npz
and say-hard.npz.
"""

import glob
import multiprocessing as mp
import os
import random
import subprocess
import sys
import tempfile

import numpy as np
from scipy.signal import resample_poly

HERE = os.path.dirname(os.path.abspath(__file__))
VOICE = os.path.join(HERE, "data/piper/en_US-libritts_r-medium.onnx")
OUT = os.path.join(HERE, "data/tts")
SPEAKERS = 904
EVAL_FROM = 800

WAKE = ["Lens.", "Lens.", "Lens!", "Lens!", "Lens?", "Lens,", "Hey Lens.", "Hey, Lens!", "Okay Lens.", "Oh, Lens."]
# Close in sound, or containing the word's sounds; none should wake the face.
HARD = """lends lend lent glens Len Lenny Lent's length lengths lands land lance glance plans clans less lest let's
lets lenses lensing wins lynx links lines loans lawns lungs leans lean learns lanes tens ten pens hens dens men's
fence sense tense dense hence pence cleanse friends trends ends bends sends blends defense intense license silence
balance violins melons talents Allen's Helen's Ellen's elements eleven lemons lesson lessons listen listens London
landed blend splendid challenge excellence parallels jealous else elves else's lends itself lent me a lens cap
lensed lense length of lanes and Lance's dance chance once pants plants planned lunch launch learn linen Lynn's
limbs lips list lists last lost lust left lift loft Glenn Glenn's Ben's Ken's Jen's when's then wrens yens zen
bells sells tells wells yells smells spells shells helps health wealth self shelf twelve realms films elms
Alex relax reflex complex flex necks next text decks lakes legs logs lids leads loads lens-like
lemonade legend legends letter letters level levels lever leather weather feather never clever seven heaven
"""
PHRASES = [
    "he lends me money", "the length of it", "she lent it out", "ten lanes of traffic", "all the glens", "less and less",
    "let's go then", "it makes sense", "the fence is tall", "my friends are here", "plans for later", "he leans back",
    "glance at this", "a dense fog", "learns quickly", "blends well", "in silence", "eleven lemons", "listen to this",
    "Len said so", "Helen's here", "the land is flat", "lines and links", "ends meet", "tens of them", "the lynx ran",
]


def speech(pcm, rate):
    """Resample to 16 kHz and cut the silence off both ends."""
    x = resample_poly(pcm.astype(np.float32), 320, 441) if rate == 22050 else pcm.astype(np.float32)
    win = 160
    n = len(x) // win
    if n < 5:
        return None
    level = np.sqrt((x[: n * win].reshape(n, win) ** 2).mean(1))
    loud = np.nonzero(level > level.max() * 10 ** (-38 / 20))[0]
    a, b = max(loud[0] - 1, 0) * win, min(loud[-1] + 2, n) * win
    x = x[a:b]
    return np.clip(x * (20000.0 / max(np.abs(x).max(), 1.0)), -32768, 32767).astype(np.int16)


_voice = None


def synth(job):
    global _voice
    from piper import PiperVoice, SynthesisConfig

    if _voice is None:
        import onnxruntime

        _voice = PiperVoice.load(VOICE)
        # one thread each: the pool already uses every core
        opts = onnxruntime.SessionOptions()
        opts.intra_op_num_threads = 1
        _voice.session = onnxruntime.InferenceSession(VOICE, sess_options=opts, providers=["CPUExecutionProvider"])
    text, speaker, seed = job
    r = random.Random(seed)
    cfg = SynthesisConfig(speaker_id=speaker, length_scale=r.uniform(0.75, 1.4), noise_scale=r.uniform(0.35, 0.95), noise_w_scale=r.uniform(0.5, 1.1))
    chunks = list(_voice.synthesize(text, cfg))
    if not chunks:
        return None
    return speech(np.concatenate([c.audio_int16_array for c in chunks]), _voice.config.sample_rate)


def sentences(n, r):
    """Stretches of a few words from the LibriSpeech transcripts, without the wake word."""
    lines = []
    for path in glob.glob(os.path.join(HERE, "data/libri/LibriSpeech/dev-clean/*/*/*.trans.txt")):
        lines += [l.split(" ", 1)[1].strip().lower() for l in open(path)]
    out = []
    while len(out) < n:
        words = r.choice(lines).split()
        k = r.randint(2, 12)
        at = r.randrange(max(len(words) - k, 1))
        s = " ".join(words[at : at + k])
        if "lens" not in s and len(s) > 6:
            out.append(s.capitalize() + r.choice([".", ".", "?", "!"]))
    return out


def save(name, clips, texts):
    clips = [(c, t) for c, t in zip(clips, texts) if c is not None and len(c) > 1600]
    arr = np.empty(len(clips), dtype=object)
    arr[:] = [c for c, _ in clips]
    np.savez(os.path.join(OUT, name), clips=arr, texts=np.array([t for _, t in clips]))
    secs = sum(len(c) for c, _ in clips) / 16000
    print(f"{name}: {len(clips)} clips, {secs / 60:.1f} min", flush=True)


def say_voices():
    out = subprocess.run(["say", "-v", "?"], capture_output=True, text=True).stdout
    names = []
    for line in out.splitlines():
        name, rest = line[:20].strip(), line[20:]
        # novelty voices sing or whisper
        if rest.strip().startswith("en_") and name.split(" (")[0] not in {"Bells", "Boing", "Bubbles", "Cellos", "Wobble", "Zarvox", "Trinoids", "Organ", "Jester", "Whisper", "Bad News", "Good News", "Bahh", "Albert", "Superstar"}:
            names.append(name)
    return names


def say(text, voice, rate):
    with tempfile.TemporaryDirectory() as d:
        path = os.path.join(d, "a.wav")
        r = subprocess.run(["say", "-v", voice, "-r", str(rate), "-o", path, "--data-format=LEI16@16000", text], capture_output=True)
        if r.returncode != 0 or not os.path.exists(path):
            return None
        import soundfile

        pcm, sr = soundfile.read(path, dtype="int16")
        return speech(pcm, sr) if sr == 16000 else None


def main():
    os.makedirs(OUT, exist_ok=True)
    r = random.Random(1)
    hard = sorted(set(HARD.split()) - {"a", "me", "of", "and", "itself", "lens", "cap", "lens-like"})
    with mp.Pool(max(mp.cpu_count() - 2, 2)) as pool:
        for tag, speakers, scale in [("", range(EVAL_FROM), 1.0), ("-eval", range(EVAL_FROM, SPEAKERS), 0.3)]:
            speakers = list(speakers)
            jobs = [(r.choice(WAKE), s, r.random()) for s in speakers for _ in range(5)]
            save("pos" + tag, pool.map(synth, jobs, chunksize=16), [j[0] for j in jobs])
            words = [w.capitalize() + r.choice([".", "!", "?", ","]) for w in hard] + [p.capitalize() + "." for p in PHRASES]
            jobs = [(w, r.choice(speakers), r.random()) for w in words for _ in range(int(10 * scale) + 1)]
            save("hard" + tag, pool.map(synth, jobs, chunksize=16), [j[0] for j in jobs])
            jobs = [(s, r.choice(speakers), r.random()) for s in sentences(int(2500 * scale), r)]
            save("sent" + tag, pool.map(synth, jobs, chunksize=16), [j[0] for j in jobs])
    if sys.platform == "darwin":
        voices = say_voices()
        print(len(voices), "say voices", flush=True)
        jobs = [(t.strip(".,!?"), v, rate) for v in voices for t in ["Lens", "Lens", "Hey Lens"] for rate in [r.randint(140, 220)]]
        save("say-pos", [say(*j) for j in jobs], [j[0] for j in jobs])
        jobs = [(r.choice(hard), v, r.randint(140, 220)) for v in voices for _ in range(12)]
        save("say-hard", [say(*j) for j in jobs], [j[0] for j in jobs])


if __name__ == "__main__":
    main()
