//! Reversible transactions over canonical single-frame XYZ rows, never viewport samples.
use crate::{
    extxyz::ExtXyzHeader,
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

#[derive(Clone, Copy)]
struct StableAtom {
    id: u32,
    point: DVec3,
    element: Element,
}

enum Transaction {
    Patch(Vec<Change>),
    Insert(Vec<(u32, StableAtom)>),
    Remove(Vec<(u32, StableAtom)>),
}

impl Transaction {
    fn len(&self) -> usize {
        match self {
            Self::Patch(rows) => rows.len(),
            Self::Insert(rows) | Self::Remove(rows) => rows.len(),
        }
    }
}

#[derive(Default)]
pub struct EditHistory {
    past: VecDeque<Transaction>,
    future: Vec<Transaction>,
    past_rows: usize,
    // Dense scene slots stay consecutive for culling, bond lookup and export.
    // Not allocated until the first insertion/deletion; IDs are ascending in
    // file order and a previously allocated ID is never assigned again.
    ids: Option<Vec<u32>>,
    next_id: Option<u32>,
}

impl EditHistory {
    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn stable_ids(&self) -> Option<&[u32]> {
        self.ids.as_deref()
    }

    fn stable(&self, scene: &StreamScene, row: u32) -> StableAtom {
        let atom = scene.atom(row);
        StableAtom {
            id: self.ids.as_ref().map_or(row, |ids| ids[row as usize]),
            point: atom.point,
            element: atom.element,
        }
    }

    fn dense(&self, scene: &StreamScene, id: u32) -> Result<u32, &'static str> {
        match &self.ids {
            Some(ids) => ids.binary_search(&id).ok().map(|idx| idx as u32),
            None => (id < scene.len()).then_some(id),
        }
        .ok_or("未选中有效原子，或该原子已被删除。")
    }

    fn set_new(&mut self, scene: &mut StreamScene, command: Transaction) -> usize {
        let count = command.len();
        if count != 0 {
            self.write(scene, &command, true);
            self.future.clear();
            self.past_rows += count;
            self.past.push_back(command);
            while self.past_rows > HISTORY_ROWS || self.past.len() > HISTORY_COMMANDS {
                self.past_rows -= self.past.pop_front().expect("history").len();
            }
        }
        count
    }

    fn valid_size(scene: &StreamScene) -> Result<(), &'static str> {
        (1..=EDIT_LIMIT)
            .contains(&scene.len())
            .then_some(())
            .ok_or("目前只编辑不超过 10 万原子的单帧 XYZ。")
    }

    fn valid_point(point: DVec3) -> Result<(), &'static str> {
        (point.is_finite() && point.abs().max_element() <= 1.0e12)
            .then_some(())
            .ok_or("坐标须为有限数字，且每轴绝对值不超过 10¹² Å；未修改任何原子。")
    }

    pub fn apply(
        &mut self,
        scene: &mut StreamScene,
        target: EditTarget,
        element: Option<Element>,
        position: EditPosition,
    ) -> Result<usize, &'static str> {
        Self::valid_size(scene)?;
        let positions = match target {
            EditTarget::Row(id) => {
                let row = self.dense(scene, id)?;
                row..row + 1
            }
            EditTarget::Element(_) => 0..scene.len(),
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
            Self::valid_point(point)?;
            let after = LodAtom {
                point,
                element: element.unwrap_or(before.element),
                ..before
            };
            if before.point != after.point || before.element != after.element {
                changes.push(Change { row, before, after });
            }
        }
        Ok(self.set_new(scene, Transaction::Patch(changes)))
    }

    pub fn add(
        &mut self,
        scene: &mut StreamScene,
        element: Element,
        point: DVec3,
    ) -> Result<usize, &'static str> {
        Self::valid_size(scene)?;
        Self::valid_point(point)?;
        let row = scene.len();
        if row >= EDIT_LIMIT {
            return Err("已达到 10 万原子的编辑上限。");
        }
        let id = self.next_id.unwrap_or(row);
        self.next_id = Some(id.checked_add(1).ok_or("本次编辑的原子编号已用完。")?);
        Ok(self.set_new(
            scene,
            Transaction::Insert(vec![(row, StableAtom { id, point, element })]),
        ))
    }

    pub fn remove(
        &mut self,
        scene: &mut StreamScene,
        target: EditTarget,
    ) -> Result<usize, &'static str> {
        Self::valid_size(scene)?;
        let rows = match target {
            EditTarget::Row(id) => {
                let row = self.dense(scene, id)?;
                vec![(row, self.stable(scene, row))]
            }
            EditTarget::Element(wanted) => (0..scene.len())
                .filter(|&row| scene.atom(row).element == wanted)
                .map(|row| (row, self.stable(scene, row)))
                .collect::<Vec<_>>(),
        };
        if rows.len() == scene.len() as usize {
            return Err("至少保留一个原子；未删除任何原子。");
        }
        if !rows.is_empty() {
            self.next_id.get_or_insert(scene.len());
        }
        Ok(self.set_new(scene, Transaction::Remove(rows)))
    }

    pub fn undo(&mut self, scene: &mut StreamScene) -> usize {
        let Some(changes) = self.past.pop_back() else {
            return 0;
        };
        self.write(scene, &changes, false);
        let count = changes.len();
        self.future.push(changes);
        self.past_rows -= count;
        count
    }

    pub fn redo(&mut self, scene: &mut StreamScene) -> usize {
        let Some(changes) = self.future.pop() else {
            return 0;
        };
        self.write(scene, &changes, true);
        let count = changes.len();
        self.past.push_back(changes);
        self.past_rows += count;
        count
    }

    fn write(&mut self, scene: &mut StreamScene, transaction: &Transaction, forward: bool) {
        let (rows, insert) = match transaction {
            Transaction::Patch(changes) => {
                let mut moved = false;
                for change in changes {
                    moved |= change.before.point != change.after.point;
                    let atom = if forward { change.after } else { change.before };
                    debug_assert_eq!(atom.id, scene.atom(change.row).id);
                    scene.replace_row(change.row, atom.point, atom.element);
                }
                if moved {
                    scene.rebuild_index();
                }
                return;
            }
            Transaction::Insert(rows) => (rows, forward),
            Transaction::Remove(rows) => (rows, !forward),
        };

        if insert && rows.len() == 1 && rows[0].0 == scene.len() {
            // The common append path does not copy or rebuild the existing tree.
            let ids = self.ids.get_or_insert_with(|| (0..scene.len()).collect());
            let (slot, atom) = rows[0];
            scene.push(slot, atom.point, atom.element);
            ids.push(atom.id);
            return;
        }

        let len = if insert {
            scene.len() + rows.len() as u32
        } else {
            scene.len() - rows.len() as u32
        };
        let mut ids = Vec::with_capacity(len as usize);
        let mut next = StreamScene::new();
        let mut changes = rows.iter().peekable();
        let mut previous = 0;
        for slot in 0..len {
            let atom = if insert && changes.peek().is_some_and(|(row, _)| *row == slot) {
                changes.next().expect("insert row").1
            } else {
                while !insert && changes.peek().is_some_and(|(row, _)| *row == previous) {
                    changes.next();
                    previous += 1;
                }
                let atom = self.stable(scene, previous);
                previous += 1;
                atom
            };
            next.push(slot, atom.point, atom.element);
            ids.push(atom.id);
        }
        debug_assert!(ids.is_sorted() && !ids.windows(2).any(|w| w[0] == w[1]));
        *scene = next;
        self.ids = Some(ids);
    }
}

