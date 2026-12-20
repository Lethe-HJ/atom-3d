#[cfg(feature = "bond-inference")]
use crate::bonds::{
    infer_bonds_with_charges, infer_crystal_bonds, BondAtom, BondLimits, BondMode, BondResult,
};
#[cfg(feature = "wasm-trajectory")]
use crate::trajectory::TrajectoryIndex;
#[cfg(feature = "wasm-structure")]
use crate::{
    editor::{patch_extended_row, xyz_chunk, EditHistory, EditPosition, EditTarget, EXPORT_ROWS},
    periodic::PeriodicView,
    periodic_preview,
    structure::{parse_crystal_json, Structure},
    EDIT_LIMIT,
};
use crate::{
    snapshot_wire::{record_size, RECORD_BYTES},
    stream_scene::{LodRequest, StreamScene},
    structure::Element,
    xyz_stream::XyzStream,
};
use glam::{DVec3, Quat};
use wasm_bindgen::prelude::*;

#[cfg(feature = "wasm-structure")]
const EXT_EDIT_FILE_BYTES: u32 = 16 * 1024 * 1024;
#[cfg(feature = "wasm-structure")]
const EXT_EXPORT_ROWS: u32 = 512;

#[cfg(feature = "wasm-trajectory")]
#[wasm_bindgen]
pub struct TrajectoryIndexer(TrajectoryIndex);

#[cfg(feature = "wasm-trajectory")]
#[wasm_bindgen]
impl TrajectoryIndexer {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self(TrajectoryIndex::default())
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        self.0.feed(bytes).map_err(js_error)
    }

    pub fn finish(&mut self) -> Result<(), JsValue> {
        self.0.finish().map_err(js_error)
    }

    pub fn frame_count(&self) -> u32 {
        self.0.frames().len() as u32
    }

    pub fn frame(&self, index: u32) -> Box<[u32]> {
        self.0
            .frames()
            .get(index as usize)
            .map(|s| Box::<[u32]>::from([s.start, s.end, s.atoms]))
            .unwrap_or_default()
    }
}

#[wasm_bindgen]
pub struct StreamingXyz {
    parser: XyzStream,
    scene: StreamScene,
    min: DVec3,
    max: DVec3,
    #[cfg(feature = "wasm-structure")]
    history: Option<Box<EditHistory>>,
}

