//! Kolonie-Modus (Schritt 1 des Konzepts in docs/konzept-kolonie.md): Man baut in Ruhe auf, bis
//! die erste Halkyon-Finsternis kommt. Bei jeder Finsternis schickt VAAR eine Welle, jede größer als
//! die vorige. Wer `GOAL` Wellen übersteht, gewinnt.
//!
//! VAAR behält vorerst ihre Basis im Osten und baut dort ihre Einheiten. Zwischen den Finsternissen
//! greift sie nicht von selbst an (`AiState::colony`, ai.rs). Die Wellen startet die Finsternis-Uhr
//! (halkyon.rs, `tick_clock`), die Anzeige oben rechts zählt bis zur nächsten Welle herunter.
//!
//! Schritt 2: Kolonisten, Wohnraum und Energie. Die Kolonie ist eine Handvoll Zahlen, einmal pro
//! Sekunde neu berechnet (`colony_tick`). Gebäude brauchen Arbeiter und Energie. Fehlt beides,
//! arbeitet die Basis langsamer: Produktion im HQ, Bau und Nachladen der Türme (`rate`).

use crate::ai::{AiPace, AiState};
use crate::components::*;
use crate::frame::MatchConfig;
use crate::halkyon::{self, Eclipse};
use crate::hud::TOP_BAR_H;
use bevy::prelude::*;

/// So viele Wellen muss die Kolonie überstehen
pub const GOAL: u32 = 10;
/// Ruhige Aufbauzeit bis zur ersten Welle (s)
pub const BUILD_TIME: f32 = 360.0;

/// Kolonisten zu Beginn (so viele passen auch ins HQ)
pub const START_COLONISTS: f32 = 20.0;
/// Alle so viele Sekunden kommt ein Kolonist dazu, solange Wohnraum frei ist
pub const GROWTH_EVERY: f32 = 8.0;

#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct Colony {
    pub active: bool,
    pub goal: u32,
    pub colonists: f32,
    pub housing: f32,
    /// Arbeiter, die alle fertigen Gebäude zusammen brauchen
    pub workers: f32,
    /// Erzeugte und verbrauchte Energie
    pub supply: f32,
    pub demand: f32,
    /// Leistung der Basis, 0.25..1 (siehe `efficiency`)
    pub efficiency: f32,
    pub grow: f32,
    pub tick: f32,
}

impl Colony {
    pub fn new(active: bool) -> Self {
        Colony {
            active,
            goal: GOAL,
            colonists: START_COLONISTS,
            housing: HQ_HOUSING,
            workers: 0.0,
            supply: HQ_ENERGY,
            demand: 0.0,
            efficiency: 1.0,
            grow: 0.0,
            tick: 0.0,
        }
    }
}

/// Das HQ ist zugleich Landeschiff: Wohnraum für den Start und ein Notkraftwerk
pub const HQ_HOUSING: f32 = 20.0;
pub const HQ_ENERGY: f32 = 10.0;

/// Was ein fertiges Gebäude in der Kolonie bringt und braucht
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Needs {
    pub housing: f32,
    /// Energie, die es erzeugt (Kraftwerk nur mit Arbeitern, Solarfeld nur bei Tag)
    pub output: f32,
    pub energy: f32,
    pub workers: f32,
}

pub fn needs(kind: BuildingKind) -> Needs {
    let n = |housing, output, energy, workers| Needs { housing, output, energy, workers };
    match kind {
        BuildingKind::Wohnmodul => n(10.0, 0.0, 2.0, 0.0),
        BuildingKind::Kraftwerk => n(0.0, 20.0, 0.0, 5.0),
        BuildingKind::Solarfeld => n(0.0, 6.0, 0.0, 0.0),
        BuildingKind::Raffinerie => n(0.0, 0.0, 4.0, 3.0),
        BuildingKind::Fabrik => n(0.0, 0.0, 6.0, 5.0),
        BuildingKind::Geschuetzturm => n(0.0, 0.0, 2.0, 1.0),
        BuildingKind::Raketenturm => n(0.0, 0.0, 3.0, 1.0),
        BuildingKind::Mauer | BuildingKind::Tor => Needs::default(),
    }
}

