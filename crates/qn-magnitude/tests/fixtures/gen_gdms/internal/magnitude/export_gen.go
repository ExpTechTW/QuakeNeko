package magnitude

// Wrappers so the golden generator can call unexported functions. The
// ported code itself is unchanged.

import (
	"github.com/ExpTechTW/gdms-eq/internal/resp"
	"github.com/ExpTechTW/gdms-eq/internal/wave"
)

func MeasureOneGen(a *wave.Archive, rs resp.Set, s Site, in wave.Instrument, band int, cfg Config) (StationML, string) {
	return measureOne(a, rs, s, in, band, cfg.withDefaults())
}

func CombineGen(st []StationML) Result { return combine(st) }

func CombinePdGen(r *PdResult, min int) { combinePd(r, min) }

func MedianOfGen(x []float64) float64 { return medianOf(x) }

func OnGen(m StationML, s Scale, depth, lat, corr float64) float64 { return m.on(s, depth, lat, corr) }