#[wasm_bindgen]
impl StreamingXyz {
    #[wasm_bindgen(constructor)]
    pub fn new(extended: bool) -> StreamingXyz {
        Self {
            parser: if extended {
                XyzStream::extended()
            } else {
                XyzStream::new()
            },
            scene: StreamScene::new(),
            min: DVec3::splat(f64::INFINITY),
            max: DVec3::splat(f64::NEG_INFINITY),
            #[cfg(feature = "wasm-structure")]
            history: None,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        let Self {
            parser,
            scene,
            min,
            max,
            ..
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
            ..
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
        self.scene.len()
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

    #[cfg(feature = "wasm-structure")]
    pub fn editable(&self) -> bool {
        self.parser.editable_comment().is_some() && (1..=EDIT_LIMIT).contains(&self.parsed())
    }

    /// 0 unavailable, 1 plain XYZ, 2 ExtXYZ, 3 ExtXYZ (coordinates only),
    /// 4 original results would be invalidated (read-only).
    #[cfg(feature = "wasm-structure")]
    pub fn edit_mode(&self, source_bytes: u32) -> u8 {
        if self.editable() {
            return 1;
        }
        let Some(header) = self.parser.header() else {
            return 0;
        };
        if header.has_computed_results() {
            return 4;
        }
        // Only a retained local source can reproduce original properties.
        if !(1..=EDIT_LIMIT).contains(&self.parsed())
            || !(1..=EXT_EDIT_FILE_BYTES).contains(&source_bytes)
            || !self.parser.is_finished()
        {
            return 0;
        }
        if header.property("formal_charge").is_some()
            || header.property("oxidation_state").is_some()
        {
            3
        } else {
            2
        }
    }

    #[cfg(feature = "wasm-structure")]
    pub fn edit(
        &mut self,
        command: &str,
        row: u32,
        filter: &str,
        replace: &str,
        values: &[f64],
        source_bytes: u32,
    ) -> Result<Box<[u32]>, JsValue> {
        let mode = self.edit_mode(source_bytes);
        if !matches!(mode, 1..=3) {
            return Err(js_error("此结构不能在当前版本编辑。"));
        }
        if mode != 1 && !matches!(command, "row" | "undo" | "redo") {
            return Err(js_error(
                "ExtXYZ 目前不增删原子或批量编辑，以保留原始字段。",
            ));
        }
        let history = self.history.get_or_insert_with(Default::default);
        let symbol =
            |name: &str| Element::parse(name).ok_or_else(|| js_error("元素符号无效，区分大小写。"));
        let coords = || -> Result<DVec3, JsValue> {
            let xyz: [f64; 3] = values
                .try_into()
                .map_err(|_| js_error("请输入三个坐标。"))?;
            Ok(DVec3::from_array(xyz))
        };
        let changed = match command {
            "undo" => history.undo(&mut self.scene),
            "redo" => history.redo(&mut self.scene),
            "add" => history
                .add(&mut self.scene, symbol(replace)?, coords()?)
                .map_err(js_error)?,
            "delete-row" => history
                .remove(&mut self.scene, EditTarget::Row(row))
                .map_err(js_error)?,
            "delete-element" => history
                .remove(&mut self.scene, EditTarget::Element(symbol(filter)?))
                .map_err(js_error)?,
            "row" | "element" => {
                let xyz = coords()?;
                let element = if replace.is_empty() {
                    None
                } else {
                    Some(symbol(replace)?)
                };
                if mode == 3
                    && element.is_some_and(|symbol| {
                        row >= self.scene.len() || self.scene.atom(row).element != symbol
                    })
                {
                    return Err(js_error("该文件声明了形式电荷或氧化态；只允许改坐标。"));
                }
                let (target, position) = if command == "row" {
                    (EditTarget::Row(row), EditPosition::Absolute(xyz))
                } else {
                    (
                        EditTarget::Element(symbol(filter)?),
                        EditPosition::Offset(xyz),
                    )
                };
                history
                    .apply(&mut self.scene, target, element, position)
                    .map_err(js_error)?
            }
            _ => return Err(js_error("未知编辑命令。")),
        };
        if changed != 0 {
            (self.min, self.max) = self.scene.bounds();
        }
        Ok(Box::new([
            changed as u32,
            u32::from(history.can_undo()),
            u32::from(history.can_redo()),
        ]))
    }

    /// Extra editor IDs are not used by the dense bond computation and
    /// exist only for bounded, structurally edited plain XYZ files.
    #[cfg(feature = "wasm-structure")]
    pub fn stable_editor_ids(&self, snapshot: &[u8]) -> Result<Box<[u32]>, JsValue> {
        let Some(ids) = self.history.as_ref().and_then(|h| h.stable_ids()) else {
            return Ok(Box::new([]));
        };
        bond_rows(snapshot, false)?
            .map(|row| {
                ids.get(bond_row_id(row))
                    .copied()
                    .ok_or_else(|| js_error("无效的编辑原子编号。"))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Vec::into_boxed_slice)
    }

    #[cfg(feature = "wasm-structure")]
    pub fn xyz_export_chunk(&self, from: u32) -> Result<Box<[u8]>, JsValue> {
        if !self.editable() || from >= self.parsed() || from % EXPORT_ROWS != 0 {
            return Err(js_error("无有效的 XYZ 导出区块。"));
        }
        let comment = self.parser.editable_comment().expect("plain source");
        Ok(xyz_chunk(&self.scene, comment, from).into_boxed_slice())
    }

    #[cfg(feature = "wasm-structure")]
    pub fn xyz_export_rows_per_chunk(&self) -> u32 {
        EXPORT_ROWS
    }

    #[cfg(feature = "wasm-structure")]
    pub fn ext_export_rows_per_chunk(&self) -> u32 {
        EXT_EXPORT_ROWS
    }

    #[cfg(feature = "wasm-structure")]
    pub fn ext_export_range(&self, from: u32, size: u32) -> Result<Box<[u32]>, JsValue> {
        let [lo, hi] = self.ext_source_chunk(from, size)?;
        Ok(Box::new([lo, hi]))
    }

    #[cfg(feature = "wasm-structure")]
    pub fn ext_export_chunk(
        &self,
        from: u32,
        size: u32,
        source: &[u8],
    ) -> Result<Box<[u8]>, JsValue> {
        let [base, end] = self.ext_source_chunk(from, size)?;
        if source.len() != (end - base) as usize {
            return Err(js_error("源 ExtXYZ 区块长度已改变。"));
        }
        let header = self.parser.header().expect("valid ExtXYZ schema");
        let mut previous = 0usize;
        let mut out = Vec::with_capacity(source.len());
        for row in from..(from + EXT_EXPORT_ROWS).min(self.parsed()) {
            let [lo, hi] = self
                .parser
                .source_row_range(row)
                .ok_or_else(|| js_error("源 ExtXYZ 行不存在。"))?;
            let lo = (lo - base) as usize;
            let hi = (hi - base) as usize;
            let atom = self.scene.atom(row);
            out.extend_from_slice(&source[previous..lo]);
            patch_extended_row(header, &source[lo..hi], atom.element, atom.point, &mut out)
                .map_err(js_error)?;
            previous = hi;
        }
        out.extend_from_slice(&source[previous..]);
        Ok(out.into_boxed_slice())
    }

    pub fn has_ids(&self) -> bool {
        self.parser.has_ids()
    }

    pub fn lattice(&self) -> Box<[f64]> {
        self.parser
            .header()
            .and_then(|h| h.lattice)
            .map(|v| v.into_iter().flat_map(|axis| axis.to_array()).collect())
            .unwrap_or_default()
    }

    pub fn origin(&self) -> Box<[f64]> {
        self.parser
            .header()
            .and_then(|h| h.origin)
            .map(|v| Box::<[f64]>::from(v.to_array()))
            .unwrap_or_default()
    }

    pub fn pbc(&self) -> Box<[u8]> {
        self.parser
            .header()
            .and_then(|h| h.pbc)
            .map(|v| Box::<[u8]>::from(v.map(u8::from)))
            .unwrap_or_default()
    }

    /// Decimal transport keeps adjacent 64-bit IDs distinct across JS.
    /// -2 means no ID schema, -1 means absent, and >=0 is a canonical row.
    pub fn find_file_id(&self, id: &str) -> Result<i32, JsValue> {
        let id = id.parse::<i64>().map_err(js_error)?;
        if !self.parser.has_ids() {
            return Ok(-2);
        }
        Ok((0..self.parser.parsed())
            .find(|&row| self.parser.source_id(row) == Some(id))
            .map_or(-1, |row| row as i32))
    }

    #[cfg(feature = "wasm-structure")]
    pub fn row_range(&self, row: u32) -> Box<[u32]> {
        self.parser
            .source_row_range(row)
            .map(Box::<[u32]>::from)
            .unwrap_or_default()
    }

    // fixed layout: center xyz, scale, normalized view rotation xyzw, half extents.
    pub fn snapshot(&self, params: &[f64]) -> Result<Box<[u8]>, JsValue> {
        let atoms = self.scene.snapshot(&view_request(params)?);
        let has_ids = self.parser.has_ids();
        let mut out = Vec::with_capacity(atoms.len() * record_size(has_ids));
        for atom in atoms {
            encode_atom(&mut out, atom.id, atom.point, atom.element);
            if has_ids {
                let source_id = self
                    .parser
                    .source_id(atom.id)
                    .expect("sample came from declared ID schema");
                out.extend(source_id.to_le_bytes());
            }
        }
        Ok(out.into_boxed_slice())
    }
}

#[cfg(feature = "wasm-structure")]
impl StreamingXyz {
    fn ext_source_chunk(&self, from: u32, size: u32) -> Result<[u32; 2], JsValue> {
        if !matches!(self.edit_mode(size), 2 | 3)
            || from >= self.parsed()
            || from % EXT_EXPORT_ROWS != 0
        {
            return Err(js_error("无有效的 ExtXYZ 导出区块。"));
        }
        let required = |row| {
            self.parser
                .source_row_range(row)
                .ok_or_else(|| js_error("源 ExtXYZ 行不存在。"))
        };
        let last = required(self.parsed() - 1)?[1];
        if size < last {
            return Err(js_error("源 ExtXYZ 文件长度已改变。"));
        }
        let lo = if from == 0 { 0 } else { required(from)?[0] };
        let after = from + EXT_EXPORT_ROWS;
        let hi = if after >= self.parsed() {
            size
        } else {
            required(after)?[0]
        };
        Ok([lo, hi])
    }
}

/// Rust/WASM source for virtual supercells. Only the source cell is stored.
#[cfg(feature = "wasm-structure")]
#[wasm_bindgen]
pub struct PeriodicCrystal {
    source: Structure,
    repeats: [u32; 3],
    #[cfg(feature = "bond-inference")]
    oxidation_signs: Option<Vec<i8>>,
}

#[cfg(feature = "wasm-structure")]
#[wasm_bindgen]
impl PeriodicCrystal {
    #[wasm_bindgen(constructor)]
    pub fn new(repeat: u32) -> Result<PeriodicCrystal, JsValue> {
        Self::from_json(crate::FIXTURE, repeat, repeat, repeat)
    }

    pub fn from_fixture(a: u32, b: u32, c: u32) -> Result<PeriodicCrystal, JsValue> {
        Self::from_json(crate::FIXTURE, a, b, c)
    }

    pub fn from_json(json: &str, a: u32, b: u32, c: u32) -> Result<PeriodicCrystal, JsValue> {
        let source = parse_crystal_json(json).map_err(js_error)?;
        let repeats = [a, b, c];
        let model = PeriodicView::new(&source, repeats, crate::periodic::MAX_PERIODIC_ATOMS)
            .map_err(js_error)?;
        if !periodic_preview::full_bounds(&model).is_some_and(|b| b.iter().all(|x| x.is_finite())) {
            return Err(JsValue::from_str("周期结构范围无效。"));
        }
        #[cfg(feature = "bond-inference")]
        let oxidation_signs = source.oxidation_states().map(|states| {
            states
                .iter()
                .map(|v| match v {
                    Some(v) if *v > 0.0 => 1,
                    Some(v) if *v < 0.0 => -1,
                    _ => 0,
                })
                .collect()
        });
        Ok(Self {
            source,
            repeats,
            #[cfg(feature = "bond-inference")]
            oxidation_signs,
        })
    }

    pub fn source_count(&self) -> u32 {
        self.source.len() as u32
    }

    pub fn lattice(&self) -> Box<[f64]> {
        self.model()
            .cell()
            .basis()
            .into_iter()
            .flat_map(|v| v.to_array())
            .collect()
    }

    pub fn declared(&self) -> u32 {
        self.model().atom_count() as u32
    }

    pub fn bounds(&self) -> Box<[f64]> {
        Box::new(periodic_preview::full_bounds(&self.model()).expect("validated bounds"))
    }

    pub fn snapshot(&self, params: &[f64]) -> Result<Box<[u8]>, JsValue> {
        let model = self.model();
        let atoms = periodic_preview::samples(&model, &view_request(params)?);
        let mut out = Vec::with_capacity(atoms.len() * RECORD_BYTES);
        for atom in atoms {
            let image = model
                .grid()
                .index(atom.id.image)
                .expect("sample grid image");
            let id = image as u32 * self.source_count() + atom.id.source_index as u32;
            encode_atom(&mut out, id, atom.point, atom.element);
        }
        Ok(out.into_boxed_slice())
    }
}

#[cfg(feature = "wasm-structure")]
impl PeriodicCrystal {
    fn model(&self) -> PeriodicView<'_> {
        PeriodicView::new(
            &self.source,
            self.repeats,
            crate::periodic::MAX_PERIODIC_ATOMS,
        )
        .expect("validated cell")
    }
}

fn js_error(error: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&error.to_string())
}

fn view_request(params: &[f64]) -> Result<LodRequest, JsValue> {
    let [x, y, z, scale, qx, qy, qz, qw, width, height] = params else {
        return Err(JsValue::from_str("无效视图参数。"));
    };
    if !params.iter().all(|n| n.is_finite()) || *scale <= 0.0 || *width <= 0.0 || *height <= 0.0 {
        return Err(JsValue::from_str("无效视图参数。"));
    }
    let rotation = Quat::from_xyzw(*qx as f32, *qy as f32, *qz as f32, *qw as f32);
    if !rotation.is_finite() || (rotation.length_squared() - 1.0).abs() > 0.01 {
        return Err(JsValue::from_str("无效视图旋转。"));
    }
    let (half_width, half_height) = (*width as f32, *height as f32);
    if !half_width.is_finite() || !half_height.is_finite() {
        return Err(JsValue::from_str("无效视口范围。"));
    }
    Ok(LodRequest {
        center: DVec3::new(*x, *y, *z),
        scale: *scale,
        rotation,
        half_width,
        half_height,
        budget: DRAW_SNAPSHOT_RECORDS,
    })
}

fn encode_atom(out: &mut Vec<u8>, id: u32, point: DVec3, element: Element) {
    out.extend(id.to_le_bytes());
    for coordinate in point.to_array() {
        out.extend(coordinate.to_le_bytes());
    }
    out.push(element.index());
}

/// Cached in the Worker. For a bounded-size molecular frame, infer against
/// all its atoms once and project its fixed graph into each visible snapshot.
#[cfg(feature = "bond-inference")]
#[wasm_bindgen]
pub struct BondSnapshot {
    atoms: Vec<BondAtom>,
    charges: Vec<i8>,
    mode: u8,
    packet: Vec<u32>,
    full: Option<(u32, BondResult, Vec<u8>)>,
}

#[cfg(feature = "bond-inference")]
const BOND_LIMITS: BondLimits = BondLimits {
    max_atoms: BOND_INPUT_RECORDS,
    max_candidate_pairs: 1_500_000,
    max_bonds: 49_152,
};

#[cfg(feature = "bond-inference")]
fn bond_mode(id: u8) -> Result<BondMode, JsValue> {
    match id {
        1 => Ok(BondMode::Molecular),
        2 => Ok(BondMode::Coordination),
        _ => Err(JsValue::from_str("无效的成键模式。")),
    }
}

fn bond_rows(bytes: &[u8], has_ids: bool) -> Result<impl Iterator<Item = &[u8]>, JsValue> {
    let width = record_size(has_ids);
    if bytes.len() % width != 0 || bytes.len() / width > BOND_INPUT_RECORDS {
        return Err(JsValue::from_str("成键坐标缓冲无效。"));
    }
    Ok(bytes.chunks_exact(width))
}

fn bond_row_id(row: &[u8]) -> usize {
    u32::from_le_bytes(row[..4].try_into().unwrap()) as usize
}

#[cfg(feature = "bond-inference")]
#[wasm_bindgen]
impl BondSnapshot {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            atoms: Vec::new(),
            charges: Vec::new(),
            mode: 0,
            packet: Vec::new(),
            full: None,
        }
    }

