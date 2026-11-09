// Command parity writes golden outputs of HypoGo's geiger method, run the way
// gdms-eq's internal/locate.Locate runs it, for qn-locate's parity test.
//
// Travel times: a homogeneous half-space with straight rays (HypoGo's
// ttt/homogeneous, identical to qn_core::traveltime::Homogeneous), on
// HypoGo's sphere (geo.Sphere, as gdms-eq uses). One case instead supplies
// the times through a ttt.Field (3-D table interface), whose partials HypoGo
// forms by ±0.5 km central differences.
package main

import (
	"context"
	"encoding/json"
	"fmt"
	"math"
	"math/rand"
	"os"
	"strconv"
	"time"

	"github.com/anyshake/HypoGo/event"
	"github.com/anyshake/HypoGo/geo"
	hlocate "github.com/anyshake/HypoGo/locate"
	"github.com/anyshake/HypoGo/method/geiger"
	"github.com/anyshake/HypoGo/ttt/homogeneous"
)

const vp, vs = 6.0, 3.5

type Sta struct {
	ID     string  `json:"id"`
	Lat    float64 `json:"lat"`
	Lon    float64 `json:"lon"`
	ElevKm float64 `json:"elev_km"`
}

// A Taiwan-like broadband network (approximate CWASN-style sites).
var network = []Sta{
	{"TW.TAP", 25.038, 121.514, 0.010},
	{"TW.ILA", 24.764, 121.756, 0.007},
	{"TW.HSN", 24.800, 120.968, 0.030},
	{"TW.NSY", 24.430, 121.030, 0.600},
	{"TW.TCU", 24.146, 120.684, 0.084},
	{"TW.HWA", 23.976, 121.614, 0.019},
	{"TW.SML", 23.881, 120.908, 0.750},
	{"TW.TWD", 24.080, 121.320, 2.100},
	{"TW.CHY", 23.496, 120.433, 0.027},
	{"TW.ALS", 23.508, 120.813, 2.413},
	{"TW.YUS", 23.487, 120.959, 3.850},
	{"TW.WGK", 23.380, 121.380, 1.200},
	{"TW.CHK", 23.098, 121.365, 0.040},
	{"TW.TAI", 22.995, 120.204, 0.015},
	{"TW.TTN", 22.752, 121.155, 0.009},
	{"TW.KAU", 22.650, 120.310, 0.002},
	{"TW.SSD", 22.810, 120.630, 0.350},
	{"TW.HEN", 22.004, 120.744, 0.022},
	{"TW.LAY", 22.037, 121.558, 0.324},
	{"TW.PNG", 23.565, 119.563, 0.011},
}

type Obs struct {
	Sta    string  `json:"sta"`
	Phase  string  `json:"phase"`
	T      float64 `json:"t"`
	Weight float64 `json:"weight"`
}

// Cfg holds the overrides, named as qn_locate::LocateConfig's fields.
type Cfg struct {
	XNear         float64   `json:"x_near,omitempty"`
	XFar          float64   `json:"x_far,omitempty"`
	NearStations  int       `json:"near_stations,omitempty"`
	GateK         float64   `json:"gate_k,omitempty"`
	GateMinP      float64   `json:"gate_min_p,omitempty"`
	GateMinS      float64   `json:"gate_min_s,omitempty"`
	Huber         float64   `json:"huber,omitempty"`
	SWeight       float64   `json:"s_weight,omitempty"`
	MaxIter       int       `json:"max_iter,omitempty"`
	MaxDepth      float64   `json:"max_depth,omitempty"`
	MinReadingErr float64   `json:"min_reading_err,omitempty"`
	TrialDepths   []float64 `json:"trial_depths,omitempty"`
	Loss          string    `json:"loss,omitempty"`
	FixedDepth    *float64  `json:"fixed_depth,omitempty"`
}

type Hypo struct {
	Lat   float64 `json:"lat"`
	Lon   float64 `json:"lon"`
	Depth float64 `json:"depth"`
}

