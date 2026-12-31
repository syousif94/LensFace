"""Train the wake word network on the simulated streams and write it out for the firmware.

    .venv/bin/python train.py [steps]

Reads data/sets/train*.npz and eval.npz (and say.npz if there), prints how many wake words are caught
against false alarms per hour, checks that the firmware's code gives the same scores, and writes
../face-core/src/wake.bin.
"""

import glob
import os
import struct
import sys

import numpy as np
import torch
import torch.nn as nn

HERE = os.path.dirname(os.path.abspath(__file__))
MELS = 40
BLOCK = 256
CHANNELS = (56, 80, 112, 112, 112)
# Frames after the block in which the word ended where the score should be high, and the frames around
# them where either answer is fine.
POS = (3, 14)
IGNORE = (-8, 22)
REST = 94
# False alarms per hour of simulated talk and noise the threshold is set for; the streams are nearly all
# talk, so a room gets far fewer. Words that sound like the wake word are counted apart, as the share of
# them that wakes the face.
ALARMS = 5.0


def layers():
    c1, c2, c3, c4, c5 = CHANNELS

    def sep(cin, cout, k, s):
        return [nn.Conv1d(cin, cin, k, s, groups=cin, bias=False), nn.BatchNorm1d(cin), nn.ReLU(), nn.Conv1d(cin, cout, 1, bias=False), nn.BatchNorm1d(cout), nn.ReLU()]

    return [nn.Conv1d(MELS, c1, 5, 2, bias=False), nn.BatchNorm1d(c1), nn.ReLU(), *sep(c1, c2, 5, 1), *sep(c2, c3, 5, 2), *sep(c3, c4, 5, 1), *sep(c4, c5, 8, 1), nn.Conv1d(c5, 1, 1)]


class Net(nn.Module):
    def __init__(self):
        super().__init__()
        self.body = nn.Sequential(*layers())

    def forward(self, x):  # [streams, frames, MELS] -> [streams, outputs]
        return self.body(x.transpose(1, 2)).squeeze(1)


def geometry(net):
    """Frames one output looks at, and frames between outputs."""
    span, stride = 1, 1
    for m in reversed([m for m in net.body if isinstance(m, nn.Conv1d)]):
        span = (span - 1) * m.stride[0] + m.kernel_size[0]
        stride *= m.stride[0]
    return span, stride


def targets(positives, streams, frames):
    """Per stream and frame: 1 where the word has just been said, 0 elsewhere, -1 where it doesn't matter."""
    t = np.zeros((streams, frames), dtype=np.int8)
    for s, end, *_ in positives:
        s, b = int(s), int(end) // BLOCK
        t[s, max(b + IGNORE[0], 0) : b + IGNORE[1] + 1] = -1
    for s, end, *_ in positives:
        s, b = int(s), int(end) // BLOCK
        t[s, b + POS[0] : b + POS[1] + 1] = 1
    return t


def load(pattern):
    feats, positives, base = [], [], 0
    for path in sorted(glob.glob(os.path.join(HERE, "data/sets", pattern))):
        d = np.load(path)
        feats.append(d["feats"])
        p = d["events"].copy()
        p[:, 0] += base
        positives.append(p)
        base += len(d["feats"])
    return np.concatenate(feats), np.concatenate(positives)


def score(net, feats, device):
    """Scores for whole streams, as the firmware would produce them: [streams, outputs]."""
    net.eval()
    out = []
    with torch.no_grad():
        for i in range(0, len(feats), 64):
            x = torch.from_numpy(feats[i : i + 64].astype(np.float32)).to(device)
            out.append(torch.sigmoid(net(x)).cpu().numpy())
    return np.concatenate(out)


