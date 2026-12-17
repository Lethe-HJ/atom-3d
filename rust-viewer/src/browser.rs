use glam::{DVec3, Vec2};
use js_sys::{Float64Array, Object, Reflect, Uint32Array, Uint8Array};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};
use wasm_bindgen::{prelude::*, JsCast};
use web_sys::{
    Blob, Document, Element, Event, HtmlAnchorElement, HtmlCanvasElement, HtmlInputElement,
    KeyboardEvent, PointerEvent, ResizeObserver, Url, WheelEvent, Window,
};

use crate::{
    feature_mesh::FeatureMeshHost,
    fps_browser::FpsHud,
    gpu::Gpu,
    periodic::ReplicaGrid,
    picking::{AtomIdentities, PickOutcome, SceneStamp, SubmittedPickFrame},
    runtime::{WorkerEndpoint, WorkerProgram},
    stream_wire::{decode_snapshot, ViewSnapshot, MAX_FILE_BYTES},
    structure::{parse_crystal_json, Structure},
    view::{cell_corners, cell_lines, DisplayModel, View, ATOM_RADIUS},
    FIXTURE,
};

type State = Rc<RefCell<App>>;

#[path = "density_browser.rs"]
mod density_browser;
use density_browser::DensityPanel;

#[derive(Clone, Copy, Debug)]
struct Frame {
    center: DVec3,
    scale: f64,
}

impl Frame {
    fn from_bounds(bounds: [f64; 6]) -> Self {
        let lo = DVec3::new(bounds[0], bounds[1], bounds[2]);
        let hi = DVec3::new(bounds[3], bounds[4], bounds[5]);
        Self {
            center: (lo + hi) * 0.5,
            scale: 0.90 / ((hi - lo).length() * 0.5).max(0.5),
        }
    }

    fn display(self, structure: &Structure) -> DisplayModel {
        DisplayModel {
            points: structure
                .positions()
                .iter()
                .map(|p| ((*p - self.center) * self.scale).as_vec3())
                .collect(),
            cell_lines: structure
                .cell
                .map(cell_corners)
                .map(|corners| cell_lines(corners, |p| ((p - self.center) * self.scale).as_vec3()))
                .unwrap_or_default(),
        }
    }
}

struct ExtendedInfo {
    lattice: Option<[DVec3; 3]>,
    pbc: Option<[bool; 3]>,
    has_ids: bool,
}

impl ExtendedInfo {
    fn from_worker(metadata: &JsValue) -> Option<Self> {
        let raw_lattice = Reflect::get(metadata, &"lattice".into())
            .ok()?
            .dyn_into::<Float64Array>()
            .ok()?;
        let raw_flags = Reflect::get(metadata, &"pbc".into())
            .ok()?
            .dyn_into::<Uint8Array>()
            .ok()?;
        let has_ids = Reflect::get(metadata, &"hasIds".into()).ok()?.as_bool()?;
        let lattice = match raw_lattice.length() {
            0 => None,
            9 => {
                let values = raw_lattice.to_vec();
                if !values.iter().all(|v| v.is_finite()) {
                    return None;
                }
                Some(std::array::from_fn(|i| DVec3::from_slice(&values[i * 3..])))
            }
            _ => return None,
        };
        let pbc = match raw_flags.length() {
            0 => None,
            3 => {
                let [x, y, z]: [u8; 3] = raw_flags.to_vec().try_into().ok()?;
                if [x, y, z].iter().any(|v| *v > 1) {
                    return None;
                }
                Some([x != 0, y != 0, z != 0])
            }
            _ => return None,
        };
        Some(Self {
            lattice,
            pbc,
            has_ids,
        })
    }

    fn fit_bounds(&self, mut bounds: [f64; 6]) -> [f64; 6] {
        if let Some(lattice) = self.lattice {
            for corner in cell_corners(lattice) {
                for i in 0..3 {
                    bounds[i] = bounds[i].min(corner[i]);
                    bounds[i + 3] = bounds[i + 3].max(corner[i]);
                }
            }
        }
        bounds
    }
}

struct Backup {
    structure: Structure,
    display: DisplayModel,
    ids: Option<Vec<u32>>,
    explicit_ids: Option<Vec<i64>>,
    periodic_identity: Option<(ReplicaGrid, u32)>,
    view: View,
    radius: f32,
    summary: Option<String>,
    picked: Option<usize>,
}

struct Progressive {
    filename: String,
    bounds: Option<[f64; 6]>,
    frame: Option<Frame>,
    frame_epoch: u32,
    sequence: u32,
    accepted_packet: Option<u32>,
    in_flight: Option<(u32, u32)>,
    dirty: bool,
    parsed: u32,
    declared: u32,
    periodic: Option<ReplicaGrid>,
    extended_info: Option<ExtendedInfo>,
    done: bool,
    explicit_topology: bool,
    edit_mode: u8,
    first_preview: bool,
    first_pick: bool,
    started_ms: f64,
}

impl Progressive {
    fn new(filename: String, started_ms: f64) -> Self {
        Self {
            filename,
            bounds: None,
            frame: None,
            frame_epoch: 0,
            sequence: 0,
            accepted_packet: None,
            in_flight: None,
            dirty: false,
            parsed: 0,
            declared: 0,
            periodic: None,
            extended_info: None,
            done: false,
            explicit_topology: false,
            edit_mode: 0,
            first_preview: false,
            first_pick: false,
            started_ms,
        }
    }
}

struct Drag {
    id: i32,
    document: u32,
    start: Vec2,
    previous: Vec2,
    moved: bool,
    pan: bool,
}

#[derive(Default)]
struct Trajectory {
    count: u32,
    generation: u32,
    requested: u32,
    shown: Option<u32>,
    loading: bool,
    playing: bool,
    key: Option<i64>,
}

struct EditorControls {
    group: Element,
    status: Element,
    element: HtmlInputElement,
    position: HtmlInputElement,
    filter: HtmlInputElement,
    replacement: HtmlInputElement,
    offset: HtmlInputElement,
    apply: Element,
    delete: Element,
    add: Element,
    batch: Element,
    export: Element,
    mode: u8,
    undo: Element,
    redo: Element,
    available: bool,
    pending: bool,
    refresh: bool,
    can_undo: bool,
    can_redo: bool,
    dirty: bool,
}

impl EditorControls {
    fn new(doc: &Document) -> Result<Self, JsValue> {
        Ok(Self {
            group: required(doc, "edit-controls")?,
            status: required(doc, "edit-status")?,
            element: required(doc, "edit-element")?,
            position: required(doc, "edit-position")?,
            filter: required(doc, "edit-match")?,
            replacement: required(doc, "edit-replace")?,
            offset: required(doc, "edit-offset")?,
            apply: required(doc, "edit-apply")?,
            delete: required(doc, "edit-delete")?,
            add: required(doc, "edit-add")?,
            batch: required(doc, "edit-batch-group")?,
            export: required(doc, "edit-export")?,
            mode: 0,
            undo: required(doc, "edit-undo")?,
            redo: required(doc, "edit-redo")?,
            available: false,
            pending: false,
            refresh: false,
            can_undo: false,
            can_redo: false,
            dirty: false,
        })
    }

    fn status(&self, text: &str) {
        self.status.set_text_content(Some(text));
    }

    fn is_extended(&self) -> bool {
        matches!(self.mode, 2 | 3)
    }

    fn set_mode(&mut self, mode: u8) {
        self.mode = mode;
        self.available = matches!(mode, 1..=3);
        let ext = self.is_extended();
        for control in [&self.add, &self.delete, &self.batch] {
            if ext {
                let _ = control.set_attribute("hidden", "");
            } else {
                let _ = control.remove_attribute("hidden");
            }
        }
        self.element.set_disabled(mode == 3);
        self.export
            .set_text_content(Some(if ext { "导出 ExtXYZ" } else { "导出 XYZ" }));
        self.status(match mode {
            1 => "点选或按元素编辑。基础 XYZ 只保存元素和坐标。",
            2 => "可编辑单颗原子的元素和坐标。保留原文件的其他字段，不重新计算其值。",
            3 => "此文件声明了形式电荷或氧化态，暂时只可改坐标。原字段会保留，不重新计算。",
            4 => "文件包含力、能量等原始计算结果。为避免把旧结果和新结构混在一起，当前只读。",
            _ => "支持完整的单帧基础 XYZ，以及部分本地 ExtXYZ（最多 10 万原子、ExtXYZ 至多 16 MiB）。",
        });
    }

    fn update_buttons(&self, selected: bool) {
        fn toggle(control: &Element, enabled: bool) {
            if enabled {
                let _ = control.remove_attribute("disabled");
            } else {
                let _ = control.set_attribute("disabled", "");
            }
        }
        toggle(
            &self.group,
            self.available && !self.pending && !self.refresh,
        );
        toggle(&self.apply, selected);
        toggle(&self.delete, selected);
        toggle(&self.undo, self.can_undo);
        toggle(&self.redo, self.can_redo);
    }

    fn clear(&mut self) {
        self.set_mode(0);
        self.pending = false;
        self.refresh = false;
        self.can_undo = false;
        self.can_redo = false;
        self.dirty = false;
        self.element.set_value("");
        self.position.set_value("");
        self.filter.set_value("");
        self.replacement.set_value("");
        self.offset.set_value("0 0 0");
        self.update_buttons(false);
    }
}

