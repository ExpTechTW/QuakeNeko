package tt3d

// Exports for the golden generator (not part of gdms-eq).

func March(nx, ny int, x0, y0, h float64, z []float64, s []float32, sx, sy, sz float64) []float32 {
	return march(&grid{nx: nx, ny: ny, x0: x0, y0: y0, h: h, z: z}, s, sx, sy, sz)
}

func SaveStation(path, model string, dom Domain, st Station, p, s *Table) error {
	return saveStation(path, fileHead{Version: version, Model: model, Domain: dom, Station: st, P: p.head(), S: s.head()}, p, s)
}

func LoadStation(path string) (*Table, *Table, error) {
	_, p, s, err := loadStation(path)
	return p, s, err
}
