import sys
from obspy import read, UTCDateTime, Stream
surface, borehole, out = sys.argv[1:4]
t0 = UTCDateTime("2026-09-28T18:20:00"); t1 = t0 + 120
sel = {  # station: [(loc, band)]
 "SHUL": [("00","HH"),("10","HN")], "HWA": [("00","HH"),("10","HL")],
 "EGC": [("10","HL")], "ESL": [("10","HL")], "ETM": [("10","HL")], "ECB": [("10","HL")],
 "EHP": [("10","HL")], "ENA": [("10","HL")], "CHK": [("10","HL")], "YUS": [("10","HL")],
 "ESA": [("10","HN")], "WPL": [("10","HL")], "NSK": [("10","HL")], "WNT": [("10","HL")], "STY": [("10","HL")],
 "EAH": [("00","HH"),("10","HN")], "EWT": [("00","HH"),("10","HN")], "EDH": [("00","HH"),("10","HN")],
 "NDS": [("00","HH"),("10","HN")], "NNS": [("10","HL")], "ECS": [("10","HL")], "WGK": [("10","HL")], "TCU": [("10","HL")],
}
st = read(surface, starttime=t0-5, endtime=t1+5) + read(borehole, starttime=t0-5, endtime=t1+5)
outst = Stream()
for tr in st:
    s = tr.stats
    if s.station in sel and (s.location, s.channel[:2]) in sel[s.station]:
        tr = tr.copy()
        tr.trim(t0, t1 - tr.stats.delta, nearest_sample=False)
        assert tr.stats.npts == 12000, (tr.id, tr.stats.npts)
        assert abs(tr.stats.starttime - t0) < 1e-6, tr.id
        outst.append(tr)
outst.sort()
print(len(outst), "traces")
outst.write(out, format="MSEED", encoding="STEIM2", reclen=4096, byteorder=">")
import os; print(os.path.getsize(out), "bytes")