    /// Used by the virtual-periodic Worker path. Input has no explicit charges.
    pub fn infer(&mut self, bytes: &[u8], has_ids: bool, id: u8) -> Result<Box<[u32]>, JsValue> {
        self.visible(bytes, has_ids, id, None, None)
    }

    #[cfg(feature = "wasm-structure")]
    pub fn infer_crystal(
        &mut self,
        bytes: &[u8],
        scene: &PeriodicCrystal,
        id: u8,
    ) -> Result<Box<[u32]>, JsValue> {
        self.visible(
            bytes,
            false,
            id,
            None,
            scene
                .oxidation_signs
                .as_deref()
                .map(|signs| (signs, Some(scene.source.len()))),
        )
    }

    pub fn infer_stream(
        &mut self,
        bytes: &[u8],
        scene: &StreamingXyz,
        frame: u32,
        id: u8,
    ) -> Result<Box<[u32]>, JsValue> {
        let has_ids = scene.parser.has_ids();
        let count = scene.parsed() as usize;
        let formal = scene.parser.formal_charges();
        if id != 1 || count > FULL_FRAME_BOND_RECORDS {
            self.full = None;
            return self.visible(
                bytes,
                has_ids,
                id,
                formal,
                scene.parser.oxidation_signs().map(|s| (s, None)),
            );
        }
        if self.full.as_ref().map(|(cached, _, _)| *cached) != Some(frame) {
            let atoms = scene.scene.bond_atoms();
            let result = infer_bonds_with_charges(&atoms, formal, BOND_LIMITS, BondMode::Molecular);
            let orders = if result.truncated {
                vec![1; result.pairs.len()]
            } else {
                crate::bond_order::infer_clear_double_bonds(&atoms, &result.pairs, formal)
            };
            self.full = Some((frame, result, orders));
        }
        let result = &self.full.as_ref().expect("cached full frame").1;
        let mut slots = vec![u32::MAX; count];
        for (slot, row) in bond_rows(bytes, has_ids)?.enumerate() {
            *slots
                .get_mut(bond_row_id(row))
                .ok_or_else(|| JsValue::from_str("无效成键原子编号。"))? = slot as u32;
        }
        let mut packet = Vec::with_capacity(2 + 2 * result.pairs.len());
        packet.extend([result.candidate_pairs, u32::from(result.truncated)]);
        for &[a, b] in &result.pairs {
            let a = slots[a as usize];
            let b = slots[b as usize];
            if a != u32::MAX && b != u32::MAX {
                packet.extend([a.min(b), a.max(b)]);
            }
        }
        Ok(packet.into_boxed_slice())
    }
    /// Orders for the same filtered molecular graph as infer_stream. Empty
    /// means all bonds are untyped; sampling never upgrades a guessed edge.
    pub fn inferred_orders(
        &self,
        bytes: &[u8],
        scene: &StreamingXyz,
        frame: u32,
    ) -> Result<Box<[u32]>, JsValue> {
        let Some((cached, result, orders)) = &self.full else {
            return Ok(Box::new([]));
        };
        if *cached != frame || !orders.contains(&2) {
            return Ok(Box::new([]));
        }
        let mut slots = vec![u32::MAX; scene.parsed() as usize];
        for (i, row) in bond_rows(bytes, scene.parser.has_ids())?.enumerate() {
            *slots
                .get_mut(bond_row_id(row))
                .ok_or_else(|| JsValue::from_str("成键编号无效。"))? = i as u32;
        }
        let mut out = Vec::new();
        for (&[a, b], &order) in result.pairs.iter().zip(orders) {
            if slots[a as usize] != u32::MAX && slots[b as usize] != u32::MAX {
                out.push(u32::from(order));
            }
        }
        Ok(out.into_boxed_slice())
    }
}

