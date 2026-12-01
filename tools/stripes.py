"""Timestamp stripes: a frame pattern that survives H.264 and carries a millisecond clock.

The frame holds two bands of 32 vertical stripes. The top band is the low 32 bits of a
millisecond timestamp, most significant bit on the left, white for 1. The bottom band is the
same bits inverted, so a decoder can reject frames it misread. tools/clock.html draws the same
layout in a browser.
"""

BITS = 32
TOP = (0.10, 0.40)
BOTTOM = (0.60, 0.90)


def frame(ms, width, height):
    """GRAY8 frame bytes for timestamp `ms`."""
    value = ms & 0xFFFFFFFF
    stripe = width // BITS
    pad = width - stripe * BITS
    top = bytearray()
    for i in range(BITS):
        bit = (value >> (BITS - 1 - i)) & 1
        top += (b"\xff" if bit else b"\x00") * stripe
    top += b"\x80" * pad
    bottom = bytes(255 - b if j < stripe * BITS else 0x80 for j, b in enumerate(top))
    grey = b"\x80" * width
    rows = []
    for y in range(height):
        f = y / height
        if TOP[0] <= f < TOP[1]:
            rows.append(bytes(top))
        elif BOTTOM[0] <= f < BOTTOM[1]:
            rows.append(bottom)
        else:
            rows.append(grey)
    return b"".join(rows)


def read(luma, width, height, stride=None):
    """Timestamp (low 32 bits) from a luma plane, or None if the bands disagree."""
    stride = stride or width
    stripe = width // BITS
    y_top = int(height * sum(TOP) / 2)
    y_bottom = int(height * sum(BOTTOM) / 2)
    value = 0
    for i in range(BITS):
        x = i * stripe + stripe // 2
        t = _patch(luma, stride, x, y_top)
        b = _patch(luma, stride, x, y_bottom)
        if (t > 128) == (b > 128) or abs(t - b) < 96:
            return None
        value = (value << 1) | (1 if t > 128 else 0)
    return value


def _patch(luma, stride, x, y, r=2):
    total = 0
    for dy in range(-r, r + 1):
        row = (y + dy) * stride
        total += sum(luma[row + x - r:row + x + r + 1])
    return total / ((2 * r + 1) ** 2)


def unwrap(low32, near_ms):
    """Full millisecond timestamp nearest `near_ms` whose low 32 bits are `low32`."""
    base = near_ms - (near_ms & 0xFFFFFFFF)
    candidates = (base - (1 << 32) + low32, base + low32, base + (1 << 32) + low32)
    return min(candidates, key=lambda c: abs(c - near_ms))
