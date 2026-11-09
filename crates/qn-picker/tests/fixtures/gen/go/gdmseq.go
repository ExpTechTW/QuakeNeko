// Functions copied VERBATIM from ../gdms-eq (read-only reference), only the
// package qualifiers adapted (dsp.X -> X):
//   internal/dsp/dsp.go        SOS, SosFilt, Demean, Detrend, ButterLowpass, ButterHighpass
//   internal/dsp/resample.go   Resample, kaiserBeta, sinc, besselI0
//   internal/picker/picker.go  windowStarts, peak, peaks, triggerOnset
//   internal/focal/read.go     Onset, firstLobe, Repick
package main

import "math"

type SOS [6]float64

func SosFilt(sos []SOS, x []float64, steady bool) {
	if len(x) == 0 {
		return
	}
	in0 := x[0]
	for _, s := range sos {
		b0, b1, b2, a1, a2 := s[0], s[1], s[2], s[4], s[5]
		var z1, z2 float64
		if steady {
			g := (b0 + b1 + b2) / (1 + a1 + a2)
			z2 = (b2 - a2*g) * in0
			z1 = (b1-a1*g)*in0 + z2
			in0 *= g
		}
		for i, v := range x {
			y := b0*v + z1
			z1 = b1*v - a1*y + z2
			z2 = b2*v - a2*y
			x[i] = y
		}
	}
}

func Demean(x []float64) float64 {
	if len(x) == 0 {
		return 0
	}
	s := 0.0
	for _, v := range x {
		s += v
	}
	m := s / float64(len(x))
	for i := range x {
		x[i] -= m
	}
	return m
}

func Detrend(x []float64) {
	n := float64(len(x))
	if n < 2 {
		Demean(x)
		return
	}
	var sx, sy, sxx, sxy float64
	for i, v := range x {
		t := float64(i)
		sx += t
		sy += v
		sxx += t * t
		sxy += t * v
	}
	den := n*sxx - sx*sx
	b := 0.0
	if den != 0 {
		b = (n*sxy - sx*sy) / den
	}
	a := (sy - b*sx) / n
	for i := range x {
		x[i] -= a + b*float64(i)
	}
}

func ButterLowpass(order int, fc, fs float64) []SOS {
	w := 2 * fs * math.Tan(math.Pi*fc/fs)
	c := 2 * fs
	var out []SOS
	for k := 0; k < order/2; k++ {
		theta := math.Pi * float64(2*k+1) / float64(2*order)
		b := 2 * math.Sin(theta) * w
		a0 := c*c + b*c + w*w
		out = append(out, SOS{w * w / a0, 2 * w * w / a0, w * w / a0, 1,
			(2*w*w - 2*c*c) / a0, (c*c - b*c + w*w) / a0})
	}
	return out
}

func ButterHighpass(order int, fc, fs float64) []SOS {
	w := 2 * fs * math.Tan(math.Pi*fc/fs)
	c := 2 * fs
	var out []SOS
	for k := 0; k < order/2; k++ {
		theta := math.Pi * float64(2*k+1) / float64(2*order)
		b := 2 * math.Sin(theta) * w
		a0 := c*c + b*c + w*w
		out = append(out, SOS{c * c / a0, -2 * c * c / a0, c * c / a0, 1,
			(2*w*w - 2*c*c) / a0, (c*c - b*c + w*w) / a0})
	}
	return out
}

func Resample(x []float64, fsIn, fsOut float64) []float64 {
	if len(x) == 0 || fsIn <= 0 || fsOut <= 0 {
		return nil
	}
	if fsIn == fsOut {
		return append([]float64(nil), x...)
	}
	ratio := fsIn / fsOut
	cut := math.Min(1, fsOut/fsIn)
	const halfTaps = 16
	a := float64(halfTaps) / cut
	n := len(x)
	m := int(math.Floor(float64(n-1)/ratio)) + 1
	out := make([]float64, m)
	type kernel struct {
		k0 int
		w  []float64
	}
	cache := map[int64]kernel{}
	i0 := besselI0(kaiserBeta)
	for i := range out {
		u := float64(i) * ratio
		fl := math.Floor(u)
		frac := u - fl
		key := int64(math.Round(frac * 1e9))
		kr, ok := cache[key]
		if !ok {
			lo := int(math.Floor(-a)) + 1
			hi := int(math.Ceil(a))
			kr.k0 = lo
			kr.w = make([]float64, hi-lo+1)
			for j := range kr.w {
				d := frac - float64(lo+j)
				if math.Abs(d) >= a {
					continue
				}
				r := d / a
				kr.w[j] = cut * sinc(cut*d) * besselI0(kaiserBeta*math.Sqrt(1-r*r)) / i0
			}
			if len(cache) < 4096 {
				cache[key] = kr
			}
		}
		base := int(fl) + kr.k0
		var s, ws float64
		for j, w := range kr.w {
			k := base + j
			if k < 0 || k >= n || w == 0 {
				continue
			}
			s += w * x[k]
			ws += w
		}
		if ws != 0 {
			out[i] = s / ws
		}
	}
	return out
}

const kaiserBeta = 8.0

func sinc(x float64) float64 {
	if x == 0 {
		return 1
	}
	return math.Sin(math.Pi*x) / (math.Pi * x)
}

func besselI0(x float64) float64 {
	sum, term := 1.0, 1.0
	q := x * x / 4
	for k := 1; k < 50; k++ {
		term *= q / float64(k*k)
		sum += term
		if term < 1e-12*sum {
			break
		}
	}
	return sum
}

func windowStarts(n, w, overlap int) []int {
	if n < w {
		return nil
	}
	stride := w - overlap
	var s []int
	for i := 0; i+w <= n; i += stride {
		s = append(s, i)
	}
	if s[len(s)-1]+w < n {
		s = append(s, n-w)
	}
	return s
}

