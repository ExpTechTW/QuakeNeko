// Golden outputs of gdms-eq's magnitude code (internal/{magnitude,moment,dsp,resp}
// copied verbatim; internal/wave replaced by an in-memory record reader) for
// qn-magnitude's parity tests. Usage: go run ./cmd/gen > gdms_magnitude.json
package main

import (
	"encoding/json"
	"math"
	"os"
	"strconv"
	"time"

	"github.com/ExpTechTW/gdms-eq/internal/magnitude"
	"github.com/ExpTechTW/gdms-eq/internal/moment"
	"github.com/ExpTechTW/gdms-eq/internal/resp"
	"github.com/ExpTechTW/gdms-eq/internal/wave"
)

// num marshals a float exactly (shortest repr); NaN as null, ±Inf as strings.
type num float64

func (v num) MarshalJSON() ([]byte, error) {
	f := float64(v)
	switch {
	case math.IsNaN(f):
		return []byte("null"), nil
	case math.IsInf(f, 1):
		return []byte(`"inf"`), nil
	case math.IsInf(f, -1):
		return []byte(`"-inf"`), nil
	}
	return []byte(strconv.FormatFloat(f, 'g', -1, 64)), nil
}

func nums(x []float64) []num {
	out := make([]num, len(x))
	for i, v := range x {
		out[i] = num(v)
	}
	return out
}

// ---- the synthetic waveform generator (reproduced in Rust) ----

// WaveGen is a wave packet: 18 sinusoids at f_k = 10^(-0.7+0.1k) Hz with
// amplitudes Amp·2πf_k/(1+(f_k/Fc)²) and phases 1.3k + Shift, under the
// envelope (1−e^(−d/0.1))·e^(−d/Tau), d = t − T0 (s after record start).
type WaveGen struct {
	T0    float64 `json:"t0"`
	Tau   float64 `json:"tau"`
	Amp   float64 `json:"amp"`
	Fc    float64 `json:"fc"`
	Shift float64 `json:"shift"`
}

// CompGen is one component: offset + white noise (LCG) + microseism lines + waves.
type CompGen struct {
	Seed   uint64       `json:"seed"`
	Noise  float64      `json:"noise"`
	Offset float64      `json:"offset"`
	Micro  [][2]float64 `json:"micro"` // (amplitude, Hz)
	Waves  []WaveGen    `json:"waves"`
}

func generate(c CompGen, n int, rate float64) []int32 {
	out := make([]int32, n)
	s := c.Seed
	for i := range out {
		t := float64(i) / rate
		s = s*6364136223846793005 + 1442695040888963407
		u := float64(s>>11) / 9007199254740992.0
		v := c.Offset + c.Noise*(2*u-1)
		for _, m := range c.Micro {
			v += m[0] * math.Sin(2*math.Pi*m[1]*t)
		}
		for _, w := range c.Waves {
			if t < w.T0 {
				continue
			}
			d := t - w.T0
			env := (1 - math.Exp(-d/0.1)) * math.Exp(-d/w.Tau)
			sum := 0.0
			for k := 0; k < 18; k++ {
				f := math.Pow(10, -0.7+0.1*float64(k))
				a := w.Amp * (2 * math.Pi * f) / (1 + (f/w.Fc)*(f/w.Fc))
				sum += a * math.Sin(2*math.Pi*f*d+1.3*float64(k)+w.Shift)
			}
			v += env * sum
		}
		out[i] = int32(math.Round(v))
	}
	return out
}

func checksum(x []int32) [2]float64 {
	var s, s2 float64
	for _, v := range x {
		s += float64(v)
		s2 += float64(v) * float64(v)
	}
	return [2]float64{s, s2}
}

// ---- the synthetic event ----

const t0Unix = 1704067200 // 2024-01-01T00:00:00Z

var origin = time.Unix(t0Unix, 0).UTC()

func at(rel float64) time.Time { return origin.Add(time.Duration(math.Round(rel * 1e9))) }

type InstrSpec struct {
	Location    string  `json:"location"`
	Band        string  `json:"band"`
	Borehole    bool    `json:"borehole"`
	Rate        float64 `json:"rate"`
	StartRel    float64 `json:"start_rel"` // record start, s after origin
	Duration    float64 `json:"duration"`
	Units       string  `json:"units"` // "" = no response epoch
	Sensitivity float64 `json:"sensitivity"`
	GapAt       int     `json:"gap_at"`
	SScale      float64 `json:"s_scale"` // S amplitude, counts scale
	PScale      float64 `json:"p_scale"`
	Noise       float64 `json:"noise"`
	Micro       [][2]float64 `json:"micro"`
}

