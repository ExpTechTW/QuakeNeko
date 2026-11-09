// solvegolden: gdms-eq's associate → locate → rescan → relocate
// (pipeline.Solve) on gdms-eq's own picks at the stations of QuakeNeko's
// real-data fixture (fixtures/gdms_m5.json "picks"), in three models, as
// JSON — the reference for the pipeline given the same station subset.
package main

import (
	"encoding/json"
	"log"
	"os"
	"strings"
	"time"

	"github.com/ExpTechTW/gdms-eq/internal/assoc"
	"github.com/ExpTechTW/gdms-eq/internal/config"
	"github.com/ExpTechTW/gdms-eq/internal/picker"
	"github.com/ExpTechTW/gdms-eq/internal/pipeline"
	"github.com/ExpTechTW/gdms-eq/internal/station"
	"github.com/ExpTechTW/gdms-eq/internal/tt3d"
	"github.com/ExpTechTW/gdms-eq/internal/velmodel"
)

func main() {
	fx, tables, out := os.Args[1], os.Args[2], os.Args[3]
	var doc struct {
		Stations []string `json:"stations"`
		Window   [2]float64
		Picks    []struct {
			Station, Instrument, Phase string
			Time, Prob                 float64
		} `json:"picks"`
	}
	b, err := os.ReadFile(fx)
	if err != nil {
		log.Fatal(err)
	}
	if err := json.Unmarshal(b, &doc); err != nil {
		log.Fatal(err)
	}
	tab, err := station.Load("resource/GDMSstations.csv")
	if err != nil {
		log.Fatal(err)
	}
	vm, err := velmodel.Load("resource/taiwan_h14_1d.vel")
	if err != nil {
		log.Fatal(err)
	}
	terms, err := pipeline.LoadCorrections("resource/station_terms.csv", "")
	if err != nil {
		log.Fatal(err)
	}
	var picks []picker.Pick
	for _, p := range doc.Picks {
		sec := int64(p.Time)
		ns := int64((p.Time - float64(sec)) * 1e9)
		picks = append(picks, picker.Pick{Station: p.Station, Instrument: p.Instrument, Phase: p.Phase[0],
			Time: time.Unix(sec, ns).UTC(), Prob: p.Prob})
	}
	m, err := tt3d.LoadModel("resource/tw_ps_h14.bin")
	if err != nil {
		log.Fatal(err)
	}
	var sts []tt3d.Station
	for _, c := range doc.Stations {
		s := tab[c]
		sts = append(sts, tt3d.Station{Code: c, Lat: s.Lat, Lon: s.Lon, ElevKm: s.ElevM / 1000})
	}
	c := &tt3d.Cache{Dir: tables, Model: m, Domain: tt3d.DefaultDomain, Workers: 8, Logf: log.Printf}
	set, err := c.Ensure(sts)
	if err != nil {
		log.Fatal(err)
	}
	cfg := config.Get()
	ref := time.Unix(int64(doc.Window[0]), 0).UTC()
	type res struct {
		Config            string
		Origin            float64
		Lat, Lon, Depth   float64
		NP, NS, NSta      int
		RMS, ERH, ERZ     float64
		Phases            []map[string]any
	}
	var all []res
	for _, run := range []struct {
		name  string
		terms *pipeline.Corrections
		times velmodel.Times
	}{{"1d", nil, nil}, {"1d_terms", terms, nil}, {"3d_terms", terms, set}} {
		pc := pipeline.Config{Workers: 8, Model: vm, Terms: run.terms, Times: run.times,
			Assoc: assoc.Config{MinP: cfg.AssocMinP, MinPicks: cfg.MinPhases}, MinP: cfg.MinP, MinPhases: cfg.MinPhases}
		evs := pipeline.Solve(ref, picks, tab, pc)
		for _, e := range evs {
			r := res{Config: run.name, Origin: float64(e.Origin.UnixNano()) / 1e9, Lat: e.Lat, Lon: e.Lon, Depth: e.Depth,
				NP: e.NP, NS: e.NS, NSta: e.NSta, RMS: e.RMS, ERH: e.ERH, ERZ: e.ERZ}
			for _, p := range e.Phases {
				r.Phases = append(r.Phases, map[string]any{"station": p.Station, "phase": p.Phase,
					"time": float64(p.Time.UnixNano()) / 1e9, "used": p.Used, "residual": p.Residual})
			}
			all = append(all, r)
			log.Printf("%s: %s %.4f/%.4f/%.2f P%d S%d sta %d rms %.3f", run.name, e.Origin.Format("15:04:05.000"),
				e.Lat, e.Lon, e.Depth, e.NP, e.NS, e.NSta, e.RMS)
		}
	}
	j, _ := json.MarshalIndent(all, "", " ")
	if err := os.WriteFile(out, j, 0o644); err != nil {
		log.Fatal(err)
	}
	_ = strings.TrimSpace
}
