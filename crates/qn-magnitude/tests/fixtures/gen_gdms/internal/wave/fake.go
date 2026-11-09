// Package wave is an in-memory stand-in for gdms-eq's archive reader: the
// same types the magnitude code uses, with Read3C cutting synthetic records.
package wave

import (
	"fmt"
	"math"
	"time"
)

type Kind int

const (
	Velocity Kind = iota
	Acceleration
)

type Instrument struct {
	Station  string
	Location string
	Band     string
	Kind     Kind
	Borehole bool
	Rate     float64
	Z, N, E  string
}

func (in Instrument) ID() string { return in.Station + "." + in.Location + "." + in.Band }

type Seg3 struct {
	Start   time.Time
	Rate    float64
	Z, N, E []int32
}

func (s Seg3) Len() int            { return len(s.Z) }
func (s Seg3) End() time.Time      { return s.TimeAt(float64(len(s.Z))) }
func (s Seg3) TimeAt(i float64) time.Time {
	return s.Start.Add(time.Duration(math.Round(i / s.Rate * 1e9)))
}

// Record is one instrument's synthetic three-component record. GapAt >= 0
// drops that sample from all components (two segments around it).
type Record struct {
	Start   time.Time
	Rate    float64
	Z, N, E []int32
	GapAt   int
}

type Archive struct{ Recs map[string]Record }

// Read3C returns the samples with from <= t < to (index tolerance 1e-3).
func (a *Archive) Read3C(in Instrument, from, to time.Time) ([]Seg3, error) {
	r, ok := a.Recs[in.ID()]
	if !ok {
		return nil, fmt.Errorf("wave: %s missing", in.Z)
	}
	n := len(r.Z)
	idx := func(t time.Time) int {
		v := math.Ceil(t.Sub(r.Start).Seconds()*r.Rate - 1e-3)
		return int(math.Max(0, math.Min(float64(n), v)))
	}
	i0, i1 := idx(from), idx(to)
	seg := func(a, b int) Seg3 {
		return Seg3{Start: r.Start.Add(time.Duration(math.Round(float64(a) / r.Rate * 1e9))), Rate: r.Rate,
			Z: r.Z[a:b], N: r.N[a:b], E: r.E[a:b]}
	}
	if i1 <= i0 {
		return nil, nil
	}
	if r.GapAt > i0 && r.GapAt < i1-1 {
		return []Seg3{seg(i0, r.GapAt), seg(r.GapAt+1, i1)}, nil
	}
	return []Seg3{seg(i0, i1)}, nil
}
