//! DOM input adapter; the pure gesture owner emits intent, not edits.
use super::*;
use crate::{
    gesture::{CameraGesture, Gestures, Motion, MovePlane, Release, Target},
    picking::{AtomHit, PickOutcome},
};
use glam::{DVec2, Vec3};
use web_sys::DomRect;

const INSTRUCTIONS: &str = "沿当前视图平面移动；松手保存，Esc 取消。";

#[derive(Clone)]
struct MoveTarget {
    hit: AtomHit,
    screen: SubmittedPickFrame,
    rect: [f64; 4],
    frame: Frame,
    atom: DVec3,
    plane: MovePlane,
}

#[derive(Clone, Copy, PartialEq)]
struct Preview {
    hit: AtomHit,
    normalized: Vec3,
}

#[derive(Default)]
pub(super) struct CanvasGestures {
    owner: Gestures<MoveTarget>,
    pending_preview: Option<Preview>,
    applied_preview: Option<Preview>,
}

fn capture_rect(rect: &DomRect) -> [f64; 4] {
    [rect.left(), rect.top(), rect.width(), rect.height()]
}

fn ndc(rect: &DomRect, at: DVec2) -> Option<Vec2> {
    if !at.is_finite() || rect.width() < 1. || rect.height() < 1. {
        return None;
    }
    Some(Vec2::new(
        ((at.x - rect.left()) * 2. / rect.width() - 1.) as f32,
        (1. - (at.y - rect.top()) * 2. / rect.height()) as f32,
    ))
}

fn coordinates(event: &PointerEvent) -> DVec2 {
    DVec2::new(f64::from(event.client_x()), f64::from(event.client_y()))
}

impl App {
    fn drag_editable(&self) -> bool {
        self.editor.available
            && !self.editor.pending
            && !self.editor.refresh
            && self.editor.drag_mode.checked()
            && self.progressive_view
            && self.source_ids.is_some()
            && self.periodic_identity.is_none()
            && self.trajectory.is_none()
            && self.import.is_some()
            && self
                .progressive
                .as_ref()
                .is_some_and(|p| p.done && matches!(p.edit_mode, 1..=3))
            && !self.gpu.is_lost()
    }

    fn drag_target(&self, rect: &DomRect, at: DVec2) -> Option<MoveTarget> {
        if !self.drag_editable() {
            return None;
        }
        let screen = self.pick_frame.as_ref()?;
        let stamp = self.pick_stamp();
        let size = [self.canvas.width(), self.canvas.height()];
        if self.surface_size(rect) != Some(size)
            || !screen.matches(stamp, &self.view, size, self.displayed_radii())
        {
            return None;
        }
        let PickOutcome::Atom(hit) = screen.atom_at(
            stamp,
            size,
            ndc(rect, at)?,
            &self.display.points,
            self.structure.elements(),
            self.atom_identities(),
        ) else {
            return None;
        };
        let frame = self.progressive.as_ref()?.frame?;
        let plane = screen.move_plane(DVec2::new(rect.width(), rect.height()), frame.scale)?;
        let atom = *self.structure.positions().get(hit.slot)?;
        Some(MoveTarget {
            hit,
            screen: screen.clone(),
            rect: capture_rect(rect),
            frame,
            atom,
            plane,
        })
    }

    fn drag_live(&self, target: &MoveTarget, rect: &DomRect) -> bool {
        self.drag_editable()
            && target.rect == capture_rect(rect)
            && self.surface_size(rect).is_some_and(|size| {
                target
                    .screen
                    .matches(self.pick_stamp(), &self.view, size, self.displayed_radii())
            })
            && target
                .hit
                .resolve(self.pick_stamp(), self.atom_identities())
                .is_some()
    }

    pub(super) fn surface_size(&self, rect: &DomRect) -> Option<[u32; 2]> {
        if rect.width() < 1. || rect.height() < 1. {
            return None;
        }
        let cap = f64::from(self.gpu.max_side());
        let dpr = self
            .window
            .device_pixel_ratio()
            .min(2.)
            .min(cap / rect.width())
            .min(cap / rect.height());
        Some([
            (rect.width() * dpr).round().max(1.) as u32,
            (rect.height() * dpr).round().max(1.) as u32,
        ])
    }

    fn clear_move_preview(&mut self) {
        self.gestures.pending_preview = None;
        if let Some(preview) = self.gestures.applied_preview.take() {
            if preview.hit.stamp == self.pick_stamp() {
                if let Some(&base) = self.display.points.get(preview.hit.slot) {
                    self.gpu
                        .write_atom_preview(preview.hit.stamp.model, preview.hit.slot, base);
                }
            }
            // The previous submitted image could still show the temporary atom.
            self.pick_frame = None;
            let _ = self.canvas.remove_attribute("data-drag-preview");
        }
    }