#[cfg(feature = "bond-inference")]
impl BondSnapshot {
    fn visible(
        &mut self,
        bytes: &[u8],
        has_ids: bool,
        id: u8,
        formal: Option<&[i8]>,
        oxidation: Option<(&[i8], Option<usize>)>,
    ) -> Result<Box<[u32]>, JsValue> {
        let mode = bond_mode(id)?;
        let mut charges = Vec::new();
        let atoms = bond_rows(bytes, has_ids)?
            .map(|row| {
                let point = DVec3::from_array(std::array::from_fn(|i| {
                    let at = 4 + i * 8;
                    f64::from_le_bytes(row[at..at + 8].try_into().unwrap())
                }));
                let element = Element::from_index(row[28])
                    .filter(|_| point.is_finite())
                    .ok_or("成键元素或坐标无效。")?;
                if id == 2 {
                    if let Some((signs, repeated)) = oxidation {
                        let canonical = repeated.map_or(bond_row_id(row), |n| bond_row_id(row) % n);
                        charges.push(*signs.get(canonical).ok_or("氧化态缺少对应位点。")?);
                    }
                } else if let Some(formal) = formal {
                    charges.push(
                        *formal
                            .get(bond_row_id(row))
                            .ok_or("形式电荷缺少对应原子。")?,
                    );
                }
                Ok(BondAtom { point, element })
            })
            .collect::<Result<Vec<_>, &str>>()
            .map_err(JsValue::from_str)?;
        if !self.packet.is_empty()
            && self.mode == id
            && charges == self.charges
            && atoms.len() == self.atoms.len()
            && atoms
                .iter()
                .zip(&self.atoms)
                .all(|(a, b)| a.point == b.point && a.element == b.element)
        {
            return Ok(self.packet.clone().into_boxed_slice());
        }
        let result = if id == 2 {
            infer_crystal_bonds(&atoms, oxidation.map(|_| charges.as_slice()), BOND_LIMITS)
        } else {
            infer_bonds_with_charges(
                &atoms,
                formal.map(|_| charges.as_slice()),
                BOND_LIMITS,
                mode,
            )
        };
        self.atoms = atoms;
        self.charges = charges;
        self.mode = id;
        self.packet.clear();
        self.packet
            .extend([result.candidate_pairs, u32::from(result.truncated)]);
        for edge in result.pairs {
            self.packet.extend(edge);
        }
        Ok(self.packet.clone().into_boxed_slice())
    }
}

