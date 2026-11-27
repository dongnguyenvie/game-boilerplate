//! Interest math: a uniform grid over quantized positions (counting sort) and the priority
//! selection of §5.3.5. No allocation after `Grid::new`.

use crate::quant::QEntity;

/// All lengths are in quantized position units (`QEntity::x`/`y`). Items outside the covered
/// area land in its edge cells.
pub struct Grid {
    min: [f32; 2],
    cell: f32,
    dims: [u32; 2],
    /// `items[cell_start[c]..cell_start[c + 1]]` are the ids of cell `c`.
    cell_start: Vec<u32>,
    items: Vec<u16>,
    max_items: usize,
}

impl Grid {
    pub fn new(world_min: [f32; 2], world_size: [f32; 2], cell: f32, max_items: u32) -> Self {
        let cell = cell.max(1.0);
        let dim = |s: f32| ((s / cell).ceil() as u32).clamp(1, 1024);
        let dims = [dim(world_size[0]), dim(world_size[1])];
        Self {
            min: world_min,
            cell,
            dims,
            cell_start: vec![0; (dims[0] * dims[1]) as usize + 1],
            items: vec![0; max_items as usize],
            max_items: max_items as usize,
        }
    }

    /// The cell side, in quantized units.
    pub fn cell_size(&self) -> f32 {
        self.cell
    }

    #[inline]
    fn coord(&self, p: u32, axis: usize) -> u32 {
        // A negative quotient saturates to 0.
        (((p as f32 - self.min[axis]) / self.cell) as u32).min(self.dims[axis] - 1)
    }

    #[inline]
    fn cell_of(&self, e: &QEntity) -> usize {
        (self.coord(e.y, 1) * self.dims[0] + self.coord(e.x, 0)) as usize
    }

    /// Counting sort of the ids by cell; items past `max_items` are ignored.
    pub fn rebuild(&mut self, items: &[QEntity]) {
        let items = &items[..items.len().min(self.max_items)];
        self.cell_start.fill(0);
        for e in items {
            let c = self.cell_of(e);
            self.cell_start[c] += 1;
        }
        let mut end = 0;
        for n in &mut self.cell_start {
            end += *n;
            *n = end;
        }
        // Backwards, so each cell keeps the input order and `cell_start` ends at the starts.
        for e in items.iter().rev() {
            let c = self.cell_of(e);
            self.cell_start[c] -= 1;
            self.items[self.cell_start[c] as usize] = e.id;
        }
    }

    /// Calls `f` with every id in the square of `radius_cells` cells around `center`.
    pub fn query(&self, center: [u32; 2], radius_cells: u16, mut f: impl FnMut(u16)) {
        let r = u32::from(radius_cells);
        let c = [self.coord(center[0], 0), self.coord(center[1], 1)];
        let x0 = c[0].saturating_sub(r);
        let x1 = (c[0] + r).min(self.dims[0] - 1);
        let y0 = c[1].saturating_sub(r);
        let y1 = (c[1] + r).min(self.dims[1] - 1);
        for y in y0..=y1 {
            let row = y * self.dims[0];
            // The cells of a row are contiguous.
            let from = self.cell_start[(row + x0) as usize] as usize;
            let to = self.cell_start[(row + x1) as usize + 1] as usize;
            for &id in &self.items[from..to] {
                f(id);
            }
        }
    }
}

/// The `k` highest priorities, highest first (ties: lower id first). Reorders `scratch`.
pub fn select_top(scratch: &mut [(f32, u16)], k: usize) -> &[(f32, u16)] {
    let order = |a: &(f32, u16), b: &(f32, u16)| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1));
    let k = k.min(scratch.len());
    if k > 0 && k < scratch.len() {
        scratch.select_nth_unstable_by(k - 1, order);
    }
    let top = &mut scratch[..k];
    top.sort_unstable_by(order);
    top
}
