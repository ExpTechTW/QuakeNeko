// Command qnpickergolden writes the gdms-eq golden outputs under
// tests/fixtures/go/ that qn-picker's unit tests compare against.
//
//	cd tests/fixtures/gen/go && go run . ../../go
//
// Inputs are generated here from fixed formulas and a fixed LCG and are saved
// next to the outputs, so the Rust side never regenerates them.
package main

import (
	"encoding/binary"
	"encoding/json"
	"fmt"
	"math"
	"os"
	"path/filepath"
)

var outDir string

// lcg is a fixed 64-bit LCG (Knuth MMIX) with a Box-Muller normal.
type lcg struct{ s uint64 }

func (g *lcg) uniform() float64 {
	g.s = g.s*6364136223846793005 + 1442695040888963407
	return (float64(g.s>>11) + 0.5) / (1 << 53)
}

func (g *lcg) normal() float64 {
	u1, u2 := g.uniform(), g.uniform()
	return math.Sqrt(-2*math.Log(u1)) * math.Cos(2*math.Pi*u2)
}

func writeF64(name string, x []float64) {
	b := make([]byte, 8*len(x))
	for i, v := range x {
		binary.LittleEndian.PutUint64(b[8*i:], math.Float64bits(v))
	}
	must(os.WriteFile(filepath.Join(outDir, name), b, 0o644))
}

func writeI32(name string, x []int32) {
	b := make([]byte, 4*len(x))
	for i, v := range x {
		binary.LittleEndian.PutUint32(b[4*i:], uint32(v))
	}
	must(os.WriteFile(filepath.Join(outDir, name), b, 0o644))
}

func writeJSON(name string, v any) {
	b, err := json.MarshalIndent(v, "", " ")
	must(err)
	must(os.WriteFile(filepath.Join(outDir, name), b, 0o644))
}

func must(err error) {
	if err != nil {
		panic(err)
	}
}

func flat(sos []SOS) []float64 {
	var out []float64
	for _, s := range sos {
		out = append(out, s[:]...)
	}
	return out
}