    pub(super) fn cancel_atom_move(&mut self) -> bool {
        if self.gestures.owner.atom().is_none() {
            return false;
        }
        let moved =
            self.gestures.pending_preview.is_some() || self.gestures.applied_preview.is_some();
        let id = self.gestures.owner.cancel(None);
        self.clear_move_preview();
        if let Some(id) = id.filter(|id| self.canvas.has_pointer_capture(*id)) {
            let _ = self.canvas.release_pointer_capture(id);
        }
        if moved {
            self.editor
                .drag_status
                .set_text_content(Some("已取消移动，坐标未改变。"));
        }
        true
    }

    pub(super) fn cancel_canvas_gesture(&mut self) {
        if !self.cancel_atom_move() {
            if let Some(id) = self
                .gestures
                .owner
                .cancel(None)
                .filter(|id| self.canvas.has_pointer_capture(*id))
            {
                let _ = self.canvas.release_pointer_capture(id);
            }
        }
    }

    pub(super) fn stage_atom_preview(&mut self, rect: &DomRect) -> bool {
        if let Some(target) = self.gestures.owner.atom() {
            if !self.drag_live(target, rect) {
                self.cancel_atom_move();
                return false;
            }
        }
        if let Some(next) = self.gestures.pending_preview {
            if self.gestures.applied_preview != Some(next) {
                if !self.gpu.write_atom_preview(
                    next.hit.stamp.model,
                    next.hit.slot,
                    next.normalized,
                ) {
                    self.cancel_atom_move();
                    return false;
                }
                self.gestures.applied_preview = Some(next);
                let _ = self.canvas.set_attribute("data-drag-preview", "true");
            }
        }
        self.gestures.applied_preview.is_some()
    }

    fn move_preview(&mut self, total: DVec2) {
        let Some(target) = self.gestures.owner.atom() else {
            return;
        };
        let rect = self.canvas.get_bounding_client_rect();
        if !self.drag_live(target, &rect) {
            self.cancel_atom_move();
            return;
        }
        let Some(position) = target.plane.position(target.atom, total) else {
            self.cancel_atom_move();
            return;
        };
        let normalized = ((position - target.frame.center) * target.frame.scale).as_vec3();
        if !normalized.is_finite() {
            self.cancel_atom_move();
            return;
        }
        if self.gestures.pending_preview.is_none() {
            self.editor
                .drag_status
                .set_text_content(Some("正在预览，松手才写入坐标。"));
        }
        self.gestures.pending_preview = Some(Preview {
            hit: target.hit,
            normalized,
        });
    }

    fn commit_move(
        &mut self,
        target: MoveTarget,
        at: DVec2,
        rect: &DomRect,
    ) -> Result<(), JsValue> {
        if !self.drag_live(&target, rect) {
            return Err(JsValue::from_str("视图已变更，未保存此次移动。"));
        }
        let position = target
            .plane
            .position(target.atom, at)
            .ok_or_else(|| JsValue::from_str("移动坐标无效。"))?;
        if position == target.atom {
            self.editor.drag_status.set_text_content(Some(INSTRUCTIONS));
            return Ok(());
        }
        let values = position.to_array();
        let request = Object::new();
        set_field(&request, "kind", "edit".into())?;
        set_field(&request, "command", "row".into())?;
        set_field(&request, "row", target.hit.identity.selection_key.into())?;
        set_field(&request, "filter", "".into())?;
        set_field(&request, "replace", "".into())?; // preserve element and file metadata
        set_field(
            &request,
            "values",
            Float64Array::from(values.as_slice()).into(),
        )?;
        self.send_edit(&request, "row")?;
        self.editor.drag_commit = true;
        self.editor
            .drag_status
            .set_text_content(Some("正在保存移动…"));
        Ok(())
    }

    fn click_canvas(&mut self, rect: &DomRect, at: DVec2) {
        let Some(ndc) = ndc(rect, at) else {
            return;
        };
        if self.editor.pending
            || self.editor.refresh
            || self.trajectory.as_ref().is_some_and(|t| t.loading)
        {
            return;
        }
        if feature_browser::click(self, rect, ndc) {
            return;
        }
        let Some(frame) = self.pick_frame.as_ref().filter(|_| !self.gpu.is_lost()) else {
            return;
        };
        let stamp = self.pick_stamp();
        let identities = self.atom_identities();
        match frame.atom_at(
            stamp,
            [self.canvas.width(), self.canvas.height()],
            ndc,
            &self.display.points,
            self.structure.elements(),
            identities,
        ) {
            PickOutcome::Stale => {}
            PickOutcome::Miss => self.set_selection(None),
            PickOutcome::Atom(hit) => {
                if let Some(slot) = hit.resolve(stamp, identities) {
                    self.set_selection(Some(slot));
                }
            }
        }
    }
}

