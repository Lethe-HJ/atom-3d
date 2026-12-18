use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use web_sys::{ErrorEvent, Event, MessageEvent, Worker, WorkerOptions, WorkerType};

use super::WorkerProgram;

/// Owns both callback lifetimes. Dropping the endpoint stops delivery and
/// terminates the worker; callbacks should capture the app only weakly.
pub(crate) struct WorkerEndpoint {
    worker: Worker,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _error: Closure<dyn FnMut(Event)>,
}

impl WorkerEndpoint {
    pub(crate) fn launch(
        program: WorkerProgram,
        mut on_message: impl FnMut(JsValue) + 'static,
        mut on_error: impl FnMut(String) + 'static,
    ) -> Result<Self, JsValue> {
        let options = WorkerOptions::new();
        options.set_type(WorkerType::Module);
        let worker = Worker::new_with_options(program.url(), &options)?;
        let message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            on_message(event.data());
        });
        let error = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            // Chrome dispatches a plain Event for a failed module graph load.
            // Reading ErrorEvent.message from it throws inside the callback and
            // leaves the import/editor stuck waiting for the worker.
            let message = event
                .dyn_ref::<ErrorEvent>()
                .map(ErrorEvent::message)
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| {
                    "模块加载失败。若要刷新，请先导出当前结构，再刷新页面重试。".into()
                });
            on_error(message);
        });
        worker.set_onmessage(Some(message.as_ref().unchecked_ref()));
        worker.set_onerror(Some(error.as_ref().unchecked_ref()));
        Ok(Self {
            worker,
            _message: message,
            _error: error,
        })
    }

    pub(crate) fn send(&self, payload: &JsValue) -> Result<(), JsValue> {
        self.worker.post_message(payload)
    }
}

impl Drop for WorkerEndpoint {
    fn drop(&mut self) {
        self.worker.set_onmessage(None);
        self.worker.set_onerror(None);
        self.worker.terminate();
    }
}