type StationSpec struct {
	Code     string      `json:"code"`
	Delta    float64     `json:"delta"`
	UntilRel *float64    `json:"until_rel"`
	Instr    []InstrSpec `json:"instruments"`
}

const depth, lat = 10.0, 23.5
const elevKm = 0.1

func hh(loc string, s, p, noise float64) InstrSpec {
	return InstrSpec{Location: loc, Band: "HH", Rate: 100, StartRel: -80, Duration: 200, Units: "M/S",
		Sensitivity: 1e9, GapAt: -1, SScale: s, PScale: p, Noise: noise, Micro: [][2]float64{{400, 0.2}}}
}

func hn(loc string, rate, s, p float64) InstrSpec {
	return InstrSpec{Location: loc, Band: "HN", Rate: rate, StartRel: -80, Duration: 200, Units: "M/S**2",
		Sensitivity: 4e5, GapAt: -1, SScale: s, PScale: p, Noise: 3, Micro: nil}
}

func f64p(v float64) *float64 { return &v }

func stations() []StationSpec {
	hypo := func(d float64) float64 { return math.Hypot(d, depth+elevKm) }
	sAmp := func(d float64) float64 { return 2500 * 22.4 / hypo(d) * math.Exp(-0.004*hypo(d)) }
	st := []StationSpec{
		{Code: "AAA", Delta: 20, Instr: []InstrSpec{hh("10", sAmp(20), 0.15*sAmp(20), 40)}},
		{Code: "BBB", Delta: 60, Instr: []InstrSpec{func() InstrSpec { s := hn("10", 100, 60, 10); s.Units = ""; return s }(),
			func() InstrSpec { s := hh("00", 0.6*sAmp(60), 0.1*sAmp(60), 30); s.Borehole = true; return s }()}},
		{Code: "CCC", Delta: 95, Instr: []InstrSpec{hn("10", 50, 2.5, 0.4)}},
		{Code: "DDD", Delta: 40, Instr: []InstrSpec{hh("10", 5000*sAmp(40), 500*sAmp(40), 40), hn("20", 100, 9, 1.5)}},
		{Code: "EEE", Delta: 150, Instr: []InstrSpec{func() InstrSpec {
			s := hh("10", 0.5*sAmp(150), 0.1*sAmp(150), 20)
			s.Micro = [][2]float64{{400, 0.2}, {6000, 0.7}}
			return s
		}()}},
		{Code: "FFF", Delta: 310, Instr: []InstrSpec{hh("10", sAmp(310), 0.1*sAmp(310), 40)}},
		{Code: "GGG", Delta: 30, Instr: []InstrSpec{func() InstrSpec { s := hh("10", sAmp(30), 0.15*sAmp(30), 40); s.StartRel = -6; return s }()}},
		{Code: "HHH", Delta: 45, Instr: []InstrSpec{func() InstrSpec { s := hh("10", sAmp(45), 0.15*sAmp(45), 40); s.GapAt = 9000; return s }()}},
		{Code: "III", Delta: 50, UntilRel: f64p(0), Instr: []InstrSpec{hh("10", sAmp(50), 0.15*sAmp(50), 40)}},
		{Code: "JJJ", Delta: 70, Instr: []InstrSpec{hh("10", 0.002*sAmp(70), 0.0005*sAmp(70), 300)}},
		{Code: "KKK", Delta: 35, Instr: []InstrSpec{hh("10", sAmp(35), 0.0002*sAmp(35), 40)}},
		{Code: "LLL", Delta: 25, Instr: []InstrSpec{hh("10", 12*sAmp(25), 1.5*sAmp(25), 40)}},
		{Code: "MMM", Delta: 120, Instr: []InstrSpec{hh("10", sAmp(120), 0.15*sAmp(120), 40)}},
	}
	return st
}

func tpRel(d float64) float64 { return math.Hypot(d, depth+elevKm)/6.0 + 0.0037 }
func tsRel(d float64) float64 { return math.Hypot(d, depth+elevKm)/3.5 + 0.0041 }

