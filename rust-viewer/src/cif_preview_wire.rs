//! Staged CIF import, geometry commands, and bounded snapshots for the structure
//! Worker. Scientific coordinates remain f64 until the existing snapshot wire.
use super::{encode_atom, js_error, view_request, StreamScene, RECORD_BYTES};
use crate::{
    cif::{self, CellCoordinates, CellHistory, CifReplicaKey, CifReplicas, P1Export, P1Plan},
    periodic::{PeriodicAtom, PeriodicCell, MAX_PERIODIC_ATOMS},
    periodic_preview,
};
use glam::DVec3;
use std::{collections::HashMap, rc::Rc};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct CifPreview {
    parser: Option<cif::Parser>,
    history: Option<CellHistory>,
    scene: StreamScene,
    occupied: Vec<usize>,
    frac_range: (DVec3, DVec3),
    coincident: HashMap<[u64; 3], Vec<usize>>,
    repeats: [u32; 3],
    export: Option<P1Plan>,
    #[cfg(feature = "bond-inference")]
    contacts: Option<Result<crate::periodic_projection::EdgeProjection, &'static str>>,
    #[cfg(feature = "bond-inference")]
    contacts_eligible: bool,
}

#[wasm_bindgen]
impl CifPreview {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            parser: Some(cif::Parser::default()),
            history: None,
            scene: StreamScene::new(),
            occupied: Vec::new(),
            frac_range: (DVec3::ZERO, DVec3::ZERO),
            coincident: HashMap::new(),
            repeats: [1; 3],
            export: None,
            #[cfg(feature = "bond-inference")]
            contacts: None,
            #[cfg(feature = "bond-inference")]
            contacts_eligible: false,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        self.parser
            .as_mut()
            .ok_or_else(|| js_error("CIF is no longer receiving input."))?
            .push(bytes)
            .map_err(js_error)
    }

    pub fn finish(&mut self) -> Result<(), JsValue> {
        let crystal = self
            .parser
            .take()
            .ok_or_else(|| js_error("CIF is no longer receiving input."))?
            .finish()
            .map_err(js_error)?;
        // Keep the previous read-only rejection for wholly empty visuals.
        if !crystal.sites.iter().any(|site| site.occupancy > 0.0) {
            return Err(js_error("CIF has no positively occupied sites to display."));
        }
        self.history = Some(CellHistory::new(Rc::new(crystal)));
        #[cfg(feature = "bond-inference")]
        {
            self.contacts_eligible = self
                .history
                .as_ref()
                .is_some_and(|h| cif::contacts::eligible(h).is_ok());
        }
        self.rebuild_base();
        Ok(())
    }

    /// Read-only base-cell input for a separate, on-demand symmetry Worker.
    pub fn symmetry_input(&self) -> Result<String, JsValue> {
        let history = self
            .history
            .as_ref()
            .ok_or_else(|| js_error("No completed CIF base cell."))?;
        cif::analysis::ordered_base_json(history).map_err(js_error)
    }

    /// Plan a separate standardized P1 download. Never commits a cell edit.
    pub fn symmetry_standard_copy(&self, input: &str) -> Result<String, JsValue> {
        let history = self
            .history
            .as_ref()
            .ok_or_else(|| js_error("No completed CIF base cell."))?;
        cif::standard_copy::prepare(history, input).map_err(js_error)
    }

    /// Read-only prepared ExtXYZ copy: a small report and independent bytes.
    /// Only the structure lane links the slab generator. No coordinates are
    /// copied into the viewer WASM or serialized into a second large JSON.
    pub fn slab_copy(&self, input: &str) -> Result<js_sys::Array, JsValue> {
        if input.len() > 1024 {
            return Err(js_error("Slab request exceeds its input budget."));
        }
        let request: crate::slab_basis::SlabRequest =
            serde_json::from_str(input).map_err(js_error)?;
        let history = self
            .history
            .as_ref()
            .ok_or_else(|| js_error("No completed CIF base cell."))?;
        let copy = cif::slab_copy::prepare(history, request).map_err(js_error)?;
        let slab = &copy.geometry;
        let report = serde_json::json!({
            "sites": slab.sites.len(), "pbc": slab.pbc,
            "normal": slab.normal.to_array(),
            "area": slab.basis[0].cross(slab.basis[1]).length(),
            "projectedHeight": slab.projected_height,
            "nuclearSpan": slab.nuclear_span,
            "planeGap": slab.plane_gap,
            "padding": request.padding,
            "bytes": copy.extxyz.len(),
        })
        .to_string();
        let result = js_sys::Array::new();
        result.push(&JsValue::from_str(&report));
        result.push(&js_sys::Uint8Array::from(copy.extxyz.as_bytes()));
        Ok(result)
    }

    pub fn declared(&self) -> u32 {
        let r = self.repeats.map(u64::from);
        (self.occupied.len() as u64 * r[0] * r[1] * r[2]) as u32
    }

    pub fn lattice(&self) -> Box<[f64]> {
        self.replicas()
            .ok()
            .map(|r| {
                r.basis()
                    .iter()
                    .flat_map(|v| v.to_array())
                    .collect::<Vec<_>>()
                    .into_boxed_slice()
            })
            .unwrap_or_default()
    }

    pub fn base_parameters(&self) -> Box<[f64]> {
        self.base_cell()
            .and_then(|c| c.parameters())
            .map(|(lengths, angles, _)| {
                lengths
                    .into_iter()
                    .chain(angles)
                    .collect::<Vec<_>>()
                    .into_boxed_slice()
            })
            .unwrap_or_default()
    }

    pub fn repeats(&self) -> Box<[u32]> {
        Box::new(self.repeats)
    }

    pub fn bounds(&self) -> Box<[f64]> {
        let Some(c) = self.base_cell() else {
            return Box::default();
        };
        let (mut lo, mut hi) = self.scene.bounds();
        for (v, n) in c.basis().into_iter().zip(self.repeats) {
            let offset = v * f64::from(n - 1);
            lo += offset.min(DVec3::ZERO);
            hi += offset.max(DVec3::ZERO);
        }
        Box::new([lo.x, lo.y, lo.z, hi.x, hi.y, hi.z])
    }

    pub fn set_repeats(&mut self, values: &[u32]) -> Result<bool, JsValue> {
        let next: [u32; 3] = values
            .try_into()
            .map_err(|_| js_error("请输入三个正整数。"))?;
        let h = self.ready()?;
        CifReplicas::new(h.source(), h.edited(), next, MAX_PERIODIC_ATOMS).map_err(js_error)?;
        if next == self.repeats {
            return Ok(false);
        }
        self.repeats = next;
        self.export = None;
        Ok(true)
    }

    pub fn change_cell(
        &mut self,
        op: &str,
        values: &[f64],
        keep_cartesian: bool,
    ) -> Result<bool, JsValue> {
        let h = self
            .history
            .as_mut()
            .ok_or_else(|| js_error("CIF still loading."))?;
        let changed = match op {
            "apply" => {
                let [a, b, c, alpha, beta, gamma]: [f64; 6] = values
                    .try_into()
                    .map_err(|_| js_error("请输入三个边长和三个角度。"))?;
                let mode = if keep_cartesian {
                    CellCoordinates::KeepCartesian
                } else {
                    CellCoordinates::KeepFractional
                };
                h.apply([a, b, c], [alpha, beta, gamma], mode)
                    .map_err(js_error)?
            }
            "undo" => h.undo(),
            "redo" => h.redo(),
            _ => return Err(js_error("未知晶胞编辑操作。")),
        };
        if changed {
            self.rebuild_base();
            self.export = None;
        }
        Ok(changed)
    }

    pub fn history_flags(&self) -> u8 {
        self.history.as_ref().map_or(0, |h| {
            u8::from(h.can_undo())
                | u8::from(h.can_redo()) << 1
                | u8::from(h.edited().is_some()) << 2
        })
    }

    pub fn selection_key(&self, row: u32) -> Box<[u32]> {
        self.replicas()
            .ok()
            .and_then(|r| r.key(row.into()))
            .map(|k| {
                Box::<[u32]>::from([k.base_record as u32, k.offset[0], k.offset[1], k.offset[2]])
            })
            .unwrap_or_default()
    }

    pub fn row_for_key(&self, key: &[u32]) -> i32 {
        let Ok(&[base, x, y, z]) = <&[u32; 4]>::try_from(key) else {
            return -1;
        };
        self.replicas()
            .ok()
            .and_then(|r| {
                r.wire_id(CifReplicaKey {
                    base_record: base as usize,
                    offset: [x, y, z],
                })
            })
            .map_or(-1, |row| row as i32)
    }

    /// Run once before the save gesture. Revisions here are immutable until
    /// another geometry command; edits/resizes invalidate the plan immediately.
    pub fn prepare_export(&mut self) -> Result<Box<[u32]>, JsValue> {
        self.export = None;
        let export = P1Export::prepare(self.replicas()?).map_err(js_error)?;
        let result = Box::new([
            export.row_count() as u32,
            export.byte_count() as u32,
            cif::P1_EXPORT_ROWS as u32,
        ]);
        self.export = Some(export.into_plan());
        Ok(result)
    }

    pub fn export_chunk(&self, from: u32) -> Result<Box<[u8]>, JsValue> {
        let plan = self
            .export
            .as_ref()
            .ok_or_else(|| js_error("请先准备当前修订的 CIF 导出。"))?;
        P1Export::from_plan(self.replicas()?, plan)
            .chunk(from.into())
            .map(Vec::into_boxed_slice)
            .map_err(js_error)
    }

    pub fn summary(&self) -> Option<String> {
        let h = self.history.as_ref()?;
        let c = h.source();
        let mut description = if h.edited().is_some() {
            format!(
                "CIF · 派生 P 1（未重新识别空间群）· {} 个源位点 · {} 条基胞记录",
                c.sites.len(),
                c.images.len()
            )
        } else {
            format!(
                "CIF · {} 个源位点 · {} 条展开记录",
                c.sites.len(),
                c.images.len()
            )
        };
        if self.repeats != [1; 3] {
            let [a, b, c] = self.repeats;
            description.push_str(&format!(" · {a}×{b}×{c} 虚拟超胞"));
        }
        if let Some(group) = &c.declared_group {
            description.push_str(&format!(" · 文件声明 {group}"));
        } else if let Some(number) = c.declared_number {
            description.push_str(&format!(" · 文件声明空间群 #{number}"));
        }
        if h.edited().is_some() {
            description.push_str("（仅作来源，未对新晶胞重新应用）");
        } else if c.file_operations {
            description.push_str(&format!(
                " · 已应用 {} 条文件操作（未重新识别空间群）",
                c.operations.len()
            ));
        } else {
            description.push_str(" · 按声明 P 1 使用恒等操作");
        }
        if c.rounded_special_positions {
            description.push_str(" · 按文件多重性合并舍入造成的特殊位点近重合");
        }
        Some(description)
    }

    pub fn site_info(&self, id: u32) -> Option<String> {
        let replicas = self.replicas().ok()?;
        let key = replicas.key(id.into())?;
        let image = self.images().get(key.base_record)?;
        let s = replicas.site(key)?;
        let p = replicas.fractional(key)?;
        let mut text =
            format!(
            "CIF 位点 {} · {} · 源位点 #{} · 源操作 #{} · 占位率 {}{} · 分数 ({:.6}, {:.6}, {:.6})",
            s.label, s.type_symbol, image.source_site + 1, image.operation + 1, s.occupancy,
            if s.occupancy_explicit { "" } else { "（缺省）" }, p.x, p.y, p.z,
        );
        if self.repeats != [1; 3] {
            let [i, j, k] = key.offset;
            text.push_str(&format!(" · 晶胞偏移 ({i}, {j}, {k})"));
        }
        if let Some(ids) = self.coincident.get(&position_key(image.fractional)) {
            use std::fmt::Write;
            text.push_str(" · 同坐标占位：");
            for (shown, &base) in ids
                .iter()
                .filter(|&&n| n != key.base_record)
                .take(4)
                .enumerate()
            {
                let alt = replicas.site(CifReplicaKey {
                    base_record: base,
                    ..key
                })?;
                if shown != 0 {
                    text.push('、');
                }
                let _ = write!(text, "{} {}", alt.label, alt.occupancy);
            }
            if ids.len() > 5 {
                let _ = write!(text, " 等 {} 条", ids.len() - 1);
            }
        }
        Some(text)
    }

    #[cfg(feature = "bond-inference")]
    pub fn contact_eligible(&self) -> bool {
        self.contacts_eligible
    }

    #[cfg(feature = "bond-inference")]
    pub fn snapshot_contacts(&mut self, bytes: &[u8]) -> Result<Box<[u32]>, JsValue> {
        use crate::periodic::{ReplicaGrid, ReplicaId};
        use crate::periodic_projection::EdgeProjection;
        if self.contacts.is_none() {
            let graph = cif::contacts::compute(self.ready()?);
            self.contacts = Some(match graph {
                Ok(edges) => EdgeProjection::new(edges.into_iter().map(|n| n.edge))
                    .map_err(|_| "CIF 周期配位接触超出预览容量。"),
                Err(cif::contacts::ContactUnavailable::CoincidentSites) => {
                    Err("CIF 位点重合，未推断周期配位接触。")
                }
                Err(cif::contacts::ContactUnavailable::Geometry(_)) => {
                    Err("CIF 周期配位搜索超出几何或计算上限，未显示部分结果。")
                }
                Err(_) => Err("当前 CIF 不适合推断周期配位接触。"),
            });
        }
        let projection = self
            .contacts
            .as_ref()
            .expect("initialized cache")
            .as_ref()
            .map_err(js_error)?;
        if bytes.len() % RECORD_BYTES != 0
            || bytes.len() / RECORD_BYTES > crate::snapshot_wire::SNAPSHOT_WIRE_RECORDS
        {
            return Err(js_error("CIF 原子预览缓冲无效。"));
        }
        let replicas = self.replicas()?;
        let visible = bytes
            .chunks_exact(RECORD_BYTES)
            .map(|row| {
                let id = u32::from_le_bytes(row[..4].try_into().expect("fixed row prefix"));
                replicas
                    .key(u64::from(id))
                    .map(|k| ReplicaId {
                        source_index: k.base_record,
                        image: k.offset,
                    })
                    .ok_or_else(|| js_error("CIF 周期映像编号无效。"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let grid = ReplicaGrid::new(self.repeats).map_err(js_error)?;
        let pairs = projection
            .project(grid, &visible, 49_152)
            .map_err(|_| js_error("当前视图的周期配位接触超过绘制上限。"))?;
        let mut packed = Vec::with_capacity(2 + pairs.len() * 2);
        packed.extend([0u32, 0u32]);
        packed.extend(pairs.into_iter().flatten());
        Ok(packed.into_boxed_slice())
    }

    pub fn snapshot(&self, params: &[f64]) -> Result<Box<[u8]>, JsValue> {
        let request = view_request(params)?;
        let replicas = self.replicas()?;
        let mut out;
        if self.repeats == [1; 3] {
            let atoms = self.scene.snapshot(&request);
            out = Vec::with_capacity(atoms.len() * RECORD_BYTES);
            for atom in atoms {
                encode_atom(&mut out, atom.id, atom.point, atom.element);
            }
        } else {
            let samples = periodic_preview::sample_from(
                self.base_cell().expect("validated CIF basis"),
                self.repeats,
                self.frac_range,
                self.occupied.len(),
                &request,
                |id| {
                    let key = CifReplicaKey {
                        base_record: self.occupied[id.source_index],
                        offset: id.image,
                    };
                    Some(PeriodicAtom {
                        id,
                        point: replicas.cartesian(key)?,
                        element: replicas.site(key)?.element,
                    })
                },
            );
            out = Vec::with_capacity(samples.len() * RECORD_BYTES);
            for atom in samples {
                let key = CifReplicaKey {
                    base_record: self.occupied[atom.id.source_index],
                    offset: atom.id.image,
                };
                let wire = replicas.wire_id(key).expect("bounded atom from this grid") as u32;
                encode_atom(&mut out, wire, atom.point, atom.element);
            }
        }
        Ok(out.into_boxed_slice())
    }
}

impl CifPreview {
    fn ready(&self) -> Result<&CellHistory, JsValue> {
        self.history
            .as_ref()
            .ok_or_else(|| js_error("CIF still loading."))
    }

    fn replicas(&self) -> Result<CifReplicas<'_>, JsValue> {
        let h = self.ready()?;
        CifReplicas::new(h.source(), h.edited(), self.repeats, MAX_PERIODIC_ATOMS).map_err(js_error)
    }

    fn base_cell(&self) -> Option<PeriodicCell> {
        let h = self.history.as_ref()?;
        h.edited()
            .map(|e| e.cell())
            .or_else(|| PeriodicCell::new(h.source().cell).ok())
    }

    fn images(&self) -> &[cif::Image] {
        let h = self.history.as_ref().expect("initialized import");
        h.edited().map_or(&h.source().images[..], |e| e.images())
    }

    fn rebuild_base(&mut self) {
        #[cfg(feature = "bond-inference")]
        {
            self.contacts = None;
        }
        let h = self.history.as_ref().expect("initialized import");
        let c = h.source();
        let images = h.edited().map_or(&c.images[..], |e| e.images());
        let cell = self.base_cell().expect("valid cell");
        let (mut lo, mut hi) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
        self.scene = StreamScene::new();
        self.occupied.clear();
        self.coincident.clear();
        for (id, image) in images.iter().enumerate() {
            let site = &c.sites[image.source_site as usize];
            if site.occupancy > 0.0 {
                lo = lo.min(image.fractional);
                hi = hi.max(image.fractional);
                self.occupied.push(id);
                self.scene.push(
                    id as u32,
                    cell.fractional_to_cartesian(image.fractional)
                        .expect("bounded CIF position"),
                    site.element,
                );
                if site.occupancy < 1.0 {
                    self.coincident
                        .entry(position_key(image.fractional))
                        .or_default();
                }
            }
        }
        if !self.coincident.is_empty() {
            for &id in &self.occupied {
                if let Some(ids) = self
                    .coincident
                    .get_mut(&position_key(images[id].fractional))
                {
                    ids.push(id);
                }
            }
            self.coincident.retain(|_, ids| ids.len() > 1);
        }
        self.frac_range = (lo, hi);
    }
}

fn position_key(p: DVec3) -> [u64; 3] {
    p.to_array().map(|v| if v == 0.0 { 0 } else { v.to_bits() })
}