struct App {
    window: Window,
    canvas: HtmlCanvasElement,
    summary: Element,
    status: Element,
    details: Element,
    gpu: Gpu,
    pick_frame: Option<SubmittedPickFrame>,
    fps_hud: FpsHud,
    structure: Structure,
    display: DisplayModel,
    view: View,
    selected: Option<usize>,
    selected_id: Option<u32>,
    source_ids: Option<Vec<u32>>,
    explicit_ids: Option<Vec<i64>>,
    periodic_identity: Option<(ReplicaGrid, u32)>,
    progressive_view: bool,
    radius: f32,
    progressive: Option<Progressive>,
    backup: Option<Backup>,
    drag: Option<Drag>,
    pending: bool,
    current_job: u32,
    import: Option<WorkerEndpoint>,
    trajectory: Option<Trajectory>,
    timeline: Element,
    slider: HtmlInputElement,
    play: Element,
    frame_label: Element,
    bonds_enabled: bool,
    bond_mode: u8,
    bond_status: Element,
    bond_pairs: Vec<([u32; 2], u8)>,
    bond_control: HtmlInputElement,
    editor: EditorControls,
    density: DensityPanel,
    feature_mesh: FeatureMeshHost,
}

impl App {
    fn set_status(&self, text: &str) {
        self.status.set_text_content(Some(text));
    }

    fn may_replace_structure(&self) -> bool {
        if self.editor.pending || self.editor.refresh {
            self.editor.status("等待当前编辑完成后再切换结构。");
            return false;
        }
        !self.editor.dirty
            || self
                .window
                .confirm_with_message("当前结构有未导出的编辑。确定切换结构并丢弃这些修改？")
                .unwrap_or(false)
    }

    fn sync_editor_selection(&self, fill: bool) {
        if !self.editor.available {
            return;
        }
        if fill {
            if let Some(i) = self.selected {
                let p = self.structure.positions()[i];
                self.editor
                    .element
                    .set_value(self.structure.elements()[i].symbol());
                self.editor
                    .position
                    .set_value(&format!("{:e} {:e} {:e}", p.x, p.y, p.z));
            } else {
                self.editor.element.set_value("");
                self.editor.position.set_value("");
            }
        }
        self.editor.update_buttons(self.selected.is_some());
    }

