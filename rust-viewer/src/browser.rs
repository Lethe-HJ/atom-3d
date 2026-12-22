use crate::display_style::{AtomStyle, SphereRadii, MAX_RADIUS_ANGSTROM};
use glam::{DVec3, Vec2};
use js_sys::{Float64Array, Object, Reflect, Uint32Array, Uint8Array};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};
use wasm_bindgen::{prelude::*, JsCast};
use web_sys::{
    Blob, Document, DragEvent, Element, Event, File, HtmlAnchorElement, HtmlCanvasElement,
    HtmlInputElement, KeyboardEvent, PointerEvent, ResizeObserver, Url, WheelEvent, Window,
};

use crate::{
    feature_registry::DocumentEvent,
    fps_browser::FpsHud,
    gpu::Gpu,
    periodic::{PeriodicCell, ReplicaGrid},
    picking::{AtomIdentities, SceneStamp, SubmittedPickFrame},
    runtime::{WorkerEndpoint, WorkerProgram},
    snapshot_wire::{decode_snapshot, ViewSnapshot, MAX_FILE_BYTES},
    structure::{parse_crystal_json, Structure},
    view::{cell_corners, cell_lines, DisplayModel, View, ATOM_RADIUS},
    FIXTURE,
};

type State = Rc<RefCell<App>>;

#[cfg(feature = "charge-density")]
use crate::feature_mesh::FeatureMeshHost;
#[cfg(feature = "charge-density")]
#[path = "density_browser.rs"]
mod density_browser;
#[cfg(feature = "charge-density")]
use density_browser::DensityPanel;
#[path = "bond_browser.rs"]
mod bond_browser;
use crate::bond_policy::{BondRequest, ReplyScope};
use bond_browser::BondFeature;
#[path = "gesture_browser.rs"]
mod gesture_browser;
use gesture_browser::CanvasGestures;
#[path = "feature_browser.rs"]
mod feature_browser;
#[path = "lattice_browser.rs"]
mod lattice_browser;
use lattice_browser::{LatticeInfo, LatticePanel};
#[path = "cif_browser.rs"]
mod cif_browser;
#[path = "slab_browser.rs"]
mod slab_browser;
#[path = "symmetry_browser.rs"]
mod symmetry_browser;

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

    fn display(self, structure: &Structure, origin: DVec3) -> DisplayModel {
        DisplayModel {
            units_per_angstrom: self.scale,
            points: structure
                .positions()
                .iter()
                .map(|p| ((*p - self.center) * self.scale).as_vec3())
                .collect(),
            cell_lines: structure
                .cell
                .map(cell_corners)
                .map(|corners| {
                    cell_lines(corners, |p| {
                        ((p + origin - self.center) * self.scale).as_vec3()
                    })
                })
                .unwrap_or_default(),
        }
    }
}

