"""Check the fixture button has actually been painted at the point the test will click."""
import base64
import struct
import zlib


def button_visible(encoded):
    png = base64.b64decode(encoded, validate=True)
    if not png.startswith(b"\x89PNG\r\n\x1a\n"):
        return False
    width, height = struct.unpack_from(">II", png, 16)
    data = bytearray()
    offset = 8
    while offset + 12 <= len(png):
        length = struct.unpack_from(">I", png, offset)[0]
        if png[offset+4:offset+8] == b"IDAT":
            data.extend(png[offset+8:offset+8+length])
        offset += length+12
    # The managed view publishes 8-bit RGB PNGs with filter 0.
    raw = zlib.decompress(data)
    row = (height//4)*(1+3*width)
    pixel = row+1+3*(width//4)
    return raw[row] == 0 and raw[pixel:pixel+3] == bytes((36,66,113))
