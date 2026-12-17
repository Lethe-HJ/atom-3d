//! Density UI and request lifecycle. The Worker owns the scientific grid.
use super::*;
use crate::{
    render_mesh::{MeshGeometry, MeshHandle},
    structure::Element as ChemicalElement,
};
use js_sys::Float32Array;

const FILE_LIMIT: f64 = 128. * 1024. * 1024.;

struct DensityJob {
    name: String,
    worker: WorkerEndpoint,
    volume: Option<DensityMeta>,
    next_seq: u32,
    running: Option<(u32, f32)>,
    wanted: f32,
}

struct DensityMeta {
    frame: Frame,
    low: f32,
    high: f32,
}

pub(super) struct DensityPanel {
    job: Option<DensityJob>,
    mesh: Option<MeshHandle>,
    controls: Element,
    status: Element,
    info: Element,
    iso: HtmlInputElement,
    slider: HtmlInputElement,
    visible: HtmlInputElement,
    opacity: HtmlInputElement,
    opacity_label: Element,
}

impl DensityPanel {
    pub(super) fn new(doc: &Document) -> Result<Self, JsValue> {
        Ok(Self {
            job: None,
            mesh: None,
            controls: required(doc, "density-controls")?,
            status: required(doc, "density-status")?,
            info: required(doc, "density-info")?,
            iso: required(doc, "density-iso")?,
            slider: required(doc, "density-slider")?,
            visible: required(doc, "density-visible")?,
            opacity: required(doc, "density-opacity")?,
            opacity_label: required(doc, "density-opacity-label")?,
        })
    }

    fn status(&self, text: &str) {
        self.status.set_text_content(Some(text));
    }

    fn opacity(&self) -> f32 {
        if self.visible.checked() {
            ((self.opacity.value_as_number() / 100.0) as f32).clamp(0., 1.)
        } else {
            0.
        }
    }

    fn remove_mesh(app: &mut App) {
        if let Some(mesh) = app.density.mesh.take() {
            app.gpu.remove_mesh(mesh);
        }
    }

    pub(super) fn clear(app: &mut App) {
        if app.density.job.take().is_some() || app.canvas.has_attribute("data-density-state") {
            DensityPanel::remove_mesh(app);
            app.bond_control.set_disabled(false);
            let p = &app.density;
            let _ = p.controls.set_attribute("disabled", "");
            let _ = p.info.set_attribute("hidden", "");
            p.status("打开 CHGCAR 或加载样本。文件只在浏览器中处理。");
            for attr in [
                "state",
                "triangles",
                "vertices",
                "iso",
                "ms",
                "grid",
                "integral",
                "visible",
                "upload-ms",
            ] {
                let _ = app.canvas.remove_attribute(&format!("data-density-{attr}"));
            }
        }
    }

    fn controls_set_value(&self, value: f32) {
        let value = value.to_string();
        self.iso.set_value(&value);
        self.slider.set_value(&value);
    }
}

fn meta_bounds(model: &Structure) -> [f64; 6] {
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    for p in model
        .positions()
        .iter()
        .copied()
        .chain(model.cell.into_iter().flat_map(cell_corners))
    {
        lo = lo.min(p);
        hi = hi.max(p);
    }
    [lo.x, lo.y, lo.z, hi.x, hi.y, hi.z]
}

fn set_state(app: &App, val: &str) {
    let _ = app.canvas.set_attribute("data-density-state", val);
}

fn request_surface(app: &mut App) -> Result<(), JsValue> {
    let Some(job) = &mut app.density.job else {
        return Ok(());
    };
    let Some(meta) = &job.volume else {
        return Ok(());
    };
    if job.running.is_some() {
        return Ok(());
    }
    let token = job.next_seq.wrapping_add(1);
    let req = Object::new();
    let frame = [
        meta.frame.center.x,
        meta.frame.center.y,
        meta.frame.center.z,
        meta.frame.scale,
    ];
    set_field(&req, "kind", "surface".into())?;
    set_field(&req, "seq", token.into())?;
    set_field(&req, "iso", f64::from(job.wanted).into())?;
    set_field(&req, "frame", Float64Array::from(frame.as_slice()).into())?;
    job.worker.send(&req)?;
    job.next_seq = token;
    job.running = Some((token, job.wanted));
    set_state(app, "computing");
    app.density
        .status("正在 Worker 中生成 Surface Nets 等值面…");
    Ok(())
}

