//! Independent WASM lane. Input slabs/candidates stay in the worker, never
//! in the renderer or DOM. Every search invalidates its previous candidates.
use crate::{
    interface_copy::{self, SlabFile},
    interface_match::Match,
};
use wasm_bindgen::prelude::*;

fn problem(error: impl AsRef<str>) -> JsValue {
    JsValue::from_str(error.as_ref())
}

#[wasm_bindgen]
pub struct InterfaceSession {
    substrate: Option<SlabFile>,
    film: Option<SlabFile>,
    matches: Vec<Match>,
}
#[wasm_bindgen]
impl InterfaceSession {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            substrate: None,
            film: None,
            matches: Vec::new(),
        }
    }
    pub fn load_substrate(&mut self, bytes: &[u8]) -> Result<u32, JsValue> {
        self.matches.clear();
        self.substrate = None;
        let slab = SlabFile::parse(bytes).map_err(problem)?;
        let count = slab.input().positions.len() as u32;
        self.substrate = Some(slab);
        Ok(count)
    }
    pub fn load_film(&mut self, bytes: &[u8]) -> Result<u32, JsValue> {
        self.matches.clear();
        self.film = None;
        let slab = SlabFile::parse(bytes).map_err(problem)?;
        let count = slab.input().positions.len() as u32;
        self.film = Some(slab);
        Ok(count)
    }
    pub fn search(&mut self, max_determinant: u32, max_strain: f64) -> Result<String, JsValue> {
        self.matches.clear();
        let s = self
            .substrate
            .as_ref()
            .ok_or_else(|| problem("Substrate slab has not been loaded."))?;
        let f = self
            .film
            .as_ref()
            .ok_or_else(|| problem("Film slab has not been loaded."))?;
        let result = interface_copy::search(s, f, max_determinant, max_strain).map_err(problem)?;
        let candidates=result.candidates.iter().enumerate().map(|(id,m)|{
            let sd=m.substrate_transform.determinant();
            let fd=m.film_transform.determinant();
            serde_json::json!({
                "id":id, "substrateTransform":m.substrate_transform.0,"filmTransform":m.film_transform.0,
                "substrateDeterminant":sd,"filmDeterminant":fd,"substrateArea":m.substrate_area,"filmArea":m.film_area,
                "strain":m.deformation.strain, "rotationDegrees":m.deformation.rotation.to_degrees(),
                "sites":s.input().positions.len()*sd as usize+f.input().positions.len()*fd as usize,
            })
        }).collect::<Vec<_>>();
        self.matches = result.candidates;
        Ok(serde_json::json!({"candidates":candidates,"evaluated":result.evaluated,"strainSide":"film"}).to_string())
    }
    pub fn prepare(&self, id: u32, gap: f64, padding: f64) -> Result<js_sys::Array, JsValue> {
        let chosen = *self
            .matches
            .get(id as usize)
            .ok_or_else(|| problem("Interface candidate is no longer available."))?;
        let s = self
            .substrate
            .as_ref()
            .ok_or_else(|| problem("Substrate slab has not been loaded."))?;
        let f = self
            .film
            .as_ref()
            .ok_or_else(|| problem("Film slab has not been loaded."))?;
        let copy = interface_copy::prepare(s, f, chosen, gap, padding).map_err(problem)?;
        let report=serde_json::json!({
            "sites":copy.geometry.sites.len(),"bytes":copy.extxyz.len(),"pbc":copy.geometry.pbc,
            "gap":gap,"padding":padding,"height":copy.geometry.basis[2].z,"strainSide":"film",
            "substrateArea":chosen.substrate_area,"filmArea":chosen.film_area,"strain":chosen.deformation.strain,
        }).to_string();
        let result = js_sys::Array::new();
        result.push(&report.into());
        result.push(&js_sys::Uint8Array::from(copy.extxyz.as_bytes()));
        Ok(result)
    }
}
