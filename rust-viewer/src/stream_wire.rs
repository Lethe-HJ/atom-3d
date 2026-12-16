use crate::{
    stream_scene::{LodRequest, StreamScene},
    structure::{Element, Structure},
    xyz_stream::XyzStream,
};
use glam::{DVec3, Quat};
use wasm_bindgen::prelude::*;

pub(crate) const RECORD_BYTES: usize = 29;
pub(crate) const SNAPSHOT_BUDGET: usize = 24_576;
pub(crate) const MAX_FILE_BYTES: f64 = 2_147_483_648.0;

#[wasm_bindgen]
pub struct StreamingXyz {
    parser: XyzStream,
    scene: StreamScene,
    min: DVec3,
    max: DVec3,
}

#[wasm_bindgen]
impl StreamingXyz {
    #[wasm_bindgen(constructor)]
    pub fn new() -> StreamingXyz {
        Self {
            parser: XyzStream::new(),
            scene: StreamScene::new(),
            min: DVec3::splat(f64::INFINITY),
            max: DVec3::splat(f64::NEG_INFINITY),
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        let Self {
            parser,
            scene,
            min,
            max,
        } = self;
        parser
            .feed(bytes, |id, point, element| {
                *min = min.min(point);
                *max = max.max(point);
                scene.push(id, point, element);
            })
            .map_err(|err| JsValue::from_str(&err.to_string()))
    }

    pub fn finish(&mut self) -> Result<(), JsValue> {
        let Self {
            parser,
            scene,
            min,
            max,
        } = self;
        parser
            .finish(|id, point, element| {
                *min = min.min(point);
                *max = max.max(point);
                scene.push(id, point, element);
            })
            .map_err(|err| JsValue::from_str(&err.to_string()))
    }

    pub fn parsed(&self) -> u32 {
        self.parser.parsed()
    }

    pub fn declared(&self) -> u32 {
        self.parser.declared().unwrap_or(0)
    }

    pub fn bounds(&self) -> Box<[f64]> {
        if self.parsed() == 0 {
            return Box::new([]);
        }
        let mut values = Vec::with_capacity(6);
        values.extend(self.min.to_array());
        values.extend(self.max.to_array());
        values.into_boxed_slice()
    }

    // fixed layout: center xyz, scale, normalized view rotation xyzw, half extents.
    pub fn snapshot(&self, params: &[f64]) -> Result<Box<[u8]>, JsValue> {
        let [x, y, z, scale, qx, qy, qz, qw, width, height] = params else {
            return Err(JsValue::from_str("无效视图参数。"));
        };
        if !params.iter().all(|n| n.is_finite()) || *scale <= 0.0 || *width <= 0.0 || *height <= 0.0
        {
            return Err(JsValue::from_str("无效视图参数。"));
        }
        let rotation = Quat::from_xyzw(*qx as f32, *qy as f32, *qz as f32, *qw as f32);
        if !rotation.is_finite() || (rotation.length_squared() - 1.0).abs() > 0.01 {
            return Err(JsValue::from_str("无效视图旋转。"));
        }
        let atoms = self.scene.snapshot(&LodRequest {
            center: DVec3::new(*x, *y, *z),
            scale: *scale,
            rotation,
            half_width: *width as f32,
            half_height: *height as f32,
            budget: SNAPSHOT_BUDGET,
        });
        let mut out = Vec::with_capacity(atoms.len() * RECORD_BYTES);
        for atom in atoms {
            out.extend(atom.id.to_le_bytes());
            for coord in atom.point.to_array() {
                out.extend(coord.to_le_bytes());
            }
            out.push(atom.element.index());
        }
        Ok(out.into_boxed_slice())
    }
}

pub(crate) fn decode_snapshot(bytes: &[u8]) -> Result<(Structure, Vec<u32>), &'static str> {
    if bytes.len() % RECORD_BYTES != 0 || bytes.len() / RECORD_BYTES > SNAPSHOT_BUDGET {
        return Err("无效的 Worker 预览缓冲。");
    }
    let count = bytes.len() / RECORD_BYTES;
    let mut ids = Vec::with_capacity(count);
    let mut positions = Vec::with_capacity(count);
    let mut elements = Vec::with_capacity(count);
    for row in bytes.chunks_exact(RECORD_BYTES) {
        let xyz = std::array::from_fn(|axis| {
            let at = 4 + axis * 8;
            f64::from_le_bytes(row[at..at + 8].try_into().unwrap())
        });
        let point = DVec3::from_array(xyz);
        if !point.is_finite() {
            return Err("Worker 预览坐标无效。");
        }
        let element = Element::from_index(row[28]).ok_or("Worker 预览元素无效。")?;
        ids.push(u32::from_le_bytes(row[..4].try_into().unwrap()));
        positions.push(point);
        elements.push(element);
    }
    Ok((Structure::from_sample(positions, elements), ids))
}
