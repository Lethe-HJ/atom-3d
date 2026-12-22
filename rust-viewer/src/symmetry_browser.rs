//! Opt-in, read-only CIF symmetry inspection. The structure worker owns input
//! geometry; a distinct cancellable Worker owns the solver and its allocation.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Key {
    job: u32,
    revision: u32,
    id: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Detect,
    Primitive,
    Conventional,
}
impl Mode {
    fn wire(self) -> &'static str {
        match self {
            Self::Detect => "detect",
            Self::Primitive => "primitive",
            Self::Conventional => "conventional",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Detect => "对称性",
            Self::Primitive => "精修原胞",
            Self::Conventional => "精修常规晶胞",
        }
    }
}

struct Pending {
    key: Key,
    tolerance: f64,
    mode: Mode,
    waiting_copy: bool,
    worker: Option<WorkerEndpoint>,
}

pub(super) struct Panel {
    detect: Element,
    cancel: Element,
    prepare: [Element; 2],
    save: Element,
    tolerance: HtmlInputElement,
    status: Element,
    owner: RefCell<Weak<RefCell<App>>>,
    sequence: Cell<u32>,
    shown: Cell<Option<(u32, u32)>>,
    pending: RefCell<Option<Pending>>,
    prepared: RefCell<Option<(Key, Mode, Blob)>>,
}

pub(super) fn disabled(node: &Element, value: bool) {
    if value {
        let _ = node.set_attribute("disabled", "");
    } else {
        let _ = node.remove_attribute("disabled");
    }
}

pub(super) fn scope(app: &App) -> Option<(u32, u32)> {
    let s = app.progressive.as_ref()?.cif_session.as_ref()?;
    (!s.changing() && app.import.is_some()).then_some((app.current_job, s.revision))
}

fn field(msg: &JsValue, name: &str) -> Option<String> {
    Reflect::get(msg, &name.into()).ok()?.as_string()
}

impl Panel {
    pub(super) fn new(doc: &Document) -> Result<Self, JsValue> {
        Ok(Self {
            detect: required(doc, "symmetry-detect")?,
            cancel: required(doc, "symmetry-cancel")?,
            prepare: [
                required(doc, "standard-primitive")?,
                required(doc, "standard-conventional")?,
            ],
            save: required(doc, "standard-save")?,
            tolerance: required(doc, "symmetry-tolerance")?,
            status: required(doc, "symmetry-status")?,
            owner: RefCell::new(Weak::new()),
            sequence: Cell::new(0),
            shown: Cell::new(None),
            pending: RefCell::new(None),
            prepared: RefCell::new(None),
        })
    }

    pub(super) fn sync(&self, app: &App) {
        let key = scope(app);
        if self.shown.replace(key) != key {
            self.pending.borrow_mut().take();
            self.prepared.borrow_mut().take();
            self.note("尚未检测当前晶胞。");
        }
        self.controls(key.is_some());
    }

    fn note(&self, text: &str) {
        self.status.set_text_content(Some(text));
    }

    fn controls(&self, ready: bool) {
        let busy = self.pending.borrow().is_some();
        disabled(&self.detect, busy || !ready);
        disabled(&self.cancel, !busy);
        self.tolerance.set_disabled(busy || !ready);
        for action in &self.prepare {
            disabled(action, busy || !ready);
        }
        disabled(
            &self.save,
            busy || !ready || self.prepared.borrow().is_none(),
        );
    }

    fn finish(&self, key: Key, msg: &str) {
        if self.pending.borrow().as_ref().map(|p| p.key) != Some(key) {
            return;
        }
        self.pending.borrow_mut().take();
        self.note(msg);
        self.controls(self.shown.get().is_some());
    }

