//! CIF slab preparation in the inspector. Computation stays in structure WASM;
//! the UI retains only a scoped result report and Blob, never the atom array.
use super::symmetry_browser::{disabled, scope};
use super::*;

const IDS: [&str; 8] = [
    "slab-h",
    "slab-k",
    "slab-l",
    "slab-nu",
    "slab-nv",
    "slab-nw",
    "slab-cut",
    "slab-padding",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Key {
    job: u32,
    revision: u32,
    id: u32,
}

pub(super) struct Panel {
    fields: Vec<HtmlInputElement>,
    periodic: HtmlInputElement,
    prepare: Element,
    cancel: Element,
    save: Element,
    status: Element,
    scope: Cell<Option<(u32, u32)>>,
    sequence: Cell<u32>,
    pending: Cell<Option<Key>>,
    prepared: RefCell<Option<(Key, Blob)>>,
    owner: RefCell<Weak<RefCell<App>>>,
}
impl Panel {
    pub(super) fn new(doc: &Document) -> Result<Self, JsValue> {
        let fields = IDS
            .iter()
            .map(|id| required::<HtmlInputElement>(doc, id))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            fields,
            periodic: required(doc, "slab-periodic")?,
            prepare: required(doc, "slab-prepare")?,
            cancel: required(doc, "slab-cancel")?,
            save: required(doc, "slab-save")?,
            status: required(doc, "slab-status")?,
            scope: Cell::new(None),
            sequence: Cell::new(0),
            pending: Cell::new(None),
            prepared: RefCell::new(None),
            owner: RefCell::new(Weak::new()),
        })
    }
    fn note(&self, text: &str) {
        self.status.set_text_content(Some(text));
    }
    fn controls(&self) {
        let ready = self.scope.get().is_some();
        let busy = self.pending.get().is_some();
        for field in &self.fields {
            field.set_disabled(!ready || busy);
        }
        self.periodic.set_disabled(!ready || busy);
        disabled(&self.prepare, !ready || busy);
        disabled(&self.cancel, !busy);
        disabled(
            &self.save,
            !ready || busy || self.prepared.borrow().is_none(),
        );
    }
    fn invalidate(&self, text: &str) {
        self.pending.set(None);
        self.prepared.borrow_mut().take();
        self.note(text);
        self.controls();
    }
    pub(super) fn sync(&self, app: &App) {
        let next = scope(app);
        if self.scope.replace(next) != next {
            self.invalidate("尚未准备当前晶胞切面。");
        }
        self.controls();
    }
    fn changed(&self) {
        for f in &self.fields {
            let _ = f.remove_attribute("aria-invalid");
        }
        self.invalidate("参数已变化，请准备新切面。");
    }
    fn read(&self) -> Option<String> {
        let mut values = [0.0; 8];
        for (i, f) in self.fields.iter().enumerate() {
            let v = f.value_as_number();
            let valid = match i {
                0..=2 => (-512.0..=512.0).contains(&v) && v.fract() == 0.0,
                3..=5 => (1.0..=100_000.0).contains(&v) && v.fract() == 0.0,
                6 => (-1.0..=1.0).contains(&v),
                _ => (0.0..=10_000.0).contains(&v),
            };
            if !valid {
                let _ = f.set_attribute("aria-invalid", "true");
                let _ = f.focus();
                self.note(match i {
                    0..=2 => "Miller 指数须为 -512 至 512 的整数。",
                    3..=5 => "重复数须为 1 至 100000 的整数。",
                    6 => "起始切面须在 -1 至 1 个面间距内。",
                    _ => "法向附加厚度须在 0 至 10000 Å 内。",
                });
                return None;
            }
            let _ = f.remove_attribute("aria-invalid");
            values[i] = v;
        }
        let hkl = [values[0] as i32, values[1] as i32, values[2] as i32];
        if hkl == [0; 3] {
            let _ = self.fields[0].set_attribute("aria-invalid", "true");
            let _ = self.fields[0].focus();
            self.note("Miller 指数不能同时为零。");
            return None;
        }
        // All values have been validated as finite numbers, integers or
        // boolean. Avoid pulling the generic JSON serializer into the UI lane.
        Some(format!(
            "{{\"miller\":[{},{},{}],\"repeats\":[{},{},{}],\"termination\":{:e},\"padding\":{:e},\"normalPeriodic\":{}}}",
            hkl[0],hkl[1],hkl[2],values[3] as u32,values[4] as u32,values[5] as u32,values[6],values[7],self.periodic.checked()
        ))
    }
    fn prepare(&self, app: &App) {
        self.sync(app);
        let Some((job, revision)) = self.scope.get() else {
            return;
        };
        if self.pending.get().is_some() {
            return;
        }
        self.prepared.borrow_mut().take();
        self.controls();
        let Some(request) = self.read() else {
            return;
        };
        let Some(id) = self.sequence.get().checked_add(1) else {
            return;
        };
        self.sequence.set(id);
        let key = Key { job, revision, id };
        let packet = Object::new();
        if set_field(&packet, "kind", "cif-slab-prepare".into())
            .and_then(|_| set_field(&packet, "requestId", id.into()))
            .and_then(|_| set_field(&packet, "cifRevision", revision.into()))
            .and_then(|_| set_field(&packet, "request", request.into()))
            .and_then(|_| app.import.as_ref().ok_or(JsValue::NULL)?.send(&packet))
            .is_err()
        {
            self.note("无法读取当前晶胞，请重试。");
            return;
        }
        self.pending.set(Some(key));
        self.note("正在生成独立切面…");
        self.controls();
        let owner = self.owner.borrow().clone();
        let timeout = Closure::once_into_js(move || {
            if let Some(state) = owner.upgrade() {
                if let Some(panel) = &state.borrow().slab_panel {
                    if panel.pending.get() == Some(key) {
                        panel.invalidate("准备超时，请减小重复数后重试。");
                    }
                }
            }
        });
        if app
            .window
            .set_timeout_with_callback_and_timeout_and_arguments_0(timeout.unchecked_ref(), 30_000)
            .is_err()
        {
            self.invalidate("无法启动准备计时，请重试。");
        }
    }
    pub(super) fn reply(&self, app: &App, msg: &JsValue, error: bool) {
        self.sync(app);
        let Some(key) = self.pending.get() else {
            return;
        };
        if self.scope.get() != Some((key.job, key.revision))
            || number(msg, "requestId") != Some(key.id)
            || number(msg, "cifRevision") != Some(key.revision)
        {
            return;
        }
        if error {
            let why = Reflect::get(msg, &"error".into())
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_default();
            let note = if why.contains("100,000") {
                "切面最多支持 100000 个位点，请减小重复数。"
            } else if why.contains("file-declared bond") {
                "此文件含有声明的键，暂不支持无损切面副本。"
            } else if why.contains("ordered") || why.contains("coincident") {
                "切面要求有序、无部分占据和重合的有效位点。"
            } else if why.contains("oxidation") {
                "暂不支持混合已知与未知氧化态的切面副本。"
            } else {
                "切面几何或参数未通过校验，请调整后重试。"
            };
            self.invalidate(note);
            return;
        }
        let result = (|| {
            let report = Reflect::get(msg, &"report".into()).ok()?;
            let sites = number(&report, "sites").filter(|n| (1..=100_000).contains(n))?;
            let height = nonnegative(&report, "projectedHeight")?;
            let gap = nonnegative(&report, "planeGap")?;
            let area = nonnegative(&report, "area")?;
            let size = nonnegative(&report, "bytes")?;
            let blob = Reflect::get(msg, &"blob".into())
                .ok()?
                .dyn_into::<Blob>()
                .ok()?;
            if size != blob.size() || !(1.0..=32.0 * 1024.0 * 1024.0).contains(&size) {
                return None;
            }
            Some((blob,format!("{sites} 位点 · 面积 {area:.3} Å² · 法向盒高 {height:.3} Å · 核面间隙 {gap:.3} Å。{}",if self.periodic.checked(){"法向周期。"}else{"法向非周期。"})))
        })();
        self.pending.set(None);
        if let Some((blob, note)) = result {
            self.prepared.replace(Some((key, blob)));
            self.note(&note);
        } else {
            self.note("切面结果不完整，未生成下载。");
        }
        self.controls();
    }
    fn save(&self, app: &App) {
        self.sync(app);
        if self.pending.get().is_some() {
            return;
        }
        let ready = self.prepared.borrow();
        let Some((key, blob)) = ready.as_ref() else {
            return;
        };
        if self.scope.get() != Some((key.job, key.revision)) {
            return;
        }
        let filename = format!("atom-3d-slab-{}.extxyz", js_sys::Date::now() as u64);
        if app.download_derived(blob, &filename).is_ok() {
            self.note("已发起新 ExtXYZ 下载，当前结构及原文件未改变。");
        } else {
            self.note("无法开始下载，准备好的副本已保留。");
        }
    }
}

pub(super) fn bind(state: &State, doc: &Document) -> Result<(), JsValue> {
    if let Some(panel) = &state.borrow().slab_panel {
        panel.owner.replace(Rc::downgrade(state));
    } else {
        return Ok(());
    }
    for id in IDS
        .into_iter()
        .chain(["slab-periodic", "slab-prepare", "slab-cancel", "slab-save"])
    {
        let owner = Rc::downgrade(state);
        let node: Element = required(doc, id)?;
        let input = IDS.contains(&id) || id == "slab-periodic";
        let cb = Closure::<dyn FnMut(Event)>::new(move |_| {
            if let Some(state) = owner.upgrade() {
                let app = state.borrow();
                if let Some(panel) = &app.slab_panel {
                    match id {
                        "slab-prepare" => panel.prepare(&app),
                        "slab-cancel" => panel.invalidate("已取消准备，不提供下载。"),
                        "slab-save" => panel.save(&app),
                        _ => panel.changed(),
                    }
                }
            }
        });
        node.add_event_listener_with_callback(
            if input { "input" } else { "click" },
            cb.as_ref().unchecked_ref(),
        )?;
        cb.forget();
    }
    Ok(())
}