    fn request_edit(&mut self, command: &str) -> Result<(), JsValue> {
        if !self.editor.available || self.editor.pending {
            return Ok(());
        }
        let e = &self.editor;
        let request = Object::new();
        if command == "export-xyz" {
            set_field(&request, "kind", "export-xyz".into())?;
        } else {
            let invalid = || JsValue::from_str("请输入三个有效坐标，以空格分隔。");
            let row = if matches!(command, "row" | "delete-row") {
                self.selected_id
                    .filter(|_| self.selected.is_some() && !e.refresh)
                    .ok_or_else(|| JsValue::from_str("请先点选原子。"))?
            } else {
                0
            };
            let coords = match command {
                "row" | "add" => e.position.value(),
                "element" => e.offset.value(),
                _ => "0 0 0".into(),
            };
            let values = coords
                .split_whitespace()
                .map(str::parse::<f64>)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| invalid())?;
            if values.len() != 3 || !values.iter().all(|val| val.is_finite()) {
                return Err(invalid());
            }
            let replace = if matches!(command, "row" | "add") {
                e.element.value()
            } else {
                e.replacement.value()
            };
            if matches!(command, "row" | "add") && replace.trim().is_empty() {
                return Err(JsValue::from_str("请输入元素符号。"));
            }
            set_field(&request, "kind", "edit".into())?;
            set_field(&request, "command", command.into())?;
            set_field(&request, "row", row.into())?;
            set_field(&request, "filter", e.filter.value().trim().into())?;
            set_field(&request, "replace", replace.trim().into())?;
            set_field(
                &request,
                "values",
                Float64Array::from(values.as_slice()).into(),
            )?;
        }
        let worker = self
            .import
            .as_ref()
            .ok_or_else(|| JsValue::from_str("结构 Worker 不可用。"))?;
        worker.send(&request)?;
        self.editor.pending = true;
        self.editor.status(if command == "export-xyz" {
            "正在编码下载…"
        } else {
            "正在提交编辑…"
        });
        self.sync_editor_selection(false);
        Ok(())
    }

    fn download_xyz(&self, blob: &Blob) -> Result<(), JsValue> {
        let filename = self
            .progressive
            .as_ref()
            .map(|load| load.filename.as_str())
            .unwrap_or("structure");
        let stem = filename.rsplit_once('.').map_or(filename, |(stem, _)| stem);
        let doc = self
            .window
            .document()
            .ok_or_else(|| JsValue::from_str("文档不可用。"))?;
        let anchor = doc.create_element("a")?.dyn_into::<HtmlAnchorElement>()?;
        let url = Url::create_object_url_with_blob(blob)?;
        anchor.set_href(&url);
        let ext = if self.editor.is_extended() {
            "extxyz"
        } else {
            "xyz"
        };
        anchor.set_download(&format!("{stem}-edited.{ext}"));
        anchor.click();
        let pending_revoke = url.clone();
        let callback = Closure::once_into_js(move || {
            let _ = Url::revoke_object_url(&pending_revoke);
        });
        if self
            .window
            .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), 1000)
            .is_err()
        {
            let _ = Url::revoke_object_url(&url);
        }
        Ok(())
    }

    fn now(&self) -> f64 {
        self.window.performance().map_or(0.0, |perf| perf.now())
    }

    fn sync_timeline(&self) {
        let Some(t) = &self.trajectory else {
            let _ = self.timeline.set_attribute("hidden", "");
            let _ = self.canvas.remove_attribute("data-trajectory-state");
            let _ = self.canvas.remove_attribute("data-trajectory-frame");
            return;
        };
        let _ = self.timeline.remove_attribute("hidden");
        self.slider.set_max(&t.count.saturating_sub(1).to_string());
        self.slider.set_value(&t.requested.to_string());
        self.slider.set_disabled(t.count < 2);
        if t.count < 2 {
            let _ = self.play.set_attribute("disabled", "");
        } else {
            let _ = self.play.remove_attribute("disabled");
        }
        self.play
            .set_text_content(Some(if t.playing { "暂停" } else { "播放" }));
        let shown = t.shown.map_or(0, |f| f + 1);
        self.frame_label.set_text_content(Some(&if t.loading {
            format!("第 {} 帧加载中 · 已索引 {}", t.requested + 1, t.count)
        } else {
            format!("第 {shown}/{} 帧", t.count)
        }));
    }

    fn seek(&mut self, frame: u32) -> Result<(), JsValue> {
        let (Some(t), Some(worker)) = (&mut self.trajectory, &self.import) else {
            return Ok(());
        };
        if frame >= t.count {
            return Ok(());
        }
        let generation = t.generation.wrapping_add(1);
        let message = Object::new();
        set_field(&message, "kind", "seek".into())?;
        set_field(&message, "generation", generation.into())?;
        set_field(&message, "frame", frame.into())?;
        worker.send(&message)?;
        t.generation = generation;
        t.requested = frame;
        t.loading = true;
        self.selected = None;
        self.selected_id = None;
        if let Some(load) = &mut self.progressive {
            load.in_flight = None;
            load.dirty = false;
        }
        let _ = self
            .canvas
            .set_attribute("data-trajectory-state", "loading");
        self.sync_timeline();
        Ok(())
    }

    fn metric(&self, key: &str, ms: f64) {
        let _ = self.canvas.set_attribute(key, &format!("{ms:.3}"));
    }

    fn resolved_bond_mode(&self) -> u8 {
        if self.bond_mode != 0 {
            return self.bond_mode;
        }
        let Some(load) = &self.progressive else {
            return if self.structure.cell.is_some() { 2 } else { 1 };
        };
        if load.periodic.is_some() {
            return 2;
        }
        if let Some(info) = &load.extended_info {
            let crystalline = info
                .pbc
                .map_or(info.lattice.is_some(), |flags| flags.iter().any(|x| *x));
            if crystalline {
                return 2;
            }
        }
        1
    }

    fn clear_bonds(&mut self) {
        if let Some(load) = &mut self.progressive {
            load.accepted_packet = None;
        }
        self.bond_pairs.clear();
        self.gpu.set_indexed_bonds(&[]);
        for key in [
            "data-bond-count",
            "data-bond-candidates",
            "data-bond-truncated",
            "data-bond-ms",
            "data-bond-profile",
            "data-bond-double",
            "data-bond-triple",
            "data-bond-aromatic",
            "data-bond-explicit",
            "data-bond-instance-bytes",
        ] {
            let _ = self.canvas.remove_attribute(key);
        }
        self.bond_status
            .set_text_content(Some(if self.bonds_enabled {
                "推断键将在结构就绪后计算。"
            } else {
                "距离推断，不代表键级。"
            }));
    }

    fn upload_bonds(&mut self) {
        self.gpu.set_indexed_bonds(&self.bond_pairs);
        let _ = self.canvas.set_attribute(
            "data-bond-instance-bytes",
            &(self.bond_pairs.len() * 8).to_string(),
        );
    }

    fn accept_bonds(&mut self, message: &JsValue) -> Result<(), String> {
        let raw = Reflect::get(message, &"bonds".into())
            .ok()
            .and_then(|v| v.dyn_into::<Uint32Array>().ok());
        let Some(raw) = raw.filter(|_| self.bonds_enabled) else {
            self.clear_bonds();
            return Ok(());
        };
        let profile = self.resolved_bond_mode();
        let explicit = Reflect::get(message, &"bondExplicit".into())
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !explicit && number(message, "bondMode") != Some(u32::from(profile)) {
            self.clear_bonds();
            return Ok(());
        }
        if !(2..=98_306).contains(&raw.length()) || raw.length() % 2 != 0 {
            return Err("Worker 成键缓冲大小无效。".into());
        }
        let packed = raw.to_vec();
        let [candidates, truncated, pairs @ ..] = &packed[..] else {
            unreachable!()
        };
        if *truncated > 1
            || pairs
                .chunks_exact(2)
                .any(|pair| pair[0] >= pair[1] || pair[1] as usize >= self.display.points.len())
        {
            return Err("Worker 成键端点无效。".into());
        }
        let orders = Reflect::get(message, &"bondOrders".into())
            .ok()
            .and_then(|v| v.dyn_into::<Uint32Array>().ok());
        if explicit && orders.is_none()
            || orders
                .as_ref()
                .is_some_and(|o| o.length() as usize != pairs.len() / 2)
        {
            return Err("Worker 键级缓冲大小无效。".into());
        }
        let mut counts = [0usize; 5];
        self.bond_pairs.clear();
        for (i, v) in pairs.chunks_exact(2).enumerate() {
            let order = orders.as_ref().map_or(1, |o| o.get_index(i as u32));
            if !(1..=4).contains(&order) {
                return Err("Worker 键级无效。".into());
            }
            counts[order as usize] += 1;
            self.bond_pairs.push(([v[0], v[1]], order as u8));
        }
        let _ = self.canvas.set_attribute(
            "data-bond-explicit",
            if explicit { "true" } else { "false" },
        );
        for (key, count) in [
            ("data-bond-double", counts[2]),
            ("data-bond-triple", counts[3]),
            ("data-bond-aromatic", counts[4]),
        ] {
            let _ = self.canvas.set_attribute(key, &count.to_string());
        }
        self.upload_bonds();
        let count = self.bond_pairs.len();
        let suffix = if *truncated != 0 {
            "（达到计算上限）"
        } else {
            ""
        };
        let limited = self
            .progressive
            .as_ref()
            .is_some_and(|p| p.declared as usize > self.display.points.len());
        let scope = if limited {
            "当前绘制的原子之间"
        } else {
            "当前结构"
        };
        let name = if explicit {
            "文件原始键"
        } else if profile == 1 {
            "分子价态约束"
        } else {
            "晶体距离配位"
        };
        let tail = if explicit {
            "未重新推断。"
        } else if profile == 1 {
            "仅对明确几何推断双键。"
        } else {
            "不自动补周期映像。"
        };
        self.bond_status.set_text_content(Some(&format!(
            "{name}：{scope}显示 {count} 条{suffix}（双键 {}）。{tail}",
            counts[2]
        )));
        let _ = self
            .canvas
            .set_attribute("data-bond-profile", &profile.to_string());
        let _ = self
            .canvas
            .set_attribute("data-bond-count", &count.to_string());
        let _ = self
            .canvas
            .set_attribute("data-bond-candidates", &candidates.to_string());
        let _ = self
            .canvas
            .set_attribute("data-bond-truncated", &truncated.to_string());
        if let Some(ms) = nonnegative(message, "bondMs") {
            self.metric("data-bond-ms", ms);
        }
        Ok(())
    }

    fn reframe_model(&mut self, frame: Frame) {
        let display = frame.display(&self.structure);
        self.gpu.set_model(&self.structure, &display);
        self.display = display;
    }

    fn replace_model(&mut self, name: &str, structure: Structure) {
        self.clear_bonds();
        let display = DisplayModel::new(&structure);
        self.gpu.set_model(&structure, &display);
        let cell = if structure.cell.is_some() {
            " · 晶胞"
        } else {
            ""
        };
        self.summary
            .set_text_content(Some(&format!("{name} · {} 个原子{cell}", structure.len())));
        self.structure = structure;
        self.display = display;
        self.view = View::default();
        self.radius = ATOM_RADIUS;
        self.source_ids = None;
        self.explicit_ids = None;
        self.periodic_identity = None;
        self.progressive_view = false;
        self.set_selection(None);
    }

    fn pick_stamp(&self) -> SceneStamp {
        SceneStamp {
            document: self.current_job,
            model: self.gpu.model_revision(),
        }
    }

    fn atom_identities(&self) -> AtomIdentities<'_> {
        AtomIdentities {
            source_ids: self.source_ids.as_deref(),
            explicit_ids: self.explicit_ids.as_deref(),
            periodic: self.periodic_identity,
        }
    }

    fn set_selection(&mut self, index: Option<usize>) {
        let identity = index.and_then(|i| self.atom_identities().at(i));
        let index = index.filter(|_| identity.is_some());
        let new_key = identity.and_then(|atom| atom.file_id);
        if let Some(t) = &mut self.trajectory {
            if t.key != new_key {
                t.key = new_key;
                if let Some(load) = &mut self.progressive {
                    load.dirty = true;
                }
            }
        }
        self.selected = index;
        self.selected_id = identity.map(|atom| atom.selection_key);
        if let (Some(i), Some(atom)) = (index, identity) {
            let p = self.structure.positions()[i];
            let element = self.structure.elements()[i].symbol();
            let id = atom.selection_key;
            let label = if let Some(replica) = atom.replica {
                let [i, j, k] = replica.image;
                let source = replica.source_index;
                format!("源原子 #{} · 副本 [{i}, {j}, {k}]", source + 1)
            } else if let Some(file_id) = atom.file_id {
                format!("原子 #{} · 文件 ID {file_id}", id + 1)
            } else {
                format!("原子 #{}", id + 1)
            };
            self.details.set_text_content(Some(&format!(
                "{label} · {element} · ({:.4}, {:.4}, {:.4}) Å",
                p.x, p.y, p.z
            )));
            let now = self.now();
            if self.progressive_view {
                if let Some(load) = &mut self.progressive {
                    if !load.first_pick {
                        load.first_pick = true;
                        let elapsed = now - load.started_ms;
                        self.metric("data-import-first-pick-ms", elapsed);
                    }
                }
            }
        } else {
            self.details.set_text_content(Some("未选中原子"));
        }
        self.sync_editor_selection(true);
    }

    fn begin_import(&mut self, filename: String, periodic: Option<ReplicaGrid>) {
        self.clear_bonds();
        self.backup = Some(Backup {
            structure: self.structure.clone(),
            display: self.display.clone(),
            ids: self.source_ids.clone(),
            explicit_ids: self.explicit_ids.clone(),
            periodic_identity: self.periodic_identity,
            view: self.view.clone(),
            radius: self.radius,
            summary: self.summary.text_content(),
            picked: self.selected,
        });
        let mut load = Progressive::new(filename, self.now());
        load.periodic = periodic;
        self.progressive = Some(load);
        self.progressive_view = false;
        for key in [
            "data-import-first-preview-ms",
            "data-import-first-pick-ms",
            "data-import-complete-ms",
            "data-import-io-ms",
            "data-import-parse-ms",
            "data-import-sample-ms",
            "data-import-read-calls",
            "data-import-drawn",
            "data-import-parsed",
            "data-import-declared",
            "data-import-state",
            "data-snapshot-sequence",
            "data-snapshot-reused",
            "data-snapshot-payloads",
        ] {
            let _ = self.canvas.remove_attribute(key);
        }
        let _ = self.canvas.set_attribute("data-import-state", "reading");
        self.set_status(if periodic.is_some() {
            "正在 Worker 中建立虚拟周期晶胞…"
        } else {
            "正在 Worker 中分块读取和解析 XYZ…"
        });
    }

    fn abandon_partial(&mut self) {
        self.editor.clear();
        self.clear_bonds();
        self.progressive = None;
        self.trajectory = None;
        self.sync_timeline();
        self.progressive_view = false;
        if let Some(backup) = self.backup.take() {
            self.gpu.set_model(&backup.structure, &backup.display);
            self.structure = backup.structure;
            self.display = backup.display;
            self.source_ids = backup.ids;
            self.explicit_ids = backup.explicit_ids;
            self.periodic_identity = backup.periodic_identity;
            self.view = backup.view;
            self.radius = backup.radius;
            self.summary.set_text_content(backup.summary.as_deref());
            self.set_selection(backup.picked);
        }
    }

    fn fail_import(&mut self, error: &str) {
        self.abandon_partial();
        let _ = self.canvas.set_attribute("data-import-state", "error");
        self.set_status(error);
    }

    fn camera_changed(&mut self) {
        self.density.invalidate_pick();
        if let Some(load) = &mut self.progressive {
            load.dirty = true;
        }
    }

    fn fit(&mut self) {
        self.view = View::default();
        if let Some(load) = &mut self.progressive {
            if let Some(bounds) = load.bounds {
                let frame = Frame::from_bounds(bounds);
                load.frame = Some(frame);
                load.frame_epoch = load.frame_epoch.wrapping_add(1);
                if self.progressive_view {
                    self.display = frame.display(&self.structure);
                    self.gpu.set_model(&self.structure, &self.display);
                }
            }
        }
        self.upload_bonds();
        self.camera_changed();
    }

    fn inform_progress(&self) {
        let Some(load) = &self.progressive else {
            return;
        };
        let drawn = if self.progressive_view {
            self.structure.len()
        } else {
            0
        };
        if let Some(grid) = load.periodic {
            let [a, b, c] = grid.repeats();
            self.summary.set_text_content(Some(&format!(
                "{} · {a} × {b} × {c} 晶胞 · {} 个虚拟原子 · 当前绘制 {drawn}",
                load.filename, load.declared
            )));
            let _ = self
                .canvas
                .set_attribute("data-import-drawn", &drawn.to_string());
            if self.progressive_view {
                self.set_status(
                    "周期复制：只存源晶胞；按视口采样，点选返回源原子编号、晶胞偏移和坐标。",
                );
            }
            return;
        }
        let cell = load
            .extended_info
            .as_ref()
            .map_or_else(String::new, |info| {
                let cell = if info.lattice.is_some() {
                    " · 晶胞"
                } else {
                    ""
                };
                match info.pbc {
                    Some(flags) => {
                        let [a, b, c] = flags.map(|flag| if flag { 'T' } else { 'F' });
                        format!("{cell} · PBC [{a}, {b}, {c}]")
                    }
                    None if info.lattice.is_some() => format!("{cell} · 未标注 PBC"),
                    None => String::new(),
                }
            });
        self.summary.set_text_content(Some(&format!(
            "{} · 已读 {}/{} 个原子 · 当前绘制 {}{}",
            load.filename, load.parsed, load.declared, drawn, cell
        )));
        let _ = self
            .canvas
            .set_attribute("data-import-drawn", &drawn.to_string());
        if load.done {
            self.set_status(if drawn < load.parsed as usize {
                "本地结构已加载；当前显示可见采样，可点选实际绘出的原子。"
            } else {
                "本地结构已加载。"
            });
        } else if drawn > 0 {
            self.set_status("渐进预览：可旋转、缩放和点选；读完文件后可重置视角以适应完整范围。");
        }
    }

    fn request_preview(&mut self, aspect: f32) -> Result<(), JsValue> {
        let bond_mode = self.resolved_bond_mode();
        let (Some(load), Some(import)) = (&mut self.progressive, &self.import) else {
            return Ok(());
        };
        let Some(frame) = load.frame else {
            return Ok(());
        };
        if !load.dirty || load.in_flight.is_some() {
            return Ok(());
        }
        let (w, h) = self.view.extents(aspect);
        let [x, y, z, qw] = self.view.rotation().to_array();
        let cull_center = frame.center + self.view.target_offset() / frame.scale;
        let request = Object::new();
        let params = Float64Array::from(
            &[
                cull_center.x,
                cull_center.y,
                cull_center.z,
                frame.scale,
                x as f64,
                y as f64,
                z as f64,
                qw as f64,
                f64::from(w + self.radius),
                f64::from(h + self.radius),
            ][..],
        );
        load.sequence = load.sequence.wrapping_add(1);
        Reflect::set(&request, &"kind".into(), &"view".into())?;
        Reflect::set(&request, &"params".into(), &params)?;
        set_field(&request, "bonds", (self.bonds_enabled && load.done).into())?;
        set_field(&request, "bondMode", bond_mode.into())?;
        if let Some(have) = load.accepted_packet {
            set_field(&request, "have", have.into())?;
        }
        if let Some(t) = &self.trajectory {
            set_field(&request, "generation", t.generation.into())?;
            set_field(&request, "view", load.sequence.into())?;
            if let Some(id) = t.key {
                set_field(&request, "fileId", id.to_string().into())?;
            }
        } else {
            set_field(&request, "seq", load.sequence.into())?;
        }
        import.send(&request)?;
        load.dirty = false;
        load.in_flight = Some((load.sequence, load.frame_epoch));
        Ok(())
    }

    fn render(&mut self) {
        let rect = self.canvas.get_bounding_client_rect();
        if rect.width() < 1.0 || rect.height() < 1.0 {
            return;
        }
        let cap = f64::from(self.gpu.max_side());
        let scale = self
            .window
            .device_pixel_ratio()
            .min(2.0)
            .min(cap / rect.width())
            .min(cap / rect.height());
        let width = (rect.width() * scale).round().max(1.0) as u32;
        let height = (rect.height() * scale).round().max(1.0) as u32;
        if self.canvas.width() != width || self.canvas.height() != height {
            self.canvas.set_width(width);
            self.canvas.set_height(height);
        }
        self.gpu.resize(width, height);
        match self.gpu.draw(&self.view, self.selected, self.radius) {
            Ok(true) => {
                self.pick_frame = Some(SubmittedPickFrame::new(
                    self.pick_stamp(),
                    &self.view,
                    [width, height],
                    self.radius,
                ));
                self.density
                    .submitted(self.feature_mesh.visible_revision(), &rect);
                self.fps_hud.submitted();
                if self.progressive_view && !self.display.points.is_empty() {
                    let now = self.now();
                    if let Some(load) = &mut self.progressive {
                        if !load.first_preview {
                            load.first_preview = true;
                            let elapsed = now - load.started_ms;
                            self.metric("data-import-first-preview-ms", elapsed);
                        }
                    }
                }
            }
            Err(error) => self.set_status(&error),
            _ => {}
        }
        if self.request_preview(width as f32 / height as f32).is_err() {
            self.fail_import("无法向结构 Worker 请求预览。");
        }
    }
}