pub(super) fn bind(
    state: &State,
    canvas: &HtmlCanvasElement,
    doc: &Document,
) -> Result<(), JsValue> {
    let s = state.clone();
    listen(canvas, "pointerdown", move |event: PointerEvent| {
        if !matches!(event.button(), 0 | 1) || !event.is_primary() {
            return;
        }
        let mut app = s.borrow_mut();
        let point = coordinates(&event);
        let target = if event.shift_key() || event.button() == 1 {
            Target::Camera(CameraGesture::Pan)
        } else if app.drag_editable() {
            let rect = app.canvas.get_bounding_client_rect();
            if let Some(target) = app.drag_target(&rect, point) {
                Target::Atom(target)
            } else {
                app.editor
                    .drag_status
                    .set_text_content(Some("请拖动一个当前可见的原子；画面更新时请稍后重试。"));
                Target::SelectionOnly
            }
        } else {
            Target::Camera(CameraGesture::Orbit)
        };
        let document = app.current_job;
        let id = event.pointer_id();
        if app.gestures.owner.begin(id, document, point, target) {
            if app.canvas.set_pointer_capture(id).is_err() {
                app.gestures.owner.cancel(Some(id));
                return;
            }
            if let Some(target) = app.gestures.owner.atom() {
                let slot = target.hit.slot;
                app.set_selection(Some(slot));
                drop(app);
                schedule(&s);
            }
        }
    })?;
    let s = state.clone();
    listen(canvas, "pointermove", move |event: PointerEvent| {
        let mut app = s.borrow_mut();
        let document = app.current_job;
        match app
            .gestures
            .owner
            .motion(event.pointer_id(), document, coordinates(&event))
        {
            Some(Motion::Camera(camera, delta)) => {
                if camera == CameraGesture::Pan {
                    let rect = app.canvas.get_bounding_client_rect();
                    app.view.pan_pixels(
                        delta.x as f32,
                        delta.y as f32,
                        rect.width() as f32,
                        rect.height() as f32,
                    );
                } else {
                    app.view.rotate(delta.x as f32, delta.y as f32);
                }
                app.camera_changed();
            }
            Some(Motion::Atom(delta)) => app.move_preview(delta),
            None => return,
        }
        drop(app);
        schedule(&s);
    })?;
    let s = state.clone();
    listen(canvas, "pointerup", move |event: PointerEvent| {
        let mut app = s.borrow_mut();
        let document = app.current_job;
        let at = coordinates(&event);
        let Some(action) = app.gestures.owner.release(event.pointer_id(), document, at) else {
            return;
        };
        app.clear_move_preview();
        let rect = app.canvas.get_bounding_client_rect();
        match action {
            Release::Pick => app.click_canvas(&rect, at),
            Release::Commit(target, total) => {
                if let Err(e) = app.commit_move(target, total, &rect) {
                    let text = e.as_string().unwrap_or_else(|| "无法提交移动。".into());
                    app.editor.drag_status.set_text_content(Some(&text));
                }
            }
            Release::None => app.editor.drag_status.set_text_content(Some(INSTRUCTIONS)),
        }
        drop(app);
        schedule(&s);
    })?;
    for name in ["lostpointercapture", "pointercancel"] {
        let s = state.clone();
        listen(canvas, name, move |event: PointerEvent| {
            let mut app = s.borrow_mut();
            let move_owned = app.gestures.owner.atom().is_some();
            if app
                .gestures
                .owner
                .cancel(Some(event.pointer_id()))
                .is_some()
                && move_owned
            {
                app.clear_move_preview();
                app.editor
                    .drag_status
                    .set_text_content(Some("已取消移动，坐标未改变。"));
                drop(app);
                schedule(&s);
            }
        })?;
    }
    let s = state.clone();
    listen(canvas, "wheel", move |event: WheelEvent| {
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
    listen(canvas, "keydown", move |event: KeyboardEvent| {
        let mut app = s.borrow_mut();
        match event.key().as_str() {
            "ArrowLeft" => app.view.rotate(-12., 0.),
            "ArrowRight" => app.view.rotate(12., 0.),
            "ArrowUp" => app.view.rotate(0., -12.),
            "ArrowDown" => app.view.rotate(0., 12.),
            "+" | "=" => app.view.zoom(-90.),
            "-" => app.view.zoom(90.),
            "Escape" => {
                if app.cancel_atom_move() {
                    event.prevent_default();
                    drop(app);
                    schedule(&s);
                    return;
                }
                app.set_selection(None);
            }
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
    ResizeObserver::new(resize.as_ref().unchecked_ref())?.observe(canvas);
    resize.forget();
    let window = state.borrow().window.clone();
    for name in ["scroll", "blur", "resize"] {
        let s = state.clone();
        listen(&window, name, move |_: Event| {
            if s.borrow_mut().cancel_atom_move() {
                schedule(&s);
            }
        })?;
    }
    let s = state.clone();
    listen(doc, "visibilitychange", move |_: Event| {
        if s.borrow_mut().cancel_atom_move() {
            schedule(&s);
        }
    })?;
    let s = state.clone();
    listen(&window, "keydown", move |event: KeyboardEvent| {
        if event.key() == "Escape" && s.borrow_mut().cancel_atom_move() {
            event.prevent_default();
            schedule(&s);
        }
    })?;
    let toggle = state.borrow().editor.drag_mode.clone();
    let s = state.clone();
    listen(&toggle, "change", move |_: Event| {
        let mut app = s.borrow_mut();
        let canceled = app.cancel_atom_move();
        if !canceled {
            app.editor.drag_status.set_text_content(Some(INSTRUCTIONS));
        }
        drop(app);
        if canceled {
            schedule(&s);
        }
    })
}