/// First explicit MOL/SDF record. File bonds remain authoritative; endpoints
/// are mapped to the matching viewport after spatial culling.
#[cfg(feature = "wasm-structure")]
#[wasm_bindgen]
pub struct ExplicitMolecule {
    scene: StreamScene,
    atoms: u32,
    bounds: [f64; 6],
    edges: Vec<crate::molfile::ExplicitBond>,
}

#[cfg(feature = "wasm-structure")]
#[wasm_bindgen]
impl ExplicitMolecule {
    #[wasm_bindgen(constructor)]
    pub fn new(text: &str) -> Result<Self, JsValue> {
        let file = crate::molfile::parse_v2000(text).map_err(js_error)?;
        let mut scene = StreamScene::new();
        let mut lo = DVec3::splat(f64::INFINITY);
        let mut hi = DVec3::splat(f64::NEG_INFINITY);
        for (i, atom) in file.atoms.iter().enumerate() {
            scene.push(i as u32, atom.point, atom.element);
            lo = lo.min(atom.point);
            hi = hi.max(atom.point);
        }
        Ok(Self {
            scene,
            atoms: file.atoms.len() as u32,
            bounds: [lo.x, lo.y, lo.z, hi.x, hi.y, hi.z],
            edges: file.bonds,
        })
    }