type peak struct {
	idx  float64
	prob float64
}

func peaks(curve []float64, thr float64) []peak {
	var out []peak
	for _, r := range triggerOnset(curve, thr, thr/2) {
		best, bi := math.Inf(-1), -1
		for k := r[0]; k <= r[1] && k < len(curve); k++ {
			if curve[k] > best {
				best, bi = curve[k], k
			}
		}
		if bi < 0 {
			continue
		}
		idx := float64(bi)
		if bi > 0 && bi+1 < len(curve) {
			y0, y1, y2 := curve[bi-1], curve[bi], curve[bi+1]
			if d := y0 - 2*y1 + y2; d < 0 && !math.IsNaN(d) {
				idx += 0.5 * (y0 - y2) / d
			}
		}
		out = append(out, peak{idx: idx, prob: best})
	}
	return out
}

func triggerOnset(c []float64, on, off float64) [][2]int {
	var ind1, ind2 []int
	for i, v := range c {
		if v > on {
			ind1 = append(ind1, i)
		}
		if v > off {
			ind2 = append(ind2, i)
		}
	}
	if len(ind1) == 0 {
		return nil
	}
	ons := []int{ind1[0]}
	offs := []int{-1}
	for k := 0; k < len(ind2); k++ {
		if k+1 >= len(ind2) || ind2[k+1]-ind2[k] > 1 {
			offs = append(offs, ind2[k])
		}
	}
	for k := 1; k < len(ind1); k++ {
		if ind1[k]-ind1[k-1] > 1 {
			ons = append(ons, ind1[k])
		}
	}
	offs = append(offs, ind2[len(ind2)-1], len(c))
	var out [][2]int
	for len(ons) > 0 && len(offs) > 0 && ons[len(ons)-1] > offs[0] {
		for len(ons) > 0 && ons[0] <= offs[0] {
			ons = ons[1:]
		}
		for len(offs) > 0 && len(ons) > 0 && offs[0] < ons[0] {
			offs = offs[1:]
		}
		if len(ons) == 0 || len(offs) == 0 {
			break
		}
		out = append(out, [2]int{ons[0], offs[0]})
	}
	return out
}

func Onset(z []int32, fs float64, pick int) (pol int, weight float64, why string) {
	pre := int(3 * fs)
	if pick-pre < 0 || pick+int(1.5*fs) > len(z) {
		return 0, 0, "trace too short"
	}
	raw := make([]float64, 0, pre+int(1.5*fs))
	for i := pick - pre; i < pick+int(1.5*fs); i++ {
		raw = append(raw, float64(z[i]))
	}
	m := 0.0
	for _, v := range raw[:pre-int(0.3*fs)] {
		m += v
	}
	m /= float64(pre - int(0.3*fs))
	for i := range raw {
		raw[i] -= m
	}
	bestR, bestSign := 0.0, 0.0
	var signs []float64
	why = "no onset above noise"
	for _, fc := range []float64{1, 2, 4} {
		x := append([]float64(nil), raw...)
		SosFilt(ButterHighpass(2, fc, fs), x, false)
		sign, r := firstLobe(x, fs, pre)
		if r < 4 {
			if r > 0 {
				why = "emergent"
			}
			continue
		}
		signs = append(signs, sign)
		if r > bestR {
			bestR, bestSign = r, sign
		}
	}
	if bestR == 0 {
		return 0, 0, why
	}
	for _, s := range signs {
		if s != bestSign {
			return 0, 0, "bands disagree"
		}
	}
	weight = 0.5
	if bestR >= 10 {
		weight = 1
	}
	return int(bestSign), weight, ""
}

func firstLobe(x []float64, fs float64, k int) (float64, float64) {
	n0, n1 := int(1*fs), k-int(0.25*fs)
	sd := 0.0
	for _, v := range x[n0:n1] {
		sd += v * v
	}
	sd = math.Sqrt(sd / float64(n1-n0))
	if sd == 0 {
		return 0, 0
	}
	for i := k - int(0.1*fs); i < k+int(0.4*fs); i++ {
		if math.Abs(x[i]) > 3*sd {
			sign := math.Copysign(1, x[i])
			peak := 0.0
			for j := i; j < len(x) && x[j]*sign > 0; j++ {
				peak = math.Max(peak, x[j]*sign)
			}
			return sign, peak / sd
		}
	}
	return 0, 0
}

func Repick(z []int32, fs float64, predicted, win int) int {
	from, to := predicted-win-int(1.5*fs), predicted+win+int(0.5*fs)
	if from < 0 || to > len(z) {
		return -1
	}
	x := make([]float64, to-from)
	for i := range x {
		x[i] = float64(z[from+i])
	}
	Demean(x)
	SosFilt(ButterHighpass(2, 4, fs), x, false)
	x = x[int(0.5*fs):]
	off := from + int(0.5*fs)
	n := len(x)
	cs, cs2 := make([]float64, n+1), make([]float64, n+1)
	for i, v := range x {
		cs[i+1], cs2[i+1] = cs[i]+v, cs2[i]+v*v
	}
	vr := func(a, b int) float64 {
		m := float64(b - a)
		mu := (cs[b] - cs[a]) / m
		return math.Max((cs2[b]-cs2[a])/m-mu*mu, 1e-12)
	}
	best, bk := math.Inf(1), -1
	lo, hi := predicted-win-off, predicted+win-off
	for k := max(lo, 10); k < min(hi, n-10); k++ {
		aic := float64(k)*math.Log(vr(0, k)) + float64(n-k-1)*math.Log(vr(k, n))
		if aic < best {
			best, bk = aic, k
		}
	}
	if bk < 0 {
		return -1
	}
	return bk + off
}
