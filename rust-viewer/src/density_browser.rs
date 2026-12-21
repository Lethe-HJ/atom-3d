//! Density UI and request lifecycle. The Worker owns the scientific grid.
use super::*;
use crate::{
    density_request::{SurfaceReply, SurfaceRequest, SurfaceRequests},
    feature_mesh::{MeshCommit, MeshOwner, MeshRevision},
    render_mesh::MeshGeometry,
    structure::Element as ChemicalElement,
    surface_bvh::surface_pick_fits,
};
use js_sys::Float32Array;

const FILE_LIMIT: f64 = 128. * 1024. * 1024.;

struct DensityJob {
    name: String,
    worker: WorkerEndpoint,
    volume: Option<DensityMeta>,
    requests: SurfaceRequests,
    pickable: Option<SurfaceRequest>,
}

struct DensityMeta {
    frame: Frame,
    low: f32,
    high: f32,
}

#[derive(Clone, Copy, PartialEq)]
struct ShownSurface {
    mesh: MeshRevision,
    rect: [f64; 4],
}

struct PendingPick {
    shown: ShownSurface,
    screen: SubmittedPickFrame,
    query: u32,
    far: f64,
}

fn canvas_rect(rect: &web_sys::DomRect) -> [f64; 4] {
    [rect.left(), rect.top(), rect.width(), rect.height()]
}

pub(super) struct DensityPanel {
    job: Option<DensityJob>,
    controls: Element,
    status: Element,
    info: Element,
    iso: HtmlInputElement,
    slider: HtmlInputElement,
    visible: HtmlInputElement,
    opacity: HtmlInputElement,
    opacity_label: Element,
    pick_controls: Element,
    pick_mode: HtmlInputElement,
    pick_result: Element,
    showing_pick_result: bool,
    submitted: Option<ShownSurface>,
    pending_pick: Option<PendingPick>,
    pick_serial: u32,
}