    pub fn declared(&self) -> u32 {
        self.atoms
    }
    pub fn bounds(&self) -> Box<[f64]> {
        Box::new(self.bounds)
    }

    pub fn snapshot(&self, params: &[f64]) -> Result<Box<[u8]>, JsValue> {
        let atoms = self.scene.snapshot(&view_request(params)?);
        let mut out = Vec::with_capacity(atoms.len() * RECORD_BYTES);
        for atom in atoms {
            encode_atom(&mut out, atom.id, atom.point, atom.element);
        }
        Ok(out.into_boxed_slice())
    }

    /// Flat [slot A, slot B, order] records. Aromatic is explicit code 4.
    pub fn explicit_orders(&self, bytes: &[u8]) -> Result<Box<[u32]>, JsValue> {
        let mut slots = vec![u32::MAX; self.atoms as usize];
        for (i, row) in bond_rows(bytes, false)?.enumerate() {
            *slots
                .get_mut(bond_row_id(row))
                .ok_or_else(|| JsValue::from_str("文件键端点无效。"))? = i as u32;
        }
        let mut out = Vec::with_capacity(self.edges.len() * 3);
        for e in &self.edges {
            let a = slots[e.a as usize];
            let b = slots[e.b as usize];
            if a != u32::MAX && b != u32::MAX {
                out.extend([a.min(b), a.max(b), u32::from(e.order)]);
            }
        }
        Ok(out.into_boxed_slice())
    }
}