fn update_threshold(app: &mut App, value: f64) {
    let Some(job) = &mut app.density.job else {
        return;
    };
    let Some(meta) = &job.volume else {
        return;
    };
    let (low, high) = (meta.low, meta.high);
    let value = value as f32;
    if !value.is_finite() || value < low || value > high {
        app.density
            .status(&format!("阈值需在 {low:.6} 至 {high:.6} 之间。"));
        return;
    }
    if job.wanted.to_bits() == value.to_bits() {
        return;
    }
    job.wanted = value;
    app.density.controls_set_value(value);
    if request_surface(app).is_err() {
        app.density.status("无法向 Worker 请求等值面。");
    }
}

fn fail_open(app: &mut App, text: &str) {
    DensityPanel::clear(app);
    set_state(app, "error");
    app.density.status(text);
}

fn message(app: &mut App, m: JsValue) -> Result<(), String> {
    let bad = || "电荷密度 Worker 返回无效数据。".to_string();
    let field = |k: &str| Reflect::get(&m, &k.into()).map_err(|_| bad());
    let kind = field("kind")?.as_string().ok_or_else(bad)?;
    match kind.as_str() {
        "ready" => {
            let name = app.density.job.as_ref().ok_or_else(bad)?.name.clone();
            let lattice = field("lattice")?
                .dyn_into::<Float64Array>()
                .map_err(|_| bad())?
                .to_vec();
            let xyz = field("positions")?
                .dyn_into::<Float64Array>()
                .map_err(|_| bad())?;
            let species = field("elements")?
                .dyn_into::<Uint8Array>()
                .map_err(|_| bad())?;
            let dims: [u32; 3] = field("dims")?
                .dyn_into::<Uint32Array>()
                .map_err(|_| bad())?
                .to_vec()
                .try_into()
                .map_err(|_| bad())?;
            let [lo, hi, integral]: [f64; 3] = field("statistics")?
                .dyn_into::<Float64Array>()
                .map_err(|_| bad())?
                .to_vec()
                .try_into()
                .map_err(|_| bad())?;
            if lattice.len() != 9
                || !lattice.iter().all(|v| v.is_finite())
                || !(1..=100_000).contains(&species.length())
                || xyz.length() != species.length() * 3
                || ![lo, hi, integral].iter().all(|v| v.is_finite())
                || lo > hi
                || dims.iter().any(|&d| d < 2)
            {
                return Err(bad());
            }
            let xyz = xyz.to_vec();
            if !xyz.iter().all(|v| v.is_finite()) {
                return Err(bad());
            }
            let elements = species
                .to_vec()
                .into_iter()
                .map(ChemicalElement::from_index)
                .collect::<Option<Vec<_>>>()
                .ok_or_else(bad)?;
            let mut model = Structure::from_sample(
                xyz.chunks_exact(3).map(DVec3::from_slice).collect(),
                elements,
            );
            model.cell = Some(std::array::from_fn(|i| {
                DVec3::from_slice(&lattice[i * 3..])
            }));
            let frame = Frame::from_bounds(meta_bounds(&model));
            app.replace_model(&name, model);
            let geometr = frame.display(&app.structure);
            app.gpu.set_model(&app.structure, &geometr);
            app.display = geometr;
            app.bonds_enabled = false;
            app.bond_control.set_checked(false);
            app.bond_control.set_disabled(true);
            app.bond_status
                .set_text_content(Some("CHGCAR 密度视图不推断原子键。"));

            let meta = DensityMeta {
                frame,
                low: lo as f32,
                high: hi as f32,
            };
            let init = if lo <= 0.2 && hi >= 0.2 {
                0.2
            } else {
                (lo + (hi - lo) * 0.37) as f32
            };
            let panel = &mut app.density;
            let job = panel.job.as_mut().ok_or_else(bad)?;
            job.volume = Some(meta);
            job.wanted = init;
            panel.iso.set_min(&lo.to_string());
            panel.iso.set_max(&hi.to_string());
            panel.slider.set_min(&lo.to_string());
            panel.slider.set_max(&hi.to_string());
            panel.controls_set_value(init);
            panel.visible.set_checked(true);
            let _ = panel.controls.remove_attribute("disabled");
            let _ = panel.info.remove_attribute("hidden");
            let [x, y, z] = dims;
            panel.info.set_text_content(Some(&format!(
                "{x} × {y} × {z} · 范围 {lo:.4} 至 {hi:.4} 电子/Å³ · 积分 {integral:.3} 电子"
            )));
            let _ = app
                .canvas
                .set_attribute("data-density-grid", &format!("{x}x{y}x{z}"));
            let _ = app
                .canvas
                .set_attribute("data-density-integral", &format!("{integral:.6}"));
            let _ = app.canvas.set_attribute("data-density-visible", "true");
            app.set_status("已读取 CHGCAR 的原子、晶胞和总电子密度。");
            request_surface(app).map_err(|_| "无法向 Worker 请求等值面。".into())
        }
        "surface" | "surface-error" => {
            let Some(job) = &mut app.density.job else {
                return Ok(());
            };
            let Some((expected, previous)) = job.running else {
                return Ok(());
            };
            if number(&m, "seq") != Some(expected) {
                return Ok(());
            }
            job.running = None;
            if job.wanted.to_bits() != previous.to_bits() {
                return request_surface(app).map_err(|_| bad());
            }
            if kind == "surface-error" {
                DensityPanel::remove_mesh(app);
                for attr in ["triangles", "vertices", "iso", "ms", "upload-ms"] {
                    let _ = app.canvas.remove_attribute(&format!("data-density-{attr}"));
                }
                set_state(app, "mesh-error");
                app.density.status(&format!(
                    "等值面生成失败：{}",
                    field("error")?.as_string().unwrap_or_default()
                ));
                return Ok(());
            }
            let pos = field("positions")?
                .dyn_into::<Float32Array>()
                .map_err(|_| bad())?;
            let normal = field("normals")?
                .dyn_into::<Float32Array>()
                .map_err(|_| bad())?;
            let ix = field("indices")?
                .dyn_into::<Uint32Array>()
                .map_err(|_| bad())?;
            if pos.length() != normal.length()
                || pos.length() % 3 != 0
                || pos.length() > 1_500_000
                || ix.length() % 3 != 0
                || ix.length() > 3_000_000
            {
                return Err(bad());
            }
            let vertices = pos.length() / 3;
            let triangles = ix.length() / 3;
            let positions = pos.to_vec();
            let normals = normal.to_vec();
            let indices = ix.to_vec();
            let mesh_pos = bytemuck::cast_slice::<f32, [f32; 3]>(&positions);
            let mesh_norm = bytemuck::cast_slice::<f32, [f32; 3]>(&normals);
            let upload_start = app.now();
            if app.density.mesh.is_none() {
                app.density.mesh = app.gpu.create_nearest_shell();
            }
            if !app.density.mesh.is_some_and(|handle| {
                app.gpu.update_mesh(
                    handle,
                    MeshGeometry {
                        positions: mesh_pos,
                        normals: mesh_norm,
                        indices: &indices,
                    },
                    app.density.opacity(),
                )
            }) {
                DensityPanel::remove_mesh(app);
                set_state(app, "mesh-error");
                app.density.status("WebGPU 无法接收此等值面。");
                return Ok(());
            }
            app.metric("data-density-upload-ms", app.now() - upload_start);
            let _ = app
                .canvas
                .set_attribute("data-density-vertices", &vertices.to_string());
            let _ = app
                .canvas
                .set_attribute("data-density-triangles", &triangles.to_string());
            let _ = app
                .canvas
                .set_attribute("data-density-iso", &previous.to_string());
            let ms = nonnegative(&m, "ms").unwrap_or(0.);
            app.metric("data-density-ms", ms);
            set_state(app, "ready");
            if triangles == 0 {
                app.density.status("该阈值下没有可绘制的等值面。");
            } else {
                app.density.status(&format!(
                    "{triangles} 个三角形 · Worker {ms:.1} ms · 单晶胞，边界裁切"
                ));
            }
            Ok(())
        }
        "error" => Err(field("error")?.as_string().unwrap_or_else(bad)),
        _ => Err(bad()),
    }
}

