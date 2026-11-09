import json, sys
S, out = sys.argv[1], sys.argv[2]
want = ["SHUL","EGC","HWA","ESL","ETM","ECB","EHP","ENA","CHK","YUS","ESA","WPL","NSK","WNT","STY",
        "EAH","EWT","EDH","NDS","NNS","ECS","WGK","TCU"]
def m5(path):
    d = json.load(open(path))
    return [e for e in d["Events"] if e["ML"] and e["ML"] > 4][0], d
full, dfull = m5(f"{S}/gdms_full.json")
t0, t1 = 1790619600.0, 1790619720.0
picks = [p for p in dfull["Picks"] if p["Station"] in want and t0 <= p["Time"] < t1]
variants = {}
for name, desc in [("full", "station terms + SSST + TW-PS-H14 3-D tables + borehole delays (the service)"),
                   ("nobh", "station terms + SSST + 3-D, no borehole delays"),
                   ("static", "static station terms + 3-D"),
                   ("1d_terms", "taiwan_h14_1d.vel + static station terms: no SSST, no 3-D, no borehole delays"),
                   ("1d", "taiwan_h14_1d.vel only: no terms, no 3-D, no borehole delays")]:
    e, _ = m5(f"{S}/gdms_{name}.json")
    variants[name] = {"config": desc, "origin": e["Origin"], "lat": e["Lat"], "lon": e["Lon"], "depth_km": e["Depth"],
                      "ml": e["ML"], "ml_stations": e["NML"], "n_phases": len(e["Phases"]), "rms": e["RMS"], "erh_km": e["ERH"], "erz_km": e["ERZ"]}
cat = json.load(open("/Users/yuyu1015/Documents/GitHub/gdms-eq/out/examples/hour_20260928_18.json"))
c = [e for e in cat["events"] if e["ml"] and e["ml"] > 4][0]
catalogue = {k: c[k] for k in ["origin", "lat", "lon", "depth_km", "ml", "erh_km", "erz_km", "rms", "gap", "quality"]}
catalogue["n_arrivals"] = len(c["arrivals"])
import os
solve = {}
sp = f"{S}/solve_golden.json"
if os.path.exists(sp):
    for r in json.load(open(sp)):
        solve[r["Config"]] = {"origin": r["Origin"], "lat": r["Lat"], "lon": r["Lon"], "depth_km": r["Depth"],
                              "n_p": r["NP"], "n_s": r["NS"], "n_stations": r["NSta"], "rms": r["RMS"],
                              "erh_km": r["ERH"], "erz_km": r["ERZ"], "ml": None}
doc = {
  "stations": want,
  "window": [t0, t1],
  "catalogue": catalogue,
  "rerun": variants,
  "solve": solve,
  "phases": [p for p in full["Phases"]],
  "amplitudes": full["Amps"],
  "picks": picks,
}
json.dump(doc, open(out, "w"), indent=0, separators=(",", ":"))
print(len(doc["phases"]), "phases", len(picks), "picks")
