# Runs inside the guest. Decode its theme there; send only a small, bounded PNG.
import ctypes as c, pathlib, sys
P, I, S = c.c_void_p, c.c_int, c.c_char_p
g = c.CDLL("libgdk_pixbuf-2.0.so.0")
load = g.gdk_pixbuf_new_from_file_at_scale
load.restype, load.argtypes = P, [S, I, I, I, P]
save = g.gdk_pixbuf_save_to_bufferv
save.restype, save.argtypes = I, [P, P, P, S, P, P, P]
key = bytes.fromhex(sys.argv[1]).decode()
home = pathlib.Path.home()
roots = [home / ".local/share", pathlib.Path("/usr/share"), pathlib.Path("/usr/local/share"),
         pathlib.Path("/var/lib/flatpak/exports/share")]
paths = []
if key.startswith("/"):
    paths.append(pathlib.Path(key))
elif "/" not in key and key not in (".", "..", ""):
    for root in roots:
        for size in ["256x256", "scalable", "512x512", "128x128", "96x96", "64x64", "48x48", "32x32"]:
            for ext in (".png", ".svg"):
                paths.append(root / "icons/hicolor" / size / "apps" / (key+ext))
        paths.extend(root / "icons/breeze/apps/48" / (key+ext) for ext in (".svg", ".png"))
        paths.extend(root / "pixmaps" / (key+ext) for ext in ("", ".png", ".svg", ".xpm"))
for path in paths:
    if not path.is_file() or path.stat().st_size > 4*1024*1024:
        continue
    for size in (256, 128, 72, 48):
        pix=load(bytes(path), size, size, 1, None)
        if not pix and path.suffix == ".svg":
            # Minimal Debian installs can lack the GdkPixbuf SVG loader.
            svg = c.CDLL("librsvg-2.so.2").rsvg_pixbuf_from_file_at_size
            svg.restype, svg.argtypes = P, [S, I, I, P]
            pix = svg(bytes(path), size, size, None)
        if not pix:
            break
        buf, n = P(), c.c_size_t()
        if save(pix,c.byref(buf),c.byref(n),b"png",None,None,None) and n.value < 24000:
            print(c.string_at(buf, n.value).hex())
            sys.exit(0)
