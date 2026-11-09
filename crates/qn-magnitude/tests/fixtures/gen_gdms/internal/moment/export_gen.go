package moment

// Wrappers so the golden generator can call unexported functions. The
// ported code itself is unchanged.

import (
	"github.com/ExpTechTW/gdms-eq/internal/resp"
	"github.com/ExpTechTW/gdms-eq/internal/wave"
)

func StationGen(a *wave.Archive, rs resp.Set, s Site, in wave.Instrument, cfg Config) (f, amp []float64, reason string) {
	cfg = cfg.withDefaults()
	sp, why := station(a, rs, s, in, cfg, 0, cfg.FMin)
	return sp.f, sp.a, why
}

func SpreadingGen(r float64) float64 { return spreading(r) }

func FitStationGen(f, a []float64, fc float64) (omega0, tstar, cost float64) {
	ft := fitStation(spectrum{f: f, a: a}, fc)
	return ft.omega0, ft.tstar, ft.cost
}

func MedianGen(x []float64) float64 { return median(x) }
