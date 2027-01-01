"""Finds the subject in every frame of a wallpaper video, once, for the clock's depth effect.

    pip install "rembg[cpu]" opencv-python-headless numpy
    python make_depth.py wallpaper.mp4                 (drawn/anime art: add  isnet-anime)

Writes wallpaper.mp4.depth next to the video."""
import struct, sys
import cv2, numpy as np
from rembg import new_session, remove

video = sys.argv[1]
session = new_session(sys.argv[2] if len(sys.argv) > 2 else "isnet-general-use")
source = cv2.VideoCapture(video)
fps = source.get(cv2.CAP_PROP_FPS) or 30
total = int(source.get(cv2.CAP_PROP_FRAME_COUNT))
frames, last, size = [], None, None
while True:
    ok, frame = source.read()
    if not ok:
        break
    height, width = frame.shape[:2]
    size = size or (480, round(480 * height / width))
    small = cv2.resize(frame, size, interpolation=cv2.INTER_AREA)
    mask = np.asarray(remove(cv2.cvtColor(small, cv2.COLOR_BGR2RGB), session=session, only_mask=True), np.float32)
    last = mask if last is None else 0.65 * mask + 0.35 * last   # calms flickering edges
    flat = (np.clip((last - 40) / 175, 0, 1) * 15).round().astype(np.uint8).ravel() * 17
    # run-length: (count, alpha) pairs
    edges = np.flatnonzero(np.diff(flat)) + 1
    out = bytearray()
    for start, end in zip(np.r_[0, edges], np.r_[edges, flat.size]):
        n = int(end - start)
        while n:
            step = min(n, 255)
            out += bytes((step, int(flat[start])))
            n -= step
    frames.append(bytes(out))
    print(f"\r{len(frames)} / {total}", end="", flush=True)

if not frames:
    sys.exit("Could not read the video.")
offsets = np.cumsum([0] + [len(f) for f in frames])
with open(video + ".depth", "wb") as f:
    f.write(b"GDD1" + struct.pack("<IIfI", *size, fps, len(frames)))
    f.write(offsets.astype("<u4").tobytes() + b"".join(frames))
print("\nSaved", video + ".depth")