type Arr struct {
	Resid *float64 `json:"resid"`
	TT    *float64 `json:"tt"`
	W     float64  `json:"w"`
	Dist  float64  `json:"dist"`
	Az    float64  `json:"az"`
	Used  bool     `json:"used"`
}

type Expect struct {
	Lat        float64  `json:"lat"`
	Lon        float64  `json:"lon"`
	Depth      float64  `json:"depth"`
	T0         float64  `json:"t0"`
	RMS        float64  `json:"rms"`
	ERH        *float64 `json:"erh"`
	ERZ        *float64 `json:"erz"`
	Gap        float64  `json:"gap"`
	DMin       float64  `json:"dmin"`
	NSta       int      `json:"nsta"`
	NPh        int      `json:"nph"`
	NP         int      `json:"np"`
	NS         int      `json:"ns"`
	QS         string   `json:"qs"`
	QD         string   `json:"qd"`
	Q          string   `json:"q"`
	Iterations int      `json:"iterations"`
	Converged  bool     `json:"converged"`
	Misfit     float64  `json:"misfit"`
	Starts     int      `json:"starts"`
	Arrivals   []Arr    `json:"arrivals"`
}

type Case struct {
	Name     string  `json:"name"`
	Field    bool    `json:"field"`
	Config   Cfg     `json:"config"`
	Start    *Hypo   `json:"start"`
	True     Hypo    `json:"true"`
	TrueT0   float64 `json:"true_t0"`
	Stations []Sta   `json:"-"`
	Obs      []Obs   `json:"obs"`
	Expect   Expect  `json:"expect"`
}

// round re-encodes every float with 12 significant digits, which keeps the
// fixture small; inputs (ns-quantised times, station coordinates) survive
// exactly.
func round(v any) any {
	b, _ := json.Marshal(v)
	var x any
	_ = json.Unmarshal(b, &x)
	var walk func(any) any
	walk = func(x any) any {
		switch t := x.(type) {
		case float64:
			r, _ := strconv.ParseFloat(strconv.FormatFloat(t, 'g', 12, 64), 64)
			return r
		case []any:
			for i := range t {
				t[i] = walk(t[i])
			}
		case map[string]any:
			for k := range t {
				t[k] = walk(t[k])
			}
		}
		return x
	}
	return walk(x)
}

func site(lat, lon float64) geo.Site { return geo.Sphere.Site(lat, lon) }

func quant(t float64) float64 { return math.Round(t*1e9) / 1e9 }

// synth makes arrival times from a source at (lat, lon, z), origin at 10 s,
// for stations within maxKM, with Gaussian noise (S twice P's).
func synth(lat, lon, z float64, stas []Sta, phases string, noise float64, rng *rand.Rand, maxKM float64) []Obs {
	src := site(lat, lon)
	var obs []Obs
	for _, s := range stas {
		st := site(s.Lat, s.Lon)
		d := geo.Between(&src, &st, false).KM
		if d > maxKM {
			continue
		}
		for _, ph := range phases {
			v, sd := vp, noise
			if ph == 'S' {
				v, sd = vs, 2*noise
			}
			tt := math.Hypot(d, z+s.ElevKm) / v
			obs = append(obs, Obs{s.ID, string(ph), quant(10 + tt + rng.NormFloat64()*sd), 1})
		}
	}
	return obs
}

// field is the homogeneous model as a 3-D travel-time field.
type field struct{ sta map[string]Sta }

func (f field) Time(station, phase string, lat, lon, depth float64) (float64, bool) {
	s, ok := f.sta[station]
	if !ok {
		return 0, false
	}
	src, st := site(lat, lon), site(s.Lat, s.Lon)
	d := geo.Between(&src, &st, false).KM
	v := vp
	if phase == "S" {
		v = vs
	}
	return math.Hypot(d, depth+s.ElevKm) / v, true
}

