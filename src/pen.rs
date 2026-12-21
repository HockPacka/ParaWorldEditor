//! Pen pressure for the brushes. A graphics tablet that reaches the window as
//! touch input with a force value scales brush size and strength.
use bevy_egui::egui;

#[derive(Clone, Copy, Default)]
pub struct Pen {
    pub size: bool,
    pub strength: bool,
    /// Pressure of the pen now, 0..1; `None` with mouse or no force reported.
    pub pressure: Option<f32>,
    /// A force value arrived at least once.
    pub seen: bool,
}

impl Pen {
    pub fn read(&mut self, ctx: &egui::Context) {
        ctx.input(|i| {
            for event in &i.events {
                if let egui::Event::Touch { phase, force, .. } = event {
                    match phase {
                        egui::TouchPhase::Start | egui::TouchPhase::Move => {
                            if let Some(force) = force {
                                self.pressure = Some(force.clamp(0.0, 1.0));
                                self.seen = true;
                            }
                        }
                        egui::TouchPhase::End | egui::TouchPhase::Cancel => self.pressure = None,
                    }
                }
            }
        });
    }

    /// 1 without pen; with pen the share between `floor` and 1.
    pub fn factor(&self, on: bool, floor: f32) -> f32 {
        match self.pressure {
            Some(p) if on => floor + (1.0 - floor) * p,
            _ => 1.0,
        }
    }

    pub fn controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Pen pressure:");
            ui.checkbox(&mut self.size, "Size");
            ui.checkbox(&mut self.strength, "Strength");
        });
        if self.size || self.strength {
            ui.small(match (self.seen, self.pressure) {
                (_, Some(p)) => format!("Pressure now {:.0} %", p * 100.0),
                (true, None) => "Pen lifted.".to_string(),
                (false, None) => "No pressure seen yet: draw once with the pen. A mouse sends none.".to_string(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressure_scales_between_floor_and_full() {
        let mut pen = Pen::default();
        assert_eq!(pen.factor(true, 0.2), 1.0);
        pen.pressure = Some(0.0);
        assert_eq!(pen.factor(true, 0.2), 0.2);
        assert_eq!(pen.factor(false, 0.2), 1.0);
        pen.pressure = Some(1.0);
        assert_eq!(pen.factor(true, 0.2), 1.0);
    }
}
