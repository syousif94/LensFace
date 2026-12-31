"""Write what the setup page needs to tune the wake word to one voice without forgetting the others.

    .venv/bin/python bundle.py

The page trains the network's last two layers on the owner's recordings (see ../tune). Alongside them
it trains on what this writes to ../firmware/web/lens-bundle.bin.gz: what those two layers are given, in
the simulated training streams, at the moments the network finds hardest to reject, at ordinary
moments, and at other people's wake words. "LFB1", the vector's length, how many must not wake and how
many must, a scale, then the vectors as bytes. Run it again whenever train.py has written a new network
(train.py does so itself).
"""

import gzip
import os
import struct

import numpy as np
import torch
import torch.nn as nn

from train import HERE, Net, geometry, load, targets

HARD, PLAIN, WORDS = 3500, 1500, 1200


def main():
    rng = np.random.default_rng(0)
    net = Net()
    net.load_state_dict(torch.load(os.path.join(HERE, "data/model.pt"), map_location="cpu"))
    net.eval()
    span, stride = geometry(net)
    mods = list(net.body)
    # the last two layers are a 1-wide convolution with its norm and ReLU, and the final one
    trunk, head = nn.Sequential(*mods[:-4]), nn.Sequential(*mods[-4:])
    feats, events = load("train*.npz")
    pick = rng.choice(len(feats), min(600, len(feats)), replace=False)
    target = targets(events[events[:, 4] == 0], len(feats), feats.shape[1])[pick]
    emb, score = [], []
    with torch.no_grad():
        for i in range(0, len(pick), 32):
            e = trunk(torch.from_numpy(feats[pick[i : i + 32]].astype(np.float32)).transpose(1, 2))
            score.append(torch.sigmoid(head(e)).squeeze(1))
            emb.append(e.transpose(1, 2))
    emb, score = torch.cat(emb), torch.cat(score)
    at = span - 1 + stride * np.arange(emb.shape[1])
    t = torch.from_numpy(target[:, at].astype(np.int64))
    no, yes = emb[t == 0], emb[t == 1]
    hard = torch.topk(score[t == 0], HARD).indices
    plain = torch.from_numpy(rng.choice(len(no), PLAIN, replace=False))
    words = torch.from_numpy(rng.choice(len(yes), WORDS, replace=False))
    vectors = torch.cat([no[hard], no[plain], yes[words]]).numpy()
    scale = float(np.percentile(vectors, 99.9)) / 255
    data = np.clip(np.round(vectors / scale), 0, 255).astype(np.uint8)
    out = os.path.join(HERE, "../firmware/web/lens-bundle.bin.gz")
    gzip.GzipFile(out, "wb", 9, mtime=0).write(b"LFB1" + struct.pack("<3If", vectors.shape[1], HARD + PLAIN, WORDS, scale) + data.tobytes())
    print(f"wrote {os.path.normpath(out)} ({os.path.getsize(out)} bytes): {HARD + PLAIN} vectors that must not wake, {WORDS} that must")


if __name__ == "__main__":
    main()
