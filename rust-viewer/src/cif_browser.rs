use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingKind {
    Change,
    Export,
}

struct Transfer {
    plan: u32,
    size: u32,
    written: u32,
    next: u32,
    stride: u32,
    rows: u32,
    parts: js_sys::Array,
}

pub(super) struct Session {
    pub(super) revision: u32,
    pub(super) display_ready: bool,
    pub(super) dirty: bool,
    base: [f64; 6],
    repeats: [u32; 3],
    history: u32,
    next: u32,
    pending: Option<(u32, PendingKind)>,
    transfer: Option<Transfer>,
    prepared: Option<Blob>,
    status: String,
}

impl Session {
    pub(super) fn from_progress(message: &JsValue) -> Option<Self> {
        let (base, repeats, history) = Self::fields(message)?;
        Some(Self {
            revision: number(message, "cifRevision")?,
            display_ready: false,
            dirty: false,
            base,
            repeats,
            history,
            next: 0,
            pending: None,
            transfer: None,
            prepared: None,
            status: String::new(),
        })
    }

    fn fields(message: &JsValue) -> Option<([f64; 6], [u32; 3], u32)> {
        let base: [f64; 6] = Reflect::get(message, &"baseCell".into())
            .ok()?
            .dyn_into::<Float64Array>()
            .ok()?
            .to_vec()
            .try_into()
            .ok()?;
        let repeats: [u32; 3] = Reflect::get(message, &"repeats".into())
            .ok()?
            .dyn_into::<Uint32Array>()
            .ok()?
            .to_vec()
            .try_into()
            .ok()?;
        let history = number(message, "history")?;
        (base.iter().all(|n| n.is_finite()) && !repeats.contains(&0) && history <= 7)
            .then_some((base, repeats, history))
    }

    pub(super) fn changing(&self) -> bool {
        self.pending.is_some_and(|(_, k)| k == PendingKind::Change) || !self.display_ready
    }

    pub(super) fn accept_snapshot(&mut self) -> bool {
        if self.display_ready {
            return false;
        }
        self.display_ready = true;
        if self.revision != 0 {
            self.status = "晶胞视图已更新。".into();
        }
        true
    }

    pub(super) fn for_backup(&mut self) {
        self.pending = None;
        self.transfer = None;
        self.prepared = None;
        self.status.clear();
    }
}

pub(super) struct Panel {
    container: Element,
    demo: Element,
    form: Element,
    grid: Element,
    status: Element,
    undo: Element,
    redo: Element,
    prepare: Element,
    save: Element,
    keep_cart: HtmlInputElement,
    base: [HtmlInputElement; 6],
    repeats: [HtmlInputElement; 3],
    shown: Cell<Option<(u32, u32)>>,
}

fn disabled(node: &Element, value: bool) {
    if value {
        let _ = node.set_attribute("disabled", "");
    } else {
        let _ = node.remove_attribute("disabled");
    }
}

impl Panel {
    pub(super) fn new(doc: &Document) -> Result<Self, JsValue> {
        Ok(Self {
            container: required(doc, "cif-controls")?,
            demo: required(doc, "lattice-demo-repeats")?,
            form: required(doc, "cif-cell-form")?,
            grid: required(doc, "cif-grid-form")?,
            status: required(doc, "cif-status")?,
            undo: required(doc, "cif-undo")?,
            redo: required(doc, "cif-redo")?,
            prepare: required(doc, "cif-prepare")?,
            save: required(doc, "cif-save")?,
            keep_cart: required(doc, "cif-keep-cart")?,
            base: [
                required(doc, "cif-a")?,
                required(doc, "cif-b")?,
                required(doc, "cif-c")?,
                required(doc, "cif-alpha")?,
                required(doc, "cif-beta")?,
                required(doc, "cif-gamma")?,
            ],
            repeats: [
                required(doc, "cif-na")?,
                required(doc, "cif-nb")?,
                required(doc, "cif-nc")?,
            ],
            shown: Cell::new(None),
        })
    }

