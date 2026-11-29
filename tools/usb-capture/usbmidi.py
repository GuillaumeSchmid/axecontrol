"""Read a usbmon pcap and return the SysEx frames exchanged with one USB-MIDI device."""
import struct

CIN_LEN = {0x4: 3, 0x5: 1, 0x6: 2, 0x7: 3}  # SysEx start/continue, ends with 1/2/3 bytes


def urbs(path, dev):
    """Yield (t, dir, data) for bulk OUT submits and bulk IN completions of `dev`."""
    raw = open(path, "rb").read()
    magic = struct.unpack_from("<I", raw)[0]
    end = "<" if magic in (0xA1B2C3D4, 0xA1B23C4D) else ">"
    link = struct.unpack_from(end + "I", raw, 20)[0]
    hlen = {220: 64, 189: 48}[link]
    off = 24
    while off + 16 <= len(raw):
        _, _, incl, _ = struct.unpack_from(end + "IIII", raw, off)
        off += 16
        pkt = raw[off:off + incl]
        off += incl
        if len(pkt) < hlen or incl > 1 << 20:
            break  # truncated tail of a capture still being written
        typ, xfer, ep, devnum = pkt[8], pkt[9], pkt[10], pkt[11]
        sec, usec = struct.unpack_from("<qi", pkt, 16)
        if devnum != dev or xfer != 3:
            continue
        data = pkt[hlen:]
        out = not ep & 0x80
        if (out and typ == ord("S")) or (not out and typ == ord("C")):
            if data:
                yield sec + usec / 1e6, "host" if out else "unit", data


def sysex(path, dev):
    """Yield (t, dir, frame) whole SysEx frames, reassembled per direction from USB-MIDI events."""
    buf = {"host": [], "unit": []}
    for t, d, data in urbs(path, dev):
        for i in range(0, len(data) - 3, 4):
            cin = data[i] & 0x0F
            n = CIN_LEN.get(cin)
            if not n:
                continue
            b = buf[d]
            for x in data[i + 1:i + 1 + n]:
                if x == 0xF0:
                    b.clear()
                b.append(x)
                if x == 0xF7:
                    yield t, d, bytes(b)
                    b.clear()
