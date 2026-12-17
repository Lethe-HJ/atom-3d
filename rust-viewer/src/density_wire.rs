use crate::{
    chgcar::{parse_chgcar, ChargeGrid},
    density_mesh::surface_nets,
    surface_bvh::{surface_pick_fits, Ray, SurfaceBvh},
};
use glam::{DMat3, DVec3};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct DensityVolume(ChargeGrid);

#[wasm_bindgen]
impl DensityVolume {
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8]) -> Result<Self, JsValue> {
        Ok(Self(
            parse_chgcar(bytes).map_err(|e| JsValue::from_str(&e))?,
        ))
    }

    pub fn lattice(&self) -> Box<[f64]> {
        self.0
            .cell
            .iter()
            .flat_map(|axis| axis.to_array())
            .collect()
    }

    /// Ordered Cartesian position triplets.
    pub fn positions(&self) -> Box<[f64]> {
        self.0.positions.iter().flat_map(|p| p.to_array()).collect()
    }

    pub fn elements(&self) -> Box<[u8]> {
        self.0.elements.iter().map(|e| e.index()).collect()
    }

    pub fn dimensions(&self) -> Box<[u32]> {
        Box::new(self.0.dims.map(|n| n as u32))
    }

    pub fn range_and_integral(&self) -> Box<[f64]> {
        let [a, b, c] = self.0.cell;
        let volume = a.dot(b.cross(c)).abs();
        let integral = self.0.values.iter().map(|&v| f64::from(v)).sum::<f64>()
            * (volume / self.0.values.len() as f64);
        Box::new([f64::from(self.0.min), f64::from(self.0.max), integral])
    }

    pub fn surface(&self, iso: f32, frame: &[f64]) -> Result<DensitySurface, JsValue> {
        let bad = || JsValue::from_str("无效的电荷密度视图坐标。");
        let [x, y, z, scale]: [f64; 4] = frame.try_into().map_err(|_| bad())?;
        let center = DVec3::new(x, y, z);
        if !center.is_finite() || !scale.is_finite() || scale <= 0. {
            return Err(bad());
        }
        let mesh =
            surface_nets(&self.0.values, self.0.dims, iso, true).map_err(JsValue::from_str)?;
        let [a, b, c] = self.0.cell;
        let basis = DMat3::from_cols(a, b, c);
        let normal_basis = basis.inverse().transpose();
        let positions = mesh
            .positions
            .iter()
            .flat_map(|p| {
                let fractional = DVec3::from_array(p.map(f64::from));
                ((basis * fractional - center) * scale).as_vec3().to_array()
            })
            .collect();
        let normals = mesh
            .normals
            .iter()
            .flat_map(|n| {
                let n = DVec3::from_array(n.map(f64::from));
                (normal_basis * n).normalize_or_zero().as_vec3().to_array()
            })
            .collect();
        Ok(DensitySurface {
            positions,
            normals,
            indices: mesh.indices,
        })
    }

    pub fn pick_budget_allows(vertices: u32, triangles: u32) -> bool {
        surface_pick_fits(vertices as usize, triangles as usize)
    }

    /// An explicit request only: the ordinary rendering path neither retains
    /// mesh copies nor allocates an index. Reuse exactly the same mesh builder
    /// and rounding as the rendered product, then consume its geometry.
    pub fn surface_index(&self, iso: f32, frame: &[f64]) -> Result<DensitySurfaceIndex, JsValue> {
        let DensitySurface {
            positions, indices, ..
        } = self.surface(iso, frame)?;
        let [x, y, z, scale]: [f64; 4] = frame
            .try_into()
            .map_err(|_| JsValue::from_str("拾取坐标系错误"))?;
        let [a, b, c] = self.0.cell;
        let inverse_cell = DMat3::from_cols(a, b, c).inverse();
        if !inverse_cell.is_finite() {
            return Err(JsValue::from_str("等值面晶胞变换不可逆。"));
        }
        Ok(DensitySurfaceIndex {
            accel: SurfaceBvh::build(positions, indices).map_err(JsValue::from_str)?,
            inverse_cell,
            center: DVec3::new(x, y, z),
            scale,
        })
    }
}

#[wasm_bindgen]
pub struct DensitySurface {
    positions: Vec<f32>,
    normals: Vec<f32>,
    indices: Vec<u32>,
}

#[wasm_bindgen]
impl DensitySurface {
    pub fn take_positions(&mut self) -> Box<[f32]> {
        std::mem::take(&mut self.positions).into_boxed_slice()
    }

    pub fn take_normals(&mut self) -> Box<[f32]> {
        std::mem::take(&mut self.normals).into_boxed_slice()
    }

    pub fn take_indices(&mut self) -> Box<[u32]> {
        std::mem::take(&mut self.indices).into_boxed_slice()
    }
}

#[wasm_bindgen]
pub struct DensitySurfaceIndex {
    accel: SurfaceBvh,
    inverse_cell: DMat3,
    center: DVec3,
    scale: f64,
}

#[wasm_bindgen]
impl DensitySurfaceIndex {
    pub fn index_bytes(&self) -> usize {
        self.accel.resident_bytes()
    }

    /// [distance in viewer units, fractional a, b, c], or empty for a miss.
    pub fn hit(&self, input: &[f64]) -> Result<Box<[f64]>, JsValue> {
        let bad = || JsValue::from_str("等值面拾取射线无效。");
        let [ox, oy, oz, dx, dy, dz, near, far]: [f64; 8] = input.try_into().map_err(|_| bad())?;
        let ray =
            Ray::new(DVec3::new(ox, oy, oz), DVec3::new(dx, dy, dz), near, far).ok_or_else(bad)?;
        let Some(hit) = self.accel.nearest(ray) else {
            return Ok(Box::new([]));
        };
        let frac = self.inverse_cell * (hit.point / self.scale + self.center);
        if !frac.is_finite() {
            return Err(JsValue::from_str("等值面拾取坐标超出范围。"));
        }
        Ok(Box::new([hit.distance, frac.x, frac.y, frac.z]))
    }
}
