// Golden values from gdms-eq's tt3d (copied verbatim into ./tt3d, plus
// tt3d/export.go exposing march/saveStation/loadStation) for qn-velocity's
// parity tests. Build for amd64 (no FMA fusion) and run:
//
//	GOARCH=amd64 go build -o gen . && ./gen <tw_ps_h14.bin> <out dir>
package main

import (
	"bufio"
	"fmt"
	"os"
	"path/filepath"
	"strconv"

	"golden/tt3d"
)

func g(v float64) string   { return strconv.FormatFloat(v, 'g', -1, 64) }
func g32(v float32) string { return strconv.FormatFloat(float64(v), 'g', -1, 32) }

type lcg uint64

func (s *lcg) next() float64 {
	*s = *s*6364136223846793005 + 1442695040888963407
	return float64(uint64(*s)>>11) / float64(uint64(1)<<53)
}

func create(out, name string) (*os.File, *bufio.Writer) {
	f, err := os.Create(filepath.Join(out, name))
	if err != nil {
		panic(err)
	}
	return f, bufio.NewWriter(f)
}

func main() {
	modelPath, out := os.Args[1], os.Args[2]
	rng := lcg(20261107)

	// (1) Raw march on a small synthetic grid: irregular levels, layered
	// slowness with a lateral gradient; one source on a node, one off.
	nx, ny, x0, y0, h := 13, 11, -10.0, -8.0, 1.5
	z := []float64{0, 0.5, 1.2, 2, 3, 4.5, 6, 8, 11}
	s := make([]float32, nx*ny*len(z))
	for k, zz := range z {
		for j := 0; j < ny; j++ {
			for i := 0; i < nx; i++ {
				x := x0 + float64(i)*h
				v := 4 + 0.3*zz + 0.05*x
				if zz > 3.5 {
					v += 1
				}
				s[(k*ny+j)*nx+i] = float32(1 / v)
			}
		}
	}
	f, w := create(out, "march_golden.csv")
	fmt.Fprintln(w, "case,idx,t")
	for c, src := range [][3]float64{{-2.5, -2, 2}, {0.3, 0.1, 2.4}} {
		tt := tt3d.March(nx, ny, x0, y0, h, z, s, src[0], src[1], src[2])
		for i, v := range tt {
			fmt.Fprintf(w, "%d,%d,%s\n", c, i, g32(v))
		}
	}
	w.Flush()
	f.Close()

	// (2) Model.At over the real model, inside, outside and above sea level.
	m, err := tt3d.LoadModel(modelPath)
	if err != nil {
		panic(err)
	}
	f, w = create(out, "h14_at_golden.csv")
	fmt.Fprintln(w, "lat,lon,depth,vp,vs")
	pts := [][3]float64{{23.7876, 120.954, 0.45}, {23.7, 121.0, -3}, {23.7, 121.0, -0.5}, {23.7, 121.0, 0},
		{21.3, 119.0, -5}, {26.1, 125.0, 300}, {20.0, 117.0, 10}, {27.0, 126.0, 400}, {24.02, 121.64, 12.3}}
	for i := 0; i < 100; i++ {
		pts = append(pts, [3]float64{21 + 5.4*rng.next(), 118.8 + 6.4*rng.next(), -6 + 326*rng.next()})
	}
	for _, p := range pts {
		vp, vs := m.At(p[0], p[1], p[2])
		fmt.Fprintf(w, "%s,%s,%s,%s,%s\n", g(p[0]), g(p[1]), g(p[2]), g(vp), g(vs))
	}
	w.Flush()
	f.Close()

	// (3) A station's tables on a small domain, saved by Go's own writer, and
	// times looked up from the saved file.
	dom := tt3d.Domain{LatMin: 23.5, LatMax: 24.0, LonMin: 120.8, LonMax: 121.2, MaxDepth: 40, Margin: 10}
	st := tt3d.Station{Code: "SSLB", Lat: 23.7876, Lon: 120.9540, ElevKm: 0.45}
	p, sTab, err := tt3d.Build(m, st, dom)
	if err != nil {
		panic(err)
	}
	file := filepath.Join(out, "sslb_small.tt3d")
	if err := tt3d.SaveStation(file, m.Name, dom, st, p, sTab); err != nil {
		panic(err)
	}
	lp, ls, err := tt3d.LoadStation(file)
	if err != nil {
		panic(err)
	}
	f, w = create(out, "sslb_small_times.csv")
	fmt.Fprintln(w, "phase,lat,lon,depth,ok,t")
	for i := 0; i < 200; i++ {
		lat, lon, dep := 23.3+0.9*rng.next(), 120.6+0.8*rng.next(), -5+50*rng.next()
		for _, ph := range []struct {
			c string
			t *tt3d.Table
		}{{"P", lp}, {"S", ls}} {
			t, ok := ph.t.Time(lat, lon, dep)
			o := 0
			if ok {
				o = 1
			}
			fmt.Fprintf(w, "%s,%s,%s,%s,%d,%s\n", ph.c, g(lat), g(lon), g(dep), o, g(t))
		}
	}
	w.Flush()
	f.Close()
}