func comps(sta StationSpec, k int, in InstrSpec) [3]CompGen {
	p0 := -in.StartRel + tpRel(sta.Delta)
	s0 := -in.StartRel + tsRel(sta.Delta)
	seed := uint64(1000*k + 17)
	mk := func(c int, pf, sf, shift float64) CompGen {
		return CompGen{Seed: seed + uint64(c), Noise: in.Noise, Offset: 100 * float64(c+1), Micro: in.Micro,
			Waves: []WaveGen{{T0: p0, Tau: 2.5, Amp: in.PScale * pf, Fc: 5, Shift: shift},
				{T0: s0, Tau: 5, Amp: in.SScale * sf, Fc: 2, Shift: shift + 0.7}}}
	}
	return [3]CompGen{mk(0, 1.0, 0.3, 0), mk(1, 0.4, 1.0, 0.5), mk(2, 0.3, 0.8, 1.1)}
}

func main() {
	out := map[string]any{}
	arch := &wave.Archive{Recs: map[string]wave.Record{}}
	rs := resp.Set{}
	var msites []magnitude.Site
	var pdsites []magnitude.PdSite
	var mwsites []moment.Site
	var stOut []map[string]any
	for k, s := range stations() {
		r := math.Hypot(s.Delta, depth+elevKm)
		tp, ts := at(tpRel(s.Delta)), at(tsRel(s.Delta))
		var until time.Time
		var untilAbs any
		if s.UntilRel != nil {
			until = at(tsRel(s.Delta) + 1.0)
			untilAbs = num(t0Unix + tsRel(s.Delta) + 1.0)
		}
		var ins []wave.Instrument
		var insOut []map[string]any
		for j, spec := range s.Instr {
			kind := wave.Velocity
			if spec.Band == "HN" {
				kind = wave.Acceleration
			}
			in := wave.Instrument{Station: s.Code, Location: spec.Location, Band: spec.Band, Kind: kind,
				Borehole: spec.Borehole, Rate: spec.Rate, Z: spec.Band + "Z", N: spec.Band + "N", E: spec.Band + "E"}
			n := int(spec.Duration * spec.Rate)
			cg := comps(s, 10*k+j, spec)
			z, nn, e := generate(cg[0], n, spec.Rate), generate(cg[1], n, spec.Rate), generate(cg[2], n, spec.Rate)
			arch.Recs[in.ID()] = wave.Record{Start: at(spec.StartRel), Rate: spec.Rate, Z: z, N: nn, E: e, GapAt: spec.GapAt}
			if spec.Units != "" {
				for _, c := range []string{"Z", "N", "E"} {
					rs[s.Code+"."+spec.Location+"."+spec.Band+c] = []resp.Epoch{{Sensitivity: spec.Sensitivity, InputUnit: spec.Units, FreqHz: 1}}
				}
			}
			ins = append(ins, in)
			insOut = append(insOut, map[string]any{"id": in.ID(), "spec": spec, "start": num(t0Unix + spec.StartRel), "n": n,
				"gen": map[string]CompGen{"Z": cg[0], "N": cg[1], "E": cg[2]},
				"checksum": map[string][2]float64{"Z": checksum(z), "N": checksum(nn), "E": checksum(e)}})
		}
		msites = append(msites, magnitude.Site{Code: s.Code, Instr: ins, Delta: s.Delta, R: r, TP: tp, TS: ts, Until: until})
		pick := at(tpRel(s.Delta) + 0.02)
		pdsites = append(pdsites, magnitude.PdSite{Code: s.Code, Instr: ins, R: r, TP: pick, TS: ts, Until: until, Picked: true})
		mwsites = append(mwsites, moment.Site{Code: s.Code, Instr: ins, R: r, TP: tp, TS: ts, Until: until})
		stOut = append(stOut, map[string]any{"code": s.Code, "delta": num(s.Delta), "r": num(r),
			"tp": num(t0Unix + tpRel(s.Delta)), "ts": num(t0Unix + tsRel(s.Delta)), "tp_pick": num(t0Unix + tpRel(s.Delta) + 0.02),
			"until": untilAbs, "instruments": insOut})
	}
	out["origin"] = map[string]any{"time": t0Unix, "lat": lat, "lon": 121.0, "depth": depth, "elev_km": elevKm}
	out["stations"] = stOut

	mlCfg := magnitude.Config{BoreholeCorr: 0.25, Scale: magnitude.Shin1993}
	out["ml_config"] = map[string]any{"borehole_corr": 0.25}
	var one []map[string]any
	for _, s := range msites {
		for _, in := range s.Instr {
			for band := 0; band < 3; band++ {
				m, why := magnitude.MeasureOneGen(arch, rs, s, in, band, mlCfg)
				one = append(one, map[string]any{"station": s.Code, "instrument": in.ID(), "band": band, "reason": why,
					"amp_n": num(m.AmpN), "amp_e": num(m.AmpE), "snr": num(m.SNR)})
			}
		}
	}
	out["ml_one"] = one
	ml := magnitude.Measure(arch, rs, msites, depth, lat, mlCfg)
	out["ml"] = mlResult(ml)
	out["ml_star"] = mlResult(magnitude.Rescale(ml.Stations, magnitude.Guan2020, depth, lat, mlCfg))

	pdCfg := magnitude.PdConfig{BoreholeCorr: 0.2}
	out["pd_config"] = map[string]any{"borehole_corr": 0.2}
	var pone []map[string]any
	for _, s := range pdsites {
		for _, in := range s.Instr {
			r, why := magnitude.PdOne(arch, rs, s, in, pdCfg)
			pone = append(pone, map[string]any{"station": s.Code, "instrument": in.ID(), "reason": why,
				"pd": num(r.Pd), "win": num(r.Win), "snr": num(r.SNR), "snr_d": num(r.SNRd)})
		}
	}
	out["pd_one"] = pone
	pd := magnitude.MeasurePd(arch, rs, pdsites, pdCfg)
	var pst []map[string]any
	for _, r := range pd.Stations {
		pst = append(pst, map[string]any{"station": r.Station, "instrument": r.Instrument, "borehole": r.Borehole,
			"r": num(r.R), "pd": num(r.Pd), "win": num(r.Win), "snr": num(r.SNR), "snr_d": num(r.SNRd), "m": num(r.M), "used": r.Used})
	}
	out["pd"] = map[string]any{"m": num(pd.M), "n": pd.N, "stations": pst, "skipped": pd.Skipped}

	mwCfg := moment.Config{}
	var spec []map[string]any
	for _, s := range mwsites {
		for _, in := range s.Instr {
			f, a, why := moment.StationGen(arch, rs, s, in, mwCfg)
			spec = append(spec, map[string]any{"station": s.Code, "instrument": in.ID(), "reason": why, "f": nums(f), "a": nums(a)})
		}
	}
	out["mw_spectra"] = spec
	mw := moment.Measure(arch, rs, mwsites, mwCfg)
	var mst []map[string]any
	for _, s := range mw.Stations {
		mst = append(mst, map[string]any{"station": s.Code, "instrument": s.Instrument, "r": num(s.R), "omega0": num(s.Omega0),
			"tstar": num(s.TStar), "mw": num(s.Mw), "f_lo": num(s.FLo), "f_hi": num(s.FHi)})
	}
	out["mw"] = map[string]any{"mw": num(mw.Mw), "mw_spectral": num(mw.MwSpectral), "m0": num(mw.M0), "fc": num(mw.Fc),
		"n": mw.N, "stations": mst, "skipped": mw.Skipped}

	out["formulas"] = formulas()
	enc := json.NewEncoder(os.Stdout)
	if err := enc.Encode(out); err != nil {
		panic(err)
	}
}

