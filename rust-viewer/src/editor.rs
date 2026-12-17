//! Reversible transactions over canonical single-frame XYZ rows, never viewport samples.
use crate::{
    stream_scene::{LodAtom, StreamScene},
    structure::Element,
};
use glam::DVec3;
use std::{collections::VecDeque, fmt::Write};

pub const EDIT_LIMIT: u32 = 100_000;
const HISTORY_COMMANDS: usize = 128;
const HISTORY_ROWS: usize = 200_000;
pub const EXPORT_ROWS: u32 = 4_096;

#[derive(Clone, Copy)]
pub enum EditTarget {
    Row(u32),
    Element(Element),
}

#[derive(Clone, Copy)]
pub enum EditPosition {
    Absolute(DVec3),
    Offset(DVec3),
}

struct Change {
    row: u32,
    before: LodAtom,
    after: LodAtom,
}

#[derive(Default)]
pub struct EditHistory {
    past: VecDeque<Vec<Change>>,
    future: Vec<Vec<Change>>,
    past_rows: usize,
}

impl EditHistory {
    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn apply(
        &mut self,
        scene: &mut StreamScene,
        target: EditTarget,
        element: Option<Element>,
        position: EditPosition,
    ) -> Result<usize, &'static str> {
        let len = scene.len();
        if !(1..=EDIT_LIMIT).contains(&len) {
            return Err("目前只编辑不超过 10 万原子的单帧 XYZ。");
        }
        let positions = match target {
            EditTarget::Row(row) if row < len => row..row + 1,
            EditTarget::Row(_) => return Err("未选中有效源原子。"),
            EditTarget::Element(_) => 0..len,
        };
        let mut changes = Vec::new();
        for row in positions {
            let before = scene.atom(row);
            if matches!(target, EditTarget::Element(wanted) if before.element != wanted) {
                continue;
            }
            let point = match position {
                EditPosition::Absolute(value) => value,
                EditPosition::Offset(delta) => before.point + delta,
            };
            if !point.is_finite() || point.abs().max_element() > 1.0e12 {
                return Err("坐标须为有限数字，且每轴绝对值不超过 10¹² Å；未修改任何原子。");
            }
            let after = LodAtom {
                point,
                element: element.unwrap_or(before.element),
                ..before
            };
            if before.point != after.point || before.element != after.element {
                changes.push(Change { row, before, after });
            }
        }
        let count = changes.len();
        if count == 0 {
            return Ok(0);
        }
        Self::write(scene, &changes, true);
        self.future.clear();
        self.past_rows += count;
        self.past.push_back(changes);
        while self.past_rows > HISTORY_ROWS || self.past.len() > HISTORY_COMMANDS {
            self.past_rows -= self.past.pop_front().expect("history").len();
        }
        Ok(count)
    }

    pub fn undo(&mut self, scene: &mut StreamScene) -> usize {
        let Some(changes) = self.past.pop_back() else {
            return 0;
        };
        Self::write(scene, &changes, false);
        let count = changes.len();
        self.future.push(changes);
        self.past_rows -= count;
        count
    }

    pub fn redo(&mut self, scene: &mut StreamScene) -> usize {
        let Some(changes) = self.future.pop() else {
            return 0;
        };
        Self::write(scene, &changes, true);
        let count = changes.len();
        self.past.push_back(changes);
        self.past_rows += count;
        count
    }

    fn write(scene: &mut StreamScene, changes: &[Change], forward: bool) {
        let mut moved = false;
        for change in changes {
            moved |= change.before.point != change.after.point;
            let atom = if forward { change.after } else { change.before };
            debug_assert_eq!(atom.id, scene.atom(change.row).id);
            scene.replace_row(change.row, atom.point, atom.element);
        }
        // The fixed-size edit path rebuilds only for positions; element-only
        // changes keep the existing spatial partition. Larger edits need an
        // incrementally updatable index before increasing EDIT_LIMIT.
        if moved {
            scene.rebuild_index();
        }
    }
}

pub fn xyz_chunk(scene: &StreamScene, comment: &str, from: u32) -> Vec<u8> {
    let end = from.saturating_add(EXPORT_ROWS).min(scene.len());
    let mut out = String::with_capacity(end.saturating_sub(from) as usize * 48);
    if from == 0 {
        writeln!(out, "{}\n{comment}", scene.len()).unwrap();
    }
    for row in from..end {
        let atom = scene.atom(row);
        let [x, y, z] = atom.point.to_array();
        // Scientific notation is bounded and Rust emits round-trip f64 digits.
        writeln!(out, "{} {x:e} {y:e} {z:e}", atom.element.symbol()).unwrap();
    }
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{stream_scene::LodRequest, xyz_stream::XyzStream};
    use glam::Quat;

    fn fixture() -> StreamScene {
        let mut scene = StreamScene::new();
        for (i, name) in ["H", "O", "H"].into_iter().enumerate() {
            scene.push(
                i as u32,
                DVec3::splat(i as f64),
                Element::parse(name).unwrap(),
            );
        }
        scene
    }

    #[test]
    fn batch_is_atomic_and_undo_redo_does_not_touch_other_rows() {
        let mut scene = fixture();
        let mut h = EditHistory::default();
        let target = EditTarget::Element(Element::parse("H").unwrap());
        let c = Element::parse("C");
        assert!(h
            .apply(
                &mut scene,
                target,
                c,
                EditPosition::Offset(DVec3::splat(1e12))
            )
            .is_err());
        assert_eq!(scene.atom(0).element.symbol(), "H");
        assert!(!h.can_undo());
        assert_eq!(
            h.apply(&mut scene, target, c, EditPosition::Offset(DVec3::X * 20.))
                .unwrap(),
            2
        );
        assert_eq!(scene.atom(1).point, DVec3::ONE);
        let picked = scene.snapshot(&LodRequest {
            center: DVec3::X * 20.,
            scale: 1.,
            rotation: Quat::IDENTITY,
            half_width: 0.1,
            half_height: 0.1,
            budget: 4,
        });
        assert_eq!(picked.iter().map(|a| a.id).collect::<Vec<_>>(), [0]);
        assert_eq!(h.undo(&mut scene), 2);
        assert!(h.can_redo());
        assert_eq!(scene.atom(2).point, DVec3::splat(2.));
        assert_eq!(h.redo(&mut scene), 2);
        assert_eq!(h.undo(&mut scene), 2);
        h.apply(
            &mut scene,
            EditTarget::Row(1),
            c,
            EditPosition::Absolute(DVec3::ZERO),
        )
        .unwrap();
        assert!(!h.can_redo());
    }

    #[test]
    fn export_multiple_chunks_round_trips_all_rows_and_comment() {
        let mut s = StreamScene::new();
        let element = Element::parse("Au").unwrap();
        let p = DVec3::new(0.1234567891234568, -1.25e-190, 5.5);
        for row in 0..EXPORT_ROWS + 1 {
            s.push(row, p, element);
        }
        let mut parser = XyzStream::new();
        let mut read = 0;
        let mut atom = |row, point, e| {
            assert_eq!(row, read);
            assert_eq!(point, p);
            assert_eq!(e, element);
            read += 1;
        };
        let first = xyz_chunk(&s, "材料 sample", 0);
        assert!(std::str::from_utf8(&first).unwrap().lines().nth(1).unwrap() == "材料 sample");
        parser.feed(&first, &mut atom).unwrap();
        parser
            .feed(&xyz_chunk(&s, "ignored", EXPORT_ROWS), &mut atom)
            .unwrap();
        parser.finish(&mut atom).unwrap();
        assert_eq!(read, EXPORT_ROWS + 1);
    }
}