    fn request(&self, app: &App, mode: Mode) {
        self.sync(app);
        let Some((job, revision)) = scope(app) else {
            return;
        };
        if self.pending.borrow().is_some() {
            return;
        }
        let tolerance = self.tolerance.value_as_number();
        if !(1e-5..=0.1).contains(&tolerance) {
            let _ = self.tolerance.set_attribute("aria-invalid", "true");
            let _ = self.tolerance.focus();
            self.note("输入 0.00001 至 0.1 Å 的距离容差。");
            return;
        }
        let _ = self.tolerance.remove_attribute("aria-invalid");
        let Some(id) = self.sequence.get().checked_add(1) else {
            return;
        };
        self.sequence.set(id);
        let key = Key { job, revision, id };
        let request = Object::new();
        if set_field(&request, "requestId", id.into())
            .and_then(|_| set_field(&request, "cifRevision", revision.into()))
            .and_then(|_| set_field(&request, "kind", "cif-symmetry-input".into()))
            .and_then(|_| app.import.as_ref().ok_or(JsValue::NULL)?.send(&request))
            .is_err()
        {
            self.note("无法读取当前晶胞，重试检测。");
            return;
        }
        self.prepared.borrow_mut().take();
        self.pending.replace(Some(Pending {
            key,
            tolerance,
            mode,
            waiting_copy: false,
            worker: None,
        }));
        self.note("正在读取完整基胞…");
        self.controls(true);
        let owner = self.owner.borrow().clone();
        let timeout = Closure::once_into_js(move || {
            if let Some(state) = owner.upgrade() {
                if let Some(panel) = &state.borrow().symmetry_panel {
                    panel.finish(key, "检测超时。可重试或换用更小的基胞。");
                }
            }
        });
        if app
            .window
            .set_timeout_with_callback_and_timeout_and_arguments_0(timeout.unchecked_ref(), 30_000)
            .is_err()
        {
            self.finish(key, "无法启动检测计时，重试检测。");
        }
    }