var epoch = time.Unix(0, 0).UTC()

func at(t float64) time.Time { return epoch.Add(time.Duration(math.Round(t * 1e9))) }

func ptr(v float64) *float64 {
	if math.IsNaN(v) {
		return nil
	}
	return &v
}

// locate is gdms-eq's internal/locate.Locate with a homogeneous model, plus
// HypoGo's FixedDepth and a missing Initial.
func locate(c *Case) error {
	req := &hlocate.Request{}
	if c.Start != nil {
		req.Initial = &event.Hypocenter{Latitude: c.Start.Lat, Longitude: c.Start.Lon, Depth: c.Start.Depth}
	}
	byID := map[string]Sta{}
	for _, s := range c.Stations {
		byID[s.ID] = s
	}
	seen := map[string]bool{}
	for _, o := range c.Obs {
		if !seen[o.Sta] {
			seen[o.Sta] = true
			s := byID[o.Sta]
			req.Stations = append(req.Stations, event.Station{ID: s.ID, Latitude: s.Lat, Longitude: s.Lon, Elevation: s.ElevKm * 1000})
		}
		req.Picks = append(req.Picks, event.Pick{Station: o.Sta, Phase: o.Phase, Time: at(o.T),
			Weight: o.Weight, Disabled: o.Weight <= 0})
	}
	req.FixedDepth = c.Config.FixedDepth
	opt := hlocate.Options{Workers: 1, Shape: geo.Sphere}
	if c.Field {
		opt.Field = field{byID}
	}
	in, err := hlocate.PrepareWith(req, opt)
	if err != nil {
		return err
	}
	m, _ := homogeneous.New("homogeneous", vp, vs)
	g := geiger.Local()
	g.Model = m
	g.ExactPhases = true
	k := c.Config
	g.XNear, g.XFar, g.NearStations = k.XNear, k.XFar, k.NearStations
	g.GateK, g.GateMinP, g.GateMinS = k.GateK, k.GateMinP, k.GateMinS
	g.Huber, g.SWeight, g.MaxIter, g.MaxDepth = k.Huber, k.SWeight, k.MaxIter, k.MaxDepth
	g.MinReadingErr, g.TrialDepths = k.MinReadingErr, k.TrialDepths
	if k.Loss == "Huber" {
		g.Loss = geiger.LossHuber
	}
	o, err := geiger.New(g).Locate(context.Background(), in)
	if err != nil {
		return err
	}
	e := Expect{
		Lat: o.Latitude, Lon: o.Longitude, Depth: o.Depth,
		T0: o.Time.Sub(epoch).Seconds(), RMS: o.Quality.WeightedRMS,
		Gap: o.Quality.AzimuthalGap, DMin: o.Quality.MinDistanceKM,
		NSta: o.Quality.UsedStations, NPh: o.Quality.UsedPhases,
		QS: o.Quality.ClassFit, QD: o.Quality.ClassGeometry, Q: o.Quality.Class,
		Iterations: o.Iterations, Converged: o.Info["converged"] == 1,
		Misfit: o.Info["misfit"], Starts: int(o.Info["starts"]),
		Arrivals: make([]Arr, len(c.Obs)),
	}
	if u := o.Uncertainty; u != nil {
		e.ERH, e.ERZ = ptr(u.HorizontalSD), ptr(u.DepthSD)
	}
	for _, a := range o.Arrivals {
		i := a.PickIndex
		r := Arr{W: a.Weight, Dist: a.DistanceKM, Az: a.Azimuth, Used: a.Used}
		if a.Residual != nil {
			r.Resid, r.TT = a.Residual, a.TravelTime
		}
		e.Arrivals[i] = r
		if a.Used {
			if c.Obs[i].Phase == "S" {
				e.NS++
			} else {
				e.NP++
			}
		}
	}
	c.Expect = e
	return nil
}

