//! The surface that the earthquake itself left, which an arrival has to differ
//! from. It is 0 far from the source, so only a box around it is kept.

use crate::grid::Field;

#[derive(Default)]
pub struct Offset {
    /// First and last but one column and row of the box, counted in the grid.
    columns: (usize, usize),
    rows: (usize, usize),
    data: Vec<f32>,
}

impl Offset {
    /// The box around everything that is not 0 in `fields`, with 0 in it.
    pub fn around<'a>(fields: impl Iterator<Item = &'a Field>) -> Self {
        let (mut columns, mut rows) = ((usize::MAX, 0), (usize::MAX, 0));
        for field in fields {
            for j in 0..field.grid.ny {
                let row = field.row(j);
                let Some(first) = row.iter().position(|v| *v != 0.0) else {
                    continue;
                };
                let end = row.iter().rposition(|v| *v != 0.0).map_or(0, |i| i + 1);
                columns = (columns.0.min(first), columns.1.max(end));
                rows = (rows.0.min(j), rows.1.max(j + 1));
            }
        }
        if rows.1 == 0 {
            return Self::default();
        }
        let size = (columns.1 - columns.0) * (rows.1 - rows.0);
        Self {
            columns,
            rows,
            data: vec![0.0; size],
        }
    }

    /// Adds `by` to a cell inside the box.
    pub fn add(&mut self, i: usize, j: usize, by: f32) {
        let width = self.columns.1 - self.columns.0;
        self.data[(j - self.rows.0) * width + i - self.columns.0] += by;
    }

    /// The part of row `j` that is in the box, and its first column.
    pub fn row(&self, j: usize) -> (usize, &[f32]) {
        if j < self.rows.0 || j >= self.rows.1 {
            return (0, &[]);
        }
        let width = self.columns.1 - self.columns.0;
        let at = (j - self.rows.0) * width;
        (self.columns.0, &self.data[at..at + width])
    }
}