    fn solver(&self, app: &App, msg: &JsValue, error: bool) {
        self.sync(app);
        let Some((job, revision)) = scope(app) else {
            return;
        };
        let Some(id) = number(msg, "requestId") else {
            return;
        };
        let key = Key { job, revision, id };
        let (tolerance, mode) = match self.pending.borrow().as_ref() {
            Some(p)
                if p.key == key
                    && p.worker.is_none()
                    && !p.waiting_copy
                    && number(msg, "cifRevision") == Some(revision) =>
            {
                (p.tolerance, p.mode)
            }
            _ => return,
        };
        if error {
            let reason = field(msg, "error").unwrap_or_default();
            let text = if reason.contains("occupancy") {
                "晶胞包含部分占位或无序组，暂不检测。"
            } else if reason.contains("coincident") {
                "晶胞包含位置重合的占位，暂不检测。"
            } else if reason.contains("8192") {
                "基胞超过 8,192 个展开位点，暂不检测。"
            } else {
                "无法读取可用于检测的基胞。"
            };
            self.finish(key, text);
            return;
        }
        let Ok(cell) = Reflect::get(msg, &"cell".into()) else {
            self.finish(key, "基胞数据不完整，重试检测。");
            return;
        };
        let owner = self.owner.borrow().clone();
        let error_owner = owner.clone();
        let path = WorkerProgram::Symmetry;
        let launched = WorkerEndpoint::launch(
            path,
            move |message| {
                if let Some(state) = owner.upgrade() {
                    let app = state.borrow();
                    if let Some(panel) = &app.symmetry_panel {
                        panel.result(&app, key, tolerance, mode, &message);
                    }
                }
            },
            move |_| {
                // Release the endpoint after the browser's startup-error
                // handler unwinds, not while it dispatches a module error.
                let error_owner = error_owner.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    if let Some(state) = error_owner.upgrade() {
                        let app = state.borrow();
                        if let Some(panel) = &app.symmetry_panel {
                            panel.sync(&app);
                            panel.finish(key, "检测模块加载失败，当前结构未改变。可重试。");
                        }
                    }
                });
            },
        );
        let Ok(worker) = launched else {
            self.finish(key, "无法启动检测，当前结构未改变。可重试。");
            return;
        };
        let request = Object::new();
        if set_field(&request, "requestId", id.into())
            .and_then(|_| set_field(&request, "cifRevision", revision.into()))
            .and_then(|_| set_field(&request, "tolerance", tolerance.into()))
            .and_then(|_| set_field(&request, "mode", mode.wire().into()))
            .and_then(|_| set_field(&request, "cell", cell))
            .and_then(|_| worker.send(&request))
            .is_err()
        {
            self.finish(key, "无法发送基胞，重试检测。");
            return;
        }
        if let Some(p) = self.pending.borrow_mut().as_mut() {
            p.worker = Some(worker);
        }
        self.note(if mode == Mode::Detect {
            "正在检测对称性…"
        } else {
            "正在精修并准备独立晶胞副本…"
        });
    }

    fn result(&self, app: &App, key: Key, requested: f64, mode: Mode, msg: &JsValue) {
        self.sync(app);
        if scope(app) != Some((key.job, key.revision))
            || number(msg, "requestId") != Some(key.id)
            || number(msg, "cifRevision") != Some(key.revision)
        {
            return;
        }
        let kind = field(msg, "kind");
        if mode != Mode::Detect && kind.as_deref() == Some("symmetry-standard-result") {
            let mut pending = self.pending.borrow_mut();
            let Some(p) = pending.as_mut().filter(|p| p.key == key && !p.waiting_copy) else {
                return;
            };
            let request = Object::new();
            let sent = Reflect::get(msg, &"copy".into())
                .and_then(|v| set_field(&request, "copy", v))
                .and_then(|_| set_field(&request, "requestId", key.id.into()))
                .and_then(|_| set_field(&request, "cifRevision", key.revision.into()))
                .and_then(|_| set_field(&request, "kind", "cif-standard-prepare".into()))
                .and_then(|_| app.import.as_ref().ok_or(JsValue::NULL)?.send(&request));
            p.waiting_copy = sent.is_ok();
            p.worker.take();
            drop(pending);
            if sent.is_err() {
                self.finish(key, "无法准备晶胞副本，原结构未改变。");
            }
            return;
        }
        if kind.as_deref() != Some("symmetry-result") || mode != Mode::Detect {
            self.finish(
                key,
                if field(msg, "reason").as_deref() == Some("module") {
                    "检测模块加载失败，当前结构未改变。可重试。"
                } else {
                    "未能在该容差下检测对称性。可调整容差重试。"
                },
            );
            return;
        }
        let result = (|| {
            let group = number(msg, "number").filter(|n| (1..=230).contains(n))?;
            let symbol = field(msg, "symbol").filter(|s| !s.is_empty() && s.len() <= 32)?;
            let ops = number(msg, "operations").filter(|n| *n > 0)?;
            let actual = nonnegative(msg, "actualTolerance").filter(|n| *n > 0.)?;
            let tolerance = if (requested - actual).abs() < 1e-10 {
                format!("容差 {actual:.5} Å")
            } else {
                format!("请求 {requested:.5} Å，实际 {actual:.5} Å")
            };
            Some(format!(
                "推断：{symbol}（#{group}），{ops} 项操作。{tolerance}。"
            ))
        })();
        self.finish(
            key,
            &result.unwrap_or_else(|| "检测结果不完整，当前结构未改变。".into()),
        );
    }
    fn standard_ready(&self, app: &App, msg: &JsValue, error: bool) {
        self.sync(app);
        let Some((job, revision)) = scope(app) else {
            return;
        };
        let Some(id) = number(msg, "requestId") else {
            return;
        };
        let key = Key { job, revision, id };
        let mode = match self.pending.borrow().as_ref() {
            Some(p)
                if p.key == key
                    && p.waiting_copy
                    && number(msg, "cifRevision") == Some(revision) =>
            {
                p.mode
            }
            _ => return,
        };
        if error {
            let reason = field(msg, "error").unwrap_or_default();
            self.finish(
                key,
                if reason.contains("file-declared bond") {
                    "此文件含有声明的键，暂不支持生成精修副本。"
                } else {
                    "精修结果未通过晶胞或化学类型校验，未生成副本。"
                },
            );
            return;
        }
        let result = (|| {
            let report = Reflect::get(msg, &"report".into()).ok()?;
            if field(&report, "kind").as_deref() != Some(mode.wire()) {
                return None;
            }
            let source = number(&report, "sourceSites").filter(|n| *n > 0)?;
            let derived = number(&report, "derivedSites").filter(|n| *n > 0)?;
            let v0 = nonnegative(&report, "sourceVolume").filter(|n| *n > 0.)?;
            let v1 = nonnegative(&report, "derivedVolume").filter(|n| *n > 0.)?;
            let blob = Reflect::get(msg, &"blob".into())
                .ok()?
                .dyn_into::<Blob>()
                .ok()?;
            if !(1.0..=32.0 * 1024.0 * 1024.0).contains(&blob.size()) {
                return None;
            }
            Some((
                blob,
                format!(
                    "{}已准备：{source} → {derived} 位点，{v0:.3} → {v1:.3} Å³。可下载新 CIF。",
                    mode.label()
                ),
            ))
        })();
        if let Some((blob, summary)) = result {
            self.prepared.replace(Some((key, mode, blob)));
            self.finish(key, &summary);
        } else {
            self.finish(key, "精修副本不完整，未生成下载。");
        }
    }

    fn save(&self, app: &App) {
        self.sync(app);
        if self.pending.borrow().is_some() {
            return;
        }
        let prepared = self.prepared.borrow();
        let Some((key, mode, blob)) = prepared.as_ref() else {
            return;
        };
        if scope(app) != Some((key.job, key.revision)) {
            return;
        }
        let filename = format!(
            "atom-3d-standard-{}-{}.cif",
            mode.wire(),
            js_sys::Date::now() as u64
        );
        if app.download_derived(blob, &filename).is_ok() {
            self.note("已发起新 CIF 下载，当前结构和原文件未改变。");
        } else {
            self.note("无法开始下载，精修副本已保留。");
        }
    }
}