/// Kolonie-Werte aus den fertigen Gebäuden, der Zahl der Kolonisten und der Dunkelheit (0..1).
/// Gibt (Wohnraum, Arbeiter gebraucht, Energie erzeugt, Energie gebraucht, Leistung) zurück.
pub fn balance(kinds: &[BuildingKind], colonists: f32, shade: f32) -> (f32, f32, f32, f32, f32) {
    let all: Vec<Needs> = kinds.iter().map(|k| needs(*k)).collect();
    let housing = HQ_HOUSING + all.iter().map(|n| n.housing).sum::<f32>();
    let workers: f32 = all.iter().map(|n| n.workers).sum();
    let staffed = if workers > 0.0 { (colonists / workers).min(1.0) } else { 1.0 };
    let supply = HQ_ENERGY
        + kinds
            .iter()
            .map(|k| match k {
                BuildingKind::Kraftwerk => needs(*k).output * staffed,
                BuildingKind::Solarfeld => needs(*k).output * (1.0 - shade),
                _ => 0.0,
            })
            .sum::<f32>();
    let demand: f32 = all.iter().map(|n| n.energy).sum();
    let powered = if demand > 0.0 { (supply / demand).min(1.0) } else { 1.0 };
    // + 0.0: eine leere Summe ist in Rust -0.0, das stünde sonst als "-0" in der Anzeige
    (housing, workers + 0.0, supply, demand + 0.0, efficiency(staffed, powered))
}

/// Ohne Arbeiter läuft ein Gebäude nur halb, ohne Energie ebenfalls; beides zusammen ein Viertel
pub fn efficiency(staffed: f32, powered: f32) -> f32 {
    (0.5 + 0.5 * staffed.clamp(0.0, 1.0)) * (0.5 + 0.5 * powered.clamp(0.0, 1.0))
}

/// Tempo der Basis eines Teams (Produktion, Bau, Nachladen der Türme): 1 außerhalb der Kolonie
pub fn rate(colony: Option<&Colony>, team: Team) -> f32 {
    match colony {
        Some(c) if c.active && team == PLAYER => c.efficiency,
        _ => 1.0,
    }
}

/// Größe der n-ten Welle (ab 1): wächst stetig, gedeckelt durch die Schwierigkeit
pub fn wave_size(n: u32, pace: &AiPace) -> usize {
    let n = n.max(1) as usize;
    (2 + 2 * n).min(pace.wave_max.min(pace.army_max).max(2))
}

/// Beim Start: Kolonie-Werte anlegen und die Finsternis-Uhr so stellen, dass die erste
/// Finsternis nach der Aufbauzeit kommt
pub fn setup_colony(mut commands: Commands, cfg: Res<MatchConfig>, mut eclipse: ResMut<Eclipse>, mut unlocks: ResMut<crate::campaign::Unlocks>) {
    let active = cfg.kolonie && cfg.duell.is_none() && cfg.mission == 0;
    commands.insert_resource(Colony::new(active));
    if active {
        eclipse.clock = halkyon::FIRST - BUILD_TIME;
        let own = &mut unlocks.buildings[PLAYER.0 as usize];
        own.extend([BuildingKind::Wohnmodul, BuildingKind::Kraftwerk, BuildingKind::Solarfeld]);
    }
}

/// Einmal pro Sekunde: Werte neu berechnen, Kolonisten ziehen zu, wenn Wohnraum frei ist
pub fn colony_tick(
    time: Res<Time>,
    colony: Option<ResMut<Colony>>,
    eclipse: Res<Eclipse>,
    outcome: Res<Outcome>,
    structures: Query<(&Team, &Structure), Without<Construction>>,
) {
    let Some(mut c) = colony.filter(|c| c.active) else { return };
    if *outcome != Outcome::Running {
        return;
    }
    c.tick += time.delta_secs();
    if c.tick < 1.0 {
        return;
    }
    let dt = std::mem::take(&mut c.tick);
    let kinds: Vec<BuildingKind> = structures.iter().filter(|(t, _)| **t == PLAYER).map(|(_, s)| s.0).collect();
    let (housing, workers, supply, demand, eff) = balance(&kinds, c.colonists, eclipse.shade);
    if c.colonists < housing {
        c.grow += dt;
        if c.grow >= GROWTH_EVERY {
            c.grow = 0.0;
            c.colonists = (c.colonists + 1.0).min(housing);
        }
    } else {
        c.grow = 0.0;
    }
    (c.housing, c.workers, c.supply, c.demand, c.efficiency) = (housing, workers, supply, demand, eff);
}

#[derive(Component)]
pub struct ColonyText;

