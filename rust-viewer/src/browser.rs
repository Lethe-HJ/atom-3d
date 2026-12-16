use glam::Vec2;
use js_sys::{Object, Reflect, Uint8Array};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};
use wasm_bindgen::{prelude::*, JsCast};
use web_sys::{
    Document, Element, ErrorEvent, Event, HtmlCanvasElement, HtmlInputElement, KeyboardEvent,
    MessageEvent, PointerEvent, ResizeObserver, WheelEvent, Window, Worker, WorkerOptions,
    WorkerType,
};

use crate::{
    gpu::Gpu,
    structure::{
        decode_worker_atoms, encode_worker_atoms, parse_crystal_json, parse_xyz, Structure,
        MAX_FILE_BYTES,
    },
    view::{DisplayModel, View},
};

const FIXTURE: &str = include_str!("../../public/structures/LiFePO4.json");
type State = Rc<RefCell<App>>;

struct Import {
    worker: Worker,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _error: Closure<dyn FnMut(ErrorEvent)>,
}

impl Drop for Import {
    fn drop(&mut self) {
        self.worker.set_onmessage(None);
        self.worker.set_onerror(None);
        self.worker.terminate();
    }
}

struct Drag {
    id: i32,
    start: Vec2,
    previous: Vec2,
    moved: bool,
}

struct App {
    window: Window,
    canvas: HtmlCanvasElement,
    summary: Element,
    status: Element,
    details: Element,
    gpu: Gpu,
    structure: Structure,
    display: DisplayModel,
    view: View,
    selected: Option<usize>,
    drag: Option<Drag>,
    pending: bool,
    current_job: u32,
    import: Option<Import>,
}

impl App {
    fn set_status(&self, text: &str) {
        self.status.set_text_content(Some(text));
    }

    fn replace_model(&mut self, name: &str, structure: Structure) {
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
        self.set_selection(None);
    }

    fn set_selection(&mut self, index: Option<usize>) {
        self.selected = index;
        if let Some(i) = index {
            let p = self.structure.positions()[i];
            let element = self.structure.elements()[i].symbol();
            self.details.set_text_content(Some(&format!(
                "原子 #{} · {element} · ({:.4}, {:.4}, {:.4}) Å",
                i + 1,
                p.x,
                p.y,
                p.z
            )));
        } else {
            self.details.set_text_content(Some("未选中原子"));
        }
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
        if let Err(error) = self.gpu.draw(&self.view, self.selected) {
            self.set_status(&error);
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
    app.current_job = app.current_job.wrapping_add(1);
    app.import = None;
}

fn bind_file(state: &State, input: HtmlInputElement) -> Result<(), JsValue> {
    let listener_input = input.clone();
    let state = state.clone();
    listen(&input, "change", move |_: Event| {
        let Some(file) = listener_input.files().and_then(|f| f.get(0)) else {
            return;
        };
        listener_input.set_value("");
        let job = {
            let mut app = state.borrow_mut();
            cancel_import(&mut app);
            if file.size() > f64::from(MAX_FILE_BYTES) {
                app.set_status("R0 暂只读取 24 MiB 以内的本地 XYZ 文件。");
                return;
            }
            app.set_status("正在 Worker 中读取和解析 XYZ…");
            app.current_job
        };
        let options = WorkerOptions::new();
        options.set_type(WorkerType::Module);
        let worker = match Worker::new_with_options("./xyz-worker.js", &options) {
            Ok(worker) => worker,
            Err(_) => {
                state.borrow().set_status("无法启动本地 XYZ Worker。");
                return;
            }
        };
        let filename = file.name();
        let weak: Weak<RefCell<App>> = Rc::downgrade(&state);
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            let mut app = state.borrow_mut();
            if app.current_job != job {
                return;
            }
            let result = event.data();
            if let Some(error) = Reflect::get(&result, &"error".into())
                .ok()
                .and_then(|v| v.as_string())
            {
                app.set_status(&error);
                return;
            }
            let Some(bytes) = Reflect::get(&result, &"bytes".into())
                .ok()
                .and_then(|v| v.dyn_into::<Uint8Array>().ok())
            else {
                app.set_status("Worker 没有返回结构数据。");
                return;
            };
            match decode_worker_atoms(&bytes.to_vec()) {
                Ok(structure) => {
                    app.replace_model(&filename, structure);
                    app.set_status("本地结构已加载。");
                }
                Err(error) => {
                    app.set_status(&error.to_string());
                    return;
                }
            }
            drop(app);
            schedule(&state);
        });
        let weak = Rc::downgrade(&state);
        let on_error = Closure::<dyn FnMut(ErrorEvent)>::new(move |event: ErrorEvent| {
            if let Some(state) = weak.upgrade() {
                let app = state.borrow();
                if app.current_job == job {
                    app.set_status(&format!("XYZ Worker 启动失败：{}", event.message()));
                }
            }
        });
        worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        worker.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        let request = Object::new();
        if Reflect::set(&request, &"file".into(), &file).is_err()
            || worker.post_message(&request).is_err()
        {
            worker.terminate();
            state.borrow().set_status("无法把本地文件交给 Worker。");
            return;
        }
        state.borrow_mut().import = Some(Import {
            worker,
            _message: on_message,
            _error: on_error,
        });
    })
}