func main() {
	outDir = os.Args[1]
	must(os.MkdirAll(outDir, 0o755))
	g := &lcg{s: 42}

	// Detrend.
	x := make([]float64, 1000)
	for i := range x {
		t := float64(i)
		x[i] = 1234.5 + 0.37*t + 20*math.Sin(2*math.Pi*0.013*t) + 3*math.Cos(2*math.Pi*0.11*t) + g.normal()
	}
	writeF64("detrend_in.f64", x)
	y := append([]float64(nil), x...)
	Detrend(y)
	writeF64("detrend_out.f64", y)

	// Filter coefficients.
	writeF64("sos_hp_4_1_100.f64", flat(ButterHighpass(4, 1, 100)))
	writeF64("sos_hp_2_4_100.f64", flat(ButterHighpass(2, 4, 100)))
	writeF64("sos_lp_4_10_100.f64", flat(ButterLowpass(4, 10, 100)))

	// High-pass, steady and zero start.
	x = make([]float64, 3000)
	for i := range x {
		t := float64(i) / 100
		x[i] = 5000 + 300*math.Sin(2*math.Pi*0.2*t) + 50*math.Sin(2*math.Pi*5*t+0.4) + 5*g.normal()
	}
	writeF64("hp_steady_in.f64", x)
	y = append([]float64(nil), x...)
	SosFilt(ButterHighpass(4, 1, 100), y, true)
	writeF64("hp_steady_out.f64", y)
	y = append([]float64(nil), x...)
	SosFilt(ButterHighpass(4, 1, 100), y, false)
	writeF64("hp_zero_out.f64", y)

	// Resample.
	x = make([]float64, 1000)
	for i := range x {
		t := float64(i)
		x[i] = math.Sin(2*math.Pi*0.013*t) + 0.5*math.Sin(2*math.Pi*0.071*t+0.3) + 0.2*math.Sin(2*math.Pi*0.19*t) + 0.01*g.normal()
	}
	writeF64("resample_in.f64", x)
	for _, c := range [][2]float64{{20, 100}, {40, 100}, {50, 100}, {125, 100}, {200, 100}, {100, 40}} {
		writeF64(fmt.Sprintf("resample_%g_%g.f64", c[0], c[1]), Resample(x, c[0], c[1]))
	}

	// Trigger + peaks on a crafted curve.
	n := 2000
	curve := make([]float64, n)
	bump := func(c, a, w float64) {
		for i := range curve {
			d := (float64(i) - c) / w
			curve[i] += a * math.Exp(-0.5*d*d)
		}
	}
	for i := range curve {
		curve[i] = 0.01
	}
	bump(0, 0.5, 6)       // peak at index 0
	bump(100.3, 0.8, 10)  // ordinary peak, off-grid centre
	bump(300, 0.35, 5)    // just above 0.3
	bump(700, 0.7, 8)     // double peak with a dip above the off threshold
	bump(722, 0.55, 8)    //
	bump(900, 0.25, 8)    // below threshold
	bump(1120, 0.9, 20)   // split by NaN below
	bump(1400.6, 0.45, 3) // narrow
	for i := 500; i <= 520; i++ {
		curve[i] = 0.6 // plateau
	}
	for i := 1110; i < 1125; i++ {
		curve[i] = math.NaN()
	}
	for i := n - 30; i < n; i++ {
		curve[i] = 0.4 + 0.55*float64(i-(n-30))/29 // rising into the end
	}
	writeF64("curve.f64", curve)
	type pk struct {
		Idx  float64 `json:"idx"`
		Prob float64 `json:"prob"`
	}
	type tcase struct {
		Thr    float64  `json:"thr"`
		Onsets [][2]int `json:"onsets"`
		Peaks  []pk     `json:"peaks"`
	}
	var cases []tcase
	for _, thr := range []float64{0.3, 0.5} {
		tc := tcase{Thr: thr, Onsets: triggerOnset(curve, thr, thr/2)}
		for _, p := range peaks(curve, thr) {
			tc.Peaks = append(tc.Peaks, pk{p.idx, p.prob})
		}
		cases = append(cases, tc)
	}
	writeJSON("trigger_peaks.json", cases)

	// Window starts.
	type ws struct {
		N, W, Overlap int
		Starts        []int
	}
	var wss []ws
	for _, c := range [][3]int{{2999, 3001, 1500}, {3001, 3001, 1500}, {3002, 3001, 1500}, {4502, 3001, 1500},
		{4503, 3001, 1500}, {6000, 3001, 1500}, {30000, 3001, 1500}, {36001, 3001, 1500},
		{3001, 3001, 2000}, {9000, 3001, 2000}, {10000, 3001, 2000}} {
		s := windowStarts(c[0], c[1], c[2])
		if s == nil {
			s = []int{}
		}
		wss = append(wss, ws{c[0], c[1], c[2], s})
	}
	writeJSON("window_starts.json", wss)

	// Onset (first motion) cases: 6 s at 100 Hz, pick at 350.
	type ocase struct {
		Case   string  `json:"case"`
		File   string  `json:"file"`
		Pick   int     `json:"pick"`
		Pol    int     `json:"pol"`
		Weight float64 `json:"weight"`
		Why    string  `json:"why"`
	}
	mk := func(seed uint64, amp float64, noise float64, walk bool, spike float64) []int32 {
		r := &lcg{s: seed}
		z := make([]int32, 600)
		lvl := 0.0
		for i := range z {
			v := 1000.0
			if walk {
				lvl += noise * r.normal()
				v += lvl
			} else {
				v += noise * r.normal()
			}
			t := float64(i-350) / 100
			if t >= 0 {
				v += amp * math.Sin(2*math.Pi*5*t) * math.Exp(-t/0.3)
				if spike != 0 && i-350 < 3 {
					v += spike
				}
			}
			z[i] = int32(math.Round(v))
		}
		return z
	}
	var ocs []ocase
	add := func(name string, z []int32) {
		pol, w, why := Onset(z, 100, 350)
		f := "onset_" + name + ".i32"
		writeI32(f, z)
		ocs = append(ocs, ocase{name, f, 350, pol, w, why})
	}
	add("up", mk(1, 800, 10, false, 0))
	add("down", mk(2, -800, 10, false, 0))
	add("noise", mk(3, 0, 10, false, 0))
	// Emergent: the smallest amplitude whose best lobe is 4–10 noise σ.
	for a := 20.0; a < 400; a += 5 {
		z := mk(4, a, 10, false, 0)
		if _, w, _ := Onset(z, 100, 350); w == 0.5 {
			add("emergent", z)
			break
		}
	}
	// Bands disagree: search a random-walk noise + slow positive pulse + sharp negative spike.
	found := false
	for seed := uint64(10); seed < 400 && !found; seed++ {
		for _, sp := range []float64{-40, -80, -150, -300} {
			z := mk(seed, 150, 3, true, sp)
			if _, _, why := Onset(z, 100, 350); why == "bands disagree" {
				add("disagree", z)
				found = true
				break
			}
		}
	}
	short := mk(5, 800, 10, false, 0)[:400]
	add("short", short)
	writeJSON("onset.json", ocs)

	// Repick (Maeda AIC) cases: 8 s at 100 Hz, onset at 420.
	type rcase struct {
		Case      string `json:"case"`
		File      string `json:"file"`
		Predicted int    `json:"predicted"`
		Win       int    `json:"win"`
		Onset     int    `json:"true_onset"`
		Got       int    `json:"got"`
	}
	var rcs []rcase
	for i, c := range []struct {
		name  string
		amp   float64
		pred  int
		onset int
	}{{"strong", 600, 440, 420}, {"weak", 60, 400, 420}, {"edge", 600, 30, 420}} {
		r := &lcg{s: uint64(100 + i)}
		z := make([]int32, 800)
		for k := range z {
			v := -500 + 10*r.normal()
			t := float64(k-c.onset) / 100
			if t >= 0 {
				v += c.amp * math.Sin(2*math.Pi*8*t) * math.Exp(-t/0.5)
			}
			z[k] = int32(math.Round(v))
		}
		f := "repick_" + c.name + ".i32"
		writeI32(f, z)
		rcs = append(rcs, rcase{c.name, f, c.pred, 50, c.onset, Repick(z, 100, c.pred, 50)})
	}
	writeJSON("repick.json", rcs)
	fmt.Println("onset cases:", len(ocs), "disagree found:", found)
	for _, o := range ocs {
		fmt.Printf("  %s pol %d w %g why %q\n", o.Case, o.Pol, o.Weight, o.Why)
	}
	for _, r := range rcs {
		fmt.Printf("  repick %s got %d (true %d)\n", r.Case, r.Got, r.Onset)
	}
}
