// respgolden: gdms-eq resp.LoadDir on a RESP directory, every channel's
// epoch in force at -at, as JSON (QuakeNeko qn-pipeline RESP parity).
package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"log"
	"os"
	"reflect"
	"sort"
	"strings"
	"time"

	"github.com/ExpTechTW/gdms-eq/internal/resp"
)

type ep struct {
	Key                    string
	Start, End             *float64
	Sensitivity, FreqHz    float64
	InputUnit              string
	A0                     float64
	Poles, Zeros           [][2]float64
	Velocity, Acceleration bool
	Resp1Hz                [2]float64
}

func dump(set resp.Set, at time.Time) []ep {
	var keys []string
	for k := range set {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	var out []ep
	for _, k := range keys {
		f := strings.Split(k, ".")
		e, ok := set.At(f[0], f[1], f[2], at)
		if !ok {
			continue
		}
		x := ep{Key: k, Sensitivity: e.Sensitivity, FreqHz: e.FreqHz, InputUnit: e.InputUnit, A0: e.A0,
			Velocity: e.Velocity(), Acceleration: e.Acceleration()}
		s := float64(e.Start.UnixNano()) / 1e9
		x.Start = &s
		if !e.End.IsZero() {
			v := float64(e.End.UnixNano()) / 1e9
			x.End = &v
		}
		for _, p := range e.Poles {
			x.Poles = append(x.Poles, [2]float64{real(p), imag(p)})
		}
		for _, z := range e.Zeros {
			x.Zeros = append(x.Zeros, [2]float64{real(z), imag(z)})
		}
		r := e.Response(1)
		x.Resp1Hz = [2]float64{real(r), imag(r)}
		out = append(out, x)
	}
	return out
}

func main() {
	orig := flag.String("orig", "", "")
	trim := flag.String("trim", "", "")
	out := flag.String("out", "", "")
	flag.Parse()
	at := time.Date(2026, 9, 28, 18, 20, 45, 0, time.UTC)
	a, err := resp.LoadDir(*orig)
	if err != nil {
		log.Fatal(err)
	}
	b, err := resp.LoadDir(*trim)
	if err != nil {
		log.Fatal(err)
	}
	da, db := dump(a, at), dump(b, at)
	if !reflect.DeepEqual(da, db) {
		log.Fatal("trimmed files parse differently")
	}
	fmt.Println(len(db), "channels identical")
	j, _ := json.MarshalIndent(map[string]any{"at": float64(at.Unix()), "epochs": db}, "", " ")
	os.WriteFile(*out, j, 0o644)
}