def measure(scores, events, span, stride, frames):
    """For each threshold: the share of wake words caught, false alarms per hour away from any word like
    it, and the share of words like it that woke the face. Also each wake word's best score."""
    # the firmware wants two scores in a row over the threshold
    scores = scores.copy()
    scores[:, 1:] = np.minimum(scores[:, 1:], scores[:, :-1])
    hours = scores.shape[0] * frames * BLOCK / 16000 / 3600
    at = span - 1 + stride * np.arange(scores.shape[1])
    near = np.zeros(scores.shape, dtype=bool)
    words, alike = events[events[:, 4] == 0], events[events[:, 4] == 1]
    best = np.zeros(len(words), dtype=np.float32)
    for i, (s, end, *_) in enumerate(words):
        s, b = int(s), int(end) // BLOCK
        near[s] |= (at >= b + IGNORE[0]) & (at <= b + 30)
        hit = (at >= b) & (at <= b + 24)
        best[i] = scores[s, hit].max() if hit.any() else 0
    fooled = np.zeros(len(alike), dtype=np.float32)
    for i, (s, end, _, _, _, start) in enumerate(alike):
        s, a, b = int(s), int(start) // BLOCK, int(end) // BLOCK
        hit = (at >= a) & (at <= b + 24) & ~near[s]
        fooled[i] = scores[s, hit].max() if hit.any() else 0
        near[s] |= (at >= a) & (at <= b + 30)
    rows = []
    for thr in [0.3, 0.5, 0.7, 0.8, 0.9, 0.95, 0.97, 0.98, 0.99, 0.995, 0.998, 0.999]:
        alarms = 0
        for s in range(scores.shape[0]):
            last = -REST
            for j in np.nonzero((scores[s] >= thr) & ~near[s])[0]:
                if at[j] - last >= REST:
                    alarms += 1
                    last = at[j]
        rows.append((thr, float((best >= thr).mean()) if len(best) else 0.0, alarms / hours, float((fooled >= thr).mean()) if len(fooled) else 0.0))
    return rows, best


def report(name, scores, events, span, stride, frames):
    rows, best = measure(scores, events, span, stride, frames)
    print(f"--- {name}: {int((events[:, 4] == 0).sum())} wake words and {int((events[:, 4] == 1).sum())} words like it in {scores.shape[0] * frames * BLOCK / 16000 / 3600:.1f} h")
    print("threshold  caught  alarms/h  like it")
    for thr, caught, alarms, fooled in rows:
        print(f"   {thr:5.3f}   {caught * 100:5.1f}%   {alarms:6.2f}   {fooled * 100:5.1f}%")
    return rows, best


def choose(rows):
    """The lowest threshold with few enough false alarms."""
    ok = [r for r in rows if r[2] <= ALARMS]
    return ok[0] if ok else rows[-1]


def export(net, threshold, path):
    """Fold the batch norms into the convolutions and write the firmware's format."""
    mods = list(net.body)
    blob = b""
    count = 0
    i = 0
    while i < len(mods):
        conv = mods[i]
        w = conv.weight.detach().cpu().double()
        b = conv.bias.detach().cpu().double() if conv.bias is not None else torch.zeros(w.shape[0], dtype=torch.float64)
        i += 1
        if i < len(mods) and isinstance(mods[i], nn.BatchNorm1d):
            bn = mods[i]
            g = bn.weight.detach().cpu().double() / torch.sqrt(bn.running_var.cpu().double() + bn.eps)
            w = w * g[:, None, None]
            b = (b - bn.running_mean.cpu().double()) * g + bn.bias.detach().cpu().double()
            i += 1
        relu = i < len(mods) and isinstance(mods[i], nn.ReLU)
        i += relu
        depthwise = conv.groups > 1
        blob += struct.pack("<6I", int(depthwise), conv.kernel_size[0], conv.stride[0], conv.in_channels, conv.out_channels, int(relu))
        flat = w[:, 0, :] if depthwise else w.permute(0, 2, 1)
        blob += flat.contiguous().numpy().astype("<f4").tobytes() + b.numpy().astype("<f4").tobytes()
        count += 1
    open(path, "wb").write(b"LFW1" + struct.pack("<I", count) + blob + struct.pack("<f", threshold))


