//! Built-in topology presentation is always available. Optional inference
//! contributes only its controls and computations, not the GPU bond graph.
use super::*;
use crate::bond_policy::{BondPolicy, BondRequest, Topology};

pub(super) struct BondFeature {
    pub(super) policy: BondPolicy,
    show: HtmlInputElement,
    #[cfg(feature = "bond-inference")]
    inference: InferenceControls,
    pub(super) status: Element,
    pairs: Vec<([u32; 2], u8)>,
}

#[cfg(feature = "bond-inference")]
struct InferenceControls {
    enable: HtmlInputElement,
    mode: Element,
}

const INFERENCE_AVAILABLE: bool = cfg!(feature = "bond-inference");

impl BondFeature {
    pub(super) fn new(doc: &Document) -> Result<Self, JsValue> {
        Ok(Self {
            policy: BondPolicy::new(INFERENCE_AVAILABLE),
            show: required(doc, "bonds")?,
            #[cfg(feature = "bond-inference")]
            inference: InferenceControls {
                enable: required(doc, "bond-inference")?,
                mode: required(doc, "bond-mode")?,
            },
            status: required(doc, "bond-status")?,
            pairs: Vec::new(),
        })
    }

    pub(super) fn sync(&self, canvas: &HtmlCanvasElement) {
        let source = self.policy.topology();
        self.show
            .set_checked(self.policy.can_show() && self.policy.shown());
        self.show.set_disabled(!self.policy.can_show());
        #[cfg(feature = "bond-inference")]
        {
            self.inference.enable.set_checked(self.policy.infer);
            self.inference
                .enable
                .set_disabled(!self.policy.can_configure_inference());
            if self.policy.can_infer() {
                let _ = self.inference.mode.remove_attribute("disabled");
            } else {
                let _ = self.inference.mode.set_attribute("disabled", "");
            }
        }
        let _ = canvas.set_attribute(
            "data-bond-source",
            match source {
                Topology::Unknown if INFERENCE_AVAILABLE => "inferable",
                Topology::Unknown => "none",
                Topology::File => "file",
                Topology::Unavailable => "unavailable",
                Topology::CifUnsupported => "cif-unsupported",
                Topology::CifContacts => "cif-contacts",
            },
        );
    }

    pub(super) fn clear_draw(&mut self, gpu: &mut Gpu, canvas: &HtmlCanvasElement) {
        gpu.set_indexed_bonds(&[]);
        self.pairs.clear();
        for key in [
            "data-bond-count",
            "data-bond-candidates",
            "data-bond-truncated",
            "data-bond-ms",
            "data-bond-profile",
            "data-bond-double",
            "data-bond-triple",
            "data-bond-aromatic",
            "data-bond-explicit",
            "data-bond-instance-bytes",
        ] {
            let _ = canvas.remove_attribute(key);
        }
        self.status
            .set_text_content(Some(match self.policy.topology() {
                Topology::Unavailable => "电荷密度视图不显示原子键。",
                Topology::CifUnsupported => {
                    "暂不显示 CIF 成键：文件拓扑、无序占位或结构类型尚不支持自动推断。"
                }
                Topology::CifContacts if self.policy.shown() => "正在计算 CIF 周期配位接触。",
                Topology::CifContacts => "可显示 CIF 周期配位接触；不是文件原始键或键级。",
                Topology::File if !self.policy.visible => "已隐藏文件自带键；未修改文件拓扑。",
                Topology::File => "从当前视图读取文件自带键。",
                Topology::Unknown if !INFERENCE_AVAILABLE => "当前版本只显示文件自带键。",
                Topology::Unknown if !self.policy.infer => "已关闭成键推断；不影响文件自带键。",
                Topology::Unknown if self.policy.visible => "推断键将在结构就绪后计算。",
                Topology::Unknown => "距离推断，不代表键级。",
            }));
    }

