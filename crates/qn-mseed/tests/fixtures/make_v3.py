"""Builds qn-mseed miniSEED 3 fixtures with pymseed (libmseed 3, independent codec).

usage: python -I make_v3.py <fixture_dir>   (reads anmo_bhz.mseed / tw_bhz.mseed there)
"""
import os, sys
from pymseed import MS3Record, DataEncoding

d = sys.argv[1]
os.chdir(d)

def load(name):
    out = []
    for r in MS3Record.from_file(name, unpack_data=True):
        out.append(dict(sourceid=r.sourceid, starttime=r.starttime, samprate=r.samprate,
                        data=list(r.datasamples)))
    return out

anmo = load("anmo_bhz.mseed")
tw = load("tw_bhz.mseed")
recs = []

def pack(sourceid, starttime, samprate, data, stype, enc, reclen=4096, pub=1, extra=None):
    msr = MS3Record()
    msr.formatversion = 3
    msr.reclen = reclen
    msr.sourceid = sourceid
    msr.starttime = starttime
    msr.samprate = samprate
    msr.encoding = enc
    msr.pubversion = pub
    if extra:
        for k, v in extra.items():
            msr.set_extra_header(k, v)
    return b"".join(msr.generate(data, stype))

out = b""
# 1. Steim2, ANMO first two records' samples, one v3 record each
for r in anmo[:2]:
    out += pack(r["sourceid"], r["starttime"], r["samprate"], r["data"], "i", DataEncoding.STEIM2)
# 2. Steim1, TW (empty location), pubversion 2, extra headers
r = tw[0]
out += pack(r["sourceid"], r["starttime"], r["samprate"], r["data"], "i", DataEncoding.STEIM1, pub=2,
            extra={"/FDSN/Time/Quality": 80})
# 3. INT32, FLOAT32, FLOAT64, INT16, TEXT
out += pack("FDSN:XX_TEST_00_H_H_Z", anmo[0]["starttime"] + 123456789, 100.0, list(range(-50, 50)), "i", DataEncoding.INT32)
out += pack("FDSN:XX_TEST_00_H_H_Z", anmo[0]["starttime"], 100.0, [x / 7.0 for x in range(-20, 20)], "f", DataEncoding.FLOAT32)
out += pack("FDSN:XX_TEST_00_L_H_Z", anmo[0]["starttime"], -10.0, [x / 3.0 for x in range(25)], "d", DataEncoding.FLOAT64)
out += pack("FDSN:XX_TEST__B_H_1", anmo[0]["starttime"], 40.0, list(range(-300, 300, 7)), "i", DataEncoding.INT16)
out += pack("FDSN:XX_LOG__L_O_G", anmo[0]["starttime"], 0.0, list("QuakeNeko miniSEED 3 text record\n"), "t", DataEncoding.TEXT)
# 4. extended channel code (non single-char band/source/subsource)
out += pack("FDSN:XX_EXT__B_H_ZZ", anmo[0]["starttime"], 1.0, [1, 2, 3, 4], "i", DataEncoding.INT32)
open("v3_mixed.mseed3", "wb").write(out)

lines = ["# pymseed (libmseed %s) decoding of v3_mixed.mseed3, one R line + one S line per record" % __import__("pymseed").libmseed_version,
         "# R sourceid start_ns rate npts encoding reclen pubversion crc_hex flags extra_json"]
for r in MS3Record.from_buffer(out, unpack_data=True, validate_crc=True):
    lines.append("R %s %d %r %d %d %d %d %08x %d %s" % (r.sourceid, r.starttime, float(r.samprate), r.samplecnt, r.encoding,
                                                     r.reclen, r.pubversion, r.crc, r.flags, r.extra or "-"))
    if r.sampletype == "t":
        lines.append("S " + bytes(r.datasamples).hex())
    elif r.sampletype == "i":
        lines.append("S " + " ".join(str(int(v)) for v in r.datasamples))
    else:
        lines.append("S " + " ".join(repr(float(v)) for v in r.datasamples))
open("v3_mixed.expected.txt", "w").write("\n".join(lines) + "\n")
print(len(out), "bytes")
