//! Opt-in, read-only CIF symmetry inspection. The structure worker owns input
//! geometry; a distinct cancellable Worker owns the solver and its allocation.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Key {
    job: u32,
    revision: u32,
    id: u32,
}

struct Pending {
    key: Key,
    tolerance: f64,
    worker: Option<WorkerEndpoint>,
}

pub(super) struct Panel {
    detect: Element,
    cancel: Element,
    tolerance: HtmlInputElement,
    status: Element,
    owner: RefCell<Weak<RefCell<App>>>,
    sequence: Cell<u32>,
    shown: Cell<Option<(u32, u32)>>,
    pending: RefCell<Option<Pending>>,
}

fn disabled(node: &Element, value: bool) {
    if value {
        let _ = node.set_attribute("disabled", "");
    } else {
        let _ = node.remove_attribute("disabled");
    }
}

fn scope(app: &App) -> Option<(u32, u32)> {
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
            tolerance: required(doc, "symmetry-tolerance")?,
            status: required(doc, "symmetry-status")?,
            owner: RefCell::new(Weak::new()),
            sequence: Cell::new(0),
            shown: Cell::new(None),
            pending: RefCell::new(None),
        })
    }

    pub(super) fn sync(&self, app: &App) {
        let key = scope(app);
        if self.shown.replace(key) != key {
            self.pending.borrow_mut().take();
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
    }

    fn finish(&self, key: Key, msg: &str) {
        if self.pending.borrow().as_ref().map(|p| p.key) != Some(key) {
            return;
        }
        self.pending.borrow_mut().take();
        self.note(msg);
        self.controls(self.shown.get().is_some());
    }

    fn request(&self, app: &App) {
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
        self.pending.replace(Some(Pending {
            key,
            tolerance,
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
        let tolerance = match self.pending.borrow().as_ref() {
            Some(p)
                if p.key == key
                    && p.worker.is_none()
                    && number(msg, "cifRevision") == Some(revision) =>
            {
                p.tolerance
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
                        panel.result(&app, key, tolerance, &message);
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
        self.note("正在检测对称性…");
    }

    fn result(&self, app: &App, key: Key, requested: f64, msg: &JsValue) {
        self.sync(app);
        if scope(app) != Some((key.job, key.revision))
            || number(msg, "requestId") != Some(key.id)
            || number(msg, "cifRevision") != Some(key.revision)
        {
            return;
        }
        if field(msg, "kind").as_deref() != Some("symmetry-result") {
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
}

pub(super) fn bind(state: &State, doc: &Document) -> Result<(), JsValue> {
    if let Some(panel) = &state.borrow().symmetry_panel {
        panel.owner.replace(Rc::downgrade(state));
    } else {
        return Ok(());
    }
    for id in ["symmetry-detect", "symmetry-cancel"] {
        let owner = Rc::downgrade(state);
        let node: Element = required(doc, id)?;
        let cb = Closure::<dyn FnMut(Event)>::new(move |_| {
            if let Some(state) = owner.upgrade() {
                let app = state.borrow();
                if let Some(panel) = &app.symmetry_panel {
                    if id == "symmetry-detect" {
                        panel.request(&app);
                    } else {
                        panel.pending.borrow_mut().take();
                        panel.note("已取消检测。");
                        panel.controls(scope(&app).is_some());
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