/// Patch a validated source row, copying every untouched byte, including
/// original numeric spelling and opaque string/logical properties.
pub(crate) fn patch_extended_row(
    header: &ExtXyzHeader,
    row: &[u8],
    element: Element,
    point: DVec3,
    out: &mut Vec<u8>,
) -> Result<(), &'static str> {
    let text = std::str::from_utf8(row).map_err(|_| "源 ExtXYZ 行不是 UTF-8。")?;
    let mut copied = 0;
    let mut columns = 0;
    for (idx, token) in text.split_ascii_whitespace().enumerate() {
        columns += 1;
        let coord = idx
            .checked_sub(header.position_offset())
            .filter(|axis| *axis < 3);
        let replacement = if idx == header.species_offset() && token != element.symbol() {
            Some(element.symbol().to_string())
        } else if let Some(axis) = coord {
            let original = token.parse::<f64>().map_err(|_| "无效的源 ExtXYZ 坐标。")?;
            (original.to_bits() != point[axis].to_bits()).then(|| format!("{:e}", point[axis]))
        } else {
            None
        };
        if let Some(replacement) = replacement {
            let start = token.as_ptr() as usize - text.as_ptr() as usize;
            out.extend_from_slice(&row[copied..start]);
            out.extend_from_slice(replacement.as_bytes());
            copied = start + token.len();
        }
    }
    if columns != header.column_count() {
        return Err("源 ExtXYZ 行与字段声明不一致。");
    }
    out.extend_from_slice(&row[copied..]);
    Ok(())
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
    fn topology_stable_keys_and_dense_slots_diverge_without_reusing_ids() {
        let mut s = fixture();
        let mut h = EditHistory::default();
        let c = Element::parse("C").unwrap();
        assert_eq!(h.remove(&mut s, EditTarget::Row(1)).unwrap(), 1);
        assert_eq!(h.stable_ids().unwrap(), [0, 2]);
        assert_eq!(s.atom(1).id, 1);
        assert_eq!(s.atom(1).point, DVec3::splat(2.));
        assert!(h
            .apply(
                &mut s,
                EditTarget::Row(1),
                Some(c),
                EditPosition::Offset(DVec3::ZERO)
            )
            .is_err());
        assert_eq!(
            h.apply(
                &mut s,
                EditTarget::Row(2),
                Some(c),
                EditPosition::Offset(DVec3::ZERO)
            )
            .unwrap(),
            1
        );
        assert_eq!(s.atom(1).element, c);
        assert_eq!(h.undo(&mut s), 1);
        assert_eq!(h.undo(&mut s), 1);
        assert_eq!(h.stable_ids().unwrap(), [0, 1, 2]);
        assert_eq!(s.atom(1).element.symbol(), "O");
        assert_eq!(h.redo(&mut s), 1);
        assert_eq!(h.redo(&mut s), 1);
        assert_eq!(h.add(&mut s, c, DVec3::X).unwrap(), 1);
        assert_eq!(h.stable_ids().unwrap(), [0, 2, 3]);
        assert_eq!(h.undo(&mut s), 1);
        assert_eq!(h.redo(&mut s), 1);
        assert_eq!(h.stable_ids().unwrap(), [0, 2, 3]);
        assert_eq!(h.undo(&mut s), 1);
        assert_eq!(h.add(&mut s, c, DVec3::Y).unwrap(), 1);
        assert_eq!(h.stable_ids().unwrap(), [0, 2, 4]);
        assert!(!h.can_redo());
        assert_eq!(s.atom(2).point, DVec3::Y);
    }

    #[test]
    fn topology_batch_restores_leading_interior_and_trailing_rows_in_order() {
        let mut s = fixture();
        let mut h = EditHistory::default();
        let wanted = EditTarget::Element(Element::parse("H").unwrap());
        assert_eq!(h.remove(&mut s, wanted).unwrap(), 2);
        assert_eq!(s.len(), 1);
        assert_eq!(h.stable_ids().unwrap(), [1]);
        assert!(h.remove(&mut s, EditTarget::Row(1)).is_err());
        assert_eq!(h.undo(&mut s), 2);
        assert_eq!(
            std::str::from_utf8(&xyz_chunk(&s, "order", 0)).unwrap(),
            "3\norder\nH 0e0 0e0 0e0\nO 1e0 1e0 1e0\nH 2e0 2e0 2e0\n"
        );
        assert_eq!(h.redo(&mut s), 2);
        assert_eq!(h.stable_ids().unwrap(), [1]);
        assert_eq!(
            std::str::from_utf8(&xyz_chunk(&s, "order", 0)).unwrap(),
            "1\norder\nO 1e0 1e0 1e0\n"
        );
    }

    #[test]
    fn extended_export_patches_only_changed_tokens_in_file_column_order() {
        use crate::extxyz::parse_extxyz_header;
        let hdr = parse_extxyz_header(
            "Properties=id:I:1:oxidation_state:I:1:pos:R:3:note:S:1:species:S:1:active:L:1",
        )
        .unwrap();
        let old = "9007199254740993  +3  1.2500\t-0 3.0000e0 标签 Fe T \r";
        let mut out = vec![];
        let fe = Element::parse("Fe").unwrap();
        patch_extended_row(
            &hdr,
            old.as_bytes(),
            fe,
            DVec3::new(1.25, -0., 3.),
            &mut out,
        )
        .unwrap();
        assert_eq!(out, old.as_bytes());
        out.clear();
        patch_extended_row(
            &hdr,
            old.as_bytes(),
            Element::parse("Ni").unwrap(),
            DVec3::new(1.125, -0., 3.),
            &mut out,
        )
        .unwrap();
        assert_eq!(
            std::str::from_utf8(&out).unwrap(),
            "9007199254740993  +3  1.125e0\t-0 3.0000e0 标签 Ni T \r"
        );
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
