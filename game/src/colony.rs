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
//!
//! Schritt 3: Versorgung. Gewächshäuser liefern Nahrung und Sauerstoff. Neue Kolonisten kommen nur,
//! wenn Wohnraum frei ist und die Versorgung reicht. Fehlt Versorgung oder Wohnraum, wandern
//! Kolonisten ab. Ohne Kolonisten ist die Partie verloren.
//!
//! Schritt 4: Ziel und Ende. Zweiter Weg zum Sieg neben den Wellen: der Funkmast. Er baut lange,
//! braucht 40 Energie und sendet danach `TRANSMIT_TIME` Sekunden lang einen Funkspruch zur Erde
//! (bei Energiemangel langsamer). Fällt er, beginnt der Funkspruch von vorn. Der Endbildschirm
//! nennt den Grund und die Kolonie-Statistik (`end_story`).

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
/// Alle so viele Sekunden kommt ein Kolonist dazu, solange Wohnraum und Versorgung reichen
pub const GROWTH_EVERY: f32 = 8.0;
/// Alle so viele Sekunden geht ein Kolonist, solange Versorgung oder Wohnraum fehlen
pub const LEAVE_EVERY: f32 = 5.0;
/// So lange sendet der fertige Funkmast bei voller Energie, bis die Erde antwortet (s)
pub const TRANSMIT_TIME: f32 = 120.0;
/// Zufriedenheit zu Beginn (0..100)
pub const START_MOOD: f32 = 60.0;
/// Darunter wandern Kolonisten ab, auch wenn Platz und Versorgung reichen
pub const MOOD_LEAVE: f32 = 25.0;
/// Darüber ziehen Kolonisten schneller zu
pub const MOOD_HAPPY: f32 = 70.0;
/// So schnell folgt die Zufriedenheit ihrem Zielwert (Punkte je Sekunde)
const MOOD_STEP: f32 = 2.0;

/// Wie die Kolonie-Partie ausging
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColonyEnd {
    /// Funkspruch zur Erde gesendet
    Funkspruch,
    /// alle Wellen überstanden
    Wellen,
    /// keine Kolonisten mehr
    Verlassen,
}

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
    /// Versorgung: für so viele Kolonisten reichen Nahrung und Sauerstoff
    pub food: f32,
    /// Leistung der Basis, 0.25..1 (siehe `efficiency`)
    pub efficiency: f32,
    /// Kolonisten wandern gerade ab
    pub leaving: bool,
    /// Höchste Zahl an Kolonisten in dieser Partie
    pub max_colonists: f32,
    /// Funkmast: keiner, im Bau, fertig
    pub mast: Mast,
    /// Fortschritt des Funkspruchs 0..1
    pub transmit: f32,
    /// Grund für das Ende (None: Partie läuft oder HQ zerstört)
    pub end: Option<ColonyEnd>,
    /// Zufriedenheit 0..100 (siehe `mood_target`)
    pub mood: f32,
    /// Trauer um Verluste: senkt die Zufriedenheit, klingt mit der Zeit ab
    pub grief: f32,
    /// Bisher gezählte eigene Verluste (Gebäude, Einheiten), um neue zu erkennen
    pub losses_seen: u32,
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
            food: HQ_FOOD,
            efficiency: 1.0,
            leaving: false,
            max_colonists: START_COLONISTS,
            mast: Mast::None,
            transmit: 0.0,
            end: None,
            mood: START_MOOD,
            grief: 0.0,
            losses_seen: 0,
            grow: 0.0,
            tick: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mast {
    None,
    Building,
    Ready,
}