func mlResult(r magnitude.Result) map[string]any {
	var st []map[string]any
	for _, s := range r.Stations {
		st = append(st, map[string]any{"station": s.Station, "instrument": s.Instrument, "borehole": s.Borehole, "band": s.Band,
			"delta": num(s.Delta), "r": num(s.R), "amp_n": num(s.AmpN), "amp_e": num(s.AmpE), "snr": num(s.SNR), "ml": num(s.ML), "used": s.Used})
	}
	return map[string]any{"ml": num(r.ML), "sd": num(r.SD), "n": r.N, "stations": st, "skipped": r.Skipped}
}

// ---- pure formulas ----

func formulas() map[string]any {
	f := map[string]any{}
	var scales [][]num
	for _, r := range []float64{1, 5, 12.5, 30, 79.9, 80, 80.5, 100, 150, 250, 400} {
		for _, d := range []float64{0.5 * r, 79.999, 80, 80.0001, r} {
			for _, dep := range []float64{10, 35, 35.0001, 90} {
				for _, la := range []float64{22.9, 23, 24} {
					scales = append(scales, []num{num(r), num(d), num(dep), num(la),
						num(magnitude.Shin1993(r, d, dep, la)), num(magnitude.Guan2020(r, d, dep, la))})
				}
			}
		}
	}
	f["scales"] = scales // r, delta, depth, lat, shin, guan

	// combine (ML): station sets → result.
	var comb []map[string]any
	for _, set := range [][]float64{{3.0}, {3.0, 3.2}, {2.0, 3.0}, {3.0, 3.1, 3.2, 3.9}, {2.5, 3.0, 3.0, 3.5, 3.5001}, {1, 2, 3, 4, 5, 6}, {}} {
		var st []magnitude.StationML
		for _, m := range set {
			st = append(st, magnitude.StationML{ML: m})
		}
		r := magnitude.CombineGen(st)
		var used []bool
		for _, s := range r.Stations {
			used = append(used, s.Used)
		}
		comb = append(comb, map[string]any{"ml": nums(set), "value": num(r.ML), "sd": num(r.SD), "n": r.N, "used": used})
	}
	f["combine_ml"] = comb

	// on(): amplitude to ML with borehole correction.
	var on [][]num
	for _, c := range []struct{ an, ae, d, r, dep float64; bh bool }{{3, 4, 15, 20, 10, false}, {0.6, 0.8, 98, 100, 10, false}, {0.3, 0.4, 58, 60, 10, true}, {30, 40, 40, 42, 50, false}} {
		m := magnitude.StationML{AmpN: c.an, AmpE: c.ae, Delta: c.d, R: c.r, Borehole: c.bh}
		bh := 0.0
		if c.bh {
			bh = 1
		}
		on = append(on, []num{num(c.an), num(c.ae), num(c.d), num(c.r), num(c.dep), num(bh),
			num(magnitude.OnGen(m, magnitude.Shin1993, c.dep, 24, 0.5)), num(magnitude.OnGen(m, magnitude.Guan2020, c.dep, 24, 0.5))})
	}
	f["on"] = on // an, ae, delta, r, depth, borehole, shin(corr .5), guan(corr .5)

	var cpd []map[string]any
	for _, c := range []struct {
		ms  []float64
		min int
	}{{[]float64{2.1}, 1}, {[]float64{2.1, 2.5}, 1}, {[]float64{1.9, 3.1}, 1}, {[]float64{2.0, 2.2, 2.3, 3.4}, 1},
		{[]float64{1.8, 1.9, 3.0, 3.1}, 1}, {[]float64{2.0, 3.4, 3.5}, 3}, {nil, 1}, {[]float64{2, 2.4, 2.5, 2.6}, 0}} {
		r := magnitude.PdResult{}
		for _, m := range c.ms {
			r.Stations = append(r.Stations, magnitude.PdReading{M: m})
		}
		magnitude.CombinePdGen(&r, c.min)
		var used []bool
		for _, s := range r.Stations {
			used = append(used, s.Used)
		}
		cpd = append(cpd, map[string]any{"m": nums(c.ms), "min": c.min, "value": num(r.M), "n": r.N, "used": used})
	}
	f["combine_pd"] = cpd

	var mpd [][]num
	for _, pd := range []float64{1e-4, 0.01, 0.5, 3} {
		for _, r := range []float64{5, 50, 150} {
			mpd = append(mpd, []num{num(pd), num(r), num(magnitude.MpdOf(pd, r))})
		}
	}
	f["mpd"] = mpd

	var med [][]num
	for _, x := range [][]float64{{1}, {3, 1, 2}, {4, 1, 3, 2}} {
		med = append(med, []num{num(magnitude.MedianOfGen(x)), num(moment.MedianGen(x))})
	}
	med = append(med, []num{num(math.NaN()), num(moment.MedianGen(nil))}) // medianOf panics on none
	f["median"] = med // for {1}, {3,1,2}, {4,1,3,2}, {}

	var spr [][]num
	for _, r := range []float64{0.5, 1, 10, 50, 50.0001, 100, 170, 171, 300} {
		spr = append(spr, []num{num(r), num(moment.SpreadingGen(r))})
	}
	f["spreading"] = spr

	var fits []map[string]any
	for _, c := range []struct{ om, fc, ts, fcTry float64 }{{1e-5, 3, 0.02, 3}, {2e-7, 8, 0.05, 5}, {1e-6, 1, 0.3, 1}, {1e-6, 1, 0.0, 2}} {
		var fr, a []float64
		for lf := math.Log10(0.2); lf <= math.Log10(20); lf += 0.1 {
			f := math.Pow(10, lf)
			fr = append(fr, f)
			// Brune spectrum with a small ripple so the fit has a residual.
			a = append(a, c.om*math.Exp(-math.Pi*f*c.ts)/(1+(f/c.fc)*(f/c.fc))*(1+0.05*math.Sin(7*f)))
		}
		om, ts, cost := moment.FitStationGen(fr, a, c.fcTry)
		fits = append(fits, map[string]any{"f": nums(fr), "a": nums(a), "fc": c.fcTry, "omega0": num(om), "tstar": num(ts), "cost": num(cost)})
	}
	f["fit_station"] = fits
	return f
}
