//! Independent, opt-in Rust/WASM controller. The viewport renderer never
//! receives file contents, candidate arrays or interface computation.
use js_sys::{Object, Reflect};
use serde::Deserialize;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};
use wasm_bindgen::{prelude::*, JsCast};
use web_sys::{
    Blob, Document, Element, Event, File, HtmlAnchorElement, HtmlDialogElement, HtmlInputElement,
    HtmlSelectElement, MessageEvent, Url, Worker, WorkerOptions, WorkerType,
};

thread_local! {static PANEL:RefCell<Option<Rc<RefCell<Panel>>>>=const{RefCell::new(None)};}
const MAX_BYTES: f64 = 32. * 1024. * 1024.;

#[derive(Clone, Copy, PartialEq)]
enum Pending {
    Load(u32, u32, f64),
    Search(u32),
    Prepare(u32),
}
impl Pending {
    fn id(self) -> u32 {
        match self {
            Self::Load(id, ..) | Self::Search(id) | Self::Prepare(id) => id,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    id: u32,
    substrate_transform: [[i64; 2]; 2],
    film_transform: [[i64; 2]; 2],
    substrate_determinant: u32,
    film_determinant: u32,
    substrate_area: f64,
    film_area: f64,
    strain: [f64; 2],
    rotation_degrees: f64,
    sites: u32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    candidates: Vec<Candidate>,
    evaluated: u32,
    strain_side: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopyReport {
    sites: u32,
    bytes: u32,
    pbc: [bool; 3],
    gap: f64,
    padding: f64,
    height: f64,
    strain_side: String,
}

struct Endpoint {
    worker: Worker,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _error: Closure<dyn FnMut(Event)>,
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        self.worker.set_onmessage(None);
        self.worker.set_onerror(None);
        self.worker.terminate();
    }
}

struct Panel {
    doc: Document,
    dialog: HtmlDialogElement,
    substrate: HtmlInputElement,
    film: HtmlInputElement,
    det: HtmlInputElement,
    strain: HtmlInputElement,
    gap: HtmlInputElement,
    padding: HtmlInputElement,
    select: HtmlSelectElement,
    summary: Element,
    status: Element,
    search: Element,
    prepare: Element,
    save: Element,
    cancel: Element,
    worker: Option<Endpoint>,
    loaded: bool,
    revision: u32,
    sequence: u32,
    pending: Option<Pending>,
    search_id: Option<u32>,
    candidates: Vec<Candidate>,
    blob: Option<Blob>,
    owner: Weak<RefCell<Panel>>,
}
fn required<T: JsCast>(doc: &Document, id: &str) -> Result<T, JsValue> {
    doc.get_element_by_id(id)
        .ok_or(JsValue::from_str(id))?
        .dyn_into::<T>()
        .map_err(JsValue::from)
}
fn set(packet: &Object, key: &str, value: JsValue) -> Result<(), JsValue> {
    Reflect::set(packet, &key.into(), &value).map(|_| ())
}
fn field(v: &JsValue, key: &str) -> JsValue {
    Reflect::get(v, &key.into()).unwrap_or(JsValue::UNDEFINED)
}
fn id(v: &JsValue, key: &str) -> Option<u32> {
    let n = field(v, key).as_f64()?;
    (n.fract() == 0. && (1.0..=u32::MAX as f64).contains(&n)).then_some(n as u32)
}
fn decode<T: serde::de::DeserializeOwned>(v: &JsValue) -> Option<T> {
    serde_json::from_str(&js_sys::JSON::stringify(v).ok()?.as_string()?).ok()
}
fn disabled(e: &Element, v: bool) {
    if v {
        let _ = e.set_attribute("disabled", "");
    } else {
        let _ = e.remove_attribute("disabled");
    }
}

impl Panel {
    fn new(doc: Document) -> Result<Self, JsValue> {
        Ok(Self {
            dialog: required(&doc, "interface-dialog")?,
            substrate: required(&doc, "interface-substrate")?,
            film: required(&doc, "interface-film")?,
            det: required(&doc, "interface-det")?,
            strain: required(&doc, "interface-strain")?,
            gap: required(&doc, "interface-gap")?,
            padding: required(&doc, "interface-padding")?,
            select: required(&doc, "interface-candidate")?,
            summary: required(&doc, "interface-summary")?,
            status: required(&doc, "interface-status")?,
            search: required(&doc, "interface-search")?,
            prepare: required(&doc, "interface-prepare")?,
            save: required(&doc, "interface-save")?,
            cancel: required(&doc, "interface-cancel")?,
            doc,
            worker: None,
            loaded: false,
            revision: 0,
            sequence: 0,
            pending: None,
            search_id: None,
            candidates: Vec::new(),
            blob: None,
            owner: Weak::new(),
        })
    }
    fn note(&self, s: &str) {
        self.status.set_text_content(Some(s));
    }
    fn controls(&self) {
        let busy = self.pending.is_some();
        self.det.set_disabled(busy);
        self.strain.set_disabled(busy);
        self.select.set_disabled(busy || self.candidates.is_empty());
        self.gap.set_disabled(busy);
        self.padding.set_disabled(busy);
        disabled(&self.search, busy);
        disabled(&self.prepare, busy || self.candidates.is_empty());
        disabled(&self.save, busy || self.blob.is_none());
        disabled(&self.cancel, !busy);
    }
    fn clear_results(&mut self) {
        self.search_id = None;
        self.candidates.clear();
        self.blob = None;
        self.select.set_text_content(None);
        self.summary.set_text_content(Some("尚未搜索匹配项。"));
    }
    fn stop(&mut self) {
        self.worker.take();
        self.loaded = false;
        self.pending = None;
        self.clear_results();
        self.controls();
    }
    fn reset_files(&mut self) {
        self.stop();
        self.note("文件已变化，点击搜索匹配。");
    }
    fn settings_changed(&mut self) {
        if self.pending.is_some() {
            self.stop();
        } else {
            self.clear_results();
        }
        let _ = self.det.remove_attribute("aria-invalid");
        let _ = self.strain.remove_attribute("aria-invalid");
        self.note("搜索条件已变化，请重新搜索。");
        self.controls();
    }
    fn copy_changed(&mut self) {
        if self.pending.is_some() {
            self.stop();
        }
        self.blob = None;
        let _ = self.gap.remove_attribute("aria-invalid");
        let _ = self.padding.remove_attribute("aria-invalid");
        self.show_candidate();
        self.note("请选择参数，准备派生界面。");
        self.controls();
    }
    fn selected(&self) -> Option<&Candidate> {
        let i = self.select.value().parse::<u32>().ok()?;
        self.candidates.iter().find(|c| c.id == i)
    }
    fn show_candidate(&self) {
        if let Some(c) = self.selected() {
            let [[a, c1], [b, d]] = c.substrate_transform;
            let [[e, g], [f, h]] = c.film_transform;
            self.summary.set_text_content(Some(&format!(
                "{} 位点 · 基底面积 {:.3} Å² · 薄膜原面积 {:.3} Å²\n薄膜主应变 {:+.3}% / {:+.3}% · 旋转 {:+.2}°\n基底超胞 det={} [{a} {b}; {c1} {d}]\n薄膜超胞 det={} [{e} {f}; {g} {h}]",
                c.sites,c.substrate_area,c.film_area,c.strain[0]*100.,c.strain[1]*100.,c.rotation_degrees,c.substrate_determinant,c.film_determinant)));
        }
    }
    fn input(
        &self,
        e: &HtmlInputElement,
        lo: f64,
        hi: f64,
        integer: bool,
        label: &str,
    ) -> Option<f64> {
        let v = e.value_as_number();
        if !(lo..=hi).contains(&v) || integer && v.fract() != 0. {
            let _ = e.set_attribute("aria-invalid", "true");
            let _ = e.focus();
            self.note(label);
            None
        } else {
            let _ = e.remove_attribute("aria-invalid");
            Some(v)
        }
    }
    fn file(&self, e: &HtmlInputElement) -> Option<File> {
        let file = e.files().and_then(|v| v.get(0));
        if file
            .as_ref()
            .is_none_or(|f| !(1.0..=MAX_BYTES).contains(&f.size()))
        {
            let _ = e.set_attribute("aria-invalid", "true");
            let _ = e.focus();
            self.note("请选择有效的 ExtXYZ 切面文件（每个最多 32 MiB）。");
            None
        } else {
            let _ = e.remove_attribute("aria-invalid");
            file
        }
    }
    fn next(&mut self) -> Option<u32> {
        self.sequence = self.sequence.checked_add(1)?;
        Some(self.sequence)
    }
    fn packet(&self, kind: &str, id: u32) -> Result<Object, JsValue> {
        let p = Object::new();
        set(&p, "kind", kind.into())?;
        set(&p, "requestId", id.into())?;
        set(&p, "revision", self.revision.into())?;
        Ok(p)
    }
    fn send(&self, p: &Object) -> Result<(), JsValue> {
        self.worker
            .as_ref()
            .ok_or(JsValue::NULL)?
            .worker
            .post_message(p)
    }
    fn endpoint(&mut self) -> Result<(), JsValue> {
        let opts = WorkerOptions::new();
        opts.set_type(WorkerType::Module);
        let w = Worker::new_with_options("./interface-worker.js", &opts)?;
        let weak = self.owner.clone();
        let message = Closure::<dyn FnMut(MessageEvent)>::new(move |e: MessageEvent| {
            if let Some(p) = weak.upgrade() {
                p.borrow_mut().reply(e.data());
            }
        });
        let weak = self.owner.clone();
        let error = Closure::<dyn FnMut(Event)>::new(move |_| {
            if let Some(p) = weak.upgrade() {
                let mut p = p.borrow_mut();
                p.stop();
                p.note("界面计算模块加载失败，请重试。");
            }
        });
        w.set_onmessage(Some(message.as_ref().unchecked_ref()));
        w.set_onerror(Some(error.as_ref().unchecked_ref()));
        self.worker = Some(Endpoint {
            worker: w,
            _message: message,
            _error: error,
        });
        self.revision = self.revision.checked_add(1).ok_or(JsValue::NULL)?;
        Ok(())
    }
    fn timeout(&self, request: u32) {
        let rev = self.revision;
        let weak = self.owner.clone();
        let timeout = Closure::once_into_js(move || {
            if let Some(p) = weak.upgrade() {
                let mut p = p.borrow_mut();
                if p.revision == rev && p.pending.is_some_and(|v| v.id() == request) {
                    p.stop();
                    p.note("处理超时，请重试或减小结构规模。");
                }
            }
        });
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(
                timeout.unchecked_ref(),
                30_000,
            );
        }
    }
    fn search(&mut self) {
        if self.pending.is_some() {
            return;
        }
        self.clear_results();
        self.controls();
        let Some(s) = self.file(&self.substrate) else {
            return;
        };
        let Some(f) = self.file(&self.film) else {
            return;
        };
        let Some(det) = self.input(
            &self.det,
            1.,
            16.,
            true,
            "最大超胞行列式须为 1 至 16 的整数。",
        ) else {
            return;
        };
        let Some(strain) = self.input(&self.strain, 0., 25., false, "最大主应变须在 0 至 25% 内。")
        else {
            return;
        };
        let det = det as u32;
        let strain = strain / 100.;
        if self.loaded {
            self.send_search(det, strain);
            return;
        }
        if self.endpoint().is_err() {
            self.stop();
            self.note("无法启动界面匹配，请重试。");
            return;
        }
        let Some(id) = self.next() else {
            return;
        };
        let sent = self.packet("interface-load", id).and_then(|p| {
            set(&p, "substrate", s.into())?;
            set(&p, "film", f.into())?;
            self.send(&p)
        });
        if sent.is_err() {
            self.stop();
            self.note("无法读取切面文件，请重试。");
            return;
        }
        self.pending = Some(Pending::Load(id, det, strain));
        self.note("正在本地读取两个切面文件…");
        self.controls();
        self.timeout(id);
    }
    fn send_search(&mut self, det: u32, strain: f64) {
        let Some(id) = self.next() else {
            return;
        };
        let sent = self.packet("interface-search", id).and_then(|p| {
            set(&p, "maxDeterminant", det.into())?;
            set(&p, "maxStrain", strain.into())?;
            self.send(&p)
        });
        if sent.is_err() {
            self.stop();
            self.note("无法开始匹配，请重试。");
            return;
        }
        self.pending = Some(Pending::Search(id));
        self.note("正在搜索有界晶格匹配…");
        self.controls();
        self.timeout(id);
    }
    fn prepare(&mut self) {
        if self.pending.is_some() {
            return;
        }
        self.blob = None;
        self.controls();
        let Some(search) = self.search_id else {
            return;
        };
        let Some(c) = self.selected().map(|c| c.id) else {
            return;
        };
        let Some(gap) = self.input(
            &self.gap,
            0.1,
            1000.,
            false,
            "核面间距须在 0.1 至 1000 Å 内。",
        ) else {
            return;
        };
        let Some(padding) = self.input(
            &self.padding,
            0.,
            10000.,
            false,
            "外部附加厚度须在 0 至 10000 Å 内。",
        ) else {
            return;
        };
        let Some(id) = self.next() else {
            return;
        };
        let sent = self.packet("interface-prepare", id).and_then(|p| {
            set(&p, "searchId", search.into())?;
            set(&p, "candidateId", c.into())?;
            set(&p, "gap", gap.into())?;
            set(&p, "padding", padding.into())?;
            self.send(&p)
        });
        if sent.is_err() {
            self.stop();
            self.note("无法准备界面，请重试。");
            return;
        }
        self.pending = Some(Pending::Prepare(id));
        self.note("正在生成独立界面结构…");
        self.controls();
        self.timeout(id);
    }
    fn reply(&mut self, msg: JsValue) {
        let Some(pending) = self.pending else {
            return;
        };
        if id(&msg, "requestId") != Some(pending.id())
            || id(&msg, "revision") != Some(self.revision)
        {
            return;
        }
        let kind = field(&msg, "kind").as_string().unwrap_or_default();
        if kind == "interface-error" {
            let reason = field(&msg, "error").as_string().unwrap_or_default();
            if matches!(pending, Pending::Load(..)) {
                self.stop();
            } else {
                self.pending = None;
                self.blob = None;
                self.controls();
            }
            self.note(&if reason.contains("PBC") {
                String::from("两份切面都须声明 PBC T T F（法向非周期）。")
            } else if reason.contains("oxidation") {
                String::from("暂不支持混合已知和未知氧化态。")
            } else if reason.contains("100,000") {
                String::from("超出 100000 位点预算，请减小结构或行列式。")
            } else if reason.contains("unsupported") || reason.contains("Unsupported") {
                String::from("切面含暂不支持的文件字段，请先导出受支持的有序切面。")
            } else {
                format!("未生成结果：{reason}")
            });
            return;
        }
        match (pending, kind.as_str()) {
            (Pending::Load(_, det, strain), "interface-loaded") => {
                self.loaded = true;
                self.pending = None;
                self.send_search(det, strain);
            }
            (Pending::Search(request), "interface-matches") => {
                self.pending = None;
                let report: Option<Report> = decode(&field(&msg, "report"));
                if let Some(r) = report.filter(|r| {
                    r.strain_side == "film"
                        && r.candidates.len() <= 16
                        && id(&msg, "searchId") == Some(request)
                }) {
                    self.search_id = Some(request);
                    self.candidates = r.candidates;
                    self.select.set_text_content(None);
                    for c in &self.candidates {
                        if let Ok(option) = self.doc.create_element("option") {
                            let _ = option.set_attribute("value", &c.id.to_string());
                            let score = c.strain[0].abs().max(c.strain[1].abs());
                            option.set_text_content(Some(&format!(
                                "{} · {} 位点 · {:.3}% · {:+.1}°",
                                c.id + 1,
                                c.sites,
                                score * 100.,
                                c.rotation_degrees
                            )));
                            let _ = self.select.append_child(&option);
                        }
                    }
                    if self.candidates.is_empty() {
                        self.summary.set_text_content(Some("没有符合条件的匹配。"));
                        self.note(&format!(
                            "检查了 {} 个候选，可适当增加行列式或应变上限。",
                            r.evaluated
                        ));
                    } else {
                        self.select.set_selected_index(0);
                        self.show_candidate();
                        self.note(&format!(
                            "找到 {} 个匹配项（检查 {} 个候选）。请选择并准备。",
                            self.candidates.len(),
                            r.evaluated
                        ));
                    }
                } else {
                    self.clear_results();
                    self.note("匹配结果不完整，请重试。");
                }
                self.controls();
            }
            (Pending::Prepare(_), "interface-ready") if id(&msg, "searchId") == self.search_id => {
                self.pending = None;
                let report: Option<CopyReport> = decode(&field(&msg, "report"));
                let blob = field(&msg, "blob").dyn_into::<Blob>().ok();
                if let (Some(r), Some(b)) = (report, blob) {
                    if r.strain_side == "film"
                        && r.pbc == [true, true, false]
                        && r.bytes as f64 == b.size()
                        && (1.0..=MAX_BYTES).contains(&b.size())
                    {
                        self.note(&format!("已准备 {} 位点；核面间距 {:.3} Å，外部附加厚度 {:.3} Å，盒高 {:.3} Å。可下载。",r.sites,r.gap,r.padding,r.height));
                        self.blob = Some(b);
                        self.controls();
                        return;
                    }
                }
                self.note("界面结果不完整，未生成下载。");
                self.controls();
            }
            _ => {}
        }
    }
    fn save(&self) {
        if self.pending.is_some() {
            return;
        }
        let Some(blob) = self.blob.as_ref() else {
            return;
        };
        let Ok(url) = Url::create_object_url_with_blob(blob) else {
            self.note("无法生成下载链接。");
            return;
        };
        if let Ok(a) = self
            .doc
            .create_element("a")
            .and_then(|e| e.dyn_into::<HtmlAnchorElement>().map_err(JsValue::from))
        {
            a.set_href(&url);
            a.set_download(&format!(
                "atom-3d-interface-{}.extxyz",
                js_sys::Date::now() as u64
            ));
            a.click();
            self.note("已开始下载新 ExtXYZ，当前结构和源切面未改变。");
        }
        let cb = Closure::once_into_js(move || {
            let _ = Url::revoke_object_url(&url);
        });
        if let Some(w) = web_sys::window() {
            let _ =
                w.set_timeout_with_callback_and_timeout_and_arguments_0(cb.unchecked_ref(), 30_000);
        }
    }
}

#[wasm_bindgen]
pub fn open_interface() -> Result<(), JsValue> {
    PANEL.with(|slot| {
        if slot.borrow().is_none() {
            let doc = web_sys::window()
                .and_then(|w| w.document())
                .ok_or(JsValue::NULL)?;
            let state = Rc::new(RefCell::new(Panel::new(doc.clone())?));
            state.borrow_mut().owner = Rc::downgrade(&state);
            for (id, event) in [
                ("interface-substrate", "change"),
                ("interface-film", "change"),
                ("interface-det", "input"),
                ("interface-strain", "input"),
                ("interface-gap", "input"),
                ("interface-padding", "input"),
                ("interface-candidate", "change"),
                ("interface-search", "click"),
                ("interface-prepare", "click"),
                ("interface-save", "click"),
                ("interface-cancel", "click"),
                ("interface-close", "click"),
                ("interface-dialog", "close"),
            ] {
                let weak = Rc::downgrade(&state);
                let node: Element = required(&doc, id)?;
                let cb = Closure::<dyn FnMut(Event)>::new(move |_| {
                    if let Some(state) = weak.upgrade() {
                        let mut p = state.borrow_mut();
                        match id {
                            "interface-substrate" | "interface-film" => p.reset_files(),
                            "interface-det" | "interface-strain" => p.settings_changed(),
                            "interface-gap" | "interface-padding" | "interface-candidate" => {
                                p.copy_changed()
                            }
                            "interface-search" => p.search(),
                            "interface-prepare" => p.prepare(),
                            "interface-save" => p.save(),
                            "interface-cancel" => {
                                p.stop();
                                p.note("已取消本地计算。");
                            }
                            "interface-close" => {
                                p.stop();
                                p.dialog.close();
                            }
                            _ => {
                                p.stop();
                                p.note("已关闭界面准备，源文件不变。");
                            }
                        }
                    }
                });
                node.add_event_listener_with_callback(event, cb.as_ref().unchecked_ref())?;
                cb.forget();
            }
            slot.replace(Some(state));
        }
        if let Some(p) = slot.borrow().as_ref() {
            let p = p.borrow();
            p.controls();
            if !p.dialog.open() {
                p.dialog.show_modal()?;
            }
        }
        Ok(())
    })
}
