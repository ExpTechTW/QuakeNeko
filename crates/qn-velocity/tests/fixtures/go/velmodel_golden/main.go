// Golden travel times from gdms-eq's velmodel (copied verbatim into ./velmodel)
// for qn-velocity's parity tests. Build for amd64 (no FMA fusion) and run:
//
//	GOARCH=amd64 go build -o gen . && ./gen <dir of the decompressed .vel files> <out dir>
package main

import (
	"bufio"
	"fmt"
	"os"
	"path/filepath"
	"strconv"

	"golden/velmodel"
)

func g(v float64) string { return strconv.FormatFloat(v, 'g', -1, 64) }

// lcg is a tiny deterministic generator (the same sequence on every run).
type lcg uint64

func (s *lcg) next() float64 {
	*s = *s*6364136223846793005 + 1442695040888963407
	return float64(uint64(*s)>>11) / float64(uint64(1)<<53)
}

func main() {
	dir, out := os.Args[1], os.Args[2]
	t1, err := velmodel.Load(filepath.Join(dir, "taiwan_1d.vel"))
	if err != nil {
		panic(err)
	}
	h14, err := velmodel.Load(filepath.Join(dir, "taiwan_h14_1d.vel"))
	if err != nil {
		panic(err)
	}
	// Swarm's DefaultVelocityModel.txt ("vp top" per line), Vs = Vp/1.73.
	sw := &velmodel.Model{Name: "swarm"}
	for _, l := range [][2]float64{{3.30, 0.0}, {5.00, 1.0}, {5.70, 4.0}, {6.70, 15.0}, {8.00, 25.0}} {
		sw.Top = append(sw.Top, l[1])
		sw.VP = append(sw.VP, l[0])
		sw.VS = append(sw.VS, l[0]/1.73)
	}
	// A low-velocity layer at 10-20 km.
	lvz := &velmodel.Model{Name: "lvz", Top: []float64{0, 5, 10, 20, 30}, VP: []float64{5.0, 6.0, 5.5, 7.0, 8.0}}
	for _, v := range lvz.VP {
		lvz.VS = append(lvz.VS, v/1.75)
	}
	models := []struct {
		name string
		m    *velmodel.Model
	}{{"taiwan_1d", t1}, {"taiwan_h14_1d", h14}, {"swarm_default", sw}, {"lvz", lvz}}

	dists := []float64{0, 0.7, 3, 8, 15, 27, 45, 75, 120, 200, 400}
	depths := []float64{0, 0.3, 2, 4, 6, 10, 15, 33, 120}
	elevs := []float64{0, 0.4, -3}

	f, err := os.Create(filepath.Join(out, "velmodel_golden.csv"))
	if err != nil {
		panic(err)
	}
	w := bufio.NewWriter(f)
	fmt.Fprintln(w, "model,phase,dist,depth,elev,t,dtdd,dtdz,head")
	row := func(name string, m *velmodel.Model, ph byte, d, z, e float64) {
		a := m.Travel(ph, d, z, e)
		h := 0
		if a.Head {
			h = 1
		}
		fmt.Fprintf(w, "%s,%c,%s,%s,%s,%s,%s,%s,%d\n", name, ph, g(d), g(z), g(e), g(a.T), g(a.DtDd), g(a.DtDz), h)
	}
	rng := lcg(20261107)
	for _, md := range models {
		for _, ph := range []byte{'P', 'S'} {
			for _, d := range dists {
				for _, z := range depths {
					for _, e := range elevs {
						row(md.name, md.m, ph, d, z, e)
					}
				}
			}
			for i := 0; i < 30; i++ {
				d := 400 * rng.next()
				z := 200 * rng.next()
				e := -1 + 4*rng.next()
				row(md.name, md.m, ph, d, z, e)
			}
		}
	}
	w.Flush()
	f.Close()

	// The associator's table: NewTable(100, 5, 50, 5, 4) on taiwan_1d, looked up off the nodes.
	tab := t1.NewTable(100, 5, 50, 5, 4)
	f, err = os.Create(filepath.Join(out, "velmodel_table_golden.csv"))
	if err != nil {
		panic(err)
	}
	w = bufio.NewWriter(f)
	fmt.Fprintln(w, "phase,dist,depth,t")
	for i := 0; i < 50; i++ {
		d := -10 + 120*rng.next()
		z := -5 + 60*rng.next()
		for _, ph := range []byte{'P', 'S'} {
			fmt.Fprintf(w, "%c,%s,%s,%s\n", ph, g(d), g(z), g(tab.Lookup(ph, d, z)))
		}
	}
	w.Flush()
	f.Close()
}