// Independent budgets: increasing visible geometry must not change chemistry.
const DRAW_SNAPSHOT_RECORDS: usize = crate::snapshot_wire::SNAPSHOT_WIRE_RECORDS;
const BOND_INPUT_RECORDS: usize = 24_576;
#[cfg(feature = "bond-inference")]
const FULL_FRAME_BOND_RECORDS: usize = 24_576;

/// The ordinary structure worker hosts a staged parser, then one read-only CIF
/// preview. No source-site strings or all-site positions cross to the UI.
#[cfg(feature = "wasm-structure")]
#[wasm_bindgen]
pub struct CifPreview {
    parser: Option<crate::cif::Parser>,
    crystal: Option<crate::cif::Crystal>,
    scene: StreamScene,
    coincident: std::collections::HashMap<[u64; 3], Vec<u32>>,
}

#[cfg(feature = "wasm-structure")]
#[wasm_bindgen]
impl CifPreview {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            parser: Some(crate::cif::Parser::default()),
            crystal: None,
            scene: StreamScene::new(),
            coincident: std::collections::HashMap::new(),
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        self.parser
            .as_mut()
            .ok_or_else(|| JsValue::from_str("CIF is no longer receiving input."))?
            .push(bytes)
            .map_err(js_error)
    }

    pub fn finish(&mut self) -> Result<(), JsValue> {
        let crystal = self
            .parser
            .take()
            .ok_or_else(|| JsValue::from_str("CIF is no longer receiving input."))?
            .finish()
            .map_err(js_error)?;
        let mut scene = StreamScene::new();
        for (id, image) in crystal.images.iter().enumerate() {
            let site = &crystal.sites[image.source_site as usize];
            if site.occupancy > 0.0 {
                scene.push(id as u32, crystal.cartesian(image.fractional), site.element);
            }
        }
        if scene.len() == 0 {
            return Err(JsValue::from_str(
                "CIF has no positively occupied sites to display.",
            ));
        }
        // Exact overlaps of positive partial sites need one click to expose
        // alternative occupants, independently of sphere depth tie-breaking.
        for image in &crystal.images {
            let occupancy = crystal.sites[image.source_site as usize].occupancy;
            if occupancy > 0. && occupancy < 1. {
                self.coincident
                    .entry(Self::position_key(image.fractional))
                    .or_default();
            }
        }
        if !self.coincident.is_empty() {
            for (id, image) in crystal.images.iter().enumerate() {
                if crystal.sites[image.source_site as usize].occupancy > 0. {
                    if let Some(ids) = self
                        .coincident
                        .get_mut(&Self::position_key(image.fractional))
                    {
                        ids.push(id as u32);
                    }
                }
            }
            self.coincident.retain(|_, ids| ids.len() > 1);
        }
        self.scene = scene;
        self.crystal = Some(crystal);
        Ok(())
    }

    pub fn declared(&self) -> u32 {
        self.scene.len()
    }

    pub fn lattice(&self) -> Box<[f64]> {
        self.crystal
            .as_ref()
            .map(|c| {
                c.cell
                    .iter()
                    .flat_map(|v| v.to_array())
                    .collect::<Vec<_>>()
                    .into_boxed_slice()
            })
            .unwrap_or_default()
    }

    pub fn bounds(&self) -> Box<[f64]> {
        if self.crystal.is_none() {
            return Box::default();
        }
        let (lo, hi) = self.scene.bounds();
        Box::new([lo.x, lo.y, lo.z, hi.x, hi.y, hi.z])
    }

    pub fn summary(&self) -> Option<String> {
        let c = self.crystal.as_ref()?;
        let mut description = format!(
            "CIF 只读 · {} 个源位点 · {} 条展开记录",
            c.sites.len(),
            c.images.len()
        );
        if let Some(group) = &c.declared_group {
            description.push_str(&format!(" · 文件声明 {group}"));
        } else if let Some(number) = c.declared_number {
            description.push_str(&format!(" · 文件声明空间群 #{number}"));
        }
        if c.file_operations {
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

    fn position_key(p: DVec3) -> [u64; 3] {
        p.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() })
    }

    pub fn site_info(&self, id: u32) -> Option<String> {
        let c = self.crystal.as_ref()?;
        let image = c.images.get(id as usize)?;
        let s = &c.sites[image.source_site as usize];
        let p = image.fractional;
        let mut text = format!(
            "CIF 位点 {} · {} · 源位点 #{} · 操作 #{} · 占位率 {}{} · 分数 ({:.6}, {:.6}, {:.6})",
            s.label,
            s.type_symbol,
            image.source_site + 1,
            image.operation + 1,
            s.occupancy,
            if s.occupancy_explicit {
                ""
            } else {
                "（缺省）"
            },
            p.x,
            p.y,
            p.z
        );
        if let Some(ids) = self.coincident.get(&Self::position_key(p)) {
            use std::fmt::Write;
            text.push_str(" · 同坐标占位：");
            for (shown, &alt) in ids.iter().filter(|&&n| n != id).take(4).enumerate() {
                let site = &c.sites[c.images[alt as usize].source_site as usize];
                if shown != 0 {
                    text.push_str("、");
                }
                let _ = write!(text, "{} {}", site.label, site.occupancy);
            }
            if ids.len() > 5 {
                let _ = write!(text, " 等 {} 条", ids.len() - 1);
            }
        }
        Some(text)
    }

    pub fn snapshot(&self, params: &[f64]) -> Result<Box<[u8]>, JsValue> {
        if self.crystal.is_none() {
            return Err(JsValue::from_str("CIF is not ready for a preview."));
        }
        let atoms = self.scene.snapshot(&view_request(params)?);
        let mut out = Vec::with_capacity(atoms.len() * RECORD_BYTES);
        for atom in atoms {
            encode_atom(&mut out, atom.id, atom.point, atom.element);
        }
        Ok(out.into_boxed_slice())
    }
}