impl DensityPanel {
    pub(super) fn new(doc: &Document) -> Result<Self, JsValue> {
        Ok(Self {
            job: None,
            controls: required(doc, "density-controls")?,
            status: required(doc, "density-status")?,
            info: required(doc, "density-info")?,
            iso: required(doc, "density-iso")?,
            slider: required(doc, "density-slider")?,
            visible: required(doc, "density-visible")?,
            opacity: required(doc, "density-opacity")?,
            opacity_label: required(doc, "density-opacity-label")?,
            pick_controls: required(doc, "density-pick-controls")?,
            pick_mode: required(doc, "density-pick-mode")?,
            pick_result: required(doc, "density-pick-result")?,
            showing_pick_result: false,
            submitted: None,
            pending_pick: None,
            pick_serial: 0,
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

    fn pick_message(&mut self, text: &str) {
        if !text.is_empty() || self.showing_pick_result {
            self.pick_result.set_text_content(Some(text));
        }
        self.showing_pick_result = !text.is_empty();
    }

    pub(super) fn invalidate_pick(&mut self) {
        self.submitted = None;
        self.pending_pick = None;
        self.pick_message("");
    }

    pub(super) fn submitted(&mut self, mesh: Option<MeshRevision>, rect: &web_sys::DomRect) {
        self.submitted = mesh.map(|mesh| ShownSurface {
            mesh,
            rect: canvas_rect(rect),
        });
    }

    fn live_surface(app: &App, rect: &web_sys::DomRect) -> Option<(ShownSurface, SurfaceRequest)> {
        let shown = app.density.submitted?;
        let ready = app.density.job.as_ref()?.pickable?;
        let size = [app.canvas.width(), app.canvas.height()];
        if shown.mesh == ready.mesh
            && shown.mesh.owner.document == app.current_job
            && Some(shown.mesh) == app.feature_mesh.visible_revision()
            && shown.rect == canvas_rect(rect)
            && !app.gpu.is_lost()
            && app.pick_frame.as_ref()?.matches(
                app.pick_stamp(),
                &app.view,
                size,
                app.displayed_radii(),
            )
        {
            Some((shown, ready))
        } else {
            None
        }
    }

    /// Return true only when this click belongs to the explicitly chosen feature.
    pub(super) fn click(app: &mut App, rect: &web_sys::DomRect, ndc: Vec2) -> bool {
        if !app.density.pick_mode.checked() {
            return false;
        }
        app.density.pending_pick = None;
        let Some((shown, _)) = Self::live_surface(app, rect) else {
            app.density.pick_message("当前没有可点选的等值面。");
            return true;
        };
        let Some(ray) = app.pick_frame.as_ref().and_then(|frame| {
            frame.surface_ray(ndc, &app.display.points, app.structure.elements())
        }) else {
            app.density.pick_message("未点中可见等值面。");
            return true;
        };
        let Some(query) = app.density.pick_serial.checked_add(1) else {
            app.density
                .pick_message("等值面点选次数达到上限，请重新打开文件。");
            return true;
        };
        let panel = &mut app.density;
        panel.pick_serial = query;
        let send = (|| -> Result<(), JsValue> {
            let request = Object::new();
            write_owner(&request, shown.mesh.owner)?;
            set_field(&request, "kind", "surface-ray".into())?;
            set_field(&request, "seq", shown.mesh.revision.into())?;
            set_field(&request, "query", query.into())?;
            set_field(&request, "ray", Float64Array::from(ray.as_slice()).into())?;
            panel
                .job
                .as_ref()
                .expect("live surface job")
                .worker
                .send(&request)
        })();
        if send.is_ok() {
            panel.pending_pick = Some(PendingPick {
                shown,
                screen: app.pick_frame.as_ref().expect("live camera").clone(),
                query,
                far: ray[7],
            });
            panel.pick_message("正在点选等值面…");
        } else {
            panel.pick_message("无法向 Worker 请求等值面点选。");
        }
        true
    }

    fn clear(app: &mut App) {
        let job = app.density.job.take();
        if job.is_some() || app.canvas.has_attribute("data-density-state") {
            if let Some(job) = job {
                app.feature_mesh.close(&mut app.gpu, job.requests.owner());
            }
            feature_browser::document(app, DocumentEvent::DensityClosed);
            let p = &mut app.density;
            p.invalidate_pick();
            p.pick_mode.set_checked(false);
            p.pick_mode.set_disabled(true);
            let _ = p.pick_controls.set_attribute("hidden", "");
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
    let frame = [
        meta.frame.center.x,
        meta.frame.center.y,
        meta.frame.center.z,
        meta.frame.scale,
    ];
    let mut sent = false;
    if !job.requests.start(|request| {
        let result = (|| -> Result<(), JsValue> {
            let req = Object::new();
            set_field(&req, "kind", "surface".into())?;
            write_owner(&req, request.mesh.owner)?;
            set_field(&req, "seq", request.mesh.revision.into())?;
            set_field(&req, "iso", f64::from(request.iso).into())?;
            set_field(&req, "frame", Float64Array::from(frame.as_slice()).into())?;
            job.worker.send(&req)
        })();
        sent = result.is_ok();
        sent
    }) {
        return Err(JsValue::from_str("无法向 Worker 请求等值面。"));
    }
    if !sent {
        return Ok(());
    }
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
    if !job.requests.want(value) {
        return;
    }
    job.pickable = None;
    app.density.invalidate_pick();
    app.density.controls_set_value(value);
    if request_surface(app).is_err() {
        app.density.status("无法向 Worker 请求等值面。");
    }
}

fn fail_open(app: &mut App, text: &str) {
    if app.editable_backup.is_some() {
        app.rollback_replacement();
    } else {
        DensityPanel::clear(app);
    }
    set_state(app, "error");
    app.density.status(text);
}

fn mesh_error(app: &App, text: &str) {
    for attr in ["triangles", "vertices", "iso", "ms", "upload-ms"] {
        let _ = app.canvas.remove_attribute(&format!("data-density-{attr}"));
    }
    set_state(app, "mesh-error");
    app.density.status(text);
}

fn write_owner(packet: &Object, owner: MeshOwner) -> Result<(), JsValue> {
    set_field(packet, "document", owner.document.into())?;
    set_field(packet, "instance", owner.instance.into())
}

fn pick_reply(app: &mut App, owner: MeshOwner, packet: &JsValue, kind: &str) {
    let Some(pending) = &app.density.pending_pick else {
        return;
    };
    if number(packet, "query") != Some(pending.query)
        || owner != pending.shown.mesh.owner
        || number(packet, "seq") != Some(pending.shown.mesh.revision)
    {
        return;
    }
    let pending = app.density.pending_pick.take().expect("matching click");
    let rect = app.canvas.get_bounding_client_rect();
    let Some((shown, request)) = DensityPanel::live_surface(app, &rect) else {
        return;
    };
    if !app.density.pick_mode.checked()
        || shown != pending.shown
        || !pending.screen.matches(
            app.pick_stamp(),
            &app.view,
            [app.canvas.width(), app.canvas.height()],
            app.displayed_radii(),
        )
    {
        return;
    }
    let panel = &mut app.density;
    let field = |k: &str| Reflect::get(packet, &k.into()).ok();
    if kind != "surface-hit" {
        panel.pick_message("当前等值面无法点选。");
        return;
    }
    let iso = field("iso").and_then(|v| v.as_f64());
    let values = field("hit")
        .and_then(|v| v.dyn_into::<Float64Array>().ok())
        .filter(|v| matches!(v.length(), 0 | 4))
        .map(|v| v.to_vec());
    match values.as_deref() {
        Some(values) if iso == Some(f64::from(request.iso)) => match values {
            [] => panel.pick_message("未点中可见等值面。"),
            &[distance, a, b, c]
                if (0.0..=pending.far).contains(&distance)
                    && [a, b, c].iter().all(|v| (-1e-5..=1.0 + 1e-5).contains(v)) =>
            {
                panel.pick_message(&format!(
                    "等值 {:.6} 电子/Å³ · 分数坐标 ({a:.6}, {b:.6}, {c:.6})",
                    request.iso
                ));
            }
            _ => panel.pick_message("等值面点选返回无效数据。"),
        },
        _ => panel.pick_message("等值面点选返回无效数据。"),
    }
}

fn message(app: &mut App, owner: MeshOwner, m: JsValue) -> Result<(), String> {
    if number(&m, "document") != Some(owner.document)
        || number(&m, "instance") != Some(owner.instance)
    {
        return Ok(());
    }
    let bad = || "电荷密度 Worker 返回无效数据。".to_string();
    let field = |k: &str| Reflect::get(&m, &k.into()).map_err(|_| bad());
    let kind = field("kind")?.as_string().ok_or_else(bad)?;
    match kind.as_str() {
        "surface-hit" | "surface-ray-stale" | "surface-ray-error" | "surface-ray-unavailable" => {
            pick_reply(app, owner, &m, &kind);
            Ok(())
        }
        "ready" => {
            let job = app.density.job.as_ref().ok_or_else(bad)?;
            if job.volume.is_some() {
                return Ok(());
            }
            let name = job.name.clone();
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
            app.replace_model(&name, model, Some([true; 3]), Some(frame))?;
            feature_browser::document(app, DocumentEvent::DensityReady);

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
            job.requests.want(init);
            panel.iso.set_min(&lo.to_string());
            panel.iso.set_max(&hi.to_string());
            panel.slider.set_min(&lo.to_string());
            panel.slider.set_max(&hi.to_string());
            panel.controls_set_value(init);
            panel.visible.set_checked(true);
            let _ = panel.controls.remove_attribute("disabled");
            let _ = panel.pick_controls.remove_attribute("hidden");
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
            let Some(revision) = number(&m, "seq") else {
                return Ok(());
            };
            let Some(iso) = field("iso")?.as_f64() else {
                return Ok(());
            };
            let reply = match job.requests.finish(MeshRevision { owner, revision }, iso) {
                SurfaceReply::Ignore => return Ok(()),
                SurfaceReply::Superseded => return request_surface(app).map_err(|_| bad()),
                SurfaceReply::Latest(reply) => reply,
            };
            if kind == "surface-error" {
                app.feature_mesh.remove(&mut app.gpu, reply.mesh);
                mesh_error(
                    app,
                    &format!(
                        "等值面生成失败：{}",
                        field("error")?.as_string().unwrap_or_default()
                    ),
                );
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
            let alpha = app.density.opacity();
            match app.feature_mesh.apply(
                &mut app.gpu,
                reply.mesh,
                MeshGeometry {
                    positions: mesh_pos,
                    normals: mesh_norm,
                    indices: &indices,
                },
                alpha,
            ) {
                MeshCommit::Applied => {}
                MeshCommit::Stale => return Ok(()),
                MeshCommit::Rejected => {
                    mesh_error(app, "WebGPU 无法接收此等值面。");
                    return Ok(());
                }
            }
            let fits = surface_pick_fits(vertices as usize, triangles as usize);
            let pickable = triangles != 0 && fits;
            app.density.job.as_mut().expect("mesh job").pickable = pickable.then_some(reply);
            if !pickable {
                app.density.pick_mode.set_checked(false);
            }
            app.density.pick_mode.set_disabled(!pickable);
            app.metric("data-density-upload-ms", app.now() - upload_start);
            let _ = app
                .canvas
                .set_attribute("data-density-vertices", &vertices.to_string());
            let _ = app
                .canvas
                .set_attribute("data-density-triangles", &triangles.to_string());
            let _ = app
                .canvas
                .set_attribute("data-density-iso", &reply.iso.to_string());
            let ms = nonnegative(&m, "ms").unwrap_or(0.);
            app.metric("data-density-ms", ms);
            set_state(app, "ready");
            if triangles == 0 {
                app.density.status("该阈值下没有可绘制的等值面。");
            } else {
                app.density.status(&format!(
                    "{triangles} 个三角形 · Worker {ms:.1} ms · 单晶胞，边界裁切{}",
                    if fits {
                        ""
                    } else {
                        " · 网格超出点选预算"
                    }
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
    let scope = {
        let mut app = state.borrow_mut();
        app.begin_replacement();
        set_state(&app, "reading");
        app.density.status("正在读取并解析 CHGCAR…");
        let document = app.current_job;
        let Some(scope) = app.feature_mesh.open(document) else {
            fail_open(&mut app, "无法创建等值面会话。");
            return Err(JsValue::from_str("无法创建等值面会话。"));
        };
        scope
    };
    let weak = Rc::downgrade(state);
    let error_owner = Rc::downgrade(state);
    let start = (|| -> Result<(), JsValue> {
        let worker = WorkerEndpoint::launch(
            WorkerProgram::Density,
            move |data| {
                let Some(state) = weak.upgrade() else {
                    return;
                };
                let mut app = state.borrow_mut();
                if app.current_job != scope.document
                    || !app
                        .density
                        .job
                        .as_ref()
                        .is_some_and(|job| job.requests.owner() == scope)
                {
                    return;
                }
                if let Err(error) = message(&mut app, scope, data) {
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
                if app.current_job == scope.document
                    && app
                        .density
                        .job
                        .as_ref()
                        .is_some_and(|job| job.requests.owner() == scope)
                {
                    fail_open(&mut app, &format!("电荷密度 Worker 错误：{error}"));
                    drop(app);
                    schedule(&state);
                }
            },
        )?;
        let request = Object::new();
        set_field(&request, "kind", "open".into())?;
        write_owner(&request, scope)?;
        if let Some(file) = file {
            set_field(&request, "file", file.into())?;
        } else {
            set_field(&request, "sample", true.into())?;
        }
        worker.send(&request)?;
        state.borrow_mut().density.job = Some(DensityJob {
            name,
            worker,
            volume: None,
            requests: SurfaceRequests::new(scope),
            pickable: None,
        });
        Ok(())
    })();
    if start.is_err() {
        let mut app = state.borrow_mut();
        fail_open(&mut app, "无法启动电荷密度 Worker。");
    }
    schedule(state);
    start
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
    let pick_mode = state.borrow().density.pick_mode.clone();
    let s = state.clone();
    listen(&pick_mode, "change", move |_: Event| {
        let mut app = s.borrow_mut();
        app.density.pending_pick = None;
        app.density.pick_message("");
    })?;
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
            if let Some(owner) = app.density.job.as_ref().map(|job| job.requests.owner()) {
                let app = &mut *app;
                app.feature_mesh.opacity(&mut app.gpu, owner, alpha);
            }
            app.density.invalidate_pick();
            drop(app);
            schedule(&s);
        })?;
    }
    file.set_disabled(false);
    sample.remove_attribute("disabled")
}

pub(super) fn lifecycle(app: &mut App, event: DocumentEvent) {
    if let DocumentEvent::Close = event {
        DensityPanel::clear(app);
    }
}
