#!/usr/bin/env python3
"""Generate a deterministic, standalone drawing for renderer and location stress tests."""
import argparse
import json
from math import cos, pi, sin
from pathlib import Path
from random import Random


def xy(x, y):
    return {"x": round(x, 2), "y": round(y, 2)}


def rgba(r, g, b, a=255):
    return dict(r=r, g=g, b=b, a=a)


INK = rgba(29, 38, 57)
PALETTE = [rgba(*rgb) for rgb in [(15, 98, 254), (0, 119, 106), (169, 58, 128),
                                 (184, 72, 38), (103, 87, 188), (52, 129, 165)]]
FONTS = ["Plex", "PlexSerif", "PlexMono", "Pixel"]


def text(label, x, y, size, font="Plex"):
    return {"Text": dict(content=label, position=xy(x, y), size=size, color=INK, font=font)}


def stroke(points, color, width, straight):
    return {"Stroke": dict(points=[xy(x, y) for x, y in points], color=color,
                           brush_size=width, straight=straight)}


def tile(rng, i, x, y):
    # Mixed kinds interleave to exercise stacking, not just object count.
    for n in range(224):
        a = x + rng.randrange(-590, 540)
        b = y + rng.randrange(-285, 250)
        phase = rng.uniform(0, 2 * pi)
        color = PALETTE[(i + n) % len(PALETTE)]
        yield stroke([(a + t * 2, b + 18 * sin(t / 5 + phase) + rng.uniform(-4, 4))
                      for t in range(32)], color, 2 + n % 5, False)
        if n % 4 == 0:
            w, h = 25 + n % 55, 15 + i % 38
            if n % 8 == 0:
                p = [(a, b), (a+w, b), (a+w, b+h), (a, b+h), (a, b)]
            else:
                p = [(a+w*cos(t*pi/16), b+h*sin(t*pi/16)) for t in range(33)]
            yield stroke(p, color, 3, True)
        if n < 64:
            yield text(f"{i+1:03}.{n+1:02} / Trace", x - 580 + (n % 8) * 145,
                       y - 235 + (n // 8) * 66, 16 + n % 5, FONTS[n % 4])
    for n in range(4):
        yield stroke([(x - 593 + t * 1.16, y + 270 + n * 11 + 8 * sin(t / 11 + n))
                      for t in range(1024)], PALETTE[n], 2, False)
    yield text(f"{i+1:03}  •  PERFORMANCE LAB", x - 586, y - 338, 34)


def generate(path, side, version):
    rng = Random(739)
    locations = []
    view = dict(font="Plex", target=xy(0, 0), rotation=0, zoom=0.8,
                foreground_color=INK, text_size=24, text_color=INK)
    with path.open("x", encoding="utf-8") as dest:
        def emit(value):
            dest.write(json.dumps(value, ensure_ascii=False, separators=(",", ":")))

        dest.write(f'{{"version":{version},"drawing":{{"objects":[{{"value":null,"version":0}}')
        count = 0
        for i in range(side * side):
            x, y = (i % side) * 1480, (i // side) * 880
            for label, zoom in [("Overview", 0.8), ("Detail", 2.5)]:
                locations.append(dict(name=f"{i+1:03} {label}", x=x, y=y, zoom=zoom))
            for kind in tile(rng, i, x, y):
                count += 1
                dest.write(",")
                value = dict(thing=dict(kind=kind), visible=True)
                if version == 7:
                    value["z"] = count
                emit(dict(value=value, version=1))
        dest.write('],"background_color":')
        emit(rgba(248, 250, 253))
        dest.write(',"locations":')
        emit(locations)
        dest.write('},"view":')
        emit(view)
        dest.write('}\n')
    print(f"{path}: {count:,} objects, {len(locations):,} locations")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new .draw file (won't overwrite)")
    parser.add_argument("--side", type=int, default=16, choices=range(1, 33), metavar="1..32")
    parser.add_argument("--version", type=int, choices=[6, 7], default=7,
                        help="save format: use 6 for builds without layering (default: 7)")
    args = parser.parse_args()
    generate(args.output, args.side, args.version)
