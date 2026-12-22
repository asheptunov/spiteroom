use super::{Estimate, NODES, SIDE};

/// Each bit denotes one interpolation interval. The 65th node of a
/// row is always a right neighbor, never a starting node.
#[derive(Clone, Copy, Debug, Default)]
struct Line {
    active: u64,
    nodes: u64,
    start: usize,
}

/// Keep only the 2x2 neighborhoods needed by nonzero confidence. Means
/// on a zero-confidence corner still contribute to the interpolated color.
#[derive(Debug)]
pub(super) struct Tile {
    lines: [Line; NODES],
    channels: [usize; 3],
    stride: usize,
    data: Box<[f32]>,
}

impl Tile {
    pub(super) fn pack(grid: &[Estimate]) -> Option<Box<Self>> {
        let mut used = [0u128; NODES];
        let mut channels = [0; 3];
        let mut stride = 3;
        for (y, row) in grid.chunks_exact(NODES).enumerate() {
            for (x, node) in row.iter().enumerate() {
                for (slot, lift) in channels.iter_mut().zip(node.lift) {
                    if lift > 0. {
                        used[y] |= 1u128 << x;
                        if *slot == 0 {
                            *slot = stride;
                            stride += 1;
                        }
                    }
                }
            }
        }
        if stride == 3 {
            return None;
        }

        // Link each node to both adjacent intervals. Compute row offsets
        // before storage so the payload needs only one allocation.
        let mut lines = [Line::default(); NODES];
        let mut count = 0;
        let mut previous = 0;
        for (y, line) in lines.iter_mut().enumerate() {
            let active = if y < SIDE {
                let pair = used[y] | used[y + 1];
                (pair | pair >> 1) as u64
            } else {
                0
            };
            let intervals = (previous | active) as u128;
            let nodes = intervals | intervals << 1;
            *line = Line {
                active,
                nodes: nodes as u64,
                start: count,
            };
            previous = active;
            used[y] = nodes;
            count += nodes.count_ones() as usize * stride;
        }

        let mut data = vec![0.; count].into_boxed_slice();
        let mut chunks = data.chunks_exact_mut(stride);
        for (y, mut mask) in used.into_iter().enumerate() {
            while mask != 0 {
                let x = mask.trailing_zeros() as usize;
                let node = grid[y * NODES + x];
                let entry = chunks.next().expect("one entry per retained node");
                entry[..3].copy_from_slice(&node.color);
                for (slot, lift) in channels.into_iter().zip(node.lift) {
                    if slot != 0 {
                        entry[slot] = lift;
                    }
                }
                mask &= mask - 1;
            }
        }
        Some(Box::new(Self {
            lines,
            channels,
            stride,
            data,
        }))
    }

    #[inline]
    pub(super) fn interpolate(&self, x: usize, y: usize, (u, v): (f32, f32)) -> Option<Estimate> {
        let bit = 1u64 << x;
        if self.lines[y].active & bit == 0 {
            return None;
        }
        // Popcount gives the rank of the left node in the packed row.
        let index =
            |line: Line| line.start + (line.nodes & (bit - 1)).count_ones() as usize * self.stride;
        let a = index(self.lines[y]);
        let b = index(self.lines[y + 1]);
        let sample = |channel: usize| {
            let blend = |row: usize| {
                let i = row + channel;
                (1. - u) * self.data[i] + u * self.data[i + self.stride]
            };
            (1. - v) * blend(a) + v * blend(b)
        };
        Some(Estimate {
            color: std::array::from_fn(sample),
            lift: self
                .channels
                .map(|offset| if offset == 0 { 0. } else { sample(offset) }),
        })
    }
}