struct ExtendedInfo {
    lattice: Option<[DVec3; 3]>,
    origin: DVec3,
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
        let raw_origin = Reflect::get(metadata, &"origin".into()).ok()?;
        let origin = if raw_origin.is_undefined() {
            DVec3::ZERO
        } else {
            let values = raw_origin.dyn_into::<Float64Array>().ok()?;
            match values.length() {
                0 => DVec3::ZERO,
                3 => {
                    let origin = DVec3::from_slice(&values.to_vec());
                    if !origin.is_finite() {
                        return None;
                    }
                    origin
                }
                _ => return None,
            }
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
            origin,
            pbc,
            has_ids,
        })
    }

    fn display_basis(&self, grid: Option<ReplicaGrid>) -> Option<[DVec3; 3]> {
        let basis = self.lattice?;
        match grid {
            Some(grid) => Some(PeriodicCell::new(basis).ok()?.supercell_basis(grid)),
            None => Some(basis),
        }
    }

    fn fit_bounds(&self, mut bounds: [f64; 6], grid: Option<ReplicaGrid>) -> [f64; 6] {
        if let Some(lattice) = self.display_basis(grid) {
            for corner in cell_corners(lattice).map(|p| p + self.origin) {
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
    lattice: Option<LatticeInfo>,
}

#[derive(Clone, Copy)]
struct SnapshotRequest {
    sequence: u32,
    frame_epoch: u32,
    scope: ReplyScope,
    bonds: BondRequest,
}

struct Progressive {
    filename: String,
    bounds: Option<[f64; 6]>,
    frame: Option<Frame>,
    frame_epoch: u32,
    sequence: u32,
    accepted_packet: Option<u32>,
    in_flight: Option<SnapshotRequest>,
    dirty: bool,
    parsed: u32,
    declared: u32,
    periodic: Option<ReplicaGrid>,
    extended_info: Option<ExtendedInfo>,
    cif_summary: Option<String>,
    cif_contacts: bool,
    cif_session: Option<cif_browser::Session>,
    cif_created: bool,
    done: bool,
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
            cif_summary: None,
            cif_contacts: false,
            cif_session: None,
            cif_created: false,
            done: false,
            edit_mode: 0,
            first_preview: false,
            first_pick: false,
            started_ms,
        }
    }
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

// A completed editable XYZ session is bounded by the Worker editor limits.
struct EditableImportBackup {
    job: u32,
    worker: WorkerEndpoint,
    load: Progressive,
    mode: u8,
    can_undo: bool,
    can_redo: bool,
    dirty: bool,
    drag_mode: bool,
}

struct EditorControls {
    group: Element,
    status: Element,
    element: HtmlInputElement,
    position: HtmlInputElement,
    drag_mode: HtmlInputElement,
    drag_status: Element,
    drag_commit: bool,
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
            drag_mode: required(doc, "edit-drag")?,
            drag_status: required(doc, "drag-status")?,
            drag_commit: false,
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
        self.drag_mode.set_disabled(!self.available);
        if !self.available {
            self.drag_mode.set_checked(false);
            self.drag_status
                .set_text_content(Some("沿当前视图平面移动；松手保存，Esc 取消。"));
        }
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
        self.drag_commit = false;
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
    lattice: Option<LatticeInfo>,
    lattice_panel: LatticePanel,
    cif_panel: Option<cif_browser::Panel>,
    symmetry_panel: Option<symmetry_browser::Panel>,
    slab_panel: Option<slab_browser::Panel>,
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
    atom_scale: f32,
    atom_style: AtomStyle,
    monochrome: bool,
    progressive: Option<Progressive>,
    backup: Option<Backup>,
    gestures: CanvasGestures,
    pending: bool,
    current_job: u32,
    next_job: u32,
    import: Option<WorkerEndpoint>,
    pending_cif: Option<(u32, WorkerEndpoint, bool)>,
    cif_probe_serial: u32,
    editable_backup: Option<EditableImportBackup>,
    trajectory: Option<Trajectory>,
    timeline: Element,
    slider: HtmlInputElement,
    play: Element,
    frame_label: Element,
    bond_feature: BondFeature,
    editor: EditorControls,
    #[cfg(feature = "charge-density")]
    density: DensityPanel,
    #[cfg(feature = "charge-density")]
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
        let cif = self
            .progressive
            .as_ref()
            .and_then(|load| load.cif_session.as_ref());
        if cif.is_some_and(|s| s.changing()) {
            self.set_status("请等待当前晶胞视图更新后再切换结构。");
            return false;
        }
        !(self.editor.dirty || cif.is_some_and(|s| s.dirty))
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
        if !self.editor.available || self.editor.pending || self.editor.refresh {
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
        self.send_edit(&request, command)
    }

    fn send_edit(&mut self, request: &Object, command: &str) -> Result<(), JsValue> {
        let worker = self
            .import
            .as_ref()
            .ok_or_else(|| JsValue::from_str("结构 Worker 不可用。"))?;
        worker.send(request)?;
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
        let ext = if self.editor.is_extended() {
            "extxyz"
        } else {
            "xyz"
        };
        self.download_derived(blob, &format!("{stem}-edited.{ext}"))
    }

    fn download_derived(&self, blob: &Blob, name: &str) -> Result<(), JsValue> {
        let doc = self
            .window
            .document()
            .ok_or_else(|| JsValue::from_str("文档不可用。"))?;
        let anchor = doc.create_element("a")?.dyn_into::<HtmlAnchorElement>()?;
        let url = Url::create_object_url_with_blob(blob)?;
        anchor.set_href(&url);
        anchor.set_download(name);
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
        self.sync_lattice();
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
        if self.bond_feature.policy.mode != 0 {
            return self.bond_feature.policy.mode;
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
        self.bond_feature.clear_draw(&mut self.gpu, &self.canvas);
    }

    fn bond_policy_changed(&mut self) {
        self.bond_feature.sync(&self.canvas);
        self.clear_bonds();
        if let Some(load) = &mut self.progressive {
            load.dirty = true;
        }
    }

    fn wants_builtin_bonds(&self) -> bool {
        self.bond_feature.policy.visible && self.bond_feature.policy.can_infer()
    }

    fn replace_model(
        &mut self,
        name: &str,
        structure: Structure,
        pbc: Option<[bool; 3]>,
        frame: Option<Frame>,
    ) -> Result<(), String> {
        let display = frame.map_or_else(
            || DisplayModel::new(&structure),
            |frame| frame.display(&structure, DVec3::ZERO),
        );
        self.gpu.set_model(&structure, &display)?;
        self.backup = None;
        self.editable_backup = None;
        self.bond_feature.policy.begin();
        self.bond_feature.sync(&self.canvas);
        self.clear_bonds();
        let cell = if structure.cell.is_some() {
            " · 晶胞"
        } else {
            ""
        };
        self.summary
            .set_text_content(Some(&format!("{name} · {} 个原子{cell}", structure.len())));
        self.lattice = structure.cell.map(|basis| LatticeInfo {
            basis,
            origin: DVec3::ZERO,
            pbc,
            grid: None,
        });
        self.structure = structure;
        self.display = display;
        self.view = View::default();
        self.radius = ATOM_RADIUS;
        self.source_ids = None;
        self.explicit_ids = None;
        self.periodic_identity = None;
        self.progressive_view = false;
        self.set_selection(None);
        Ok(())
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

    fn sync_cif_panel(&self) {
        if let Some(panel) = &self.slab_panel {
            panel.sync(self);
        }
        if let Some(panel) = &self.symmetry_panel {
            panel.sync(self);
        }
        if let Some(panel) = &self.cif_panel {
            panel.sync(
                self.current_job,
                self.progressive
                    .as_ref()
                    .and_then(|load| load.cif_session.as_ref()),
            );
        }
    }

    fn sync_lattice(&mut self) {
        let point = self
            .selected
            .and_then(|i| self.structure.positions().get(i))
            .copied();
        self.lattice_panel.sync(self.lattice, point);
        self.sync_cif_panel();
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
            if self.progressive_view
                && self
                    .progressive
                    .as_ref()
                    .is_some_and(|load| load.cif_summary.is_some())
            {
                if let Some(worker) = &self.import {
                    let request = Object::new();
                    let revision = self
                        .progressive
                        .as_ref()
                        .and_then(|load| load.cif_session.as_ref())
                        .map_or(0, |s| s.revision);
                    if set_field(&request, "cifRevision", revision.into()).is_ok()
                        && set_field(&request, "kind", "cif-site".into()).is_ok()
                        && set_field(&request, "row", id.into()).is_ok()
                    {
                        let _ = worker.send(&request);
                    }
                }
            }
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
        self.sync_lattice();
        self.sync_editor_selection(true);
    }

    fn capture_structure(&self) -> Backup {
        Backup {
            structure: self.structure.clone(),
            display: self.display.clone(),
            ids: self.source_ids.clone(),
            explicit_ids: self.explicit_ids.clone(),
            periodic_identity: self.periodic_identity,
            view: self.view.clone(),
            radius: self.radius,
            summary: self.summary.text_content(),
            picked: self.selected,
            lattice: self.lattice,
        }
    }

    fn begin_replacement(&mut self) {
        // Superseding a replacement keeps the same completed editable source.
        if self.editable_backup.is_some() {
            self.rollback_replacement();
        }
        self.cancel_canvas_gesture();
        let saved = if self.trajectory.is_none()
            && self.progressive_view
            && self.progressive.as_ref().is_some_and(|load| {
                load.done
                    && (load.cif_summary.is_some()
                        || (self.editor.available && load.declared <= crate::EDIT_LIMIT))
            })
            && self.import.is_some()
        {
            Some(EditableImportBackup {
                job: self.current_job,
                worker: self.import.take().expect("checked worker"),
                load: self.progressive.take().expect("checked import"),
                mode: self.editor.mode,
                can_undo: self.editor.can_undo,
                can_redo: self.editor.can_redo,
                dirty: self.editor.dirty,
                drag_mode: self.editor.drag_mode.checked(),
            })
        } else {
            None
        };
        cancel_import(self);
        self.abandon_partial();
        if saved.is_some() {
            self.backup = Some(self.capture_structure());
        }
        self.editable_backup = saved;
    }

    fn begin_import(&mut self, filename: String, periodic: Option<ReplicaGrid>) {
        self.clear_bonds();
        if self.backup.is_none() {
            self.backup = Some(self.capture_structure());
        }
        let mut load = Progressive::new(filename, self.now());
        load.periodic = periodic;
        self.progressive = Some(load);
        self.sync_cif_panel();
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
        feature_browser::document(self, DocumentEvent::ResetStructure);
        self.progressive = None;
        self.sync_cif_panel();
        self.trajectory = None;
        self.sync_timeline();
        self.progressive_view = false;
        if let Some(backup) = self.backup.take() {
            // Restore the CPU document even if the device itself was lost.
            if let Err(error) = self.gpu.set_model(&backup.structure, &backup.display) {
                self.set_status(&error);
            }
            self.structure = backup.structure;
            self.display = backup.display;
            self.source_ids = backup.ids;
            self.explicit_ids = backup.explicit_ids;
            self.periodic_identity = backup.periodic_identity;
            self.lattice = backup.lattice;
            self.view = backup.view;
            self.radius = backup.radius;
            self.summary.set_text_content(backup.summary.as_deref());
            self.set_selection(backup.picked);
        }
    }

    fn rollback_replacement(&mut self) {
        let saved = self.editable_backup.take();
        cancel_import(self);
        self.abandon_partial();
        if let Some(mut saved) = saved {
            // Any previous in-flight response may have been ignored while staged.
            // A subsequent user action can request a new snapshot with a new sequence.
            saved.load.in_flight = None;
            saved.load.dirty = false;
            if let Some(s) = &mut saved.load.cif_session {
                s.for_backup();
            }
            self.current_job = saved.job;
            self.import = Some(saved.worker);
            let is_cif = saved.load.cif_summary.is_some();
            let contacts = saved.load.cif_contacts;
            self.progressive = Some(saved.load);
            if is_cif && self.bond_feature.policy.configure_cif(contacts) {
                self.bond_policy_changed();
            }
            self.progressive_view = true;
            self.editor.set_mode(saved.mode);
            self.editor.can_undo = saved.can_undo;
            self.editor.can_redo = saved.can_redo;
            self.editor.dirty = saved.dirty;
            self.editor.drag_mode.set_checked(saved.drag_mode);
            self.set_selection(self.selected);
        }
    }

    fn fail_import(&mut self, error: &str) {
        self.rollback_replacement();
        let _ = self.canvas.set_attribute("data-import-state", "error");
        self.set_status(error);
    }

    fn camera_changed(&mut self) {
        self.cancel_atom_move();
        #[cfg(feature = "charge-density")]
        self.density.invalidate_pick();
        if let Some(load) = &mut self.progressive {
            load.dirty = true;
        }
    }

    fn fit(&mut self) {
        self.cancel_atom_move();
        self.view = View::default();
        if let Some(load) = &mut self.progressive {
            if let Some(bounds) = load.bounds {
                let frame = Frame::from_bounds(bounds);
                load.frame = Some(frame);
                load.frame_epoch = load.frame_epoch.wrapping_add(1);
                if self.progressive_view {
                    let display = frame.display(
                        &self.structure,
                        self.lattice.map_or(DVec3::ZERO, |i| i.origin),
                    );
                    match self.gpu.set_model(&self.structure, &display) {
                        Ok(()) => self.display = display,
                        Err(error) => self.set_status(&error),
                    }
                }
            }
        }
        self.clear_bonds();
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
        if let Some(cif) = &load.cif_summary {
            self.summary.set_text_content(Some(&format!(
                "{} · {cif} · 当前绘制 {drawn}",
                load.filename
            )));
            let _ = self
                .canvas
                .set_attribute("data-import-drawn", &drawn.to_string());
            if self.progressive_view {
                self.set_status("CIF 预览已加载。点击原子查看源位点、操作和占位率。");
            }
            return;
        }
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

    fn displayed_radii(&self) -> SphereRadii {
        SphereRadii {
            ball: self.radius * self.atom_scale,
            per_angstrom: if self.atom_style == AtomStyle::SpaceFill {
                self.display.units_per_angstrom as f32 * self.atom_scale
            } else {
                0.
            },
        }
    }

    fn invalidate_style_picking(&mut self) {
        self.cancel_atom_move();
        self.pick_frame = None;
        #[cfg(feature = "charge-density")]
        self.density.invalidate_pick();
    }

    fn request_preview(&mut self, aspect: f32) -> Result<(), JsValue> {
        let ball_radius = self.radius * self.atom_scale;
        let bond_mode = self.resolved_bond_mode();
        let scope = self.bond_feature.policy.scope(self.current_job);
        let (Some(load), Some(import)) = (&mut self.progressive, &self.import) else {
            return Ok(());
        };
        let Some(frame) = load.frame else {
            return Ok(());
        };
        if !load.dirty || load.in_flight.is_some() {
            return Ok(());
        }
        // Request the union of both styles' visible extents. Style and
        // palette changes can then redraw without changing snapshot slots.
        let visual_radius =
            ball_radius.max(frame.scale as f32 * self.atom_scale * MAX_RADIUS_ANGSTROM);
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
                f64::from(w + visual_radius),
                f64::from(h + visual_radius),
            ][..],
        );
        load.sequence = load.sequence.wrapping_add(1);
        Reflect::set(&request, &"kind".into(), &"view".into())?;
        Reflect::set(&request, &"params".into(), &params)?;
        if let Some(s) = &load.cif_session {
            set_field(&request, "cifRevision", s.revision.into())?;
        }
        let bonds = self.bond_feature.policy.request(load.done, bond_mode);
        set_field(&request, "bonds", (bonds != BondRequest::None).into())?;
        if bonds == BondRequest::CifContacts {
            set_field(&request, "cifContacts", true.into())?;
        }
        set_field(&request, "bondDocument", scope.document.into())?;
        set_field(&request, "bondRevision", scope.policy.into())?;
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
        load.in_flight = Some(SnapshotRequest {
            sequence: load.sequence,
            frame_epoch: load.frame_epoch,
            scope,
            bonds,
        });
        Ok(())
    }

    fn render(&mut self) {
        let rect = self.canvas.get_bounding_client_rect();
        let Some([width, height]) = self.surface_size(&rect) else {
            self.cancel_atom_move();
            return;
        };
        let preview = self.stage_atom_preview(&rect);
        if self.canvas.width() != width || self.canvas.height() != height {
            self.canvas.set_width(width);
            self.canvas.set_height(height);
        }
        self.gpu.resize(width, height);
        let visual_radii = self.displayed_radii();
        #[cfg(feature = "png-ui")]
        let capture_coverage = {
            use crate::gpu::CaptureCoverage;
            match (&self.progressive, self.progressive_view) {
                (Some(load), true) => CaptureCoverage {
                    total: (load.declared > 0).then_some(load.declared),
                    loaded: Some(load.parsed),
                    partial: !load.done && load.periodic.is_none(),
                    virtual_atoms: load.periodic.is_some(),
                },
                (Some(_), false) => CaptureCoverage {
                    // An import may still be showing the previous frame. Do
                    // not attribute its drawn atoms to the pending file.
                    total: None,
                    loaded: None,
                    partial: true,
                    virtual_atoms: false,
                },
                (None, _) => CaptureCoverage {
                    total: u32::try_from(self.structure.len()).ok(),
                    loaded: None,
                    partial: false,
                    virtual_atoms: false,
                },
            }
        };
        match self.gpu.draw(
            &self.view,
            self.selected,
            visual_radii,
            self.radius,
            self.monochrome,
            self.atom_style == AtomStyle::BallAndStick,
            self.lattice_panel.show_cell(),
            #[cfg(feature = "png-ui")]
            capture_coverage,
        ) {
            Ok(true) => {
                let changing = self
                    .progressive
                    .as_ref()
                    .and_then(|l| l.cif_session.as_ref())
                    .is_some_and(|s| s.changing());
                self.pick_frame = (!preview && !changing).then(|| {
                    SubmittedPickFrame::new(
                        self.pick_stamp(),
                        &self.view,
                        [width, height],
                        visual_radii,
                    )
                });
                #[cfg(feature = "charge-density")]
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
            Err(error) => {
                self.cancel_atom_move();
                self.set_status(&error);
            }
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
    app.cancel_canvas_gesture();
    feature_browser::document(app, DocumentEvent::Close);
    app.next_job = app.next_job.wrapping_add(1);
    app.current_job = app.next_job;
    app.import = None;
    app.pending_cif = None;
    app.editable_backup = None;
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

fn reply_matches(scope: ReplyScope, message: &JsValue) -> bool {
    scope.accepts(
        number(message, "bondDocument"),
        number(message, "bondRevision"),
    )
}

fn accept_unchanged(app: &mut App, message: &JsValue, seq_field: &str) {
    let Some(load) = &mut app.progressive else {
        return;
    };
    let Some(request) = load.in_flight else {
        return;
    };
    if number(message, seq_field) != Some(request.sequence)
        || !reply_matches(request.scope, message)
    {
        return;
    }
    load.in_flight = None;
    if request.frame_epoch != load.frame_epoch
        || load.accepted_packet.is_none()
        || request.scope != app.bond_feature.policy.scope(app.current_job)
    {
        load.dirty = true;
        return;
    }
    let _ = app
        .canvas
        .set_attribute("data-snapshot-sequence", &request.sequence.to_string());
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
            for k in ["lattice", "origin", "pbc", "hasIds"] {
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
            let Some(load) = &mut app.progressive else {
                return Ok(());
            };
            let Some(request) = load.in_flight else {
                return Ok(());
            };
            if request.sequence != view || !reply_matches(request.scope, message) {
                return Ok(());
            }
            if request.frame_epoch != load.frame_epoch
                || request.scope != app.bond_feature.policy.scope(app.current_job)
            {
                load.in_flight = None;
                load.dirty = true;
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
                ("bondDocument", get("bondDocument")),
                ("bondRevision", get("bondRevision")),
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
            let moved = std::mem::take(&mut app.editor.drag_commit);
            match kind.as_deref() {
                Some("edit-result") => {
                    let changed = number(message, "changed").ok_or("无效的编辑结果。")?;
                    if moved {
                        app.editor
                            .drag_status
                            .set_text_content(Some(if changed != 0 {
                                "移动已保存，可撤销。"
                            } else {
                                "未改变坐标。"
                            }));
                    }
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
                            .filter(|n| (1..=crate::EDIT_LIMIT).contains(n))
                            .ok_or("无效的编辑后原子数。")?;
                        let load = app.progressive.as_mut().ok_or("结构已关闭。")?;
                        load.bounds = Some(
                            load.extended_info
                                .as_ref()
                                .map_or(bounds, |info| info.fit_bounds(bounds, load.periodic)),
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
                        app.sync_lattice();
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
                    if moved {
                        app.editor
                            .drag_status
                            .set_text_content(Some("未保存移动。"));
                    }
                    app.editor.status(&error);
                }
            }
            app.sync_editor_selection(false);
            Ok(())
        }
        Some(k @ ("cif-slab-ready" | "cif-slab-error")) => {
            if let Some(panel) = &app.slab_panel {
                panel.reply(app, message, k.ends_with("-error"));
            }
            Ok(())
        }
        Some(k @ ("cif-standard-ready" | "cif-standard-error")) => {
            symmetry_browser::standard_ready(app, message, k.ends_with("-error"));
            Ok(())
        }
        Some(k @ ("cif-symmetry-input-ready" | "cif-symmetry-input-error")) => {
            symmetry_browser::input_ready(app, message, k.ends_with("-error"));
            Ok(())
        }
        Some(k @ ("cif-result" | "cif-error" | "cif-export-ready" | "cif-export-chunk")) => {
            cif_browser::reply(app, k, message)
        }
        Some("cif-stale-view") => {
            if let Some(load) = &mut app.progressive {
                if load
                    .in_flight
                    .is_some_and(|r| number(message, "seq") == Some(r.sequence))
                {
                    load.in_flight = None;
                    load.dirty = true;
                }
            }
            Ok(())
        }
        Some("cif-site") => {
            if app.progressive.as_ref().is_some_and(|load| {
                load.cif_summary.is_some()
                    && load.cif_session.as_ref().is_none_or(|s| {
                        s.display_ready && number(message, "cifRevision") == Some(s.revision)
                    })
            }) && number(message, "row").is_some_and(|row| app.selected_id == Some(row))
            {
                if let Some(text) = Reflect::get(message, &"text".into())
                    .ok()
                    .and_then(|v| v.as_string())
                {
                    let previous = app.details.text_content().unwrap_or_default();
                    if !previous.contains("CIF 位点") {
                        app.details
                            .set_text_content(Some(&format!("{previous} · {text}")));
                    }
                }
            }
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
                && app.bond_feature.policy.set_file()
            {
                app.bond_feature.sync(&app.canvas);
            }
            let metadata = Reflect::get(message, &"metadata".into()).map_err(|_| invalid())?;
            if !metadata.is_undefined() {
                if load.extended_info.is_some() {
                    return Err(invalid());
                }
                load.extended_info =
                    Some(ExtendedInfo::from_worker(&metadata).ok_or_else(invalid)?);
            }
            if let Ok(value) = Reflect::get(message, &"cifSummary".into()) {
                if let Some(summary) = value.as_string() {
                    load.cif_summary = Some(summary);
                    load.cif_contacts = Reflect::get(message, &"cifContacts".into())
                        .ok()
                        .and_then(|value| value.as_bool())
                        == Some(true)
                        && cfg!(feature = "bond-inference");
                    if app.cif_panel.is_some() {
                        load.cif_session = cif_browser::Session::from_progress(message);
                        if let Some(session) = &mut load.cif_session {
                            session.dirty = load.cif_created;
                        }
                    }
                    // Display occupancy alternatives without inferring a single
                    // chemical-bond topology from coincident fractional sites.
                }
            }
            if parsed < load.parsed {
                return Err(invalid());
            }
            if let Some(bounds) = bounds {
                let bounds = load
                    .extended_info
                    .as_ref()
                    .map_or(bounds, |info| info.fit_bounds(bounds, load.periodic));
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
            let is_cif = load.cif_summary.is_some();
            let cif_contacts = load.cif_contacts;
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
            if is_cif && app.bond_feature.policy.configure_cif(cif_contacts) {
                app.bond_policy_changed();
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
            let Some(request) = load.in_flight else {
                return Ok(());
            };
            if seq != request.sequence || !reply_matches(request.scope, message) {
                return Ok(());
            }
            load.in_flight = None;
            if load
                .cif_session
                .as_ref()
                .is_some_and(|s| number(message, "cifRevision") != Some(s.revision))
            {
                load.dirty = true;
                return Ok(());
            }
            if request.frame_epoch != load.frame_epoch
                || request.scope != app.bond_feature.policy.scope(app.current_job)
            {
                load.dirty = true;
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
            sample.cell = load
                .extended_info
                .as_ref()
                .and_then(|info| info.display_basis(load.periodic));
            let lattice = load.extended_info.as_ref().and_then(|info| {
                Some(LatticeInfo {
                    basis: info.lattice?,
                    origin: info.origin,
                    pbc: info.pbc,
                    grid: load.periodic,
                })
            });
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
            let display = load
                .frame
                .ok_or("XYZ 预览没有视图范围。")?
                .display(&sample, lattice.map_or(DVec3::ZERO, |i| i.origin));
            app.cancel_atom_move();
            let load = app.progressive.as_mut().ok_or("结构已关闭。")?;
            app.gpu.set_model(&sample, &display)?;
            app.selected = app
                .selected_id
                .and_then(|id| ids.iter().position(|candidate| *candidate == id));
            app.structure = sample;
            app.lattice = lattice;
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
                app.editable_backup = None;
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
            if let Some(s) = &mut app.progressive.as_mut().expect("active import").cif_session {
                if s.accept_snapshot() {
                    app.sync_cif_panel();
                    if app.selected.is_some() {
                        app.set_selection(app.selected);
                    } else if app.selected_id.is_some() {
                        app.details
                            .set_text_content(Some("选中原子不在当前绘制范围。"));
                    } else {
                        app.details.set_text_content(Some("未选中原子"));
                    }
                }
            }
            app.sync_lattice();
            if let Some(ms) = nonnegative(message, "sampleMs") {
                app.metric("data-import-sample-ms", ms);
            }
            let drawn = app.display.points.len();
            let limited = app
                .progressive
                .as_ref()
                .is_some_and(|load| load.declared as usize > drawn);
            if let Err(error) = app.bond_feature.accept(
                &mut app.gpu,
                &app.canvas,
                message,
                drawn,
                limited,
                request.bonds,
            ) {
                app.clear_bonds();
                app.bond_feature.status.set_text_content(Some(&error));
            }
            snapshot_counts(app, message);
            app.inform_progress();
            Ok(())
        }
        _ => Err("未知 XYZ Worker 消息。".into()),
    }
}

fn start_worker(
    state: &State,
    request: &Object,
    filename: String,
    periodic: Option<ReplicaGrid>,
) -> bool {
    if !state.borrow().may_replace_structure() {
        return false;
    }
    let job = {
        let mut app = state.borrow_mut();
        app.begin_replacement();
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
        return false;
    }
    true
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

// Optional assets use stable URLs in production. A previous Worker graph can
// load successfully but not understand CIF. Negotiate before changing scenes.
fn start_cif(
    state: &State,
    request: Object,
    filename: String,
    created: bool,
) -> Result<(), JsValue> {
    const PROBE_TIMEOUT_MS: i32 = 8_000;
    let (serial, window) = {
        let mut app = state.borrow_mut();
        app.pending_cif = None;
        app.cif_probe_serial = app.cif_probe_serial.wrapping_add(1);
        (app.cif_probe_serial, app.window.clone())
    };
    let pending = move |app: &App| {
        app.pending_cif
            .as_ref()
            .is_some_and(|(id, _, _)| *id == serial)
    };
    let accepted_job = Rc::new(Cell::new(None));
    let message_job = accepted_job.clone();
    let receiver = Rc::downgrade(state);
    let errors = Rc::downgrade(state);
    let worker = WorkerEndpoint::launch(
        WorkerProgram::Structure,
        move |message| {
            let Some(state) = receiver.upgrade() else {
                return;
            };
            let mut app = state.borrow_mut();
            if let Some(job) = message_job.get() {
                if app.current_job != job || app.progressive.is_none() {
                    return;
                }
                if let Err(error) = import_update(&mut app, &message) {
                    app.fail_import(&error);
                }
            } else if pending(&app) && number(&message, "cifProtocol") == Some(1) {
                let (_, worker, _) = app.pending_cif.take().expect("checked CIF probe");
                if created && !cif_browser::draft_is_open(&app.window) {
                    return;
                }
                if created && number(&message, "cifEditProtocol") != Some(1) {
                    cif_browser::draft_status(
                        &app.window,
                        "当前模块不支持新建晶胞，原结构未改动。请重试。",
                    );
                    return;
                }
                if !app.may_replace_structure() {
                    if created {
                        cif_browser::draft_status(&app.window, "未切换结构。草稿已保留。");
                    }
                    return;
                }
                app.begin_replacement();
                app.begin_import(filename.clone(), None);
                if let Some(load) = &mut app.progressive {
                    load.cif_created = created;
                }
                app.set_status("正在 Worker 中分块读取和解析 CIF…");
                if app.cif_panel.is_some() && number(&message, "cifEditProtocol") == Some(1) {
                    let _ = set_field(&request, "cifEditProtocol", 1u32.into());
                }
                message_job.set(Some(app.current_job));
                if worker.send(&request).is_err() {
                    app.fail_import("无法向 CIF Worker 发送文件。");
                    if created {
                        cif_browser::draft_status(&app.window, "无法启动晶胞。草稿已保留。");
                    }
                } else {
                    app.import = Some(worker);
                    if created {
                        cif_browser::close_draft(&app.window);
                    }
                }
            } else {
                return;
            }
            drop(app);
            schedule(&state);
        },
        move |error| {
            let Some(state) = errors.upgrade() else {
                return;
            };
            let mut app = state.borrow_mut();
            if pending(&app) {
                app.pending_cif = None;
                app.set_status(&format!("无法加载 CIF 模块：{error}"));
                if created {
                    cif_browser::draft_status(&app.window, "无法加载 CIF 模块。草稿已保留。");
                }
            } else if accepted_job.get() == Some(app.current_job) {
                app.fail_import(&format!("CIF Worker 错误：{error}"));
                drop(app);
                schedule(&state);
            }
        },
    )?;
    let probe = Object::new();
    set_field(&probe, "kind", "cif-probe".into())?;
    worker.send(&probe)?;
    let timeout_owner = Rc::downgrade(state);
    let timeout = Closure::once_into_js(move || {
        if let Some(state) = timeout_owner.upgrade() {
            let mut app = state.borrow_mut();
            if pending(&app) {
                app.pending_cif = None;
                app.set_status(
                    "CIF 模块未响应，当前结构未更改。可重试；若仍失败，请先导出编辑再刷新。",
                );
                if created {
                    cif_browser::draft_status(&app.window, "CIF 模块未响应。草稿已保留。");
                }
            }
        }
    });
    window.set_timeout_with_callback_and_timeout_and_arguments_0(
        timeout.unchecked_ref(),
        PROBE_TIMEOUT_MS,
    )?;
    let mut app = state.borrow_mut();
    app.pending_cif = Some((serial, worker, created));
    app.set_status("正在检查 CIF 模块…");
    Ok(())
}

fn open_structure(state: &State, file: File) {
    if !(0.0 < file.size() && file.size() <= MAX_FILE_BYTES) {
        state
            .borrow()
            .set_status("结构文件必须非空且不超过 2 GiB。");
        return;
    }
    let name = file.name().to_ascii_lowercase();
    let extended = name.ends_with(".extxyz");
    let molfile = name.ends_with(".sdf") || name.ends_with(".mol");
    let request = Object::new();
    if set_field(&request, "extended", extended.into()).is_ok()
        && set_field(
            &request,
            "kind",
            if molfile {
                "molfile"
            } else if name.ends_with(".cif") {
                "cif"
            } else {
                "open"
            }
            .into(),
        )
        .is_ok()
        && set_field(&request, "file", file.clone().into()).is_ok()
    {
        if name.ends_with(".cif") {
            if start_cif(state, request, file.name(), false).is_err() {
                state
                    .borrow()
                    .set_status("无法启动 CIF 模块，当前结构未更改。");
            }
        } else {
            start_worker(state, &request, file.name(), None);
        }
    }
}

fn bind_file(state: &State, input: HtmlInputElement) -> Result<(), JsValue> {
    let listener = input.clone();
    let state = state.clone();
    listen(&input, "change", move |_: Event| {
        let Some(file) = listener.files().and_then(|f| f.get(0)) else {
            return;
        };
        listener.set_value("");
        open_structure(&state, file);
    })
}

fn bind_viewport_drop(state: &State, canvas: &HtmlCanvasElement) -> Result<(), JsValue> {
    let hover = canvas.clone();
    listen(canvas, "dragover", move |event: DragEvent| {
        if let Some(data) = event.data_transfer() {
            if data
                .types()
                .iter()
                .any(|kind| kind.as_string().as_deref() == Some("Files"))
            {
                event.prevent_default();
                data.set_drop_effect("copy");
                if !hover.has_attribute("data-file-hover") {
                    let _ = hover.set_attribute("data-file-hover", "");
                }
            }
        }
    })?;
    let hover = canvas.clone();
    listen(canvas, "dragleave", move |_: DragEvent| {
        let _ = hover.remove_attribute("data-file-hover");
    })?;
    let hover = canvas.clone();
    let state = state.clone();
    listen(canvas, "drop", move |event: DragEvent| {
        let _ = hover.remove_attribute("data-file-hover");
        let Some(files) = event.data_transfer().and_then(|data| data.files()) else {
            return;
        };
        if files.length() == 0 {
            return;
        }
        event.prevent_default();
        if files.length() != 1 {
            state.borrow().set_status("请一次拖入一个结构文件。");
            return;
        }
        let Some(file) = files.get(0) else {
            return;
        };
        let name = file.name().to_ascii_lowercase();
        if [".xyz", ".extxyz", ".mol", ".sdf", ".cif"]
            .iter()
            .any(|ext| name.ends_with(ext))
        {
            open_structure(&state, file);
        } else {
            state
                .borrow()
                .set_status("这里接受单帧 XYZ、ExtXYZ、MOL、SDF 或 CIF；轨迹请使用顶部打开菜单。");
        }
    })
}

fn start_trajectory(s: &State, request: &Object, filename: String, sample: bool) {
    if !s.borrow().may_replace_structure() {
        return;
    }
    let job = {
        let mut app = s.borrow_mut();
        app.begin_replacement();
        app.begin_import(filename, None);
        app.trajectory = Some(Trajectory::default());
        let _ = app.canvas.remove_attribute("data-trajectory-frame");
        let _ = app
            .canvas
            .set_attribute("data-trajectory-state", "indexing");
        app.set_status(if sample {
            "正在打开轨迹样本…"
        } else {
            "正在 Worker 顺序索引轨迹…"
        });
        app.sync_timeline();
        app.current_job
    };
    if attach_worker(s, request, job).is_err() {
        s.borrow_mut().fail_import("无法启动轨迹 Worker。");
        schedule(s);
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
    let menu = required::<Element>(document, "sample-menu")?;
    let status = required::<Element>(document, "sample-catalog-status")?;
    let state = state.clone();
    let document = document.clone();
    let loading = Rc::new(Cell::new(false));
    let loaded = Rc::new(Cell::new(false));
    let load = Rc::new(move || {
        if loaded.get() || loading.replace(true) {
            return;
        }
        status.set_text_content(Some("正在读取样本列表…"));
        let (state, document, status) = (state.clone(), document.clone(), status.clone());
        let (loading, loaded) = (loading.clone(), loaded.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let outcome = async {
                let window = state.borrow().window.clone();
                let response = wasm_bindgen_futures::JsFuture::from(
                    window.fetch_with_str("./samples/catalog.json"),
                )
                .await?
                .dyn_into::<web_sys::Response>()?;
                if !response.ok() {
                    return Err(JsValue::from_str("样本列表不可用。"));
                }
                let raw = wasm_bindgen_futures::JsFuture::from(response.text()?)
                    .await?
                    .as_string()
                    .ok_or_else(|| JsValue::from_str("无法读取样本列表。"))?;
                let results = serde_json::from_str::<Vec<SampleEntry>>(&raw)
                    .map_err(|_| JsValue::from_str("样本列表格式不正确。"))?;
                install_samples(&state, &document, Rc::new(results))
            }
            .await;
            loading.set(false);
            if outcome.is_ok() {
                loaded.set(true);
                status.set_text_content(None);
            } else {
                status.set_text_content(Some("样本列表加载失败；关闭后重新打开可重试。"));
            }
        });
    });
    // The popover can open while WebGPU is still starting.
    if menu.matches(":popover-open")? {
        load();
    }
    listen(&menu, "beforetoggle", move |event: Event| {
        if Reflect::get(&event, &"newState".into())
            .ok()
            .and_then(|value| value.as_string())
            .as_deref()
            == Some("open")
        {
            load();
        }
    })
}

fn install_samples(
    state: &State,
    document: &Document,
    catalogue: Rc<Vec<SampleEntry>>,
) -> Result<(), JsValue> {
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
        } else if start_worker(&s, &request, entry.file.clone(), None) {
            s.borrow().set_status("正在打开结构样本…");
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

fn bind_periodic(state: &State, button: &Element, repeat: u32) -> Result<(), JsValue> {
    let s = state.clone();
    listen(button, "click", move |_: Event| {
        if let Ok(grid) = ReplicaGrid::new([repeat; 3]) {
            lattice_browser::launch_repeat(&s, grid);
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
    let demo_source_count = structure.len() as u64;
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
        lattice: structure.cell.map(|basis| LatticeInfo {
            basis,
            origin: DVec3::ZERO,
            pbc: Some([true; 3]),
            grid: None,
        }),
        lattice_panel: LatticePanel::new(&document)?,
        cif_panel: cif_browser::Panel::new(&document).ok(),
        symmetry_panel: symmetry_browser::Panel::new(&document).ok(),
        slab_panel: slab_browser::Panel::new(&document).ok(),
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
        atom_scale: 1.0,
        atom_style: AtomStyle::default(),
        monochrome: false,
        progressive: None,
        backup: None,
        gestures: CanvasGestures::default(),
        pending: false,
        current_job: 0,
        pending_cif: None,
        cif_probe_serial: 0,
        next_job: 0,
        import: None,
        editable_backup: None,
        trajectory: None,
        timeline: required::<Element>(&document, "timeline")?,
        slider: slider.clone(),
        play: play.clone(),
        frame_label: required::<Element>(&document, "trajectory-label")?,
        bond_feature: BondFeature::new(&document)?,
        editor: EditorControls::new(&document)?,
        #[cfg(feature = "charge-density")]
        density: DensityPanel::new(&document)?,
        #[cfg(feature = "charge-density")]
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
        gpu.set_model(structure, display)
            .map_err(|error| JsValue::from_str(&error))?;
        app.summary.set_text_content(Some(&format!(
            "LiFePO₄ · {} 个原子 · 晶胞",
            app.structure.len()
        )));
        app.sync_lattice();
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
            let canceled = app.cancel_atom_move();
            if let Err(e) = app.request_edit(command) {
                app.editor
                    .status(&e.as_string().unwrap_or_else(|| "无法提交编辑。".into()));
            }
            drop(app);
            if canceled {
                schedule(&s);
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
    // View preference only: scientific coordinates and atom record layout stay put.
    if let (Ok(control), Ok(readout)) = (
        required::<HtmlInputElement>(&document, "atom-size"),
        required::<Element>(&document, "atom-size-readout"),
    ) {
        control.set_value("100");
        control.set_disabled(false);
        let s = state.clone();
        let slider = control.clone();
        listen(&control, "input", move |_: Event| {
            let value = slider.value_as_number();
            if !value.is_finite() {
                return;
            }
            let percent = value.clamp(50.0, 200.0);
            let scale = (percent / 100.0) as f32;
            let mut app = s.borrow_mut();
            if app.atom_scale == scale {
                return;
            }
            app.atom_scale = scale;
            app.pick_frame = None;
            app.camera_changed();
            let label = format!("{percent:.0}%");
            let _ = slider.set_attribute("aria-valuetext", &label);
            readout.set_text_content(Some(&label));
            drop(app);
            schedule(&s);
        })?;
    }
    for id in ["atom-style", "atom-palette"] {
        let field: Element = required(&document, id)?;
        field.remove_attribute("disabled")?;
        let select = field.clone();
        let s = state.clone();
        let note: Element = required(&document, "atom-style-note")?;
        listen(&field, "change", move |_: Event| {
            let Ok(value) = Reflect::get(&select, &"value".into()) else {
                return;
            };
            let mut app = s.borrow_mut();
            if id == "atom-style" {
                let filled = value.as_string().as_deref() == Some("space-fill");
                app.atom_style = if filled {
                    AtomStyle::SpaceFill
                } else {
                    AtomStyle::BallAndStick
                };
                app.invalidate_style_picking();
                if filled {
                    let _ = note.remove_attribute("hidden");
                } else {
                    let _ = note.set_attribute("hidden", "");
                }
            } else {
                app.monochrome = value.as_string().as_deref() == Some("mono");
            }
            drop(app);
            schedule(&s);
        })?;
    }
    feature_browser::bind(&state, &document)?;
    lattice_browser::bind(&state, &document, demo_source_count)?;
    cif_browser::bind(&state, &document)?;
    symmetry_browser::bind(&state, &document)?;
    slab_browser::bind(&state, &document)?;
    cif_browser::bind_draft(&state, &document)?;
    bind_file(&state, input.clone())?;
    bind_viewport_drop(&state, &canvas)?;
    #[cfg(feature = "png-ui")]
    {
        let app = state.clone();
        listen(&canvas, "atom3d-image-capture", move |_: Event| {
            schedule(&app)
        })?;
    }

    bind_samples(&state, &document)?;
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
        if s.borrow().wants_builtin_bonds() {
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
            Ok(model) => match app.replace_model("LiFePO₄", model, Some([true; 3]), None) {
                Ok(()) => app.set_status("已载入内置晶体。"),
                Err(error) => app.set_status(&error),
            },
            Err(e) => app.set_status(&e.to_string()),
        }
        drop(app);
        schedule(&s);
    })?;

    gesture_browser::bind(&state, &canvas, &document)?;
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
    schedule(&state);
    Ok(())
}
