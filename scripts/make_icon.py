# Builds packaging/AppIcon.icns and assets/icon/* from a square RGBA artwork:
#   python3 scripts/make_icon.py artwork.png assets/icon && mv assets/icon/AppIcon.icns packaging/
import sys, io, struct
from PIL import Image
src, out_dir = sys.argv[1], sys.argv[2]
im = Image.open(src).convert("RGBA")
a = im.getchannel("A").point(lambda v: 0 if v < 10 else v)
im.putalpha(a)
box = a.point(lambda v: 255 if v >= 128 else 0).getbbox()
print("body bbox", box)
body = im.crop(box)
# macOS icon grid: 824x824 body centred on a 1024x1024 canvas.
body = body.resize((824, 824), Image.LANCZOS)
master = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
master.paste(body, (100, 100), body)
master.save(f"{out_dir}/icon-1024.png")

def png(size):
    b = io.BytesIO(); master.resize((size, size), Image.LANCZOS).save(b, "PNG", optimize=True); return b.getvalue()

# PNG-encoded icns entries.
entries = [(b"icp4", 16), (b"icp5", 32), (b"icp6", 64), (b"ic07", 128), (b"ic08", 256), (b"ic09", 512),
           (b"ic10", 1024), (b"ic11", 32), (b"ic12", 64), (b"ic13", 256), (b"ic14", 512)]
body_bytes = b"".join(t + struct.pack(">I", len(d) + 8) + d for t, d in ((t, png(s)) for t, s in entries))
with open(f"{out_dir}/AppIcon.icns", "wb") as f:
    f.write(b"icns" + struct.pack(">I", len(body_bytes) + 8) + body_bytes)

# Raw RGBA for the window icon and the in-app brand mark (egui has no PNG decoder here).
for s in (64, 256):
    open(f"{out_dir}/icon-{s}.rgba", "wb").write(master.resize((s, s), Image.LANCZOS).tobytes())
