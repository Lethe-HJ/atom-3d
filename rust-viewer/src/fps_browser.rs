use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{Document, Element, Performance, Window};

use crate::frame_rate::{trace, FrameRate, FrameSample, HISTORY};

#[derive(Clone)]
struct Display {
    fps: Element,
    submit: Element,
    fps_path: Element,
    submit_path: Element,
}

impl Display {
    fn reset(&self) {
        self.fps.set_text_content(Some("绘制 — FPS"));
        self.submit.set_text_content(Some("主线程 — ms"));
        let _ = self.fps_path.set_attribute("d", "");
        let _ = self.submit_path.set_attribute("d", "");
    }

    fn update(&self, sample: FrameSample, history: &VecDeque<FrameSample>) {
        self.fps
            .set_text_content(Some(&format!("绘制 {:.1} FPS", sample.fps)));
        let text = sample
            .mean_submit_ms
            .map_or("主线程 — ms".to_owned(), |ms| {
                format!("主线程 {ms:.2} ms")
            });
        self.submit.set_text_content(Some(&text));
        let fps_ceiling = history.iter().map(|s| s.fps).fold(60.0, f64::max);
        let ms_ceiling = history
            .iter()
            .filter_map(|s| s.mean_submit_ms)
            .fold(16.7, f64::max);
        let _ = self.fps_path.set_attribute(
            "d",
            &trace(history.iter().map(|s| Some(s.fps)), fps_ceiling),
        );
        let _ = self.submit_path.set_attribute(
            "d",
            &trace(history.iter().map(|s| s.mean_submit_ms), ms_ceiling),
        );
    }
}

struct ActiveCounter {
    timer: i32,
    rate: Rc<RefCell<FrameRate>>,
    clock: Performance,
    _tick: Closure<dyn FnMut()>,
}

pub(crate) struct FpsHud {
    window: Window,
    document: Document,
    root: Element,
    display: Display,
    active: Option<ActiveCounter>,
}

impl FpsHud {
    pub(crate) fn new(window: Window, document: Document, root: Element) -> Result<Self, JsValue> {
        let find = |selector| {
            root.query_selector(selector)?
                .ok_or_else(|| JsValue::from_str(selector))
        };
        Ok(Self {
            window,
            document,
            display: Display {
                fps: find("#fps-value")?,
                submit: find("#fps-submit")?,
                fps_path: find("#fps-history")?,
                submit_path: find("#fps-submit-history")?,
            },
            root,
            active: None,
        })
    }

    pub(crate) fn enable(&mut self, enabled: bool) -> Result<(), JsValue> {
        if enabled == self.active.is_some() {
            return Ok(());
        }
        if !enabled {
            self.clear();
            self.root.set_attribute("hidden", "")?;
            return Ok(());
        }
        let clock = self
            .window
            .performance()
            .ok_or("Performance clock unavailable")?;
        let tick_clock = clock.clone();
        let rate = Rc::new(RefCell::new(FrameRate::start(clock.now())));
        let tick_rate = rate.clone();
        let display = self.display.clone();
        let document = self.document.clone();
        let mut history = VecDeque::with_capacity(HISTORY);
        let mut was_hidden = false;
        let tick = Closure::<dyn FnMut()>::new(move || {
            let now = tick_clock.now();
            let mut rate = tick_rate.borrow_mut();
            let hidden = document.hidden();
            if hidden || was_hidden {
                *rate = FrameRate::start(now);
                history.clear();
                display.reset();
            } else if let Some(sample) = rate.sample(now) {
                if history.len() == HISTORY {
                    history.pop_front();
                }
                history.push_back(sample);
                display.update(sample, &history);
            }
            was_hidden = hidden;
        });
        let timer = self
            .window
            .set_interval_with_callback_and_timeout_and_arguments_0(
                tick.as_ref().unchecked_ref(),
                500,
            )?;
        self.active = Some(ActiveCounter {
            timer,
            rate,
            clock,
            _tick: tick,
        });
        self.display.reset();
        self.root.remove_attribute("hidden")?;
        Ok(())
    }

    /// No performance-clock query or allocation when disabled.
    pub(crate) fn begin_draw(&self) -> Option<f64> {
        self.active.as_ref().map(|active| active.clock.now())
    }

    pub(crate) fn submitted(&self, began: Option<f64>) {
        if let (Some(active), Some(began)) = (&self.active, began) {
            active.rate.borrow_mut().submit(active.clock.now() - began);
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
