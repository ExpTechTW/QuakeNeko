// assocgolden: gdms-eq's internal/assoc on the scene of its own
// TestTwoEventsInNoise (two overlapping events in noise picks, CWASN
// stations, taiwan_h14_1d.vel, math/rand seed 3), run with two consumers,
// written as JSON for QuakeNeko's qn-pipeline parity test.
package main

import (
	"encoding/json"
	"log"
	"math/rand"
	"os"
	"sort"

	"github.com/ExpTechTW/gdms-eq/internal/assoc"
	"github.com/ExpTechTW/gdms-eq/internal/geo"
	"github.com/ExpTechTW/gdms-eq/internal/station"
	"github.com/ExpTechTW/gdms-eq/internal/velmodel"
)

type pk struct {
	Sta   int
	Phase string
	T     float64
	Prob  float64
}

type ev struct {
	Lat, Lon, Depth, T0, Score float64
	Seed                       int
	Picks                      []int
}

func main() {
	m, err := velmodel.Load("resource/taiwan_h14_1d.vel")
	if err != nil {
		log.Fatal(err)
	}
	tab, err := station.Load("resource/GDMSstations.csv")
	if err != nil {
		log.Fatal(err)
	}
	var sts []assoc.Station
	for _, s := range tab {
		if s.Network == "CWASN" {
			sts = append(sts, assoc.Station{Code: s.Code, Lat: s.Lat, Lon: s.Lon, ElevKm: s.ElevM / 1000})
		}
	}
	sort.Slice(sts, func(i, j int) bool { return sts[i].Code < sts[j].Code })
	rng := rand.New(rand.NewSource(3))
	type src struct{ lat, lon, z, t0 float64 }
	events := []src{{23.75, 121.81, 16, 100}, {24.1, 120.9, 8, 112}}
	var picks []assoc.Pick
	for _, e := range events {
		for si, s := range sts {
			d, _ := geo.DistAz(e.lat, e.lon, s.Lat, s.Lon)
			if d > 150 {
				continue
			}
			for _, ph := range []byte{'P', 'S'} {
				if ph == 'S' && rng.Float64() < 0.5 {
					continue
				}
				tt := m.Travel(ph, d, e.z, s.ElevKm).T
				picks = append(picks, assoc.Pick{Sta: si, Phase: ph, T: e.t0 + tt + rng.NormFloat64()*0.2, Prob: 0.6 + 0.4*rng.Float64()})
			}
		}
	}
	for k := 0; k < 50; k++ {
		picks = append(picks, assoc.Pick{Sta: rng.Intn(len(sts)), Phase: 'P', T: rng.Float64() * 400, Prob: 0.5 + 0.3*rng.Float64()})
	}
	sort.SliceStable(picks, func(a, b int) bool { return picks[a].T < picks[b].T })
	g := assoc.NewGrid(m, sts, assoc.Config{Workers: 4})
	conv := func(e assoc.Event) ev {
		return ev{e.Lat, e.Lon, e.Depth, e.T0, e.Score, e.Seed, append([]int(nil), e.Picks...)}
	}
	var all []ev
	g.Run(picks, func(e assoc.Event) ([]int, []int, bool) {
		all = append(all, conv(e))
		return e.Picks, nil, true
	})
	// The second consumer: rejects candidates of fewer than 10 picks; of the
	// others uses the picks at even positions and absorbs those at odd
	// positions plus every pick within 1 s of the seed.
	var mixed []ev
	g.Run(picks, func(e assoc.Event) ([]int, []int, bool) {
		mixed = append(mixed, conv(e))
		if len(e.Picks) < 10 {
			return nil, nil, false
		}
		var used, abs []int
		for i, k := range e.Picks {
			if i%2 == 0 {
				used = append(used, k)
			} else {
				abs = append(abs, k)
			}
		}
		for k, p := range picks {
			if d := p.T - picks[e.Seed].T; d >= -1 && d <= 1 {
				abs = append(abs, k)
			}
		}
		return used, abs, true
	})
	var out struct {
		Stations []assoc.Station
		Picks    []pk
		Nodes    int
		Accept   []ev `json:"accept_all"`
		Mixed    []ev `json:"mixed"`
	}
	out.Stations = sts
	for _, p := range picks {
		out.Picks = append(out.Picks, pk{p.Sta, string(p.Phase), p.T, p.Prob})
	}
	out.Nodes = g.Nodes()
	out.Accept, out.Mixed = all, mixed
	b, _ := json.Marshal(out)
	os.WriteFile(os.Args[1], b, 0o644)
	log.Printf("%d stations, %d picks, %d nodes; %d / %d offered", len(sts), len(picks), g.Nodes(), len(all), len(mixed))
}