def main():
    steps = int(sys.argv[1]) if len(sys.argv) > 1 else 12000
    device = "mps" if torch.backends.mps.is_available() else "cpu"
    torch.manual_seed(0)
    rng = np.random.default_rng(0)
    feats, events = load("train*.npz")
    positives = events[events[:, 4] == 0]
    streams, frames, _ = feats.shape
    net = Net().to(device)
    span, stride = geometry(net)
    print(f"{streams} streams, {len(positives)} wake words; the network sees {span} frames, {sum(p.numel() for p in net.parameters())} weights")
    target = targets(positives, streams, frames)
    outs = 96
    crop = span + stride * (outs - 1)
    with_word = np.unique(positives[:, 0].astype(int))
    opt = torch.optim.AdamW(net.parameters(), lr=3e-3, weight_decay=1e-4)
    sched = torch.optim.lr_scheduler.OneCycleLR(opt, max_lr=3e-3, total_steps=max(steps, 1), pct_start=0.1)
    batch = 128
    for step in range(steps):
        net.train()
        # half the crops from streams with a wake word in them
        ids = np.where(rng.random(batch) < 0.5, rng.choice(with_word, batch), rng.integers(streams, size=batch))
        starts = rng.integers(frames - crop + 1, size=batch)
        x = np.stack([feats[i, s : s + crop] for i, s in zip(ids, starts)]).astype(np.float32)
        y = np.stack([target[i, s + span - 1 : s + crop : stride] for i, s in zip(ids, starts)])
        x = torch.from_numpy(x).to(device)
        # hide a band of pitch now and then, and add a little noise
        for b in np.nonzero(rng.random(batch) < 0.3)[0]:
            lo = rng.integers(MELS - 4)
            x[b, :, lo : lo + rng.integers(1, 5)] = 0
        x = x + 0.03 * torch.randn_like(x)
        y = torch.from_numpy(y).to(device)
        logits = net(x)
        loss = nn.functional.binary_cross_entropy_with_logits(logits, (y == 1).float(), weight=(y >= 0).float() * torch.where(y == 1, 3.0, 1.0), reduction="sum") / batch
        opt.zero_grad()
        loss.backward()
        opt.step()
        sched.step()
        if step % 500 == 0 or step == steps - 1:
            print(f"step {step}: loss {loss.item():.3f}", flush=True)
    if steps:
        torch.save(net.state_dict(), os.path.join(HERE, "data/model.pt"))
    else:
        # `train.py 0`: measure and export the network trained last
        net.load_state_dict(torch.load(os.path.join(HERE, "data/model.pt")))

    ev, evs = load("eval.npz")
    rows, best = report("unseen voices and rooms", score(net, ev, device), evs, span, stride, frames)
    thr, caught, alarms, fooled = choose(rows)
    print(f"threshold {thr}: {caught * 100:.1f}% caught, {alarms:.2f} false alarms an hour, {fooled * 100:.1f}% of words like it")
    evpos = evs[evs[:, 4] == 0]
    talking = evpos[:, 2] > -90
    margin = evpos[:, 3] - evpos[:, 2]
    for name, sel in [("face quiet", ~talking), ("face talking", talking), ("  echo up to 10 dB louder than the word", talking & (margin > -10)), ("  echo 10 to 20 dB louder", talking & (margin <= -10) & (margin > -20)), ("  echo over 20 dB louder", talking & (margin <= -20))]:
        if sel.any():
            print(f"  {name}: {(best[sel] >= thr).mean() * 100:.1f}% of {sel.sum()}")
    for name, lo, hi in [("word below -40 dB", -99, -40), ("-40 to -30 dB", -40, -30), ("above -30 dB", -30, 0)]:
        sel = ~talking & (evpos[:, 3] > lo) & (evpos[:, 3] <= hi)
        if sel.any():
            print(f"  face quiet, {name}: {(best[sel] >= thr).mean() * 100:.1f}% of {sel.sum()}")
    if os.path.exists(os.path.join(HERE, "data/sets/say.npz")):
        sv, svs = load("say.npz")
        _, sbest = report("macOS voices (another synthesiser)", score(net, sv, device), svs, span, stride, frames)
        print(f"at {thr}: {(sbest >= thr).mean() * 100:.1f}% caught")

    out = os.path.join(HERE, "data/wake.bin")
    export(net, thr, out)
    # the firmware's code must agree with PyTorch
    from sim import build

    f2, rust, _ = build("eval", 8, 30_000_000, model=out)
    mine = score(net, f2, device)
    at = span - 1 + stride * np.arange(mine.shape[1])
    worst = float(np.abs(rust[:, at] - mine).max())
    print(f"firmware code against PyTorch: scores differ by at most {worst:.4f}")
    # the firmware keeps the weights in 8 bits, which moves a score near 0.5 by up to a tenth
    if worst < 0.15:
        final = os.path.join(HERE, "../face-core/src/wake.bin")
        os.replace(out, final)
        print(f"wrote {os.path.normpath(final)} ({os.path.getsize(final)} bytes)")
        # what the setup page tunes against goes with the network
        import bundle

        bundle.main()
    else:
        print("NOT written: the two disagree")


if __name__ == "__main__":
    main()