fn schedule(state: &State) {
    let window = {
        let mut app = state.borrow_mut();
        if app.pending {
            return;
        }
        app.pending = true;
        app.window.clone()
    };
    let weak = Rc::downgrade(state);
    let callback = Closure::once_into_js(move || {
        if let Some(state) = weak.upgrade() {
            let mut app = state.borrow_mut();
            app.pending = false;
            app.render();
        }
    });
    if let Err(error) = window.request_animation_frame(callback.unchecked_ref()) {
        let mut app = state.borrow_mut();
        app.pending = false;
        app.set_status(&format!("无法调度画布刷新：{error:?}"));
    }
}

fn required<T: JsCast>(document: &Document, id: &str) -> Result<T, JsValue> {
    document
        .get_element_by_id(id)
        .ok_or_else(|| JsValue::from_str(id))?
        .dyn_into()
        .map_err(|_| JsValue::from_str(id))
}

fn listen<T: JsCast + 'static>(
    node: &web_sys::EventTarget,
    event: &str,
    mut f: impl FnMut(T) + 'static,
) -> Result<(), JsValue> {
    let callback = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
        if let Ok(typed) = event.dyn_into::<T>() {
            f(typed);
        }
    });
    node.add_event_listener_with_callback(event, callback.as_ref().unchecked_ref())?;
    callback.forget(); // App and listeners live for one static page.
    Ok(())
}

fn cancel_import(app: &mut App) {
    DensityPanel::clear(app);
    app.current_job = app.current_job.wrapping_add(1);
    app.import = None;
}

fn nonnegative(message: &JsValue, key: &str) -> Option<f64> {
    let n = Reflect::get(message, &key.into()).ok()?.as_f64()?;
    (n.is_finite() && n >= 0.0).then_some(n)
}

fn number(message: &JsValue, key: &str) -> Option<u32> {
    let n = nonnegative(message, key)?;
    (n <= f64::from(u32::MAX) && n.fract() == 0.0).then_some(n as u32)
}

fn set_field(target: &Object, key: &str, value: JsValue) -> Result<(), JsValue> {
    if Reflect::set(target, &key.into(), &value)? {
        Ok(())
    } else {
        Err(JsValue::from_str(key))
    }
}

fn snapshot_counts(app: &App, message: &JsValue) {
    for (field, attr) in [
        ("reused", "data-snapshot-reused"),
        ("sent", "data-snapshot-payloads"),
    ] {
        if let Some(v) = number(message, field) {
            let _ = app.canvas.set_attribute(attr, &v.to_string());
        }
    }
}

fn accept_unchanged(app: &mut App, message: &JsValue, seq_field: &str) {
    let Some(load) = &mut app.progressive else {
        return;
    };
    let Some((expected, epoch)) = load.in_flight else {
        return;
    };
    if number(message, seq_field) != Some(expected) {
        return;
    }
    load.in_flight = None;
    if epoch != load.frame_epoch || load.accepted_packet.is_none() {
        load.dirty = true;
        return;
    }
    let _ = app
        .canvas
        .set_attribute("data-snapshot-sequence", &expected.to_string());
    snapshot_counts(app, message);
}