/// Das HQ ist zugleich Landeschiff: Wohnraum für den Start und ein Notkraftwerk
pub const HQ_HOUSING: f32 = 20.0;
pub const HQ_ENERGY: f32 = 10.0;
/// Vorräte des Landeschiffs: reichen für die Startbesatzung
pub const HQ_FOOD: f32 = 20.0;
/// So viele Kolonisten versorgt ein voll besetztes Gewächshaus mit Energie
pub const GREENHOUSE_FOOD: f32 = 15.0;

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
        BuildingKind::Gewaechshaus => n(0.0, 0.0, 3.0, 3.0),
        BuildingKind::Funkmast => n(0.0, 0.0, 40.0, 4.0),
        BuildingKind::Labor => n(0.0, 0.0, 4.0, 3.0),
        BuildingKind::Raffinerie => n(0.0, 0.0, 4.0, 3.0),
        BuildingKind::Fabrik => n(0.0, 0.0, 6.0, 5.0),
        BuildingKind::Geschuetzturm => n(0.0, 0.0, 2.0, 1.0),
        BuildingKind::Raketenturm => n(0.0, 0.0, 3.0, 1.0),
        BuildingKind::Radar => n(0.0, 0.0, 3.0, 1.0),
        BuildingKind::Mauer | BuildingKind::Tor => Needs::default(),
    }
}

/// Kolonie-Werte, berechnet aus Gebäuden, Kolonisten und Dunkelheit (`balance`)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Balance {
    pub housing: f32,
    pub workers: f32,
    pub supply: f32,
    pub demand: f32,
    pub food: f32,
    pub efficiency: f32,
    /// Anteil des Energiebedarfs, der gedeckt ist (0..1)
    pub powered: f32,
}

/// Kolonie-Werte aus den fertigen Gebäuden, der Zahl der Kolonisten und der Dunkelheit (0..1)
#[cfg(test)]
pub fn balance(kinds: &[BuildingKind], colonists: f32, shade: f32) -> Balance {
    balance_boosted(kinds, colonists, shade, 1.0, 1.0)
}

/// Wie `balance`, mit Faktoren aus der Forschung für Solarstrom und Gewächshäuser (research.rs)
pub fn balance_boosted(kinds: &[BuildingKind], colonists: f32, shade: f32, solar: f32, farm: f32) -> Balance {
    let all: Vec<Needs> = kinds.iter().map(|k| needs(*k)).collect();
    let housing = HQ_HOUSING + all.iter().map(|n| n.housing).sum::<f32>();
    let workers: f32 = all.iter().map(|n| n.workers).sum();
    let staffed = if workers > 0.0 { (colonists / workers).min(1.0) } else { 1.0 };
    let supply = HQ_ENERGY
        + kinds
            .iter()
            .map(|k| match k {
                BuildingKind::Kraftwerk => needs(*k).output * staffed,
                BuildingKind::Solarfeld => needs(*k).output * solar * (1.0 - shade),
                _ => 0.0,
            })
            .sum::<f32>();
    let demand: f32 = all.iter().map(|n| n.energy).sum();
    let powered = if demand > 0.0 { (supply / demand).min(1.0) } else { 1.0 };
    // Gewächshäuser liefern nur mit Arbeitern und Energie voll
    let greenhouses = kinds.iter().filter(|k| **k == BuildingKind::Gewaechshaus).count() as f32;
    let food = HQ_FOOD + greenhouses * GREENHOUSE_FOOD * farm * staffed * powered;
    // + 0.0: eine leere Summe ist in Rust -0.0, das stünde sonst als "-0" in der Anzeige
    Balance { housing, workers: workers + 0.0, supply, demand: demand + 0.0, food, efficiency: efficiency(staffed, powered), powered }
}

/// Wohin sich die Zahl der Kolonisten bewegt: +1 (Zuzug), -1 (Abwanderung) oder 0
pub fn trend(colonists: f32, b: &Balance) -> i8 {
    let room = b.housing.min(b.food.floor());
    if colonists > room {
        -1
    } else if colonists < room {
        1
    } else {
        0
    }
}