    pub(super) fn accept(
        &mut self,
        gpu: &mut Gpu,
        canvas: &HtmlCanvasElement,
        message: &JsValue,
        slots: usize,
        limited: bool,
        want: BondRequest,
    ) -> Result<(), String> {
        if want == BondRequest::None {
            self.clear_draw(gpu, canvas);
            return Ok(());
        }
        let cif_contacts = want == BondRequest::CifContacts;
        if cif_contacts
            && Reflect::get(message, &"bondCifContacts".into())
                .ok()
                .and_then(|value| value.as_bool())
                == Some(true)
        {
            if let Some(error) = Reflect::get(message, &"bondError".into())
                .ok()
                .and_then(|value| value.as_string())
            {
                self.clear_draw(gpu, canvas);
                self.status.set_text_content(Some(&error));
                return Ok(());
            }
        }
        let raw = Reflect::get(message, &"bonds".into())
            .ok()
            .and_then(|v| v.dyn_into::<Uint32Array>().ok())
            .ok_or("Worker 未返回请求的成键数据。")?;
        let explicit = Reflect::get(message, &"bondExplicit".into())
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let profile = match want {
            BondRequest::File if explicit => 0,
            BondRequest::CifContacts
                if !explicit
                    && Reflect::get(message, &"bondCifContacts".into())
                        .ok()
                        .and_then(|v| v.as_bool())
                        == Some(true) =>
            {
                2
            }
            BondRequest::Inferred(profile)
                if !explicit && number(message, "bondMode") == Some(u32::from(profile)) =>
            {
                profile
            }
            _ => return Err("Worker 成键来源与当前结构或模式不符。".into()),
        };
        if !(2..=98_306).contains(&raw.length()) || raw.length() % 2 != 0 {
            return Err("Worker 成键缓冲大小无效。".into());
        }
        let packed = raw.to_vec();
        let [candidates, truncated, pairs @ ..] = &packed[..] else {
            unreachable!()
        };
        if *truncated > 1
            || pairs
                .chunks_exact(2)
                .any(|pair| pair[0] >= pair[1] || pair[1] as usize >= slots)
        {
            return Err("Worker 成键端点无效。".into());
        }
        let orders = Reflect::get(message, &"bondOrders".into())
            .ok()
            .and_then(|v| v.dyn_into::<Uint32Array>().ok());
        if (cif_contacts && orders.is_some())
            || (explicit && orders.is_none())
            || orders
                .as_ref()
                .is_some_and(|o| o.length() as usize != pairs.len() / 2)
        {
            return Err("Worker 键级缓冲大小无效。".into());
        }
        let mut counts = [0usize; 5];
        self.pairs.clear();
        for (i, v) in pairs.chunks_exact(2).enumerate() {
            let order = orders.as_ref().map_or(1, |o| o.get_index(i as u32));
            if !(1..=4).contains(&order) {
                return Err("Worker 键级无效。".into());
            }
            counts[order as usize] += 1;
            self.pairs.push(([v[0], v[1]], order as u8));
        }
        let _ = canvas.set_attribute(
            "data-bond-explicit",
            if explicit { "true" } else { "false" },
        );
        for (key, count) in [
            ("data-bond-double", counts[2]),
            ("data-bond-triple", counts[3]),
            ("data-bond-aromatic", counts[4]),
        ] {
            let _ = canvas.set_attribute(key, &count.to_string());
        }
        gpu.set_indexed_bonds(&self.pairs);
        let _ = canvas.set_attribute(
            "data-bond-instance-bytes",
            &(self.pairs.len() * 8).to_string(),
        );
        let count = self.pairs.len();
        let suffix = if *truncated != 0 {
            "（达到计算上限）"
        } else {
            ""
        };
        let scope = if limited {
            "当前绘制的原子之间"
        } else {
            "当前结构"
        };
        let name = if cif_contacts {
            "CIF 周期配位接触"
        } else if explicit {
            "文件原始键"
        } else if profile == 1 {
            "分子价态约束"
        } else {
            "晶体距离配位"
        };
        let tail = if cif_contacts {
            "仅显示两端均在当前预览的接触，不代表化学键级。"
        } else if explicit {
            "未重新推断。"
        } else if profile == 1 {
            "仅对明确几何推断双键。"
        } else {
            "不自动补周期映像。"
        };
        self.status.set_text_content(Some(&if cif_contacts {
            format!("{name}：{scope}显示 {count} 条。{tail}")
        } else {
            format!(
                "{name}：{scope}显示 {count} 条{suffix}（双键 {}）。{tail}",
                counts[2]
            )
        }));
        let _ = canvas.set_attribute("data-bond-profile", &profile.to_string());
        let _ = canvas.set_attribute("data-bond-count", &count.to_string());
        if cif_contacts {
            let _ = canvas.remove_attribute("data-bond-candidates");
        } else {
            let _ = canvas.set_attribute("data-bond-candidates", &candidates.to_string());
        }
        let _ = canvas.set_attribute("data-bond-truncated", &truncated.to_string());
        let _ = canvas.remove_attribute("data-bond-ms");
        if let Some(ms) = nonnegative(message, "bondMs") {
            let _ = canvas.set_attribute("data-bond-ms", &format!("{ms:.3}"));
        }
        Ok(())
    }
}