fn trajectory_update(app: &mut App, message: &JsValue) -> Result<(), String> {
    let get = |k: &str| Reflect::get(message, &k.into()).unwrap_or(JsValue::UNDEFINED);
    let kind = get("kind").as_string();
    let invalid = || "无效的轨迹 Worker 消息。".to_string();
    let Some(t) = &mut app.trajectory else {
        return Ok(());
    };
    if kind.as_deref() == Some("index") {
        t.count = number(message, "frames").ok_or_else(invalid)?;
        if t.generation == 0 && t.count > 0 {
            app.seek(0).map_err(|_| invalid())?;
        }
        app.sync_timeline();
        return Ok(());
    }
    if kind.as_deref() == Some("error") {
        return Err(get("error").as_string().unwrap_or_else(invalid));
    }
    if Some(t.generation) != number(message, "generation") {
        return Ok(());
    }
    if kind.as_deref() == Some("seek-error") {
        t.loading = false;
        t.playing = false;
        if let Some(load) = &mut app.progressive {
            load.in_flight = None;
            load.dirty = false;
        }
        let _ = app.canvas.set_attribute("data-trajectory-state", "error");
        app.set_status(&get("error").as_string().unwrap_or_else(invalid));
        app.sync_timeline();
        return Ok(());
    }
    if Some(t.requested) != number(message, "frame") {
        return Err(invalid());
    }
    match kind.as_deref() {
        Some("unchanged") => {
            accept_unchanged(app, message, "view");
            Ok(())
        }
        Some("frame") => {
            let meta = Object::new();
            for k in ["lattice", "pbc", "hasIds"] {
                set_field(&meta, k, get(k)).map_err(|_| invalid())?;
            }
            let progress = Object::new();
            let atoms = number(message, "atoms").ok_or_else(invalid)?;
            for (k, value) in [
                ("kind", "progress".into()),
                ("parsed", atoms.into()),
                ("declared", atoms.into()),
                ("done", true.into()),
                ("bounds", get("bounds")),
                ("metadata", meta.into()),
            ] {
                set_field(&progress, k, value).map_err(|_| invalid())?;
            }
            if let Some(load) = &mut app.progressive {
                load.parsed = 0;
                load.accepted_packet = None;
                load.extended_info = None;
                load.frame_epoch = load.frame_epoch.wrapping_add(1);
                load.in_flight = None;
            }
            import_update(app, &progress)
        }
        Some("snapshot") => {
            let view = number(message, "view").ok_or_else(invalid)?;
            if app
                .progressive
                .as_ref()
                .and_then(|p| p.in_flight)
                .map(|(v, _)| v)
                != Some(view)
            {
                return Ok(());
            }
            let row = get("row")
                .as_f64()
                .filter(|r| r.fract() == 0.0 && *r >= -2.0 && *r < u32::MAX as f64);
            let echoed_key = get("fileId").as_string();
            let key = t.key;
            if echoed_key != key.map(|id| id.to_string()) {
                if let Some(load) = &mut app.progressive {
                    load.in_flight = None;
                    load.dirty = true;
                }
                return Ok(());
            }
            let requested = t.requested;
            t.shown = Some(requested);
            t.loading = false;
            if key.is_some() {
                app.selected_id = row.filter(|r| *r >= 0.0).map(|r| r as u32);
            }
            let snapshot = Object::new();
            for (k, value) in [
                ("kind", "snapshot".into()),
                ("seq", view.into()),
                ("bytes", get("bytes")),
                ("bonds", get("bonds")),
                ("bondMs", get("bondMs")),
                ("bondMode", get("bondMode")),
                ("reused", get("reused")),
                ("sent", get("sent")),
                ("bondOrders", get("bondOrders")),
                ("bondExplicit", get("bondExplicit")),
            ] {
                set_field(&snapshot, k, value).map_err(|_| invalid())?;
            }
            import_update(app, &snapshot)?;
            if let Some(i) = app.selected {
                app.set_selection(Some(i));
            } else if let Some(id) = key {
                let reason = match row.map(|v| v as i64) {
                    Some(-2) => "此帧没有文件 ID，无法确认同一原子",
                    Some(-1) => "此 ID 不在当前帧",
                    _ => "此原子在当前帧，但未绘制",
                };
                app.details
                    .set_text_content(Some(&format!("文件 ID {id} · {reason}")));
            } else {
                app.details.set_text_content(Some("未选中原子"));
            }
            let _ = app.canvas.set_attribute("data-trajectory-state", "ready");
            let _ = app
                .canvas
                .set_attribute("data-trajectory-frame", &requested.to_string());
            app.sync_timeline();
            Ok(())
        }
        _ => Err(invalid()),
    }
}

