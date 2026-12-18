use super::{listen, required, set_field, start_worker, State};
use crate::periodic::{PeriodicCell, ReplicaGrid, MAX_PERIODIC_ATOMS};
use glam::DVec3;
use js_sys::{Array, Object};
use wasm_bindgen::prelude::*;
use web_sys::{Document, Element, Event, HtmlInputElement};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct LatticeInfo {
    pub basis: [DVec3; 3],
    pub origin: DVec3,
    pub pbc: Option<[bool; 3]>,
    pub grid: Option<ReplicaGrid>,
}

pub(super) struct LatticePanel {
    root: Element,
    parameters: Element,
    basis: Element,
    pbc: Element,
    fractional: Element,
    visible: HtmlInputElement,
    show_cell: bool,
    shown: Option<LatticeInfo>,
    cell: Option<PeriodicCell>,
    last_point: Option<DVec3>,
}

impl LatticePanel {
    pub fn new(document: &Document) -> Result<Self, JsValue> {
        Ok(Self {
            root: required(document, "lattice-panel")?,
            parameters: required(document, "lattice-parameters")?,
            basis: required(document, "lattice-basis")?,
            pbc: required(document, "lattice-pbc")?,
            fractional: required(document, "lattice-fractional")?,
            visible: required(document, "lattice-visible")?,
            show_cell: true,
            shown: None,
            cell: None,
            last_point: None,
        })
    }

    pub fn show_cell(&self) -> bool {
        self.show_cell
    }

    pub fn sync(&mut self, info: Option<LatticeInfo>, point: Option<DVec3>) {
        if self.shown != info {
            self.shown = info;
            self.cell = info.and_then(|i| PeriodicCell::new(i.basis).ok());
            self.update_parameters(info);
            self.update_fractional(point);
        } else if self.last_point != point {
            self.update_fractional(point);
        }
    }

    fn update_parameters(&self, info: Option<LatticeInfo>) {
        let Some(info) = info else {
            let _ = self.root.set_attribute("hidden", "");
            return;
        };
        let _ = self.root.remove_attribute("hidden");
        let parameters = self.cell.and_then(|c| c.parameters()).map_or_else(
            || "晶胞矩阵退化或超出数值范围，无法计算晶格参数。".to_owned(),
            |([a, b, c], [alpha, beta, gamma], volume)| {
                format!(
                    "a {a:.5} · b {b:.5} · c {c:.5} Å\nα {alpha:.3}° · β {beta:.3}° · γ {gamma:.3}°\n体积 {volume:.5} Å³"
                )
            },
        );
        self.parameters.set_text_content(Some(&parameters));
        let [a, b, c] = info.basis.map(vector);
        let title = info.grid.map_or(String::new(), |grid| {
            let [x, y, z] = grid.repeats();
            format!("超胞 {x} × {y} × {z} · 下列为源晶胞\n")
        });
        let offset = if info.origin == DVec3::ZERO {
            String::new()
        } else {
            format!("\n晶胞原点 {}", vector(info.origin))
        };
        self.basis.set_text_content(Some(&format!(
            "{title}晶格矢量（Å）\na {a}\nb {b}\nc {c}{offset}"
        )));
        let flags = info.pbc.map_or("未标注".into(), |flags| {
            let [a, b, c] = flags.map(|enabled| if enabled { "开" } else { "关" });
            format!("a {a} · b {b} · c {c}")
        });
        self.pbc
            .set_text_content(Some(&format!("周期边界（PBC）：{flags}")));
    }

    fn update_fractional(&mut self, point: Option<DVec3>) {
        self.last_point = point;
        if let Some(value) = self
            .cell
            .and_then(|c| c.cartesian_to_fractional(point? - self.shown?.origin))
        {
            let _ = self.fractional.remove_attribute("hidden");
            self.fractional.set_text_content(Some(&format!(
                "选中原子的分数坐标（源晶胞基底，不折回）：{}",
                vector(value)
            )));
        } else {
            self.fractional.set_text_content(None);
            let _ = self.fractional.set_attribute("hidden", "");
        }
    }
}

fn vector(value: DVec3) -> String {
    let [x, y, z] = value.to_array();
    format!("[{x:.6}, {y:.6}, {z:.6}]")
}

pub(super) fn bind(state: &State, document: &Document, source_count: u64) -> Result<(), JsValue> {
    let toggle = state.borrow().lattice_panel.visible.clone();
    let s = state.clone();
    let input = toggle.clone();
    listen(&toggle, "change", move |_: Event| {
        s.borrow_mut().lattice_panel.show_cell = input.checked();
        super::schedule(&s);
    })?;

    let button: Element = required(document, "lattice-apply")?;
    let feedback: Element = required(document, "lattice-feedback")?;
    let inputs: [HtmlInputElement; 3] = [
        required(document, "lattice-repeat-a")?,
        required(document, "lattice-repeat-b")?,
        required(document, "lattice-repeat-c")?,
    ];
    let s = state.clone();
    listen(&button, "click", move |_: Event| {
        let repeats = inputs.each_ref().map(|input| {
            let value = input.value_as_number();
            (value.fract() == 0.0 && (1.0..=u32::MAX as f64).contains(&value))
                .then_some(value as u32)
        });
        let [Some(a), Some(b), Some(c)] = repeats else {
            feedback.set_text_content(Some("每个方向请输入正整数。"));
            return;
        };
        let Ok(grid) = ReplicaGrid::new([a, b, c]) else {
            feedback.set_text_content(Some("复制倍数过大。"));
            return;
        };
        if grid.replica_count() > MAX_PERIODIC_ATOMS / source_count {
            feedback.set_text_content(Some("超胞不能超过 2,000 万个虚拟原子。"));
            return;
        }
        feedback.set_text_content(None);
        launch_repeat(&s, grid);
    })
}

pub(super) fn launch_repeat(state: &State, grid: ReplicaGrid) {
    let [a, b, c] = grid.repeats();
    let request = Object::new();
    // Keep the scalar request for older cached workers and avoid sending an
    // approximation when only a true anisotropic replication is acceptable.
    let dimensions = if a == b && b == c {
        set_field(&request, "repeat", a.into())
    } else {
        let dims = Array::new();
        for n in [a, b, c] {
            dims.push(&n.into());
        }
        set_field(&request, "repeats", dims.into())
    };
    if dimensions.is_ok()
        && set_field(&request, "kind", "periodic".into()).is_ok()
        && set_field(&request, "latticeInfo", true.into()).is_ok()
    {
        start_worker(state, &request, "LiFePO₄".into(), Some(grid));
    }
}
