"""More voices for the training set, from a second synthesiser (Kokoro), blended in pairs.

    .venv-kokoro/bin/python kokoro_tts.py [part]     # run a few parts side by side: it is slow

Kokoro needs an older PyTorch than the training does, hence its own environment:
    uv venv --python 3.11 .venv-kokoro && uv pip install --python .venv-kokoro/bin/python torch==2.6.0 kokoro soundfile scipy numpy
Writes data/tts/kokoro-pos<part>.npz, kokoro-hard<part>.npz and kokoro-sent<part>.npz in the format of tts.py.
"""

import random
import sys

import numpy as np
from scipy.signal import resample_poly

import tts

VOICES = """af_alloy af_aoede af_bella af_heart af_jessica af_kore af_nicole af_nova af_river af_sarah af_sky am_adam am_echo am_eric
am_fenrir am_liam am_michael am_onyx am_puck am_santa bf_alice bf_emma bf_isabella bf_lily bm_daniel bm_fable bm_george bm_lewis""".split()


def main():
    from kokoro import KPipeline

    part = sys.argv[1] if len(sys.argv) > 1 else ""
    r = random.Random("kokoro" + part)
    pipes = {c: KPipeline(lang_code=c, repo_id="hexgrad/Kokoro-82M") for c in "ab"}
    packs = {v: pipes[v[0]].load_voice(v) for v in VOICES}

    def speak(text):
        a, b = r.sample(VOICES, 2)
        k = r.random()
        voice = k * packs[a] + (1 - k) * packs[b]
        audio = [res.audio.numpy() for res in pipes[r.choice([a, b])[0]](text, voice=voice, speed=r.uniform(0.75, 1.35)) if res.audio is not None]
        if not audio:
            return None
        return tts.speech(resample_poly(np.concatenate(audio) * 32767, 2, 3), 16000)

    hard = sorted(set(tts.HARD.split()) - {"a", "me", "of", "and", "itself", "lens", "cap", "lens-like"})
    for name, texts in [
        ("kokoro-pos", [r.choice(tts.WAKE) for _ in range(400)]),
        ("kokoro-hard", [w.capitalize() + r.choice(".!?,") for w in r.sample(hard, 140)] + [p.capitalize() + "." for p in tts.PHRASES]),
        ("kokoro-sent", tts.sentences(100, r)),
    ]:
        tts.save(name + part, [speak(t) for t in texts], texts)


if __name__ == "__main__":
    main()