fn open(state: &State, name: String, file: Option<web_sys::File>) -> Result<(), JsValue> {
    if !state.borrow().may_replace_structure() {
        return Ok(());
    }
    let job = {
        let mut app = state.borrow_mut();
        cancel_import(&mut app);
        app.abandon_partial();
        set_state(&app, "reading");
        app.density.status("正在读取并解析 CHGCAR…");
        app.current_job
    };
    let weak = Rc::downgrade(state);
    let error_owner = Rc::downgrade(state);
    let owner = WorkerEndpoint::launch(
        WorkerProgram::Density,
        move |data| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            let mut app = state.borrow_mut();
            if app.current_job != job || app.density.job.is_none() {
                return;
            }
            if let Err(error) = message(&mut app, data) {
                fail_open(&mut app, &error);
            }
            drop(app);
            schedule(&state);
        },
        move |error| {
            let Some(state) = error_owner.upgrade() else {
                return;
            };
            let mut app = state.borrow_mut();
            if app.current_job == job && app.density.job.is_some() {
                fail_open(&mut app, &format!("电荷密度 Worker 错误：{error}"));
            }
        },
    )?;
    let request = Object::new();
    set_field(&request, "kind", "open".into())?;
    if let Some(file) = file {
        set_field(&request, "file", file.into())?;
    } else {
        set_field(&request, "sample", true.into())?;
    }
    owner.send(&request)?;
    state.borrow_mut().density.job = Some(DensityJob {
        name,
        worker: owner,
        volume: None,
        next_seq: 0,
        running: None,
        wanted: 0.,
    });
    Ok(())
}

