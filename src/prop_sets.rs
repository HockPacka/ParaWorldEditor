//! Named arrangements of placed objects: select several, save them as one set, then
//! put the whole arrangement down with one click. Kept in one text file.
use std::path::PathBuf;

use bevy::prelude::*;

/// More objects than this are not kept in one set.
pub const MAX_ITEMS: usize = 300;

#[derive(Clone, Debug, PartialEq)]
pub struct SetItem {
    pub model: String,
    /// Metres east and south of the anchor (the first selected object).
    pub offset: Vec2,
    /// Height above the ground under the object.
    pub lift: f32,
    pub rotation: Quat,
    pub scale: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropSet {
    pub name: String,
    pub items: Vec<SetItem>,
}

impl PropSet {
    /// Where its objects end up when it goes down at `at`, as (model, pose). Those
    /// without ground below take the height of `at`.
    pub fn poses(&self, at: Vec3, turn: Quat, size: f32, ground: &dyn Fn(Vec2) -> Option<f32>) -> Vec<(String, crate::prop_edit::Pose)> {
        self.items.iter().map(|item| {
            let spot = turn * Vec3::new(item.offset.x, 0.0, item.offset.y) * size;
            let (x, z) = (at.x + spot.x, at.z + spot.z);
            let base = ground(Vec2::new(x, z)).unwrap_or(at.y);
            (item.model.clone(), crate::prop_edit::Pose {
                position: Vec3::new(x, base + item.lift * size, z),
                rotation: (turn * item.rotation).normalize(),
                scale: (item.scale * size).clamp(0.05, 100.0),
            })
        }).collect()
    }
}

#[derive(Default)]
pub struct PropSets {
    list: Option<Vec<PropSet>>,
    /// Name typed for the next set.
    pub name: String,
    /// "Save selection as set" was pressed.
    pub save_requested: bool,
    pub message: String,
}

fn file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("ParaWorldEditor").join("prop_sets.txt"))
}

/// One line per object: name, model, offset x and z, lift, rotation x y z w, scale.
pub fn to_text(list: &[PropSet]) -> String {
    list.iter().flat_map(|set| set.items.iter().map(move |i| {
        let q = i.rotation.to_array();
        format!("{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n", set.name.replace(['\t', '\n'], " "), i.model,
            i.offset.x, i.offset.y, i.lift, q[0], q[1], q[2], q[3], i.scale)
    })).collect()
}

pub fn from_text(text: &str) -> Vec<PropSet> {
    let mut list: Vec<PropSet> = Vec::new();
    for line in text.lines() {
        let part: Vec<&str> = line.split('\t').collect();
        if part.len() != 10 { continue; }
        let number = |i: usize| part[i].parse::<f32>().ok().filter(|v| v.is_finite());
        let (Some(x), Some(z), Some(lift), Some(qx), Some(qy), Some(qz), Some(qw), Some(scale)) =
            (number(2), number(3), number(4), number(5), number(6), number(7), number(8), number(9))
            else { continue };
        let quat = Quat::from_xyzw(qx, qy, qz, qw);
        let item = SetItem {
            model: part[1].to_string(), offset: Vec2::new(x, z), lift,
            rotation: if quat.length_squared() > 1e-4 { quat.normalize() } else { Quat::IDENTITY },
            scale: scale.clamp(0.05, 100.0),
        };
        match list.iter_mut().find(|s| s.name == part[0]) {
            Some(set) if set.items.len() < MAX_ITEMS => set.items.push(item),
            Some(_) => {}
            None => list.push(PropSet { name: part[0].to_string(), items: vec![item] }),
        }
    }
    list
}

impl PropSets {
    fn list_mut(&mut self) -> &mut Vec<PropSet> {
        self.list.get_or_insert_with(|| from_text(&file()
            .and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default()))
    }

    pub fn all(&mut self) -> &[PropSet] { self.list_mut() }

    fn save(&mut self) {
        let text = to_text(self.list_mut());
        let written = file().ok_or("No settings folder".to_string()).and_then(|f| {
            if let Some(parent) = f.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(f, text).map_err(|e| e.to_string())
        });
        self.message = written.err().unwrap_or_default();
    }

    /// Keep `set`; one of the same name is replaced.
    pub fn add(&mut self, set: PropSet) {
        let list = self.list_mut();
        match list.iter_mut().find(|s| s.name == set.name) {
            Some(old) => *old = set,
            None => list.push(set),
        }
        self.save();
    }

    pub fn remove(&mut self, name: &str) {
        self.list_mut().retain(|s| s.name != name);
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_survive_the_text_file() {
        let set = PropSet { name: "Camp".into(), items: vec![
            SetItem { model: "Art\\Prop\\Tent.m3".into(), offset: Vec2::ZERO, lift: 0.0,
                rotation: Quat::IDENTITY, scale: 1.0 },
            SetItem { model: "Art\\Prop\\Fire.m3".into(), offset: Vec2::new(3.5, -2.0), lift: 0.25,
                rotation: Quat::from_rotation_y(1.0), scale: 0.5 },
        ]};
        let back = from_text(&to_text(std::slice::from_ref(&set)));
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].items.len(), 2);
        assert_eq!(back[0].items[1].offset, Vec2::new(3.5, -2.0));
        assert!(back[0].items[1].rotation.abs_diff_eq(set.items[1].rotation, 1e-5));
    }
}