    pub(super) fn sync(&self, job: u32, session: Option<&Session>) {
        let Some(s) = session else {
            let _ = self.container.set_attribute("hidden", "");
            let _ = self.demo.remove_attribute("hidden");
            self.shown.set(None);
            return;
        };
        let _ = self.container.remove_attribute("hidden");
        let _ = self.demo.set_attribute("hidden", "");
        let key = (job, s.revision);
        let previous = self.shown.replace(Some(key));
        if previous.is_none_or(|old| old.0 != job) {
            self.keep_cart.set_checked(false);
        }
        if previous != Some(key) {
            for (input, value) in self.base.iter().zip(s.base) {
                input.set_value(&value.to_string());
            }
            for (input, value) in self.repeats.iter().zip(s.repeats) {
                input.set_value(&value.to_string());
            }
        }
        let busy = s.pending.is_some() || !s.display_ready;
        disabled(&self.form, busy);
        disabled(&self.grid, busy);
        disabled(&self.undo, s.history & 1 == 0);
        disabled(&self.redo, s.history & 2 == 0);
        disabled(&self.prepare, busy);
        disabled(&self.save, busy || s.prepared.is_none());
        if self.status.text_content().as_deref() != Some(&s.status) {
            self.status.set_text_content(Some(&s.status));
        }
    }
}

pub(super) fn bind(state: &State, doc: &Document) -> Result<(), JsValue> {
    if state.borrow().cif_panel.is_none() {
        return Ok(());
    }
    for (id, op) in [
        ("cif-apply", "apply"),
        ("cif-undo", "undo"),
        ("cif-redo", "redo"),
        ("cif-repeat", "repeats"),
        ("cif-prepare", "prepare"),
        ("cif-save", "save"),
    ] {
        let control: Element = required(doc, id)?;
        let state = state.clone();
        listen(&control, "click", move |_: Event| {
            let mut app = state.borrow_mut();
            if let Err(error) = command(&mut app, op) {
                if let Some(c) = app
                    .progressive
                    .as_mut()
                    .and_then(|l| l.cif_session.as_mut())
                {
                    c.status = error
                        .as_string()
                        .unwrap_or_else(|| "未能完成 CIF 操作。".into());
                }
            }
            app.sync_cif_panel();
            drop(app);
            schedule(&state);
        })?;
    }
    Ok(())
}

fn command(app: &mut App, op: &str) -> Result<(), JsValue> {
    let Some(panel) = &app.cif_panel else {
        return Ok(());
    };
    let Some(load) = &mut app.progressive else {
        return Ok(());
    };
    let Some(s) = &mut load.cif_session else {
        return Ok(());
    };
    if !s.display_ready || s.pending.is_some() {
        return Ok(());
    }
    if op == "save" {
        let Some(blob) = s.prepared.clone() else {
            return Ok(());
        };
        // The browser owns the download destination. Never request a handle to
        // the input or an existing user file.
        let name = format!(
            "atom-3d-derived-r{}-{}.cif",
            s.revision,
            js_sys::Date::now() as u64
        );
        app.download_derived(&blob, &name)?;
        if let Some(s) = app
            .progressive
            .as_mut()
            .and_then(|l| l.cif_session.as_mut())
        {
            s.status = "已发起新 CIF 下载，原文件未改动。".into();
        }
        return Ok(());
    }
    let worker = app
        .import
        .as_ref()
        .ok_or_else(|| JsValue::from_str("CIF Worker 不可用。"))?;
    let request = Object::new();
    let id = s
        .next
        .checked_add(1)
        .ok_or_else(|| JsValue::from_str("操作编号超出范围。"))?;
    set_field(&request, "requestId", id.into())?;
    set_field(&request, "cifRevision", s.revision.into())?;
    let kind = if op == "prepare" {
        set_field(&request, "kind", "cif-export-prepare".into())?;
        PendingKind::Export
    } else {
        set_field(&request, "kind", "cif-change".into())?;
        set_field(&request, "command", op.into())?;
        if let Some(row) = app.selected_id {
            set_field(&request, "row", row.into())?;
        }
        if matches!(op, "apply" | "repeats") {
            let values: Vec<f64> = if op == "apply" {
                panel
                    .base
                    .iter()
                    .map(HtmlInputElement::value_as_number)
                    .collect()
            } else {
                panel
                    .repeats
                    .iter()
                    .map(HtmlInputElement::value_as_number)
                    .collect()
            };
            if !values
                .iter()
                .all(|x| x.is_finite() && *x > 0. && (op != "repeats" || x.fract() == 0.))
            {
                return Err(JsValue::from_str(if op == "apply" {
                    "请输入有效的正边长和角度。"
                } else {
                    "请输入三个正整数。"
                }));
            }
            let arr = js_sys::Array::new();
            for v in values {
                arr.push(&v.into());
            }
            set_field(&request, "values", arr.into())?;
            set_field(&request, "keepCartesian", panel.keep_cart.checked().into())?;
        }
        PendingKind::Change
    };
    worker.send(&request)?;
    s.next = id;
    s.pending = Some((id, kind));
    if kind == PendingKind::Export {
        s.prepared = None;
    }
    s.status = if kind == PendingKind::Export {
        "正在准备派生 CIF…"
    } else {
        "正在更新晶胞…"
    }
    .into();
    if kind == PendingKind::Change {
        app.pick_frame = None;
    }
    Ok(())
}

