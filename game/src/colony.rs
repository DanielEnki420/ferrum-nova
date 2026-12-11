//! Kolonie-Modus (Schritt 1 des Konzepts in docs/konzept-kolonie.md): Man baut in Ruhe auf, bis
//! die erste Halkyon-Finsternis kommt. Bei jeder Finsternis schickt VAAR eine Welle, jede größer als
//! die vorige. Wer `GOAL` Wellen übersteht, gewinnt.
//!
//! VAAR behält vorerst ihre Basis im Osten und baut dort ihre Einheiten. Zwischen den Finsternissen
//! greift sie nicht von selbst an (`AiState::colony`, ai.rs). Die Wellen startet die Finsternis-Uhr
//! (halkyon.rs, `tick_clock`), die Anzeige oben rechts zählt bis zur nächsten Welle herunter.

use crate::ai::{AiPace, AiState};
use crate::components::*;
use crate::frame::MatchConfig;
use crate::halkyon::{self, Eclipse};
use bevy::prelude::*;

/// So viele Wellen muss die Kolonie überstehen
pub const GOAL: u32 = 10;
/// Ruhige Aufbauzeit bis zur ersten Welle (s)
pub const BUILD_TIME: f32 = 360.0;

#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct Colony {
    pub active: bool,
    pub goal: u32,
}

/// Größe der n-ten Welle (ab 1): wächst stetig, gedeckelt durch die Schwierigkeit
pub fn wave_size(n: u32, pace: &AiPace) -> usize {
    let n = n.max(1) as usize;
    (2 + 2 * n).min(pace.wave_max.min(pace.army_max).max(2))
}

/// Beim Start: Kolonie-Werte anlegen und die Finsternis-Uhr so stellen, dass die erste
/// Finsternis nach der Aufbauzeit kommt
pub fn setup_colony(mut commands: Commands, cfg: Res<MatchConfig>, mut eclipse: ResMut<Eclipse>) {
    let active = cfg.kolonie && cfg.duell.is_none() && cfg.mission == 0;
    commands.insert_resource(Colony { active, goal: GOAL });
    if active {
        eclipse.clock = halkyon::FIRST - BUILD_TIME;
    }
}

/// Sieg, wenn alle Finsternisse vorbei sind und keine Welle mehr unterwegs ist
pub fn check_colony(colony: Option<Res<Colony>>, eclipse: Res<Eclipse>, ai: Res<AiState>, mut outcome: ResMut<Outcome>) {
    let Some(c) = colony.filter(|c| c.active) else { return };
    if *outcome == Outcome::Running && halkyon::finished(eclipse.clock) >= c.goal && ai.wave.is_none() {
        *outcome = Outcome::Won;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waves_grow_and_respect_the_difficulty_cap() {
        let hard = AiPace::default();
        let sizes: Vec<usize> = (1..=GOAL).map(|n| wave_size(n, &hard)).collect();
        assert!(sizes.windows(2).all(|w| w[0] <= w[1]), "{sizes:?}");
        assert_eq!(sizes[0], 4);
        assert!(*sizes.last().unwrap() <= hard.wave_max);
        let easy = crate::frame::Difficulty::Leicht.pace();
        assert!((1..=GOAL).all(|n| wave_size(n, &easy) <= easy.army_max));
    }

    /// Die Dämmerung startet im Kolonie-Modus sofort eine Welle passender Größe
    #[test]
    fn dusk_launches_a_wave() {
        let mut app = App::new();
        app.add_message::<crate::audio::PlaySfx>()
            .init_resource::<Time>()
            .insert_resource(Eclipse { clock: halkyon::FIRST - 0.5, shade: 0.0 })
            .insert_resource(AiState { colony: true, next_attack: f32::INFINITY, elapsed: 400.0, ..default() })
            .insert_resource(Colony { active: true, goal: GOAL })
            .add_systems(Update, halkyon::tick_clock);
        app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs(1));
        app.update();
        let ai = app.world().resource::<AiState>();
        assert_eq!(ai.next_attack, 400.0);
        assert_eq!(ai.wave_size, wave_size(1, &ai.pace));
    }

    #[test]
    fn first_wave_comes_after_the_build_time() {
        let start = halkyon::FIRST - BUILD_TIME;
        assert_eq!(halkyon::until_next(start), BUILD_TIME);
        assert_eq!(halkyon::begun(start), 0);
        assert_eq!(halkyon::begun(halkyon::FIRST + 1.0), 1);
        assert_eq!(halkyon::finished(halkyon::FIRST + halkyon::LENGTH - 1.0), 0);
        assert_eq!(halkyon::finished(halkyon::FIRST + halkyon::LENGTH + 1.0), 1);
    }
}
