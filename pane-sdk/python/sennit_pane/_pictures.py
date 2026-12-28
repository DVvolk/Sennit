"""Pictures as the bytes of a PNG or JPEG file."""
import io
import struct
import zlib


def encode(source):
    """PNG or JPEG bytes, a matplotlib figure or a Pillow image, as bytes."""
    if isinstance(source, (bytes, bytearray, memoryview)):
        data = bytes(source)
        kind(data)
        return data
    out = io.BytesIO()
    if hasattr(source, "savefig"):
        source.savefig(out, format="png", dpi="figure")
    elif hasattr(source, "save") and hasattr(source, "mode"):
        source.save(out, "PNG", compress_level=1)
    else:
        raise TypeError(
            "a picture is PNG or JPEG bytes, a matplotlib figure or a Pillow image, "
            f"not {type(source).__name__}"
        )
    return out.getvalue()


def is_picture(value):
    return (
        isinstance(value, (bytes, bytearray, memoryview))
        or hasattr(value, "savefig")
        or (hasattr(value, "save") and hasattr(value, "mode"))
    )


def kind(data):
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        return "png"
    if data.startswith(b"\xff\xd8\xff"):
        return "jpeg"
    raise ValueError("a picture has to be PNG or JPEG")


def png(width, height, rgb):
    """A PNG file from raw pixels: 3 bytes (red, green, blue) each, row by row from the top."""
    if len(rgb) != width * height * 3:
        raise ValueError(f"{width} x {height} pixels need {width * height * 3} bytes, not {len(rgb)}")

    def chunk(name, data):
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))

    row = width * 3
    pixels = b"".join(b"\0" + bytes(rgb[y * row : (y + 1) * row]) for y in range(height))
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(pixels, 1))
        + chunk(b"IEND", b"")
    )