fn request_chunk(worker: &WorkerEndpoint, s: &Session, id: u32) -> Result<(), String> {
    let transfer = s.transfer.as_ref().ok_or("缺少导出计划。")?;
    let req = Object::new();
    for (key, value) in [
        ("requestId", id),
        ("cifRevision", s.revision),
        ("planId", transfer.plan),
        ("from", transfer.next),
    ] {
        set_field(&req, key, value.into()).map_err(|_| "无法创建导出请求。")?;
    }
    set_field(&req, "kind", "cif-export-next".into()).map_err(|_| "无法创建导出请求。")?;
    worker.send(&req).map_err(|_| "无法读取导出区块。".into())
}

pub(super) fn reply(app: &mut App, kind: &str, msg: &JsValue) -> Result<(), String> {
    let Some(load) = &mut app.progressive else {
        return Ok(());
    };
    let Some(s) = &mut load.cif_session else {
        return Ok(());
    };
    let Some((id, pending)) = s.pending else {
        return Ok(());
    };
    if number(msg, "requestId") != Some(id) {
        return Ok(());
    }
    let revision = number(msg, "cifRevision").ok_or("无效的晶胞修订。")?;
    if kind == "cif-result" && pending == PendingKind::Change {
        let changed = Reflect::get(msg, &"changed".into())
            .ok()
            .and_then(|v| v.as_bool())
            .ok_or("无效的晶胞结果。")?;
        if s.revision.checked_add(u32::from(changed)) != Some(revision) {
            return Ok(());
        }
        s.pending = None;
        if changed {
            let (base, repeats, history) = Session::fields(msg).ok_or("无效的晶胞参数。")?;
            let raw = Reflect::get(msg, &"bounds".into()).map_err(|_| "缺少晶胞范围。")?;
            let bounds: [f64; 6] = raw
                .dyn_into::<Float64Array>()
                .map_err(|_| "无效的晶胞范围。")?
                .to_vec()
                .try_into()
                .map_err(|_| "无效的晶胞范围。")?;
            if !bounds.iter().all(|v| v.is_finite()) {
                return Err("无效的晶胞范围。".into());
            }
            let raw = Reflect::get(msg, &"metadata".into()).map_err(|_| "缺少晶胞元数据。")?;
            let info = ExtendedInfo::from_worker(&raw).ok_or("无效的晶胞元数据。")?;
            let declared = number(msg, "declared")
                .filter(|&n| (1..=20_000_000).contains(&n))
                .ok_or("无效的超胞记录数。")?;
            let summary = Reflect::get(msg, &"cifSummary".into())
                .ok()
                .and_then(|v| v.as_string())
                .ok_or("缺少 CIF 说明。")?;
            s.base = base;
            s.repeats = repeats;
            s.history = history;
            s.revision = revision;
            s.display_ready = false;
            s.dirty = true;
            s.prepared = None;
            s.status = "晶胞已更新，正在刷新视图…".into();
            load.cif_summary = Some(summary);
            let bounds = info.fit_bounds(bounds, None);
            load.extended_info = Some(info);
            load.bounds = Some(bounds);
            load.frame = Some(Frame::from_bounds(bounds));
            load.frame_epoch = load.frame_epoch.wrapping_add(1);
            load.in_flight = None;
            load.accepted_packet = None;
            load.dirty = true;
            load.declared = declared;
            load.parsed = declared;
            app.selected = None;
            app.selected_id = number(msg, "selectedRow").filter(|&row| row < declared);
            app.details.set_text_content(Some("正在刷新选择…"));
            app.radius = if declared < 10_000 {
                ATOM_RADIUS
            } else {
                (0.80 / (declared as f32).cbrt()).clamp(0.002, ATOM_RADIUS)
            };
            app.pick_frame = None;
            let _ = app
                .canvas
                .set_attribute("data-import-declared", &declared.to_string());
        } else {
            s.status = "晶胞参数未变化。".into();
        }
    } else if revision == s.revision {
        if kind == "cif-error" {
            s.pending = None;
            s.transfer = None;
            let message = Reflect::get(msg, &"error".into())
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_else(|| "CIF 操作未完成。".into());
            s.status = if message.contains("disorder") {
                "此结构包含无序组，暂不支持导出为派生 CIF。".into()
            } else if message.contains("file-declared bond geometry") {
                "此文件含有声明的键。派生 CIF 目前无法保留这些键，已停止导出。".into()
            } else {
                message
            };
        } else if pending == PendingKind::Export {
            let result = (|| -> Result<(), String> {
                let worker = app.import.as_ref().ok_or("CIF Worker 已关闭。")?;
                match kind {
                    "cif-export-ready" => {
                        let size = number(msg, "bytes")
                            .filter(|&n| (1..=32 * 1024 * 1024).contains(&n))
                            .ok_or("导出大小无效。")?;
                        let rows = number(msg, "rows")
                            .filter(|&n| (1..=100_000).contains(&n))
                            .ok_or("导出行数无效。")?;
                        let stride = number(msg, "stride")
                            .filter(|&n| n == 512)
                            .ok_or("导出分块无效。")?;
                        let plan = number(msg, "planId").ok_or("导出计划无效。")?;
                        s.transfer = Some(Transfer {
                            plan,
                            size,
                            written: 0,
                            next: 0,
                            stride,
                            rows,
                            parts: js_sys::Array::new(),
                        });
                        request_chunk(worker, s, id)
                    }
                    "cif-export-chunk" => {
                        let t = s.transfer.as_mut().ok_or("缺少导出计划。")?;
                        if number(msg, "planId") != Some(t.plan)
                            || number(msg, "from") != Some(t.next)
                        {
                            return Err("导出区块顺序不一致。".into());
                        }
                        let chunk = Reflect::get(msg, &"bytes".into())
                            .map_err(|_| "缺少导出区块。")?
                            .dyn_into::<Uint8Array>()
                            .map_err(|_| "无效的导出区块。")?;
                        t.written = t
                            .written
                            .checked_add(chunk.length())
                            .filter(|&n| n <= t.size)
                            .ok_or("导出字节数超限。")?;
                        t.next += t.stride;
                        t.parts.push(&chunk);
                        let done = Reflect::get(msg, &"done".into())
                            .ok()
                            .and_then(|v| v.as_bool())
                            .ok_or("导出状态无效。")?;
                        if done != (t.next >= t.rows) {
                            return Err("导出分块不完整。".into());
                        }
                        if done {
                            if t.written != t.size {
                                return Err("导出字节数不一致。".into());
                            }
                            s.prepared = Some(
                                Blob::new_with_u8_array_sequence(&t.parts)
                                    .map_err(|_| "无法生成下载文件。")?,
                            );
                            s.pending = None;
                            s.transfer = None;
                            s.status = "派生 CIF 已准备好，可下载为新文件。".into();
                            Ok(())
                        } else {
                            request_chunk(worker, s, id)
                        }
                    }
                    _ => Ok(()),
                }
            })();
            if let Err(error) = result {
                s.pending = None;
                s.transfer = None;
                s.prepared = None;
                s.status = error;
            }
        }
    }
    app.sync_cif_panel();
    Ok(())
}

