"""The files the checks of step 57c open (the `datei` of a program's Ablauf). Two are on every stick and are copied
from there: the text /etc/os-release (user/packaging/os-release, manifest `data /etc/os-release`) and the picture
brave.png (manifest `stick brave.png`). The others are written here, small and fixed, because the stick ships none
of their kind (spec windows-programme.md, question 5)."""
import struct

ON_STICK = {"txt": "/etc/os-release", "png": "/boot/BITSOS2/bin/brave.png"}


def wav():
    """One second of silence: 8 kHz, mono, 16 bit PCM (a sound file that never sounds)."""
    data = b"\0\0" * 8000
    fmt = struct.pack("<HHIIHH", 1, 1, 8000, 16000, 2, 16)
    return b"RIFF" + struct.pack("<I", 4 + 8 + len(fmt) + 8 + len(data)) + b"WAVE" + b"fmt " + struct.pack("<I", len(fmt)) + fmt + b"data" + struct.pack("<I", len(data)) + data


def pdf():
    """A one-page PDF with the line "BitsOS", its cross-reference table at the right offsets."""
    stream = b"BT /F1 24 Tf 72 720 Td (BitsOS) Tj ET"
    objs = [b"<< /Type /Catalog /Pages 2 0 R >>",
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
            b"<< /Length %d >>\nstream\n%s\nendstream" % (len(stream), stream),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]
    out, offsets = b"%PDF-1.4\n", []
    for n, body in enumerate(objs, 1):
        offsets.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (n, body)
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1) + b"".join(b"%010d 00000 n \n" % o for o in offsets)
    return out + b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objs) + 1, xref)


WRITTEN = {
    "wav": wav,
    "pdf": pdf,
    "svg": lambda: b'<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="#2e7d32"/><circle cx="32" cy="32" r="20" fill="#ffffff"/></svg>\n',
    "md": lambda: b"# BitsOS\n\nEin kleiner Text in *Markdown* mit einer Liste:\n\n- Wine\n- Windows-Programme\n",
    "js": lambda: b"require('fs').writeFileSync(process.argv[2], 'BitsOS\\n');\n",
}


def source(kind):
    """-> ('copy', path on the stick) or ('write', bytes) for a kind of the list's `datei`."""
    if kind in ON_STICK:
        return "copy", ON_STICK[kind]
    return "write", WRITTEN[kind]()