pub(super) fn bind(state: &State, doc: &Document) -> Result<(), JsValue> {
    let file: HtmlInputElement = required(doc, "density-file")?;
    let sample: Element = required(doc, "density-sample")?;
    let s = state.clone();
    let input = file.clone();
    listen(&file, "change", move |_: Event| {
        let Some(file) = input.files().and_then(|v| v.get(0)) else {
            return;
        };
        input.set_value("");
        if !(0. < file.size() && file.size() <= FILE_LIMIT) {
            s.borrow()
                .density
                .status("CHGCAR 必须非空且不超过 128 MiB。");
            return;
        }
        if open(&s, file.name(), Some(file)).is_err() {
            fail_open(&mut s.borrow_mut(), "无法启动电荷密度 Worker。");
        }
    })?;
    let s = state.clone();
    listen(&sample, "click", move |_: Event| {
        if open(&s, "硅 · pyRho CHGCAR".into(), None).is_err() {
            fail_open(&mut s.borrow_mut(), "无法启动电荷密度 Worker。");
        }
    })?;
    let (iso, slider, visible, opacity) = {
        let app = state.borrow();
        let p = &app.density;
        (
            p.iso.clone(),
            p.slider.clone(),
            p.visible.clone(),
            p.opacity.clone(),
        )
    };
    for (control, event) in [(iso, "change"), (slider, "input")] {
        let input = control.clone();
        let s = state.clone();
        listen(&control, event, move |_: Event| {
            update_threshold(&mut s.borrow_mut(), input.value_as_number());
        })?;
    }
    for (control, event) in [(visible, "change"), (opacity, "input")] {
        let s = state.clone();
        listen(&control, event, move |_: Event| {
            let mut app = s.borrow_mut();
            let p = &app.density;
            let alpha = p.opacity();
            let _ = app
                .canvas
                .set_attribute("data-density-visible", &p.visible.checked().to_string());
            p.opacity_label
                .set_text_content(Some(&format!("{}%", p.opacity.value())));
            if let Some(mesh) = app.density.mesh {
                app.gpu.set_mesh_opacity(mesh, alpha);
            }
            drop(app);
            schedule(&s);
        })?;
    }
    file.set_disabled(false);
    sample.remove_attribute("disabled")
}
