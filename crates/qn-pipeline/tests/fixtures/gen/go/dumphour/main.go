// dumphour runs gdms-eq's hourly pipeline exactly as cmd/evalhour does and
// writes every event in full (phases with pick times, ML amplitudes) and all
// picks to JSON. Throwaway, for QuakeNeko's qn-pipeline fixtures.
package main

import (
	"encoding/json"
	"flag"
	"log"
	"math"
	"os"
	"runtime"
	"strings"
	"time"

	"github.com/ExpTechTW/gdms-eq/internal/assoc"
	"github.com/ExpTechTW/gdms-eq/internal/config"
	"github.com/ExpTechTW/gdms-eq/internal/locate"
	"github.com/ExpTechTW/gdms-eq/internal/magnitude"
	"github.com/ExpTechTW/gdms-eq/internal/picker"
	"github.com/ExpTechTW/gdms-eq/internal/pipeline"
	"github.com/ExpTechTW/gdms-eq/internal/resp"
	"github.com/ExpTechTW/gdms-eq/internal/station"
	"github.com/ExpTechTW/gdms-eq/internal/tt3d"
	"github.com/ExpTechTW/gdms-eq/internal/velmodel"
	"github.com/ExpTechTW/gdms-eq/internal/wave"
)

func nan(v float64) any {
	if math.IsNaN(v) || math.IsInf(v, 0) {
		return nil
	}
	return v
}

