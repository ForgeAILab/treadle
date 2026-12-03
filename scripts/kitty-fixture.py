#!/usr/bin/env python3
"""Emit a deterministic Kitty graphics fixture, without external image tools."""

import base64
import struct
import sys
import zlib


def at(row, column, text=""):
    sys.stdout.write(f"\x1b[{row};{column}H{text}")


def graphics(control, payload=b""):
    encoded = base64.b64encode(payload).decode()
    chunks = [encoded[i : i + 4096] for i in range(0, len(encoded), 4096)] or [""]
    for index, chunk in enumerate(chunks):
        more = int(index + 1 < len(chunks))
        header = control + f",m={more}" if index == 0 else f"m={more}"
        sys.stdout.write(f"\x1b_G{header};{chunk}\x1b\\")


def png_chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))


colors = [(230, 70, 60, 255), (55, 190, 100, 255), (50, 115, 230, 255), (245, 200, 50, 255)]
pixels = b"".join(bytes(colors[(y // 8) * 2 + x // 8]) for y in range(16) for x in range(16))
png = (
    b"\x89PNG\r\n\x1a\n"
    + png_chunk(b"IHDR", struct.pack(">IIBBBBB", 16, 16, 8, 6, 0, 0, 0))
    + png_chunk(b"IDAT", zlib.compress(b"".join(b"\0" + pixels[y * 64 : (y + 1) * 64] for y in range(16))))
    + png_chunk(b"IEND", b"")
)

if "--delete" in sys.argv:
    graphics("a=d,d=A,q=2")
    at(23, 1, "Images deleted; labels and text remain.")
else:
    sys.stdout.write("\x1b[2J\x1b[H\x1b[?25l")
    at(1, 2, "Kitty graphics fixture: inline pixels, crop, scale and layers")
    at(3, 3, "RGBA / 16 x 6 cells")
    at(4, 3)
    graphics("a=T,f=32,s=16,v=16,i=101,p=1,c=16,r=6,C=1,q=2", pixels)
    at(3, 24, "PNG / 16 x 6 cells")
    at(4, 24)
    graphics("a=T,f=100,i=102,p=1,c=16,r=6,C=1,q=2", png)
    at(3, 45, "Crop: blue quarter")
    at(4, 45)
    graphics("a=p,i=101,p=2,c=12,r=6,x=0,y=8,w=8,h=8,C=1,q=2")
    at(12, 3, "Below text (z=-1)")
    at(13, 3)
    graphics("a=p,i=101,p=3,c=16,r=5,z=-1,C=1,q=2")
    at(15, 4, "VISIBLE TEXT")
    at(12, 24, "Above text (z=1)")
    at(15, 25, "HIDDEN TEXT")
    at(13, 24)
    graphics("a=p,i=101,p=4,c=16,r=5,z=1,C=1,q=2")
    at(20, 2, "PNG and RGBA match; crop is solid blue; only left text shows.")
    at(22, 2, "KITTY FIXTURE READY")
sys.stdout.write("\r\n")
sys.stdout.flush()