fn import_update(app: &mut App, message: &JsValue) -> Result<(), String> {
    let kind = Reflect::get(message, &"kind".into())
        .ok()
        .and_then(|x| x.as_string());
    match kind.as_deref() {
        Some("unchanged") => {
            accept_unchanged(app, message, "seq");
            Ok(())
        }
        Some("error") => Err(Reflect::get(message, &"error".into())
            .ok()
            .and_then(|x| x.as_string())
            .unwrap_or_else(|| "XYZ Worker 解析失败。".into())),
        Some("edit-result" | "edit-error" | "xyz-export") => {
            if !app.editor.pending {
                return Ok(());
            }
            app.editor.pending = false;
            match kind.as_deref() {
                Some("edit-result") => {
                    let changed = number(message, "changed").ok_or("无效的编辑结果。")?;
                    let flag = |key: &str| {
                        Reflect::get(message, &key.into())
                            .ok()
                            .and_then(|v| v.as_bool())
                    };
                    app.editor.can_undo = flag("undo").ok_or("无效的撤销状态。")?;
                    app.editor.can_redo = flag("redo").ok_or("无效的重做状态。")?;
                    if changed > 0 {
                        let raw: Float64Array = Reflect::get(message, &"bounds".into())
                            .ok()
                            .and_then(|v| v.dyn_into().ok())
                            .ok_or("无效的编辑后坐标范围。")?;
                        let bounds: [f64; 6] = raw
                            .to_vec()
                            .try_into()
                            .map_err(|_| "无效的编辑后坐标范围。")?;
                        if !bounds.iter().all(|n| n.is_finite()) {
                            return Err("无效的编辑后坐标范围。".into());
                        }
                        let count = number(message, "count")
                            .filter(|n| (1..=crate::editor::EDIT_LIMIT).contains(n))
                            .ok_or("无效的编辑后原子数。")?;
                        let load = app.progressive.as_mut().ok_or("结构已关闭。")?;
                        load.bounds = Some(
                            load.extended_info
                                .as_ref()
                                .map_or(bounds, |info| info.fit_bounds(bounds)),
                        );
                        load.declared = count;
                        load.parsed = count;
                        let _ = app
                            .canvas
                            .set_attribute("data-import-parsed", &count.to_string());
                        let _ = app
                            .canvas
                            .set_attribute("data-import-declared", &count.to_string());
                        load.in_flight = None;
                        load.dirty = true;
                        app.editor.dirty = true;
                        app.editor.refresh = true;
                        // Suspend details and selection highlight while the displayed
                        // slots still belong to the preceding revision.
                        app.selected = None;
                        app.details.set_text_content(Some("正在更新选中原子…"));
                        app.clear_bonds();
                        app.editor
                            .status(&format!("已更新 {changed} 个源原子，可以导出当前结构。"));
                    } else {
                        app.editor.status("没有原子发生变化。");
                    }
                }
                Some("xyz-export") => {
                    let blob = Reflect::get(message, &"blob".into())
                        .ok()
                        .and_then(|v| v.dyn_into::<Blob>().ok());
                    if blob.is_some_and(|b| app.download_xyz(&b).is_ok()) {
                        app.editor.dirty = false;
                        app.editor.status("已发起结构文件下载。");
                    } else {
                        app.editor.status("无法发起 XYZ 下载。");
                    }
                }
                _ => {
                    let error = Reflect::get(message, &"error".into())
                        .ok()
                        .and_then(|v| v.as_string())
                        .unwrap_or_else(|| "编辑未提交。".into());
                    app.editor.status(&error);
                }
            }
            app.sync_editor_selection(false);
            Ok(())
        }
        Some("progress") => {
            let invalid = || "无效的 XYZ 进度消息。".to_string();
            let parsed = number(message, "parsed").ok_or_else(invalid)?;
            let declared = number(message, "declared").ok_or_else(invalid)?;
            let done = Reflect::get(message, &"done".into())
                .ok()
                .and_then(|x| x.as_bool())
                .ok_or_else(invalid)?;
            let periodic = app.progressive.as_ref().and_then(|load| load.periodic);
            let valid_counts = if let Some(grid) = periodic {
                done && parsed > 0
                    && u64::from(parsed) * grid.replica_count() == u64::from(declared)
            } else {
                parsed <= declared && (!done || (parsed > 0 && parsed == declared))
            };
            if !valid_counts {
                return Err(invalid());
            }
            let raw = Reflect::get(message, &"bounds".into())
                .ok()
                .and_then(|x| x.dyn_into::<Float64Array>().ok())
                .ok_or_else(invalid)?;
            let bounds = if parsed == 0 {
                None
            } else {
                let values: [f64; 6] = raw.to_vec().try_into().map_err(|_| invalid())?;
                if !values.iter().all(|x| x.is_finite()) {
                    return Err(invalid());
                }
                Some(values)
            };
            let now = app.now();
            let Some(load) = &mut app.progressive else {
                return Ok(());
            };
            if Reflect::get(message, &"explicitTopology".into())
                .ok()
                .and_then(|v| v.as_bool())
                == Some(true)
                && !load.explicit_topology
            {
                load.explicit_topology = true;
                app.bonds_enabled = true;
                app.bond_control.set_checked(true);
            }
            let metadata = Reflect::get(message, &"metadata".into()).map_err(|_| invalid())?;
            if !metadata.is_undefined() {
                if load.extended_info.is_some() || load.periodic.is_some() {
                    return Err(invalid());
                }
                load.extended_info =
                    Some(ExtendedInfo::from_worker(&metadata).ok_or_else(invalid)?);
            }
            if parsed < load.parsed {
                return Err(invalid());
            }
            if let Some(bounds) = bounds {
                let bounds = load
                    .extended_info
                    .as_ref()
                    .map_or(bounds, |info| info.fit_bounds(bounds));
                load.bounds = Some(bounds);
                if load.frame.is_none() {
                    load.frame = Some(Frame::from_bounds(bounds));
                    // A late block never reframes the camera automatically.
                    app.view = View::default();
                    app.radius = if declared < 10_000 {
                        ATOM_RADIUS
                    } else {
                        (0.80 / (declared as f32).cbrt()).clamp(0.002, ATOM_RADIUS)
                    };
                    app.selected = None;
                    app.selected_id = None;
                    app.details.set_text_content(Some("未选中原子"));
                }
                load.dirty = true;
            }
            load.parsed = parsed;
            load.declared = declared;
            load.done = done;
            load.edit_mode = if done {
                number(message, "editMode")
                    .filter(|mode| *mode <= 4)
                    .unwrap_or(0) as u8
            } else {
                0
            };
            let elapsed = now - load.started_ms;
            let _ = app
                .canvas
                .set_attribute("data-import-parsed", &parsed.to_string());
            let _ = app
                .canvas
                .set_attribute("data-import-declared", &declared.to_string());
            for (field, attr) in [
                ("ioMs", "data-import-io-ms"),
                ("parseMs", "data-import-parse-ms"),
                ("sampleMs", "data-import-sample-ms"),
            ] {
                if let Some(ms) = nonnegative(message, field) {
                    app.metric(attr, ms);
                }
            }
            if let Some(calls) = number(message, "readCalls") {
                let _ = app
                    .canvas
                    .set_attribute("data-import-read-calls", &calls.to_string());
            }
            if done {
                app.metric("data-import-complete-ms", elapsed);
                let _ = app.canvas.set_attribute("data-import-state", "complete");
            }
            app.inform_progress();
            Ok(())
        }
        Some("snapshot") => {
            let seq = number(message, "seq").ok_or("无效的 XYZ 预览编号。")?;
            let Some(load) = &mut app.progressive else {
                return Ok(());
            };
            let Some((expected, epoch)) = load.in_flight else {
                return Ok(());
            };
            if seq != expected {
                return Ok(());
            }
            load.in_flight = None;
            if epoch != load.frame_epoch {
                return Ok(());
            }
            let bytes = Reflect::get(message, &"bytes".into())
                .ok()
                .and_then(|v| v.dyn_into::<Uint8Array>().ok())
                .ok_or("XYZ Worker 未返回预览缓冲。")?;
            let ViewSnapshot {
                structure: mut sample,
                rows: ids,
                explicit_ids,
            } = decode_snapshot(
                &bytes.to_vec(),
                load.extended_info.as_ref().is_some_and(|info| info.has_ids),
            )?;
            sample.cell = load.extended_info.as_ref().and_then(|info| info.lattice);
            if !ids.iter().all(|id| *id < load.declared) {
                return Err("XYZ Worker 返回无效的原子编号。".into());
            }
            let stable =
                Reflect::get(message, &"stableIds".into()).map_err(|_| "无效的编辑原子编号。")?;
            let ids = if stable.is_undefined() {
                ids
            } else {
                let stable = stable
                    .dyn_into::<Uint32Array>()
                    .map_err(|_| "无效的编辑原子编号。")?;
                if load.edit_mode != 1 || stable.length() as usize != ids.len() {
                    return Err("无效的编辑原子编号。".into());
                }
                stable.to_vec()
            };
            let display = load.frame.ok_or("XYZ 预览没有视图范围。")?.display(&sample);
            app.gpu.set_model(&sample, &display);
            app.selected = app
                .selected_id
                .and_then(|id| ids.iter().position(|candidate| *candidate == id));
            app.structure = sample;
            app.display = display;
            app.source_ids = Some(ids);
            app.explicit_ids = explicit_ids;
            app.periodic_identity = load.periodic.map(|grid| (grid, load.parsed));
            load.accepted_packet = Some(seq);
            let _ = app
                .canvas
                .set_attribute("data-snapshot-sequence", &seq.to_string());
            app.progressive_view = true;
            if load.done {
                app.backup = None;
            }
            let editor_first = load.edit_mode != app.editor.mode;
            let editor_refresh = app.editor.refresh;
            if editor_first {
                app.editor.set_mode(load.edit_mode);
            }
            if editor_refresh {
                app.editor.refresh = false;
            }
            if app.editor.available {
                if editor_first || editor_refresh {
                    app.set_selection(app.selected);
                } else {
                    app.sync_editor_selection(false);
                }
            }
            if let Some(ms) = nonnegative(message, "sampleMs") {
                app.metric("data-import-sample-ms", ms);
            }
            if let Err(error) = app.accept_bonds(message) {
                app.clear_bonds();
                app.bond_status.set_text_content(Some(&error));
            }
            snapshot_counts(app, message);
            app.inform_progress();
            Ok(())
        }
        _ => Err("未知 XYZ Worker 消息。".into()),
    }
}

fn start_worker(state: &State, request: &Object, filename: String, periodic: Option<ReplicaGrid>) {
    if !state.borrow().may_replace_structure() {
        return;
    }
    let job = {
        let mut app = state.borrow_mut();
        cancel_import(&mut app);
        app.abandon_partial();
        app.begin_import(filename, periodic);
        app.current_job
    };
    if let Err(error) = attach_worker(state, request, job) {
        state.borrow_mut().fail_import(
            &error
                .as_string()
                .unwrap_or_else(|| "无法启动结构 Worker。".into()),
        );
        schedule(state);
    }
}

fn attach_worker(state: &State, request: &Object, job: u32) -> Result<(), JsValue> {
    let trajectory = state.borrow().trajectory.is_some();
    let program = if trajectory {
        WorkerProgram::Trajectory
    } else {
        WorkerProgram::Structure
    };
    let weak: Weak<RefCell<App>> = Rc::downgrade(state);
    let error_owner = Rc::downgrade(state);
    let worker = WorkerEndpoint::launch(
        program,
        move |message| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            let mut app = state.borrow_mut();
            if app.current_job != job || app.progressive.is_none() {
                return;
            }
            let result = if trajectory {
                trajectory_update(&mut app, &message)
            } else {
                import_update(&mut app, &message)
            };
            if let Err(error) = result {
                app.fail_import(&error);
            }
            drop(app);
            schedule(&state);
        },
        move |error| {
            if let Some(state) = error_owner.upgrade() {
                let mut app = state.borrow_mut();
                if app.current_job == job {
                    app.fail_import(&format!("结构 Worker 错误：{error}"));
                    drop(app);
                    schedule(&state);
                }
            }
        },
    )
    .map_err(|_| JsValue::from_str("无法启动本地结构 Worker。"))?;
    worker.send(request)?;
    state.borrow_mut().import = Some(worker);
    Ok(())
}

fn bind_file(state: &State, input: HtmlInputElement) -> Result<(), JsValue> {
    let listener = input.clone();
    let state = state.clone();
    listen(&input, "change", move |_: Event| {
        let Some(file) = listener.files().and_then(|f| f.get(0)) else {
            return;
        };
        listener.set_value("");
        if !(0.0 < file.size() && file.size() <= MAX_FILE_BYTES) {
            state
                .borrow()
                .set_status("支持非空、至多 2 GiB 的本地单帧 XYZ 文件。");
            return;
        }
        let request = Object::new();
        let name = file.name().to_ascii_lowercase();
        let extended = name.ends_with(".extxyz");
        let molfile = name.ends_with(".sdf") || name.ends_with(".mol");
        if Reflect::set(&request, &"extended".into(), &extended.into()).is_ok()
            && set_field(
                &request,
                "kind",
                if molfile { "molfile" } else { "open" }.into(),
            )
            .is_ok()
            && Reflect::set(&request, &"file".into(), &file).is_ok()
        {
            start_worker(&state, &request, file.name(), None);
        }
    })
}

fn start_trajectory(s: &State, request: &Object, filename: String, sample: bool) {
    if !s.borrow().may_replace_structure() {
        return;
    }
    let job = {
        let mut app = s.borrow_mut();
        cancel_import(&mut app);
        app.abandon_partial();
        app.begin_import(filename, None);
        app.trajectory = Some(Trajectory::default());
        let _ = app.canvas.remove_attribute("data-trajectory-frame");
        let _ = app
            .canvas
            .set_attribute("data-trajectory-state", "indexing");
        app.set_status(if sample {
            "正在下载静态轨迹样本…"
        } else {
            "正在 Worker 顺序索引轨迹…"
        });
        app.sync_timeline();
        app.current_job
    };
    if attach_worker(s, request, job).is_err() {
        s.borrow_mut().fail_import("无法启动轨迹 Worker。");
    }
}

