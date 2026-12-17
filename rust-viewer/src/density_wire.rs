use crate::{
    chgcar::{parse_chgcar, ChargeGrid},
    density_mesh::surface_nets,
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