#[wasm_bindgen]
pub fn parse_local_xyz(bytes: &[u8]) -> Result<Box<[u8]>, JsValue> {
    if bytes.len() > MAX_FILE_BYTES as usize {
        return Err(JsValue::from_str("R0 暂只支持 24 MiB 以内的 XYZ 文件。"));
    }
    let text =
        std::str::from_utf8(bytes).map_err(|_| JsValue::from_str("XYZ 必须为 UTF-8 文本。"))?;
    parse_xyz(text)
        .map(|s| encode_worker_atoms(&s).into_boxed_slice())
        .map_err(|e| JsValue::from_str(&e.to_string()))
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
    let gpu = Gpu::new(canvas.clone())
        .await
        .map_err(|e| JsValue::from_str(&e))?;
    let structure = parse_crystal_json(FIXTURE).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let display = DisplayModel::new(&structure);
    let state = Rc::new(RefCell::new(App {
        window,
        canvas: canvas.clone(),
        summary,
        status,
        details,
        gpu,
        structure,
        display,
        view: View::default(),
        selected: None,
        drag: None,
        pending: false,
        current_job: 0,
        import: None,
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

    bind_file(&state, input.clone())?;
    input.set_disabled(false);
    reset.remove_attribute("disabled")?;
    demo.remove_attribute("disabled")?;

    let s = state.clone();
    listen(&reset, "click", move |_: Event| {
        s.borrow_mut().view = View::default();
        schedule(&s);
    })?;
    let s = state.clone();
    listen(&demo, "click", move |_: Event| {
        let mut app = s.borrow_mut();
        cancel_import(&mut app);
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
        if event.button() != 0 || !event.is_primary() {
            return;
        }
        let mut app = s.borrow_mut();
        let point = Vec2::new(event.client_x() as f32, event.client_y() as f32);
        let _ = app.canvas.set_pointer_capture(event.pointer_id());
        app.drag = Some(Drag {
            id: event.pointer_id(),
            start: point,
            previous: point,
            moved: false,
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
        app.view.rotate(delta.x, delta.y);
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
        if drag.moved {
            return;
        }
        let rect = app.canvas.get_bounding_client_rect();
        if rect.width() < 1.0 || rect.height() < 1.0 {
            return;
        }
        let x = ((f64::from(event.client_x()) - rect.left()) * 2.0 / rect.width() - 1.0) as f32;
        let y = (1.0 - (f64::from(event.client_y()) - rect.top()) * 2.0 / rect.height()) as f32;
        let hit = app.view.pick(
            &app.display.points,
            rect.width() as f32 / rect.height() as f32,
            Vec2::new(x, y),
        );
        app.set_selection(hit);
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
        s.borrow_mut().view.zoom((event.delta_y() * unit) as f32);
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
        drop(app);
        schedule(&s);
    })?;

    let s = state.clone();
    let resize = Closure::<dyn FnMut()>::new(move || schedule(&s));
    let observer = ResizeObserver::new(resize.as_ref().unchecked_ref())?;
    observer.observe(&canvas);
    // The DOM observer and callback live with this single-page viewer.
    let s = state.clone();
    let window = state.borrow().window.clone();
    listen(&window, "pagehide", move |_: Event| {
        cancel_import(&mut s.borrow_mut());
    })?;
    resize.forget();
    schedule(&state);
    Ok(())
}