#[derive(serde::Deserialize)]
struct SampleEntry {
    title: String,
    url: String,
    file: String,
    kind: String,
}

fn bind_samples(state: &State, document: &Document) -> Result<(), JsValue> {
    let catalogue: Rc<Vec<SampleEntry>> = Rc::new(
        serde_json::from_str(include_str!("../web/samples/catalog.json"))
            .map_err(|e| JsValue::from_str(&e.to_string()))?,
    );
    let select = required::<Element>(document, "sample-select")?;
    let open = required::<Element>(document, "sample-open")?;
    let download = required::<Element>(document, "sample-download")?;
    for (i, entry) in catalogue.iter().enumerate() {
        let option = document.create_element("option")?;
        option.set_attribute("value", &i.to_string())?;
        option.set_text_content(Some(&entry.title));
        select.append_child(&option)?;
    }
    select.remove_attribute("disabled")?;
    let selected = |select: &Element| {
        Reflect::get(select, &"value".into())
            .ok()?
            .as_string()?
            .parse::<usize>()
            .ok()
    };
    {
        let select_node = select.clone();
        let catalogue = catalogue.clone();
        let open = open.clone();
        let download = download.clone();
        listen(&select, "change", move |_: Event| {
            if let Some(entry) = selected(&select_node).and_then(|i| catalogue.get(i)) {
                let _ = open.remove_attribute("disabled");
                let _ = download.set_attribute("href", &entry.url);
                let _ = download.set_attribute("download", &entry.file);
                let _ = download.remove_attribute("hidden");
            } else {
                let _ = open.set_attribute("disabled", "");
                let _ = download.remove_attribute("href");
                let _ = download.set_attribute("hidden", "");
            }
        })?;
    }
    let s = state.clone();
    listen(&open, "click", move |_: Event| {
        let Some(entry) = selected(&select).and_then(|i| catalogue.get(i)) else {
            return;
        };
        let request = Object::new();
        let trajectory = matches!(entry.kind.as_str(), "trajectory" | "ext-trajectory");
        let extended = matches!(entry.kind.as_str(), "extxyz" | "ext-trajectory");
        for (k, v) in [
            ("kind", "sample".into()),
            ("url", entry.url.as_str().into()),
            ("format", entry.kind.as_str().into()),
            ("extended", extended.into()),
        ] {
            if set_field(&request, k, v).is_err() {
                return;
            }
        }
        if trajectory {
            start_trajectory(&s, &request, entry.file.clone(), true);
        } else {
            start_worker(&s, &request, entry.file.clone(), None);
            if s.borrow().import.is_some() {
                s.borrow().set_status("正在从站点读取静态结构样本…");
            }
        }
    })
}

fn bind_trajectory(
    state: &State,
    input: HtmlInputElement,
    slider: HtmlInputElement,
    play: Element,
) -> Result<(), JsValue> {
    let s = state.clone();
    let file_input = input.clone();
    listen(&input, "change", move |_: Event| {
        let Some(file) = file_input.files().and_then(|f| f.get(0)) else {
            return;
        };
        file_input.set_value("");
        if !(0.0 < file.size() && file.size() <= MAX_FILE_BYTES) {
            s.borrow()
                .set_status("支持非空、至多 2 GiB 的本地轨迹文件。");
            return;
        }
        let request = Object::new();
        if set_field(&request, "kind", "open".into()).is_err()
            || set_field(&request, "file", file.clone().into()).is_err()
            || set_field(
                &request,
                "extended",
                file.name().to_ascii_lowercase().ends_with(".extxyz").into(),
            )
            .is_err()
        {
            return;
        }
        start_trajectory(&s, &request, file.name(), false);
    })?;
    input.set_disabled(false);
    let s = state.clone();
    let slider_input = slider.clone();
    listen(&slider, "input", move |_: Event| {
        let mut app = s.borrow_mut();
        if let Some(t) = &mut app.trajectory {
            t.playing = false;
        }
        if let Ok(frame) = slider_input.value().parse() {
            if app.seek(frame).is_err() {
                app.set_status("无法跳转到所选轨迹帧。");
            }
        }
    })?;
    let s = state.clone();
    listen(&play, "click", move |_: Event| {
        let mut app = s.borrow_mut();
        if let Some(t) = &mut app.trajectory {
            t.playing = !t.playing;
        }
        app.sync_timeline();
    })?;
    let s = state.clone();
    let timer = Closure::<dyn FnMut()>::new(move || {
        let mut app = s.borrow_mut();
        let Some(t) = &app.trajectory else {
            return;
        };
        if !t.playing || t.loading {
            return;
        }
        let Some(frame) = t.shown else {
            return;
        };
        if frame + 1 < t.count && app.seek(frame + 1).is_ok() {
            return;
        }
        if let Some(t) = &mut app.trajectory {
            t.playing = false;
        }
        app.sync_timeline();
    });
    state
        .borrow()
        .window
        .set_interval_with_callback_and_timeout_and_arguments_0(
            timer.as_ref().unchecked_ref(),
            250,
        )?;
    timer.forget();
    Ok(())
}

fn launch_crystal(state: &State) {
    let request = Object::new();
    if set_field(&request, "kind", "crystal".into()).is_ok() {
        start_worker(state, &request, "LiFePO₄".into(), None);
    }
}

fn bind_bonds(state: &State, control: HtmlInputElement) -> Result<(), JsValue> {
    let s = state.clone();
    let input = control.clone();
    listen(&control, "change", move |_: Event| {
        let mut app = s.borrow_mut();
        app.bonds_enabled = input.checked();
        if !app.bonds_enabled {
            app.clear_bonds();
        }
        let use_builtin = app.bonds_enabled && app.import.is_none();
        app.camera_changed();
        drop(app);
        if use_builtin {
            launch_crystal(&s);
        }
        schedule(&s);
    })?;
    control.set_disabled(false);
    Ok(())
}

fn bind_bond_mode(state: &State, control: Element) -> Result<(), JsValue> {
    let s = state.clone();
    let input = control.clone();
    listen(&control, "change", move |_: Event| {
        let mode = Reflect::get(&input, &"value".into())
            .ok()
            .and_then(|v| v.as_string());
        let mut app = s.borrow_mut();
        app.bond_mode = match mode.as_deref() {
            Some("molecular") => 1,
            Some("coordination") => 2,
            _ => 0,
        };
        app.clear_bonds();
        app.camera_changed();
        drop(app);
        schedule(&s);
    })?;
    control.remove_attribute("disabled")
}

fn bind_periodic(state: &State, button: &Element, repeat: u32) -> Result<(), JsValue> {
    let s = state.clone();
    listen(button, "click", move |_: Event| {
        let request = Object::new();
        if let Ok(grid) = ReplicaGrid::new([repeat; 3]) {
            if Reflect::set(&request, &"kind".into(), &"periodic".into()).is_ok()
                && Reflect::set(&request, &"repeat".into(), &repeat.into()).is_ok()
            {
                start_worker(&s, &request, "LiFePO₄".into(), Some(grid));
            }
        }
    })?;
    button.remove_attribute("disabled")
}

