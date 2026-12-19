//! Shared compact payload contract; not a wasm-bindgen export.
#[cfg(feature = "wasm-ui")]
use crate::structure::{Element, Structure};
#[cfg(feature = "wasm-ui")]
use glam::DVec3;

pub(crate) const RECORD_BYTES: usize = 29;
pub(crate) const SNAPSHOT_BUDGET: usize = 24_576;
#[cfg(feature = "bench-full-draw")]
pub(crate) const FULL_DRAW_LIMIT: usize = 10_000_000;
#[cfg(feature = "wasm-ui")]
pub(crate) const MAX_FILE_BYTES: f64 = 2_147_483_648.0;
pub(crate) fn record_size(has_ids: bool) -> usize {
    RECORD_BYTES + if has_ids { 8 } else { 0 }
}

#[cfg(feature = "wasm-ui")]
pub(crate) struct ViewSnapshot {
    pub structure: Structure,
    pub rows: Vec<u32>,
    pub explicit_ids: Option<Vec<i64>>,
}

#[cfg(feature = "wasm-ui")]
pub(crate) fn decode_snapshot(bytes: &[u8], has_ids: bool) -> Result<ViewSnapshot, &'static str> {
    let width = record_size(has_ids);
    #[cfg(feature = "bench-full-draw")]
    let limit = FULL_DRAW_LIMIT;
    #[cfg(not(feature = "bench-full-draw"))]
    let limit = SNAPSHOT_BUDGET;
    if bytes.len() % width != 0 || bytes.len() / width > limit {
        return Err("无效的 Worker 预览缓冲。");
    }
    let count = bytes.len() / width;
    let mut rows = Vec::with_capacity(count);
    let mut explicit_ids = has_ids.then(|| Vec::with_capacity(count));
    let mut positions = Vec::with_capacity(count);
    let mut elements = Vec::with_capacity(count);
    for row in bytes.chunks_exact(width) {
        let xyz = std::array::from_fn(|axis| {
            let at = 4 + axis * 8;
            f64::from_le_bytes(row[at..at + 8].try_into().unwrap())
        });
        let point = DVec3::from_array(xyz);
        if !point.is_finite() {
            return Err("Worker 预览坐标无效。");
        }
        let element = Element::from_index(row[28]).ok_or("Worker 预览元素无效。")?;
        rows.push(u32::from_le_bytes(row[..4].try_into().unwrap()));
        if let Some(ids) = &mut explicit_ids {
            ids.push(i64::from_le_bytes(row[RECORD_BYTES..].try_into().unwrap()));
        }
        positions.push(point);
        elements.push(element);
    }
    Ok(ViewSnapshot {
        structure: Structure::from_sample(positions, elements),
        rows,
        explicit_ids,
    })
}