func main() {
	rng := rand.New(rand.NewSource(20261107))
	start := func(lat, lon, z float64) *Hypo { return &Hypo{lat, lon, z} }
	z12 := 12.0
	var cases []Case
	add := func(name string, ev Hypo, st *Hypo, stas []Sta, phases string, noise, maxKM float64, cfg Cfg) *Case {
		c := Case{Name: name, Config: cfg, Start: st, True: ev, TrueT0: 10, Stations: stas,
			Obs: synth(ev.Lat, ev.Lon, ev.Depth, stas, phases, noise, rng, maxKM)}
		cases = append(cases, c)
		return &cases[len(cases)-1]
	}
	add("inland_shallow_noiseless", Hypo{23.80, 121.20, 8}, start(24.2, 120.8, 10), network, "PS", 0, 250, Cfg{})
	add("offshore_hualien_noisy", Hypo{23.75, 121.85, 16.3}, start(23.9, 121.5, 10), network, "PS", 0.05, 250, Cfg{})
	add("deep_slab_noisy", Hypo{24.60, 122.00, 70}, start(24.2, 121.6, 10), network, "PS", 0.05, 250, Cfg{})
	c := add("outliers_gated", Hypo{23.30, 121.40, 12}, start(23.7, 121.0, 10), network, "PS", 0.03, 250, Cfg{})
	for _, k := range []int{3, 10, 21} {
		c.Obs[k].T = quant(c.Obs[k].T + 4 + 6*rng.Float64())
	}
	add("fixed_depth", Hypo{23.80, 121.20, 8}, start(24.0, 121.0, 10), network, "PS", 0.04, 250, Cfg{FixedDepth: &z12})
	add("huber_loss", Hypo{23.75, 121.85, 16.3}, start(23.9, 121.5, 10), network, "PS", 0.05, 250, Cfg{Loss: "Huber"})
	add("few_stations_p_only", Hypo{23.70, 121.00, 15}, start(23.5, 121.2, 10),
		[]Sta{network[4], network[5], network[6], network[9], network[11]}, "P", 0, 250, Cfg{})
	c = add("weights_and_disabled", Hypo{23.60, 120.90, 20}, start(23.9, 121.3, 10), network, "PS", 0.03, 250, Cfg{})
	for i := range c.Obs {
		c.Obs[i].Weight = []float64{1, 0.75, 0.5, 0.25}[i%4]
	}
	c.Obs[5].Weight = 0
	c.Obs[5].T = quant(c.Obs[5].T + 7) // disabled: reported, not used
	add("outside_network_se", Hypo{21.60, 122.40, 30}, start(22.3, 121.3, 10), network, "PS", 0.05, 400, Cfg{})
	add("no_start_centroid", Hypo{23.40, 120.70, 11}, nil, network, "PS", 0.02, 250, Cfg{})
	add("custom_window", Hypo{24.30, 121.10, 6}, start(24.0, 121.4, 10), network, "PS", 0.04, 250,
		Cfg{XNear: 20, XFar: 60, NearStations: 3, SWeight: 1, TrialDepths: []float64{3, 30}, MinReadingErr: 0.05,
			GateK: 3, GateMinP: 0.5, GateMinS: 0.8, Huber: 0.2, MaxIter: 40})
	add("very_shallow_airquake", Hypo{23.90, 121.30, 0.8}, start(23.95, 121.25, 0.5), network, "PS", 0, 250, Cfg{})
	add("field_fd_partials", Hypo{23.60, 121.10, 14}, start(23.9, 120.9, 10), network, "PS", 0.03, 250, Cfg{})
	cases[len(cases)-1].Field = true
	for i := range cases {
		if err := locate(&cases[i]); err != nil {
			fmt.Fprintln(os.Stderr, cases[i].Name, err)
			os.Exit(1)
		}
	}
	out := map[string]any{"model": map[string]float64{"vp": vp, "vs": vs}, "stations": network, "cases": round(cases)}
	enc := json.NewEncoder(os.Stdout)
	if err := enc.Encode(out); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