#[wasm_bindgen]
pub async fn start() -> Result<(), JsValue> {
    std::panic::set_hook(Box::new(|message| {
        web_sys::console::error_1(&JsValue::from_str(&message.to_string()));
    }));
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("Window unavailable"))?;
    let navigator = Reflect::get(window.as_ref(), &"navigator".into())?;
    let gpu_feature = Reflect::get(&navigator, &"gpu".into())?;
    if gpu_feature.is_undefined() || gpu_feature.is_null() {
        return Err(JsValue::from_str(
            "此页面没有 WebGPU。请用最新版 Chrome 在 HTTPS 或 localhost 打开。",
        ));
    }
    let document = window
        .document()
        .ok_or_else(|| JsValue::from_str("Document unavailable"))?;
    let canvas = required::<HtmlCanvasElement>(&document, "scene")?;
    let input = required::<HtmlInputElement>(&document, "file")?;
    let summary = required::<Element>(&document, "structure")?;
    let status = required::<Element>(&document, "status")?;
    let details = required::<Element>(&document, "selection")?;
    let reset = required::<Element>(&document, "reset")?;
    let demo = required::<Element>(&document, "demo")?;
    let slider = required::<HtmlInputElement>(&document, "trajectory-slider")?;
    let play = required::<Element>(&document, "trajectory-play")?;
    let gpu = Gpu::new(canvas.clone())
        .await
        .map_err(|e| JsValue::from_str(&e))?;
    let structure = parse_crystal_json(FIXTURE).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let display = DisplayModel::new(&structure);
    let fps_switch = required::<HtmlInputElement>(&document, "fps-switch")?;
    let fps_hud = FpsHud::new(
        window.clone(),
        document.clone(),
        required(&document, "fps-hud")?,
    );
    let state = Rc::new(RefCell::new(App {
        window,
        canvas: canvas.clone(),
        summary,
        status,
        details,
        gpu,
        pick_frame: None,
        fps_hud,
        structure,
        display,
        view: View::default(),
        selected: None,
        selected_id: None,
        source_ids: None,
        explicit_ids: None,
        periodic_identity: None,
        progressive_view: false,
        radius: ATOM_RADIUS,
        progressive: None,
        backup: None,
        drag: None,
        pending: false,
        current_job: 0,
        import: None,
        trajectory: None,
        timeline: required::<Element>(&document, "timeline")?,
        slider: slider.clone(),
        play: play.clone(),
        frame_label: required::<Element>(&document, "trajectory-label")?,
        bonds_enabled: false,
        bond_mode: 0,
        bond_status: required::<Element>(&document, "bond-status")?,
        bond_pairs: Vec::new(),
        bond_control: required::<HtmlInputElement>(&document, "bonds")?,
        editor: EditorControls::new(&document)?,
        density: DensityPanel::new(&document)?,
        feature_mesh: FeatureMeshHost::default(),
    }));
    {
        let mut app = state.borrow_mut();
        let App {
            gpu,
            structure,
            display,
            ..
        } = &mut *app;
        gpu.set_model(structure, display);
        app.summary.set_text_content(Some(&format!(
            "LiFePO₄ · {} 个原子 · 晶胞",
            app.structure.len()
        )));
        app.set_status("WebGPU 已就绪。");
    }

    for (id, command) in [
        ("edit-apply", "row"),
        ("edit-add", "add"),
        ("edit-delete", "delete-row"),
        ("edit-batch-delete", "delete-element"),
        ("edit-batch", "element"),
        ("edit-undo", "undo"),
        ("edit-redo", "redo"),
        ("edit-export", "export-xyz"),
    ] {
        let control = required::<Element>(&document, id)?;
        let s = state.clone();
        listen(&control, "click", move |_: Event| {
            let mut app = s.borrow_mut();
            if let Err(e) = app.request_edit(command) {
                app.editor
                    .status(&e.as_string().unwrap_or_else(|| "无法提交编辑。".into()));
            }
        })?;
    }
    fps_switch.set_checked(false);
    fps_switch.set_disabled(false);
    let fps_control = fps_switch.clone();
    let fps_state = state.clone();
    listen(&fps_switch, "change", move |_: Event| {
        let mut app = fps_state.borrow_mut();
        if app.fps_hud.enable(fps_control.checked()).is_err() {
            fps_control.set_checked(false);
            let _ = app.fps_hud.enable(false);
            app.set_status("无法开启 FPS 计数器。");
        }
    })?;
    density_browser::bind(&state, &document)?;
    bind_file(&state, input.clone())?;
    bind_samples(&state, &document)?;
    bind_bonds(&state, required::<HtmlInputElement>(&document, "bonds")?)?;
    bind_bond_mode(&state, required::<Element>(&document, "bond-mode")?)?;
    bind_trajectory(
        &state,
        required::<HtmlInputElement>(&document, "trajectory-file")?,
        slider,
        play,
    )?;
    bind_periodic(&state, &required::<Element>(&document, "repeat-8")?, 8)?;
    bind_periodic(&state, &required::<Element>(&document, "repeat-71")?, 71)?;
    input.set_disabled(false);
    reset.remove_attribute("disabled")?;
    demo.remove_attribute("disabled")?;

    let s = state.clone();
    listen(&reset, "click", move |_: Event| {
        s.borrow_mut().fit();
        schedule(&s);
    })?;
    let s = state.clone();
    listen(&demo, "click", move |_: Event| {
        if s.borrow().bonds_enabled {
            launch_crystal(&s);
            return;
        }
        if !s.borrow().may_replace_structure() {
            return;
        }
        let mut app = s.borrow_mut();
        cancel_import(&mut app);
        app.abandon_partial();
        match parse_crystal_json(FIXTURE) {
            Ok(model) => {
                app.replace_model("LiFePO₄", model);
                app.set_status("已载入内置晶体。");
            }
            Err(e) => app.set_status(&e.to_string()),
        }
        drop(app);
        schedule(&s);
    })?;

    let s = state.clone();
    listen(&canvas, "pointerdown", move |event: PointerEvent| {
        if !matches!(event.button(), 0 | 1) || !event.is_primary() {
            return;
        }
        let mut app = s.borrow_mut();
        let point = Vec2::new(event.client_x() as f32, event.client_y() as f32);
        let _ = app.canvas.set_pointer_capture(event.pointer_id());
        app.drag = Some(Drag {
            id: event.pointer_id(),
            document: app.current_job,
            start: point,
            previous: point,
            moved: false,
            pan: event.shift_key() || event.button() == 1,
        });
    })?;
    let s = state.clone();
    listen(&canvas, "pointermove", move |event: PointerEvent| {
        let mut app = s.borrow_mut();
        let Some(drag) = &mut app.drag else {
            return;
        };
        if drag.id != event.pointer_id() {
            return;
        }
        let current = Vec2::new(event.client_x() as f32, event.client_y() as f32);
        if !drag.moved && current.distance(drag.start) <= 4.0 {
            return;
        }
        let delta = current - drag.previous;
        drag.previous = current;
        drag.moved = true;
        let pan = drag.pan;
        if pan {
            let rect = app.canvas.get_bounding_client_rect();
            app.view
                .pan_pixels(delta.x, delta.y, rect.width() as f32, rect.height() as f32);
        } else {
            app.view.rotate(delta.x, delta.y);
        }
        app.camera_changed();
        drop(app);
        schedule(&s);
    })?;
    let s = state.clone();
    listen(&canvas, "pointerup", move |event: PointerEvent| {
        let mut app = s.borrow_mut();
        if app.drag.as_ref().map(|d| d.id) != Some(event.pointer_id()) {
            return;
        }
        let Some(drag) = app.drag.take() else {
            return;
        };
        if drag.moved || drag.pan || drag.document != app.current_job {
            return;
        }
        let rect = app.canvas.get_bounding_client_rect();
        if rect.width() < 1.0 || rect.height() < 1.0 {
            return;
        }
        let x = ((f64::from(event.client_x()) - rect.left()) * 2.0 / rect.width() - 1.0) as f32;
        let y = (1.0 - (f64::from(event.client_y()) - rect.top()) * 2.0 / rect.height()) as f32;
        if app.editor.pending
            || app.editor.refresh
            || app.trajectory.as_ref().is_some_and(|t| t.loading)
        {
            return;
        }
        if DensityPanel::click(&mut app, &rect, Vec2::new(x, y)) {
            return;
        }
        let Some(frame) = app.pick_frame.as_ref().filter(|_| !app.gpu.is_lost()) else {
            return;
        };
        let stamp = app.pick_stamp();
        let identities = app.atom_identities();
        match frame.atom_at(
            stamp,
            [app.canvas.width(), app.canvas.height()],
            Vec2::new(x, y),
            &app.display.points,
            identities,
        ) {
            PickOutcome::Stale => return,
            PickOutcome::Miss => app.set_selection(None),
            PickOutcome::Atom(hit) => {
                if let Some(slot) = hit.resolve(stamp, identities) {
                    app.set_selection(Some(slot));
                }
            }
        }
        drop(app);
        schedule(&s);
    })?;
    for event in ["lostpointercapture", "pointercancel"] {
        let s = state.clone();
        listen(&canvas, event, move |event: PointerEvent| {
            let mut app = s.borrow_mut();
            if app.drag.as_ref().map(|d| d.id) == Some(event.pointer_id()) {
                app.drag = None;
            }
        })?;
    }
    let s = state.clone();
    listen(&canvas, "wheel", move |event: WheelEvent| {
        event.prevent_default();
        let unit = match event.delta_mode() {
            1 => 16.0,
            2 => 250.0,
            _ => 1.0,
        };
        let mut app = s.borrow_mut();
        app.view.zoom((event.delta_y() * unit) as f32);
        app.camera_changed();
        drop(app);
        schedule(&s);
    })?;
    let s = state.clone();
    listen(&canvas, "keydown", move |event: KeyboardEvent| {
        let mut app = s.borrow_mut();
        match event.key().as_str() {
            "ArrowLeft" => app.view.rotate(-12.0, 0.0),
            "ArrowRight" => app.view.rotate(12.0, 0.0),
            "ArrowUp" => app.view.rotate(0.0, -12.0),
            "ArrowDown" => app.view.rotate(0.0, 12.0),
            "+" | "=" => app.view.zoom(-90.0),
            "-" => app.view.zoom(90.0),
            "Escape" => app.set_selection(None),
            _ => return,
        }
        event.prevent_default();
        app.camera_changed();
        drop(app);
        schedule(&s);
    })?;

    let s = state.clone();
    let resize = Closure::<dyn FnMut()>::new(move || {
        s.borrow_mut().camera_changed();
        schedule(&s);
    });
    let observer = ResizeObserver::new(resize.as_ref().unchecked_ref())?;
    observer.observe(&canvas);
    // The DOM observer and callback live with this single-page viewer.
    let s = state.clone();
    let window = state.borrow().window.clone();
    let edit_guard = state.clone();
    listen(&window, "beforeunload", move |event: Event| {
        if edit_guard.borrow().editor.dirty {
            event.prevent_default();
            let _ = Reflect::set(&event, &"returnValue".into(), &"".into());
        }
    })?;
    listen(&window, "pagehide", move |_: Event| {
        cancel_import(&mut s.borrow_mut());
    })?;
    resize.forget();
    schedule(&state);
    Ok(())
}
