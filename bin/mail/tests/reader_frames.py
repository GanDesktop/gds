#!/usr/bin/env python3
"""Measure a lossless screen recording of a pointer drag in GDS Mail."""
import argparse
import hashlib
import json
import subprocess


def rectangle(value):
    try:
        x, y, width, height = map(int, value.split(","))
        if min(x, y) < 0 or min(width, height) < 1:
            raise ValueError
        return x, y, width, height
    except ValueError as error:
        raise argparse.ArgumentTypeError("expected x,y,width,height") from error


def measure(args, bounds):
    x, y, width, height = bounds
    cmd = [args.ffmpeg, "-v", "error", "-i", args.recording, "-an",
           "-vf", f"crop={width}:{height}:{x}:{y}", "-fps_mode", "passthrough",
           "-pix_fmt", "gray", "-f", "rawvideo", "pipe:1"]
    size = width * height
    frames = blank = 0
    fingerprints = set()
    with subprocess.Popen(cmd, stdout=subprocess.PIPE) as process:
        while frame := process.stdout.read(size):
            if len(frame) != size:
                raise ValueError("partial frame")
            frames += 1
            blank += max(frame) - min(frame) < 12
            fingerprints.add(hashlib.sha256(frame).digest())
        if process.wait() != 0:
            raise RuntimeError("FFmpeg failed to decode the recording")
    return {"frames": frames, "blank_frames": blank, "different_images": len(fingerprints)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recording")
    parser.add_argument("--title", type=rectangle, required=True, help="fixed heading, x,y,width,height")
    parser.add_argument("--selection", type=rectangle, required=True, help="selected line, x,y,width,height")
    parser.add_argument("--ffmpeg", default="ffmpeg")
    args = parser.parse_args()
    title, selection = (measure(args, region) for region in (args.title, args.selection))
    print(json.dumps({"title": title, "selection": selection}, ensure_ascii=False, indent=2))
    if title["frames"] < 2 or title["frames"] != selection["frames"] or title["blank_frames"]:
        raise SystemExit("heading became blank or recording is incomplete")
    if title["different_images"] != 1 or selection["different_images"] < 3:
        raise SystemExit("fixed heading changed, or no active drag was captured")


if __name__ == "__main__":
    main()
