"""Keeps only what gdms-eq's and QuakeNeko's RESP parsers read, for the
epoch in force at T: the B050/B052 channel header and the lines of stages 0
and 1 (the sensor's poles and zeros and the overall sensitivity). Comments,
other epochs and stages 2 and up (digitiser gain, FIR coefficients,
decimation) are dropped, so the files are no longer usable by evalresp.
`gen/go/respgolden` checks that the trimmed files parse exactly as the
originals."""
import sys, os
T = (2026, 271, 18*3600 + 20*60)  # 2026-09-28 18:20 UTC = day 271
STAGE = ("B053F04", "B054F04", "B057F03", "B058F03", "B061F03", "B062F04")
def key(s):
    s = s.strip()
    if s.startswith("No Ending"): return None
    p = s.split(",")
    y, d = int(p[0]), int(p[1])
    h, m, sec = (p[2].split(":") + ["0","0","0"])[:3] if len(p) > 2 else ("0","0","0")
    return (y, d, int(h)*3600 + int(m)*60 + float(sec))
src, dst = sys.argv[1:3]
for name in sorted(os.listdir(src)):
    lines = open(os.path.join(src, name), encoding="latin-1").read().splitlines()
    blocks, cur = [], []
    for l in lines:
        if l.startswith("B050F03") and cur:
            blocks.append(cur); cur = []
        cur.append(l)
    blocks.append(cur)
    kept = []
    for b in blocks:
        st = [l for l in b if l.startswith("B052F22")]
        en = [l for l in b if l.startswith("B052F23")]
        if not st: continue
        s = key(st[0].split(":", 1)[1]); e = key(en[0].split(":", 1)[1]) if en else None
        if s <= T and (e is None or T < e):
            kept.append(b)
    assert len(kept) == 1, (name, len(kept))
    out, stage, pending = [], None, []
    for l in kept[0]:
        if not l.startswith("B"):
            continue
        if l.startswith(("B053F03", "B054F03")):  # the type line precedes its stage number
            pending = [l]; continue
        if l.startswith(STAGE):
            stage = int(l.split(":", 1)[1])
            if stage <= 1: out += pending + [l]
            pending = []; continue
        if stage is None or stage <= 1:
            out.append(l)
    open(os.path.join(dst, name), "w").write("\n".join(out) + "\n")
print("ok")