pub(super) fn bind(state: &State, doc: &Document) -> Result<(), JsValue> {
    if let Some(panel) = &state.borrow().symmetry_panel {
        panel.owner.replace(Rc::downgrade(state));
    } else {
        return Ok(());
    }
    for id in [
        "symmetry-detect",
        "symmetry-cancel",
        "standard-primitive",
        "standard-conventional",
        "standard-save",
    ] {
        let owner = Rc::downgrade(state);
        let node: Element = required(doc, id)?;
        let cb = Closure::<dyn FnMut(Event)>::new(move |_| {
            if let Some(state) = owner.upgrade() {
                let app = state.borrow();
                if let Some(panel) = &app.symmetry_panel {
                    match id {
                        "symmetry-detect" => panel.request(&app, Mode::Detect),
                        "standard-primitive" => panel.request(&app, Mode::Primitive),
                        "standard-conventional" => panel.request(&app, Mode::Conventional),
                        "standard-save" => panel.save(&app),
                        _ => {
                            let pending = panel.pending.borrow_mut().take();
                            if let Some(pending) = pending {
                                panel.note(if pending.mode == Mode::Detect {
                                    "已取消检测。"
                                } else {
                                    "已取消准备精修副本。"
                                });
                            }
                            panel.controls(scope(&app).is_some());
                        }
                    }
                }
            }
        });
        node.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref())?;
        cb.forget();
    }
    Ok(())
}

pub(super) fn input_ready(app: &App, message: &JsValue, error: bool) {
    if let Some(panel) = &app.symmetry_panel {
        panel.solver(app, message, error);
    }
}

pub(super) fn standard_ready(app: &App, message: &JsValue, error: bool) {
    if let Some(panel) = &app.symmetry_panel {
        panel.standard_ready(app, message, error);
    }
}
