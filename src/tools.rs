//! The five core terrain tools. Each bundles brushes that share their goal;
//! the numbers are the brush modes of `ParaWorldState`.

/// Name, help and the brushes of each tool.
pub const GROUPS: [(&str, &str, &[(usize, &str)]); 5] = [
    ("Shape", "Build ground up or dig it", &[(0, "Brush"), (20, "Landform"), (5, "Stamp"), (3, "Noise")]),
    ("Refine", "Change the character of what is there", &[(1, "Smooth"), (11, "Sharpen"), (7, "Erode"), (9, "Rain"),
        (18, "Strata")]),
    ("Level", "Bring ground to a plan", &[(2, "Flatten"), (6, "Terrace"), (14, "Slope"), (8, "Path")]),
    ("Move", "Push ground around", &[(19, "Points"), (13, "Smudge"), (12, "Pinch"), (4, "Clone")]),
    ("Area", "Work on parts of the map", &[(17, "Slice"), (15, "Protect"), (10, "Holes / Masks")]),
];

pub fn group_of(mode: usize) -> usize {
    GROUPS.iter().position(|(_, _, brushes)| brushes.iter().any(|&(m, _)| m == mode)).unwrap_or(0)
}

/// The brush each tool was last used with.
#[derive(Clone, Copy)]
pub struct Memory([usize; 5]);

impl Default for Memory {
    fn default() -> Self { Memory(GROUPS.map(|(_, _, brushes)| brushes[0].0)) }
}

impl Memory {
    pub fn remember(&mut self, mode: usize) { self.0[group_of(mode)] = mode; }

    /// The brush to switch to when `group` is picked while `mode` is in use.
    /// Picking the tool in use again goes to its next brush.
    pub fn pick(&mut self, group: usize, mode: usize) -> usize {
        self.remember(mode);
        if group_of(mode) != group { return self.0[group]; }
        let brushes = GROUPS[group].2;
        let at = brushes.iter().position(|&(m, _)| m == mode).unwrap_or(0);
        brushes[(at + 1) % brushes.len()].0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_brush_belongs_to_one_tool() {
        let mut modes: Vec<usize> = GROUPS.iter().flat_map(|(_, _, b)| b.iter().map(|&(m, _)| m)).collect();
        modes.sort_unstable();
        // 16 was a tool of its own before it became part of the slice tool.
        assert_eq!(modes, (0..21).filter(|&m| m != 16).collect::<Vec<_>>());
    }

    #[test]
    fn a_tool_remembers_its_brush_and_cycles() {
        let mut memory = Memory::default();
        assert_eq!(memory.pick(1, 0), 1);
        assert_eq!(memory.pick(1, 1), 11);
        assert_eq!(memory.pick(0, 11), 0);
        assert_eq!(memory.pick(1, 0), 11);
    }
}