/// Zeile unter der Finsternis-Anzeige: Kolonisten, Arbeiter, Energie, Leistung
pub fn setup_colony_hud(mut commands: Commands, cfg: Res<MatchConfig>) {
    if !cfg.kolonie || cfg.duell.is_some() || cfg.mission > 0 {
        return;
    }
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            top: px(TOP_BAR_H + 32.0),
            right: px(10),
            padding: UiRect::axes(px(8), px(4)),
            border_radius: BorderRadius::all(px(4)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.05, 0.07, 0.10, 0.7)),
        children![(
            Text::new(""),
            TextFont { font_size: FontSize::Px(13.0), ..default() },
            TextColor(Color::srgb(0.75, 0.82, 0.9)),
            ColonyText,
        )],
    ));
}

pub fn update_colony_hud(colony: Option<Res<Colony>>, mut text: Query<(&mut Text, &mut TextColor), With<ColonyText>>) {
    let (Some(c), Ok((mut t, mut color))) = (colony, text.single_mut()) else { return };
    let msg = format!(
        "Kolonisten {:.0}/{:.0}  |  Arbeiter {:.0}/{:.0}  |  Energie {:.0}/{:.0}  |  Leistung {:.0} %",
        c.colonists, c.housing, c.colonists.min(c.workers), c.workers, c.supply, c.demand, c.efficiency * 100.0
    );
    if **t != msg {
        **t = msg;
    }
    let want = if c.efficiency < 0.99 { Color::srgb(1.0, 0.75, 0.35) } else { Color::srgb(0.75, 0.82, 0.9) };
    if color.0 != want {
        color.0 = want;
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
            .insert_resource(Colony::new(true))
            .add_systems(Update, halkyon::tick_clock);
        app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs(1));
        app.update();
        let ai = app.world().resource::<AiState>();
        assert_eq!(ai.next_attack, 400.0);
        assert_eq!(ai.wave_size, wave_size(1, &ai.pace));
    }

    #[test]
    fn workers_and_energy_slow_the_base_down() {
        use BuildingKind as B;
        // Start: nur das HQ, alles im grünen Bereich
        let (housing, _, supply, demand, eff) = balance(&[], START_COLONISTS, 0.0);
        assert_eq!((housing, supply, demand, eff), (HQ_HOUSING, HQ_ENERGY, 0.0, 1.0));
        // Fabrik und Raffinerie: 8 Arbeiter (genug), 10 Energie vom Notkraftwerk (genau genug)
        assert_eq!(balance(&[B::Fabrik, B::Raffinerie], 20.0, 0.0).4, 1.0);
        // ein Turm mehr: Energie knapp, die Basis wird langsamer
        let (_, _, _, _, low) = balance(&[B::Fabrik, B::Raffinerie, B::Geschuetzturm, B::Raketenturm], 20.0, 0.0);
        assert!(low < 1.0 && low > 0.5, "{low}");
        // ein Kraftwerk behebt das, solange Arbeiter da sind
        let plenty = [B::Fabrik, B::Raffinerie, B::Geschuetzturm, B::Raketenturm, B::Kraftwerk];
        assert_eq!(balance(&plenty, 20.0, 0.0).4, 1.0);
        let (_, _, supply, _, few) = balance(&plenty, 5.0, 0.0);
        assert!(supply < HQ_ENERGY + 20.0 && few < 0.7, "{supply} {few}");
        // Solarfeld liefert in voller Finsternis nichts
        assert_eq!(balance(&[B::Solarfeld], 20.0, 1.0).2, HQ_ENERGY);
        assert_eq!(balance(&[B::Solarfeld], 20.0, 0.0).2, HQ_ENERGY + 6.0);
        // Wohnmodul: mehr Wohnraum; schlimmster Fall ein Viertel Leistung
        assert_eq!(balance(&[B::Wohnmodul], 20.0, 0.0).0, HQ_HOUSING + 10.0);
        assert_eq!(efficiency(0.0, 0.0), 0.25);
    }

    #[test]
    fn colonists_move_in_while_housing_is_free() {
        let mut app = App::new();
        app.init_resource::<Time>()
            .insert_resource(Outcome::Running)
            .insert_resource(Eclipse::default())
            .insert_resource(Colony::new(true))
            .add_systems(Update, colony_tick);
        app.world_mut().spawn((PLAYER, Structure(BuildingKind::Wohnmodul)));
        for _ in 0..60 {
            app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs(1));
            app.update();
        }
        let c = *app.world().resource::<Colony>();
        assert_eq!(c.housing, HQ_HOUSING + 10.0);
        assert!(c.colonists > START_COLONISTS + 5.0 && c.colonists <= c.housing, "{}", c.colonists);
        for _ in 0..120 {
            app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs(1));
            app.update();
        }
        assert_eq!(app.world().resource::<Colony>().colonists, c.housing);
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