pub(super) fn draft_status(window: &Window, status: &str) {
    if let Some(node) = window
        .document()
        .and_then(|d| d.get_element_by_id("new-cell-status"))
    {
        node.set_text_content(Some(status));
    }
}

pub(super) fn draft_is_open(window: &Window) -> bool {
    window
        .document()
        .and_then(|d| d.get_element_by_id("new-cell-dialog"))
        .is_some_and(|node| node.has_attribute("open"))
}

pub(super) fn close_draft(window: &Window) {
    if let Some(dialog) = window
        .document()
        .and_then(|d| d.get_element_by_id("new-cell-dialog"))
        .and_then(|node| node.dyn_into::<web_sys::HtmlDialogElement>().ok())
    {
        dialog.close();
    }
}

pub(super) fn bind_draft(state: &State, document: &Document) -> Result<(), JsValue> {
    // If an older HTML shell is still open, keep CIF viewing functional.
    let Ok(dialog) = required::<web_sys::HtmlDialogElement>(document, "new-cell-dialog") else {
        return Ok(());
    };
    let open: Element = required(document, "new-cell-open")?;
    let cancel: Element = required(document, "new-cell-cancel")?;
    let form: Element = required(document, "new-cell-form")?;
    let status: Element = required(document, "new-cell-status")?;
    let sites: web_sys::HtmlTextAreaElement = required(document, "new-cell-sites")?;
    let inputs: [HtmlInputElement; 6] = [
        required(document, "new-cell-a")?,
        required(document, "new-cell-b")?,
        required(document, "new-cell-c")?,
        required(document, "new-cell-alpha")?,
        required(document, "new-cell-beta")?,
        required(document, "new-cell-gamma")?,
    ];
    let d = dialog.clone();
    let feedback = status.clone();
    listen(&open, "click", move |_: Event| {
        feedback.set_text_content(None);
        let _ = d.show_modal();
    })?;
    let d = dialog.clone();
    listen(&cancel, "click", move |_: Event| d.close())?;
    let s = state.clone();
    listen(&dialog, "close", move |_: Event| {
        let mut app = s.borrow_mut();
        if app
            .pending_cif
            .as_ref()
            .is_some_and(|(_, _, created)| *created)
        {
            app.pending_cif = None;
            app.set_status("已取消新建晶胞，当前结构未更改。");
        }
    })?;
    let s = state.clone();
    listen(&form, "submit", move |event: Event| {
        event.prevent_default();
        let cell = inputs.each_ref().map(|i| i.value_as_number());
        let input = sites.value();
        let text = match crate::cif::p1_draft(cell, &input) {
            Ok(text) => text,
            Err(e) => {
                status.set_text_content(Some(&e));
                return;
            }
        };
        let outcome = (|| {
            let source = js_sys::Array::of1(&JsValue::from_str(&text));
            let file = Blob::new_with_str_sequence(&source)?;
            let request = Object::new();
            set_field(&request, "kind", "cif".into())?;
            set_field(&request, "file", file.into())?;
            super::start_cif(&s, request, "新建晶胞.cif".into(), true)
        })();
        status.set_text_content(Some(if outcome.is_ok() {
            "正在检查晶胞模块…"
        } else {
            "无法创建晶胞。草稿已保留。"
        }));
    })?;
    if state.borrow().cif_panel.is_some() {
        open.remove_attribute("disabled")?;
    }
    Ok(())
}
