//! Cache a bounded strip of color conversions while preserving the original tile order.
use super::Progress;
use crate::{
    denoise::{Backend, SIDE},
    AiError,
};
use rayon::{prelude::*, ThreadPool, ThreadPoolBuilder};
use std::sync::OnceLock;

const OVERLAP: usize = 64;
const STRIDE: usize = SIDE - OVERLAP;
pub(super) const CACHE_BYTES: usize = 128 * 1024 * 1024;
type Prepared = [[f32; 3]; 2];

fn parallel(work: impl FnOnce() + Send) {
    static POOL: OnceLock<Option<ThreadPool>> = OnceLock::new();
    let pool = POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(6);
        ThreadPoolBuilder::new().num_threads(threads).build().ok()
    });
    if let Some(pool) = pool {
        pool.install(work);
    } else {
        work();
    }
}

pub fn run(
    backend: &mut impl Backend,
    input: &[[f32; 3]],
    dims: (usize, usize),
    prepare: impl Fn([f32; 3]) -> Prepared + Sync,
    decode: impl Fn([f32; 3], Prepared, [f32; 3]) -> [u16; 3] + Sync,
    mut cancelled: impl FnMut() -> bool,
    mut progress: impl FnMut(Progress),
) -> Result<Vec<[u16; 3]>, AiError> {
    let (width, height) = dims;
    let n = width
        .checked_mul(height)
        .ok_or_else(|| AiError::BadInput("image is too large".into()))?;
    if n == 0 || n > 128_000_000 || n != input.len() {
        return Err(AiError::BadInput(
            "denoise supports nonempty images up to 128 megapixels".into(),
        ));
    }
    let origins = |len: usize| -> Vec<usize> {
        (0..len)
            .step_by(STRIDE)
            .take_while(|&p| p == 0 || p - STRIDE + SIDE < len)
            .collect()
    };
    let xs = origins(width);
    let ys = origins(height);
    let total = xs.len() * ys.len();
    let mut completed = 0;
    let mut output = vec![[0u16; 3]; n];
    let mut weights = vec![0u16; n];
    progress(Progress { completed, total });
    let max_width = CACHE_BYTES / SIDE / std::mem::size_of::<Prepared>();
    let group_size = (max_width - SIDE) / STRIDE + 1;
    for y0 in ys {
        let rows = SIDE.min(height - y0);
        for group in xs.chunks(group_size) {
            if cancelled() {
                return canceled();
            }
            let x_start = group[0];
            let columns = (group[group.len() - 1] - x_start + SIDE).min(width - x_start);
            let mut cache = vec![[[0.0; 3]; 2]; rows * columns];
            debug_assert!(cache.len() * std::mem::size_of::<Prepared>() <= CACHE_BYTES);
            parallel(|| {
                cache
                    .par_chunks_mut(columns)
                    .enumerate()
                    .for_each(|(y, row)| {
                        for (x, value) in row.iter_mut().enumerate() {
                            *value = prepare(input[(y0 + y) * width + x_start + x]);
                        }
                    })
            });
            // The accelerator can start the next tile while the CPU converts
            // this one. A rendezvous bounds the handoff to one result, and
            // one consumer keeps overlap accumulation in reference order.
            std::thread::scope(|scope| -> Result<(), AiError> {
                let (send, receive) = std::sync::mpsc::sync_channel::<(usize, Vec<f32>)>(0);
                let cache = &cache;
                let decode = &decode;
                let output = &mut output[y0 * width..(y0 + rows) * width];
                let weights = &mut weights[y0 * width..(y0 + rows) * width];
                scope.spawn(move || {
                    for (x0, cleaned) in receive {
                        let cols = SIDE.min(width - x0);
                        parallel(|| {
                            output
                                .par_chunks_mut(width)
                                .zip(weights.par_chunks_mut(width))
                                .enumerate()
                                .for_each(|(y, (row, weight))| {
                                    for x in 0..cols {
                                        let rgb = std::array::from_fn(|c| {
                                            cleaned[c * SIDE * SIDE + y * SIDE + x]
                                        });
                                        let value = decode(
                                            input[(y0 + y) * width + x0 + x],
                                            cache[y * columns + x0 - x_start + x],
                                            rgb,
                                        );
                                        let edge = x.min(SIDE - 1 - x).min(y.min(SIDE - 1 - y));
                                        let added =
                                            (edge.min(OVERLAP) * 255 / OVERLAP).max(1) as u16;
                                        let old = u32::from(weight[x0 + x]);
                                        let dst = &mut row[x0 + x];
                                        if old == 0 {
                                            *dst = value;
                                        } else {
                                            let add = u32::from(added);
                                            for c in 0..3 {
                                                dst[c] = ((u32::from(dst[c]) * old
                                                    + u32::from(value[c]) * add
                                                    + (old + add) / 2)
                                                    / (old + add))
                                                    as u16;
                                            }
                                        }
                                        weight[x0 + x] += added;
                                    }
                                });
                        });
                    }
                });
                for &x0 in group {
                    if cancelled() {
                        return canceled();
                    }
                    let mut tile = vec![0.0; 3 * SIDE * SIDE];
                    for y in 0..SIDE {
                        for x in 0..SIDE {
                            let pixel = cache
                                [y.min(rows - 1) * columns + (x0 - x_start + x).min(columns - 1)]
                                [0];
                            for c in 0..3 {
                                tile[c * SIDE * SIDE + y * SIDE + x] = pixel[c];
                            }
                        }
                    }
                    let cleaned = backend.infer(tile)?;
                    if cleaned.len() != 3 * SIDE * SIDE || cleaned.iter().any(|v| !v.is_finite()) {
                        return Err(AiError::Inference("invalid denoise tile".into()));
                    }
                    if cancelled() {
                        return canceled();
                    }
                    send.send((x0, cleaned))
                        .map_err(|_| AiError::Inference("tile conversion stopped".into()))?;
                    completed += 1;
                    progress(Progress { completed, total });
                }
                Ok(())
            })?;
            if cancelled() {
                return canceled();
            }
        }
    }
    Ok(output)
}

fn canceled<T>() -> Result<T, AiError> {
    Err(AiError::Inference("denoise canceled".into()))
}

#[cfg(test)]
#[path = "denoise_cached_tests.rs"]
mod tests;