pub(super) fn lifecycle(app: &mut App, event: DocumentEvent) {
    match event {
        DocumentEvent::ResetStructure => {
            app.bond_feature.policy.begin();
            app.bond_feature.sync(&app.canvas);
            app.clear_bonds();
        }
        DocumentEvent::DensityReady => {
            app.bond_feature.policy.suspend();
            app.bond_policy_changed();
        }
        DocumentEvent::DensityClosed => {
            app.bond_feature.policy.begin();
            app.bond_feature.sync(&app.canvas);
        }
        DocumentEvent::Close => {}
    }
}

pub(super) fn bind_builtin(state: &State) -> Result<(), JsValue> {
    let input = {
        let app = state.borrow();
        app.bond_feature.sync(&app.canvas);
        if !INFERENCE_AVAILABLE {
            app.bond_feature
                .status
                .set_text_content(Some("当前版本只显示文件自带键。"));
        }
        app.bond_feature.show.clone()
    };
    let s = state.clone();
    let control = input.clone();
    listen(&control, "change", move |_: Event| {
        let mut app = s.borrow_mut();
        if app.bond_feature.policy.show(input.checked()) {
            refresh_policy(app, &s);
        }
    })
}

fn refresh_policy(mut app: std::cell::RefMut<'_, App>, state: &State) {
    app.bond_policy_changed();
    let builtin = app.wants_builtin_bonds() && app.import.is_none();
    drop(app);
    if builtin {
        launch_crystal(state);
    }
    schedule(state);
}

#[cfg(feature = "bond-inference")]
pub(super) fn bind_inference(state: &State, _: &Document) -> Result<(), JsValue> {
    let (enable, mode) = {
        let app = state.borrow();
        let controls = &app.bond_feature.inference;
        (controls.enable.clone(), controls.mode.clone())
    };
    let s = state.clone();
    let input = enable.clone();
    listen(&enable, "change", move |_: Event| {
        let mut app = s.borrow_mut();
        if app.bond_feature.policy.inference(input.checked()) {
            refresh_policy(app, &s);
        }
    })?;
    let input = mode.clone();
    let s = state.clone();
    listen(&mode, "change", move |_: Event| {
        let mode = Reflect::get(&input, &"value".into())
            .ok()
            .and_then(|v| v.as_string());
        let mut app = s.borrow_mut();
        if app.bond_feature.policy.mode(match mode.as_deref() {
            Some("molecular") => 1,
            Some("coordination") => 2,
            _ => 0,
        }) {
            app.bond_policy_changed();
        }
        drop(app);
        schedule(&s);
    })
}
