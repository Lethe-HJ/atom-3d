use std::{cell::RefCell, rc::Rc};

use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{Document, Element, Performance, Window};

use crate::frame_rate::FrameRate;

struct ActiveCounter {
    timer: i32,
    rate: Rc<RefCell<FrameRate>>,
    _tick: Closure<dyn FnMut()>,
}

pub(crate) struct FpsHud {
    window: Window,
    document: Document,
    status: Element,
    active: Option<ActiveCounter>,
}

impl FpsHud {
    pub(crate) fn new(window: Window, document: Document, status: Element) -> Self {
        Self {
            window,
            document,
            status,
            active: None,
        }
    }

    pub(crate) fn enable(&mut self, enabled: bool) -> Result<(), JsValue> {
        if enabled == self.active.is_some() {
            return Ok(());
        }
        if !enabled {
            self.clear();
            self.status.set_attribute("hidden", "")?;
            return Ok(());
        }
        let clock: Performance = self
            .window
            .performance()
            .ok_or("Performance clock unavailable")?;
        let rate = Rc::new(RefCell::new(FrameRate::start(clock.now())));
        let tick_rate = rate.clone();
        let output = self.status.clone();
        let document = self.document.clone();
        let tick = Closure::<dyn FnMut()>::new(move || {
            let now = clock.now();
            let mut rate = tick_rate.borrow_mut();
            if document.hidden() {
                *rate = FrameRate::start(now);
                output.set_text_content(Some("绘制 — FPS"));
            } else if let Some(fps) = rate.sample(now) {
                output.set_text_content(Some(&format!("绘制 {fps:.1} FPS")));
            }
        });
        let timer = self
            .window
            .set_interval_with_callback_and_timeout_and_arguments_0(
                tick.as_ref().unchecked_ref(),
                1000,
            )?;
        self.active = Some(ActiveCounter {
            timer,
            rate,
            _tick: tick,
        });
        self.status.set_text_content(Some("绘制 — FPS"));
        self.status.remove_attribute("hidden")?;
        Ok(())
    }

    pub(crate) fn submitted(&mut self) {
        if let Some(active) = &self.active {
            active.rate.borrow_mut().submit();
        }
    }

    fn clear(&mut self) {
        if let Some(active) = self.active.take() {
            self.window.clear_interval_with_handle(active.timer);
        }
    }
}

impl Drop for FpsHud {
    fn drop(&mut self) {
        self.clear();
    }
}
