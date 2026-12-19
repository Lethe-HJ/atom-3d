//! Benchmark-only, procedural construction of an explicit atom buffer. The
//! fixture has the same rows as the XYZ generator, without parsing an XYZ file.
use crate::{
    full_raster::GRID_CHUNK,
    gpu::Gpu,
    view::{View, ATOM_RADIUS},
};
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

pub(crate) fn columns(n: u32) -> u32 {
    f64::from(n).sqrt().ceil() as u32
}

pub(crate) fn grid_rows(n: u32, columns: u32) -> u32 {
    n.div_ceil(columns)
}

pub(crate) fn grid_point(index: u32, n: u32, columns: u32, rows: u32) -> [i32; 2] {
    let row = index / columns;
    let count = (n - row * columns).min(columns);
    [
        2 * (index % columns) as i32 - (count - 1) as i32,
        2 * row as i32 - (rows - 1) as i32,
    ]
}

pub(crate) fn grid_scale(columns: u32, rows: u32) -> f64 {
    0.90 / f64::from(columns - 1).hypot(f64::from(rows - 1)).max(0.5)
}

pub(crate) fn packed_coordinates(index: u32, n: u32, columns: u32, rows: u32) -> u32 {
    let [x, y] = grid_point(index, n, columns, rows);
    let x = i16::try_from(x).expect("grid x is a signed 16-bit integer") as u16;
    let y = i16::try_from(y).expect("grid y is a signed 16-bit integer") as u16;
    u32::from(x) | (u32::from(y) << 16)
}

#[wasm_bindgen]
pub struct GridBenchmark {
    gpu: Gpu,
    view: View,
    radius: f32,
    columns: u32,
    rows: u32,
}

#[wasm_bindgen]
impl GridBenchmark {
    pub async fn create(
        canvas: HtmlCanvasElement,
        count: u32,
        variant: &str,
    ) -> Result<GridBenchmark, JsValue> {
        if !(24576..=1_000_000_000).contains(&count) {
            return Err(JsValue::from_str(
                "Expected 24,576 to 1,000,000,000 grid atoms",
            ));
        }
        let (width, height) = (canvas.width(), canvas.height());
        let mut gpu = Gpu::new(canvas).await.map_err(|e| JsValue::from_str(&e))?;
        gpu.resize(width, height);
        gpu.set_grid_fixture(count, variant)
            .map_err(|e| JsValue::from_str(&e))?;
        let columns = if count == 1_000_000_000 {
            32_000
        } else {
            columns(count)
        };
        Ok(Self {
            gpu,
            view: View::default(),
            columns,
            rows: grid_rows(count, columns),
            radius: (0.80 / (count as f32).cbrt()).clamp(0.002, ATOM_RADIUS),
        })
    }

    pub fn draw(&mut self, direction: f32) -> Result<bool, JsValue> {
        if direction != 0.0 {
            self.view.rotate(direction * 12.0, 0.0);
        }
        self.gpu
            .draw(&self.view, None, self.radius, false)
            .map_err(|e| JsValue::from_str(&e))
    }

    pub fn upload_js_xyz(&mut self, data: &js_sys::Int16Array) -> Result<u32, JsValue> {
        self.gpu
            .upload_js_xyz(data)
            .map_err(|e| JsValue::from_str(&e))
    }

    pub fn columns(&self) -> u32 {
        self.columns
    }
    pub fn rows(&self) -> u32 {
        self.rows
    }

    pub fn chunk_atoms(&self) -> u32 {
        GRID_CHUNK
    }
}