func main() {
	file := flag.String("file", "", "archive files")
	respDir := flag.String("resp", "/Users/yuyu1015/Documents/GitHub/gdms-server/Resp_CWASN", "")
	termsPath := flag.String("terms", "", "")
	ssstPath := flag.String("ssst", "", "")
	tt3dDir := flag.String("tt3d", "", "")
	bhPath := flag.String("borehole", "", "")
	vel := flag.String("vel", "resource/taiwan_h14_1d.vel", "")
	hourS := flag.String("hour", "", "")
	outPath := flag.String("out", "", "")
	flag.Parse()
	cfg := config.Get()
	tab, err := station.Load("resource/GDMSstations.csv")
	if err != nil {
		log.Fatal(err)
	}
	vm, err := velmodel.Load(*vel)
	if err != nil {
		log.Fatal(err)
	}
	rs, err := resp.LoadDir(*respDir)
	if err != nil {
		log.Fatal(err)
	}
	var terms *pipeline.Corrections
	if *termsPath != "" {
		if terms, err = pipeline.LoadCorrections(*termsPath, *ssstPath); err != nil {
			log.Fatal(err)
		}
	}
	if err := picker.InitORT(""); err != nil {
		log.Fatal(err)
	}
	pk, err := picker.New(picker.Config{P: picker.ETHZ100("resource/phasenet_ethz_100hz.onnx"), Sessions: runtime.NumCPU()})
	if err != nil {
		log.Fatal(err)
	}
	defer pk.Close()
	hour, _ := time.Parse("2006-01-02T15", *hourS)
	var times velmodel.Times
	if *tt3dDir != "" {
		m, err := tt3d.LoadModel("resource/tw_ps_h14.bin")
		if err != nil {
			log.Fatal(err)
		}
		a, err := wave.Open(strings.Split(*file, ",")...)
		if err != nil {
			log.Fatal(err)
		}
		have := map[string]bool{}
		for _, in := range a.Instruments() {
			have[in.Station] = true
		}
		var want []tt3d.Station
		for code, st := range tab {
			if have[code] {
				want = append(want, tt3d.Station{Code: code, Lat: st.Lat, Lon: st.Lon, ElevKm: st.ElevM / 1000})
			}
		}
		c := &tt3d.Cache{Dir: *tt3dDir, Model: m, Domain: tt3d.DefaultDomain, Workers: 12, Logf: log.Printf}
		set, err := c.Ensure(want)
		if err != nil {
			log.Fatal(err)
		}
		times = set
	}
	var bh *pipeline.BoreholeDelays
	if *bhPath != "" {
		if bh, err = pipeline.LoadBoreholeDelays(*bhPath); err != nil {
			log.Fatal(err)
		}
	}
	out, err := pipeline.Run(pipeline.Window{Hour: hour, Current: strings.Split(*file, ","), TailKeep: cfg.TailKeep, Preroll: cfg.Preroll}, pk,
		pipeline.Config{Workers: runtime.NumCPU(), Stations: tab, Model: vm, Times: times, Resp: rs, Terms: terms, Borehole: bh,
			Assoc:  assoc.Config{MinP: cfg.AssocMinP, MinPicks: cfg.MinPhases},
			Locate: locate.Config{},
			Mag:    magnitude.Config{Scale: magnitude.Shin1993, Star: magnitude.Guan2020, BoreholeCorr: cfg.MLBoreholeCorr},
			MinP:   cfg.MinP, MinPhases: cfg.MinPhases, Log: log.Printf,
			Pd: magnitude.PdConfig{BoreholeCorr: cfg.MpdBoreholeCorr}})
	if err != nil {
		log.Fatal(err)
	}
	type ph struct {
		Station, Instrument, Phase string
		Time                       float64
		Prob                       float64
		WeightCode                 int
		Residual, Weight           any
		DistKm, Azimuth            float64
		Used                       bool
	}
	type amp struct {
		Station, Instrument string
		Borehole            bool
		Band                int
		Delta, R            float64
		AmpN, AmpE, SNR, ML any
		Used                bool
	}
	type ev struct {
		Origin                       float64
		Lat, Lon, Depth              float64
		ML, MLSD                     any
		NML                          int
		NSta, NPh, NP, NS            int
		DMin, Gap, RMS, ERH, ERZ     any
		Quality, QS, QD              string
		Phases                       []ph
		Amps                         []amp
	}
	type pk_ struct {
		Station, Instrument, Phase string
		Time, Prob                 float64
	}
	var res struct {
		Start, End float64
		Stations   []string
		Events     []ev
		Picks      []pk_
	}
	ts := func(t time.Time) float64 { return float64(t.UnixNano()) / 1e9 }
	res.Start, res.End, res.Stations = ts(out.Start), ts(out.End), out.Stations
	for _, e := range out.Events {
		x := ev{Origin: ts(e.Origin), Lat: e.Lat, Lon: e.Lon, Depth: e.Depth, ML: nan(e.ML), MLSD: nan(e.MLSD), NML: e.NML,
			NSta: e.NSta, NPh: e.NPh, NP: e.NP, NS: e.NS, DMin: nan(e.DMin), Gap: nan(e.Gap), RMS: nan(e.RMS), ERH: nan(e.ERH), ERZ: nan(e.ERZ),
			Quality: e.Quality, QS: e.QS, QD: e.QD}
		for _, p := range e.Phases {
			x.Phases = append(x.Phases, ph{p.Station, p.Instrument, p.Phase, ts(p.Time), p.Prob, p.WeightCode, nan(p.Residual), nan(p.Weight), p.DistKm, p.Azimuth, p.Used})
		}
		for _, a := range e.Amps {
			x.Amps = append(x.Amps, amp{a.Station, a.Instrument, a.Borehole, a.Band, a.Delta, a.R, nan(a.AmpN), nan(a.AmpE), nan(a.SNR), nan(a.ML), a.Used})
		}
		res.Events = append(res.Events, x)
	}
	for _, p := range out.Picks {
		res.Picks = append(res.Picks, pk_{p.Station, p.Instrument, string(p.Phase), ts(p.Time), p.Prob})
	}
	b, _ := json.MarshalIndent(res, "", " ")
	if err := os.WriteFile(*outPath, b, 0o644); err != nil {
		log.Fatal(err)
	}
	log.Printf("%d events, %d picks", len(out.Events), len(out.Picks))
}
