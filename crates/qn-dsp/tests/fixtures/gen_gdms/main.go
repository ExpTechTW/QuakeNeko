// Golden outputs of gdms-eq internal/dsp (copied verbatim into ./dsp) for
// qn-dsp's parity tests. Usage: go run . > gdms_dsp.json
package main

import (
	"encoding/json"
	"math"
	"os"
	"strconv"

	"qndspref/dsp"
)

// sig is the same deterministic signal as gen_scipy.py's sig(n).
func sig(n int) []float64 {
	x := make([]float64, n)
	for i := range x {
		f := float64(i)
		step := 0.0
		if i >= n/3 {
			step = 0.5
		}
		x[i] = math.Sin(0.05*f) + 0.3*math.Cos(0.31*f+0.2) + step + 0.1*(float64((i*7919)%101)/50.0-1.0) + 2.0
	}
	return x
}

// num prints a float rounded to 15 significant digits.
type num float64

func (v num) MarshalJSON() ([]byte, error) {
	f := float64(v)
	if math.IsNaN(f) || math.IsInf(f, 0) {
		return []byte("null"), nil
	}
	return []byte(strconv.FormatFloat(f, 'g', 15, 64)), nil
}

func nums(x []float64) []num {
	out := make([]num, len(x))
	for i, v := range x {
		out[i] = num(v)
	}
	return out
}

func rows(s []dsp.SOS) [][]float64 {
	var out [][]float64
	for _, r := range s {
		out = append(out, append([]float64(nil), r[:]...))
	}
	return out
}

func cp(x []float64) []float64 { return append([]float64(nil), x...) }

func main() {
	out := map[string]any{}

	// Filters with and without steady start, and forward-backward.
	const nf = 160
	x := sig(nf)
	var filters []map[string]any
	for _, c := range []struct {
		name string
		sos  []dsp.SOS
	}{
		{"highpass2_0.5_50", dsp.ButterHighpass(2, 0.5, 50)},
		{"highpass4_1_100", dsp.ButterHighpass(4, 1, 100)},
		{"lowpass4_5_100", dsp.ButterLowpass(4, 5, 100)},
		{"mlband", dsp.MLBand},
	} {
		a, b, d := cp(x), cp(x), cp(x)
		dsp.SosFilt(c.sos, a, false)
		dsp.SosFilt(c.sos, b, true)
		dsp.SosFiltFilt(c.sos, d)
		filters = append(filters, map[string]any{"name": c.name, "sos": rows(c.sos),
			"plain": nums(a), "steady": nums(b), "filtfilt": nums(d)})
	}
	out["filters"] = map[string]any{"n": nf, "cases": filters}

	// Baselines.
	x50 := sig(50)
	dm := cp(x50)
	mean := dsp.Demean(dm)
	dt := cp(x50)
	dsp.Detrend(dt)
	out["baseline"] = map[string]any{"n": 50, "mean": num(mean), "demean": nums(dm), "detrend": nums(dt)}

	// Resampling and 2:1 decimation.
	var rs []map[string]any
	for _, c := range []struct {
		n          int
		fin, fout  float64
	}{{120, 20, 100}, {200, 100, 40}, {150, 50, 100}, {90, 40, 100}} {
		rs = append(rs, map[string]any{"n": c.n, "fs_in": c.fin, "fs_out": c.fout, "y": nums(dsp.Resample(sig(c.n), c.fin, c.fout))})
	}
	out["resample"] = rs
	y2, off := dsp.Decimate2(sig(200))
	out["decimate2"] = map[string]any{"n": 200, "offset": off, "y": nums(y2)}

	// Wood-Anderson simulation (m) from velocity and acceleration.
	const nw = 400
	const fsw = 50.0
	ground := sig(nw)
	for i := range ground {
		ground[i] = (ground[i] - 2.0) * 1e-5
	}
	var wa []map[string]any
	for _, c := range []struct {
		vel  bool
		band [4]float64
	}{{true, [4]float64{0.5, 1.0, 30, 40}}, {false, [4]float64{1, 2, 20, 24}}} {
		wa = append(wa, map[string]any{"from_velocity": c.vel, "pre_filt": c.band, "taper": 5.0,
			"y": nums(dsp.WoodAndersonTrace(ground, fsw, c.vel, 5, c.band))})
	}
	out["wood_anderson"] = map[string]any{"n": nw, "fs": fsw, "scale": 1e-5, "offset": -2.0, "cases": wa}

	// RemoveResponse with an STS-2-like response (counts per m/s or m/s²).
	zeros := []complex128{0, 0}
	poles := []complex128{complex(-0.037004, 0.037016), complex(-0.037004, -0.037016), complex(-251.33, 0),
		complex(-131.04, -467.29), complex(-131.04, 467.29)}
	const a0, sens = 60077000.0, 2.5e9
	h := func(f float64) complex128 {
		s := complex(0, 2*math.Pi*f)
		r := complex(a0, 0)
		for _, z := range zeros {
			r *= s - z
		}
		for _, p := range poles {
			r /= s - p
		}
		return r * complex(sens, 0)
	}
	counts := sig(300)
	for i := range counts {
		counts[i] = (counts[i] - 2.0) * 1e4
	}
	var rr []map[string]any
	for _, c := range []struct{ acc, vel bool }{{false, false}, {true, true}, {false, true}} {
		band := [4]float64{0.2, 0.5, 15, 20}
		rr = append(rr, map[string]any{"from_acceleration": c.acc, "to_velocity": c.vel, "pre_filt": band, "taper": 2.0,
			"y": nums(dsp.RemoveResponse(counts, 50, h, band, c.acc, c.vel, 2))})
	}
	out["remove_response"] = map[string]any{"n": 300, "fs": 50.0, "scale": 1e4, "offset": -2.0,
		"zeros": [][2]float64{{0, 0}, {0, 0}},
		"poles": [][2]float64{{-0.037004, 0.037016}, {-0.037004, -0.037016}, {-251.33, 0}, {-131.04, -467.29}, {-131.04, 467.29}},
		"a0": a0, "sensitivity": sens, "cases": rr}

	// Amplitude spectrum.
	amp, df := dsp.AmplitudeSpectrum(sig(300), 50)
	out["amplitude_spectrum"] = map[string]any{"n": 300, "fs": 50.0, "df": num(df), "a": nums(amp)}

	enc := json.NewEncoder(os.Stdout)
	if err := enc.Encode(out); err != nil {
		panic(err)
	}
}
