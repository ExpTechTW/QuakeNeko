"""Builds qn-mseed golden fixtures with ObsPy (independent libmseed-based codec).

usage: python -I make_fixtures.py <fixture_dir>
Inputs (already in <fixture_dir>): anmo_bhz.mseed, tw_bhz.mseed, tw_bhz_q.mseed (EarthScope FDSN dataselect).
Writes ObsPy-encoded variants and <name>.expected.txt for every *.mseed.
"""
import io, os, sys
import numpy as np
import obspy

d = sys.argv[1]
os.chdir(d)

anmo = obspy.read("anmo_bhz.mseed")[0]
N = 300
base = anmo.copy()
base.data = anmo.data[:N].astype(np.int32)

def write(tr, name, enc, reclen, order):
    tr.write(name, format="MSEED", encoding=enc, reclen=reclen, byteorder=order)

write(base.copy(), "anmo_steim1_be.mseed", "STEIM1", 512, ">")
write(base.copy(), "anmo_steim2_le.mseed", "STEIM2", 512, "<")
write(base.copy(), "anmo_int32_le.mseed", "INT32", 512, "<")
t = base.copy(); t.data = (base.data - 950).astype(np.int16)
write(t, "anmo_int16_be.mseed", "INT16", 256, ">")
t = base.copy(); t.data = (base.data.astype(np.float32) / np.float32(3.7)).astype(np.float32)
write(t, "anmo_float32_be.mseed", "FLOAT32", 512, ">")
t = base.copy(); t.data = base.data[:120].astype(np.float64) / 3.7
write(t, "anmo_float64_le.mseed", "FLOAT64", 512, "<")
tw = obspy.read("tw_bhz.mseed")
tw.merge()
full = tw[0].copy(); full.data = full.data.astype(np.int32)
write(full, "tw_steim2_4096.mseed", "STEIM2", 4096, ">")
text = ("QuakeNeko log record test\nline 2: miniSEED ASCII encoding 0\n") * 3
t = obspy.Trace(np.frombuffer(text.encode(), dtype="|S1").copy())
t.stats.network, t.stats.station, t.stats.location, t.stats.channel = "XX", "LOG", "", "LOG"
t.stats.starttime = obspy.UTCDateTime(2024, 4, 2, 23, 58, 9, 500000)
t.stats.sampling_rate = 0.0
write(t, "text_log.mseed", "ASCII", 512, ">")

def reclen_of(rec_bytes):
    # read the record length from blockette 1000 via ObsPy itself
    from obspy.io.mseed.util import get_record_information
    return get_record_information(io.BytesIO(rec_bytes))["record_length"]

for name in sorted(f for f in os.listdir(".") if f.endswith(".mseed")):
    raw = open(name, "rb").read()
    out = ["# ObsPy %s decoding of %s, one R line + one S line per record" % (obspy.__version__, name),
           "# R seq quality NET.STA.LOC.CHA start_us rate npts encoding reclen byteorder"]
    off = 0
    while off < len(raw):
        rl = reclen_of(raw[off:off + 65536])
        rec = raw[off:off + rl]
        from obspy.io.mseed.util import get_record_information
        info = get_record_information(io.BytesIO(rec))
        st = obspy.read(io.BytesIO(rec), format="MSEED", details=True)
        tr = st[0]
        seq = rec[0:6].decode("ascii")
        q = rec[6:7].decode("ascii")
        nslc = "%s.%s.%s.%s" % (tr.stats.network, tr.stats.station, tr.stats.location, tr.stats.channel)
        start_us = (tr.stats.starttime.ns + 500) // 1000
        rate = tr.stats.sampling_rate
        out.append("R %s %s %s %d %r %d %d %d %s" % (seq, q, nslc, start_us, float(rate), tr.stats.npts,
                                                   info["encoding"], rl, info["byteorder"]))
        if info["encoding"] == 0:
            out.append("S " + tr.data.tobytes().hex())
        elif tr.data.dtype.kind in "iu":
            out.append("S " + " ".join(str(int(v)) for v in tr.data))
        else:
            out.append("S " + " ".join(repr(float(v)) for v in tr.data))
        off += rl
    open(name.replace(".mseed", ".expected.txt"), "w").write("\n".join(out) + "\n")
    print(name, len(raw), "bytes,", (len(out) - 2) // 2, "records")