/// Zielwert der Zufriedenheit (0..100): Wohnraum, Versorgung, Energie, Fortschritt (Forschung,
/// Funkmast) und Trauer um Verluste
pub fn mood_target(colonists: f32, b: &Balance, techs: usize, mast_ready: bool, grief: f32) -> f32 {
    let room = if colonists > b.housing { -20.0 } else if colonists < b.housing { 5.0 } else { 0.0 };
    let food = if b.food < colonists { -25.0 } else if b.food >= colonists + 5.0 { 10.0 } else { 0.0 };
    let energy = -20.0 * (1.0 - b.powered);
    let hope = 3.0 * techs.min(6) as f32 + if mast_ready { 10.0 } else { 0.0 };
    (START_MOOD + room + food + energy + hope - grief).clamp(0.0, 100.0)
}

/// Faktor der Zufriedenheit auf die Leistung: 1 beim Startwert 60, 0,8 bei 30 oder weniger,
/// 1,1 ab 80
pub fn mood_factor(mood: f32) -> f32 {
    if mood < START_MOOD {
        0.8 + 0.2 * ((mood - 30.0) / (START_MOOD - 30.0)).clamp(0.0, 1.0)
    } else {
        1.0 + 0.1 * ((mood - START_MOOD) / 20.0).min(1.0)
    }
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

/// Testmodus (`?welle=N`): so viele Sekunden vor Welle N geht es los
pub const WARP_LEAD: f32 = 45.0;
/// Testmodus: Startgeld obendrauf, damit schnell eine Verteidigung steht (Ferrit, Plasma)
pub const WARP_BUDGET: [u32; 2] = [1500, 800];

/// Beim Start: Kolonie-Werte anlegen und die Finsternis-Uhr so stellen, dass die erste
/// Finsternis nach der Aufbauzeit kommt. Im Testmodus (`?welle=N`, nicht beim Laden) steht die
/// Uhr kurz vor Welle N, und es gibt Startgeld obendrauf.
pub fn setup_colony(
    mut commands: Commands,
    cfg: Res<MatchConfig>,
    mut eclipse: ResMut<Eclipse>,
    mut unlocks: ResMut<crate::campaign::Unlocks>,
    stock: Option<ResMut<Stock>>,
) {
    let active = cfg.kolonie && cfg.duell.is_none() && cfg.mission == 0;
    commands.insert_resource(Colony::new(active));
    if active {
        eclipse.clock = halkyon::FIRST - BUILD_TIME;
        if cfg.welle > 0 && !cfg.laden {
            eclipse.clock = halkyon::start_of(cfg.welle) - WARP_LEAD;
            if let Some(mut s) = stock {
                let me = &mut s.0[PLAYER.0 as usize];
                me[0] += WARP_BUDGET[0];
                me[1] += WARP_BUDGET[1];
            }
            info!("Testmodus: vorgespult bis kurz vor Welle {}", cfg.welle);
        }
        let own = &mut unlocks.buildings[PLAYER.0 as usize];
        own.extend([BuildingKind::Wohnmodul, BuildingKind::Kraftwerk, BuildingKind::Solarfeld, BuildingKind::Gewaechshaus, BuildingKind::Funkmast, BuildingKind::Labor]);
    }
}

/// Einmal pro Sekunde: Werte neu berechnen, Kolonisten ziehen zu oder wandern ab, der Funkmast
/// sendet. Ohne Kolonisten ist die Partie verloren, mit fertigem Funkspruch gewonnen.
pub fn colony_tick(
    time: Res<Time>,
    colony: Option<ResMut<Colony>>,
    eclipse: Res<Eclipse>,
    mut outcome: ResMut<Outcome>,
    structures: Query<(&Team, &Structure, Has<Construction>)>,
    unlocks: Option<ResMut<crate::campaign::Unlocks>>,
    research: Option<Res<crate::research::Research>>,
    stats: Option<Res<crate::frame::Stats>>,
) {
    let Some(mut c) = colony.filter(|c| c.active) else { return };
    use crate::research::{Tech, boost};
    let r = research.as_deref();
    if *outcome != Outcome::Running {
        return;
    }
    c.tick += time.delta_secs();
    if c.tick < 1.0 {
        return;
    }
    let dt = std::mem::take(&mut c.tick);
    let own = || structures.iter().filter(|(t, _, _)| **t == PLAYER);
    let kinds: Vec<BuildingKind> = own().filter(|(_, _, building)| !building).map(|(_, s, _)| s.0).collect();
    let b = balance_boosted(&kinds, c.colonists, eclipse.shade, boost(r, PLAYER, Tech::Solarzellen), boost(r, PLAYER, Tech::Hydroponik));
    c.mast = match own().find(|(_, s, _)| s.0 == BuildingKind::Funkmast) {
        None => Mast::None,
        Some((_, _, true)) => Mast::Building,
        Some(_) => Mast::Ready,
    };
    // Funkspruch: nur ein fertiger Mast sendet, bei Energiemangel langsamer; fällt er, von vorn
    if c.mast == Mast::Ready {
        c.transmit = (c.transmit + dt / TRANSMIT_TIME * b.powered * boost(r, PLAYER, Tech::Funkverstaerker)).min(1.0);
    } else {
        c.transmit = 0.0;
    }
    // nur ein Funkmast: Knopf ausblenden, solange einer steht oder gebaut wird
    if let Some(mut u) = unlocks {
        let list = &u.buildings[PLAYER.0 as usize];
        let offered = list.contains(&BuildingKind::Funkmast);
        if offered && c.mast != Mast::None {
            u.buildings[PLAYER.0 as usize].retain(|k| *k != BuildingKind::Funkmast);
        } else if !offered && c.mast == Mast::None {
            u.buildings[PLAYER.0 as usize].push(BuildingKind::Funkmast);
        }
    }
    // Zufriedenheit: neue Verluste wecken Trauer (Gebäude wiegen schwerer), sie klingt langsam ab
    let losses = stats.map_or(0, |s| s.structures_lost[PLAYER.0 as usize] * 3 + s.units_lost[PLAYER.0 as usize]);
    if losses > c.losses_seen {
        c.grief = (c.grief + 2.0 * (losses - c.losses_seen) as f32).min(30.0);
    }
    c.losses_seen = losses;
    c.grief = (c.grief - 0.25 * dt).max(0.0);
    let techs = r.map_or(0, |r| r.done.len());
    let goal = mood_target(c.colonists, &b, techs, c.mast == Mast::Ready, c.grief);
    c.mood += (goal - c.mood).clamp(-MOOD_STEP * dt, MOOD_STEP * dt);
    // sehr unzufrieden: Kolonisten gehen, auch wenn Platz und Versorgung reichen
    let t = if c.mood < MOOD_LEAVE { -1 } else { trend(c.colonists, &b) };
    // bei einem Wechsel (Zuzug <-> Abwanderung) beginnt die Wartezeit neu
    if (t < 0) != c.leaving || t == 0 {
        c.grow = 0.0;
    }
    c.leaving = t < 0;
    if t != 0 {
        c.grow += dt;
        let every = match t {
            1 if c.mood >= MOOD_HAPPY => GROWTH_EVERY * 0.6,
            1 => GROWTH_EVERY,
            _ => LEAVE_EVERY,
        };
        if c.grow >= every {
            c.grow = 0.0;
            c.colonists = (c.colonists + t as f32).max(0.0);
        }
    }
    (c.housing, c.workers, c.supply, c.demand, c.food) = (b.housing, b.workers, b.supply, b.demand, b.food);
    c.efficiency = b.efficiency * mood_factor(c.mood);
    c.max_colonists = c.max_colonists.max(c.colonists);
    if c.colonists <= 0.0 {
        c.end = Some(ColonyEnd::Verlassen);
        *outcome = Outcome::Lost;
    } else if c.transmit >= 1.0 {
        c.end = Some(ColonyEnd::Funkspruch);
        *outcome = Outcome::Won;
    }
}

/// Text für den Endbildschirm: Grund und Kolonie-Statistik
pub fn end_story(c: &Colony, waves: u32, won: bool, aliens: bool) -> String {
    let reason = match (c.end, won) {
        (Some(ColonyEnd::Funkspruch), _) => "Der Funkspruch hat die Erde erreicht. Die Antwort kommt sofort: Ein Schiff ist unterwegs.",
        (Some(ColonyEnd::Wellen), _) if aliens => "Der Schwarm zieht sich in die Tiefe zurück. Nach der letzten Finsternis bleibt es still auf Nova.",
        (Some(ColonyEnd::Wellen), _) => "VAAR hat aufgegeben. Nach der letzten Finsternis bleibt es still auf Nova.",
        (Some(ColonyEnd::Verlassen), _) => "Die letzten Kolonisten haben die Kolonie verlassen.",
        (None, true) => "Die Kolonie hat überlebt.",
        (None, false) if aliens => "Das HQ ist gefallen. Der Schwarm hat die Kolonie überrannt.",
        (None, false) => "Das HQ ist gefallen. VAAR hat die Kolonie überrannt.",
    };
    format!(
        "{reason}\n\n{} von {} Wellen überstanden  |  Kolonisten am Ende {:.0}, höchstens {:.0}",
        waves.min(c.goal),
        c.goal,
        c.colonists,
        c.max_colonists
    )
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

pub fn update_colony_hud(
    colony: Option<Res<Colony>>,
    mut text: Query<(&mut Text, &mut TextColor), With<ColonyText>>,
    cfg: Option<Res<MatchConfig>>,
    nests: Query<(), With<crate::aliens::Nest>>,
) {
    let (Some(c), Ok((mut t, mut color))) = (colony, text.single_mut()) else { return };
    let mut mast = match c.mast {
        Mast::None => String::new(),
        Mast::Building => "  |  Funkmast im Bau".into(),
        Mast::Ready => format!("  |  Funkspruch {:.0} %", c.transmit * 100.0),
    };
    // gegen die Aliens: wie viele Nester noch stehen
    if cfg.is_some_and(|c| c.vs_aliens()) {
        mast += &format!("  |  Nester {}/{}", nests.iter().count(), crate::aliens::nest_count());
    }
    let msg = format!(
        "Kolonisten {:.0}/{:.0}{}  |  Versorgung {:.0}  |  Arbeiter {:.0}/{:.0}  |  Energie {:.0}/{:.0}  |  Zufriedenheit {:.0} %  |  Leistung {:.0} %",
        c.colonists,
        c.housing,
        match (c.leaving, c.mood < MOOD_LEAVE) {
            (true, true) => " (unzufrieden, wandern ab)",
            (true, false) => " (wandern ab)",
            _ => "",
        },
        c.food.floor(),
        c.colonists.min(c.workers),
        c.workers,
        c.supply,
        c.demand,
        c.mood,
        c.efficiency * 100.0
    ) + &mast;
    if **t != msg {
        **t = msg;
    }
    let want = if c.leaving {
        Color::srgb(1.0, 0.45, 0.35)
    } else if c.efficiency < 0.99 || c.mood < 45.0 {
        Color::srgb(1.0, 0.75, 0.35)
    } else {
        Color::srgb(0.75, 0.82, 0.9)
    };
    if color.0 != want {
        color.0 = want;
    }
}

/// Sieg, wenn alle Finsternisse vorbei sind und keine Welle mehr unterwegs ist
pub fn check_colony(colony: Option<ResMut<Colony>>, eclipse: Res<Eclipse>, ai: Res<AiState>, mut outcome: ResMut<Outcome>) {
    let Some(mut c) = colony.filter(|c| c.active) else { return };
    if *outcome == Outcome::Running && halkyon::finished(eclipse.clock) >= c.goal && ai.wave.is_none() {
        c.end = Some(ColonyEnd::Wellen);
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
        let b = balance(&[], START_COLONISTS, 0.0);
        assert_eq!((b.housing, b.supply, b.demand, b.efficiency, b.food), (HQ_HOUSING, HQ_ENERGY, 0.0, 1.0, HQ_FOOD));
        // Fabrik und Raffinerie: 8 Arbeiter (genug), 10 Energie vom Notkraftwerk (genau genug)
        assert_eq!(balance(&[B::Fabrik, B::Raffinerie], 20.0, 0.0).efficiency, 1.0);
        // ein Turm mehr: Energie knapp, die Basis wird langsamer
        let low = balance(&[B::Fabrik, B::Raffinerie, B::Geschuetzturm, B::Raketenturm], 20.0, 0.0).efficiency;
        assert!(low < 1.0 && low > 0.5, "{low}");
        // ein Kraftwerk behebt das, solange Arbeiter da sind
        let plenty = [B::Fabrik, B::Raffinerie, B::Geschuetzturm, B::Raketenturm, B::Kraftwerk];
        assert_eq!(balance(&plenty, 20.0, 0.0).efficiency, 1.0);
        let Balance { supply, efficiency: few, .. } = balance(&plenty, 5.0, 0.0);
        assert!(supply < HQ_ENERGY + 20.0 && few < 0.7, "{supply} {few}");
        // Solarfeld liefert in voller Finsternis nichts
        assert_eq!(balance(&[B::Solarfeld], 20.0, 1.0).supply, HQ_ENERGY);
        assert_eq!(balance(&[B::Solarfeld], 20.0, 0.0).supply, HQ_ENERGY + 6.0);
        // Wohnmodul: mehr Wohnraum; schlimmster Fall ein Viertel Leistung
        assert_eq!(balance(&[B::Wohnmodul], 20.0, 0.0).housing, HQ_HOUSING + 10.0);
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
        app.world_mut().spawn((PLAYER, Structure(BuildingKind::Gewaechshaus)));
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
    fn supply_limits_growth_and_shortage_drives_colonists_away() {
        use BuildingKind as B;
        // Wohnraum ohne Gewächshaus: niemand zieht zu, die Vorräte reichen genau für den Start
        let homes = balance(&[B::Wohnmodul, B::Wohnmodul], 20.0, 0.0);
        assert_eq!(trend(20.0, &homes), 0);
        // mit Gewächshaus (Arbeiter und Energie da) wächst die Kolonie
        let farm = balance(&[B::Wohnmodul, B::Wohnmodul, B::Gewaechshaus], 20.0, 0.0);
        assert_eq!(farm.food, HQ_FOOD + GREENHOUSE_FOOD);
        assert_eq!(trend(20.0, &farm), 1);
        // Gewächshaus ohne Energie liefert weniger: zu viele Kolonisten wandern ab
        let dark = balance(&[B::Wohnmodul, B::Wohnmodul, B::Gewaechshaus, B::Fabrik, B::Fabrik, B::Raketenturm], 34.0, 1.0);
        assert!(dark.food < 34.0, "{}", dark.food);
        assert_eq!(trend(34.0, &dark), -1);
        // Wohnmodul zerstört: mehr Kolonisten als Wohnraum
        assert_eq!(trend(25.0, &balance(&[B::Gewaechshaus], 25.0, 0.0)), -1);
    }

    #[test]
    fn satisfaction_follows_living_conditions() {
        use BuildingKind as B;
        let ok = balance(&[], 20.0, 0.0);
        assert_eq!(mood_target(20.0, &ok, 0, false, 0.0), START_MOOD, "Startlage ist neutral");
        assert_eq!(mood_factor(START_MOOD), 1.0, "neutral heißt volle Leistung");
        // Hunger und Enge drücken, Fortschritt und Platz heben
        let hungry = balance(&[B::Wohnmodul, B::Wohnmodul], 30.0, 0.0);
        assert!(mood_target(30.0, &hungry, 0, false, 0.0) <= START_MOOD - 20.0, "Hunger drückt die Stimmung");
        let good = balance(&[B::Wohnmodul, B::Gewaechshaus], 20.0, 0.0);
        let happy = mood_target(20.0, &good, 4, true, 0.0);
        assert!(happy >= 80.0, "{happy}");
        assert!(mood_target(20.0, &good, 4, true, 30.0) < happy - 25.0, "Verluste trüben die Stimmung");
        assert_eq!((mood_factor(10.0), mood_factor(90.0)), (0.8, 1.1));
    }

    #[test]
    fn unhappy_colonists_leave_and_losses_hurt() {
        let mut app = App::new();
        app.init_resource::<Time>()
            .insert_resource(Outcome::Running)
            .insert_resource(Eclipse::default())
            .insert_resource(Colony { mood: 10.0, ..Colony::new(true) })
            .insert_resource(crate::frame::Stats::default())
            .add_systems(Update, colony_tick);
        let run = |app: &mut App, secs: usize| {
            for _ in 0..secs {
                app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs(1));
                app.update();
            }
        };
        // Platz und Versorgung reichen genau, aber die Stimmung ist im Keller: Kolonisten gehen
        run(&mut app, 6);
        let c = *app.world().resource::<Colony>();
        assert!(c.leaving && c.colonists < START_COLONISTS, "{c:?}");
        assert!(c.efficiency < 0.85, "unzufrieden arbeitet langsamer: {}", c.efficiency);
        // die Stimmung erholt sich zum Zielwert hin
        run(&mut app, 30);
        assert!(app.world().resource::<Colony>().mood > 40.0);
        // drei verlorene Gebäude: Trauer, die Stimmung sinkt
        let before = app.world().resource::<Colony>().mood;
        app.world_mut().resource_mut::<crate::frame::Stats>().structures_lost = [3, 0];
        run(&mut app, 5);
        let c = *app.world().resource::<Colony>();
        assert!(c.grief > 10.0 && c.mood < before, "{c:?}");
    }

    #[test]
    fn colony_is_lost_without_colonists() {
        let mut app = App::new();
        app.init_resource::<Time>()
            .insert_resource(Outcome::Running)
            .insert_resource(Eclipse::default())
            .insert_resource(Colony::new(true))
            .add_systems(Update, colony_tick);
        // einer zu viel für Wohnraum und Vorräte: er zieht nach `LEAVE_EVERY` Sekunden weg
        app.world_mut().resource_mut::<Colony>().colonists = HQ_HOUSING + 1.0;
        for _ in 0..(LEAVE_EVERY as usize + 1) {
            app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs(1));
            app.update();
        }
        assert_eq!(app.world().resource::<Colony>().colonists, HQ_HOUSING);
        // der letzte Kolonist ist weg: verloren
        app.world_mut().resource_mut::<Colony>().colonists = 0.0;
        app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs(1));
        app.update();
        assert_eq!(*app.world().resource::<Outcome>(), Outcome::Lost);
    }

    fn tick_app() -> App {
        let mut app = App::new();
        let mut unlocks = crate::campaign::Unlocks::default();
        unlocks.buildings[PLAYER.0 as usize].push(BuildingKind::Funkmast);
        app.init_resource::<Time>()
            .insert_resource(Outcome::Running)
            .insert_resource(Eclipse::default())
            .insert_resource(Colony::new(true))
            .insert_resource(unlocks)
            .add_systems(Update, colony_tick);
        app
    }

    fn run(app: &mut App, secs: usize) {
        for _ in 0..secs {
            app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs(1));
            app.update();
        }
    }

    #[test]
    fn radio_mast_wins_when_powered_and_restarts_when_lost() {
        // mit genug Energie (zwei Kraftwerke): Sieg nach `TRANSMIT_TIME`
        let mut app = tick_app();
        app.world_mut().spawn((PLAYER, Structure(BuildingKind::Kraftwerk)));
        app.world_mut().spawn((PLAYER, Structure(BuildingKind::Kraftwerk)));
        app.world_mut().spawn((PLAYER, Structure(BuildingKind::Funkmast)));
        run(&mut app, TRANSMIT_TIME as usize / 2);
        let half = app.world().resource::<Colony>().transmit;
        assert!((0.4..0.6).contains(&half), "{half}");
        run(&mut app, TRANSMIT_TIME as usize / 2 + 2);
        assert_eq!(*app.world().resource::<Outcome>(), Outcome::Won);
        assert_eq!(app.world().resource::<Colony>().end, Some(ColonyEnd::Funkspruch));

        // nur das Notkraftwerk (10 von 40 Energie): sendet viel langsamer
        let mut app = tick_app();
        let mast = app.world_mut().spawn((PLAYER, Structure(BuildingKind::Funkmast))).id();
        run(&mut app, TRANSMIT_TIME as usize);
        let slow = app.world().resource::<Colony>().transmit;
        assert!(slow < 0.4, "{slow}");
        assert_eq!(*app.world().resource::<Outcome>(), Outcome::Running);
        // Mast zerstört: der Funkspruch beginnt von vorn, der Knopf ist wieder da
        app.world_mut().despawn(mast);
        run(&mut app, 2);
        let c = *app.world().resource::<Colony>();
        assert_eq!((c.mast, c.transmit), (Mast::None, 0.0));
        assert!(app.world().resource::<crate::campaign::Unlocks>().building(PLAYER, BuildingKind::Funkmast));
    }

    #[test]
    fn only_one_radio_mast_is_offered() {
        let mut app = tick_app();
        app.world_mut().spawn((PLAYER, Structure(BuildingKind::Funkmast), Construction { progress: 0.1, dust: 0.0 }));
        run(&mut app, 2);
        assert_eq!(app.world().resource::<Colony>().mast, Mast::Building);
        assert_eq!(app.world().resource::<Colony>().transmit, 0.0, "im Bau wird noch nicht gesendet");
        assert!(!app.world().resource::<crate::campaign::Unlocks>().building(PLAYER, BuildingKind::Funkmast));
    }

    #[test]
    fn end_story_names_reason_and_statistics() {
        let mut c = Colony::new(true);
        c.colonists = 31.0;
        c.max_colonists = 47.0;
        c.end = Some(ColonyEnd::Funkspruch);
        let s = end_story(&c, 4, true, false);
        assert!(s.contains("Funkspruch") && s.contains("4 von 10 Wellen") && s.contains("höchstens 47"), "{s}");
        c.end = None;
        assert!(end_story(&c, 12, false, false).contains("HQ ist gefallen"));
        assert!(end_story(&c, 12, false, false).contains("10 von 10"));
        assert!(end_story(&c, 12, false, true).contains("Schwarm"));
    }

    #[test]
    fn test_mode_warps_to_the_chosen_wave() {
        let mut app = App::new();
        app.insert_resource(MatchConfig { kolonie: true, welle: 4, ..default() })
            .init_resource::<Eclipse>()
            .init_resource::<crate::campaign::Unlocks>()
            .insert_resource(Stock([[200, 50], [200, 50]]))
            .add_systems(Update, setup_colony);
        app.update();
        let clock = app.world().resource::<Eclipse>().clock;
        assert_eq!(halkyon::begun(clock), 3, "Welle 4 hat noch nicht begonnen");
        assert!((halkyon::until_next(clock) - WARP_LEAD).abs() < 0.01);
        assert_eq!(halkyon::finished(clock), 3, "drei Wellen gelten als überstanden");
        assert_eq!(app.world().resource::<Stock>().0[0], [200 + WARP_BUDGET[0], 50 + WARP_BUDGET[1]]);
        // ohne Schalter: normale Aufbauzeit
        let mut app = App::new();
        app.insert_resource(MatchConfig { kolonie: true, ..default() })
            .init_resource::<Eclipse>()
            .init_resource::<crate::campaign::Unlocks>()
            .add_systems(Update, setup_colony);
        app.update();
        assert_eq!(app.world().resource::<Eclipse>().clock, halkyon::FIRST - BUILD_TIME);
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
