//! Forschung im Kolonie-Modus (Schritt 7 im Konzept, docs/konzept-kolonie.md)
//!
//! Ein fertiges Labor erlaubt Forschung. Immer läuft höchstens ein Vorhaben; es kostet beim Start
//! Rohstoffe und dauert eine feste Zeit, die mit der Leistung der Kolonie (Arbeiter, Energie)
//! langsamer wird. Ein zweites und drittes Labor beschleunigen um je 50 %.
//! Kleiner Baum: manche Vorhaben setzen ein anderes voraus.
//!
//! Die Wirkungen fragen andere Module über `boost` ab (colony.rs, units.rs, construction.rs).
//! Ohne Kolonie gibt es keine `Research`-Ressource; dann gilt überall der Faktor 1.

use bevy::prelude::*;
use bevy::input::ButtonState;
use bevy::input::mouse::MouseButtonInput;
use bevy::ui::RelativeCursorPosition;

use crate::colony::Colony;
use crate::components::*;
use crate::frame::MatchConfig;
use crate::hud::TOP_BAR_H;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tech {
    /// Solarfelder liefern 50 % mehr Strom
    Solarzellen,
    /// Gewächshäuser versorgen 50 % mehr Kolonisten
    Hydroponik,
    /// Sammler laden 50 % mehr
    Laderaum,
    /// Türme treffen 30 % härter
    Zielsysteme,
    /// Bauen geht 30 % schneller (setzt Laderaum voraus)
    Fertigbau,
    /// Der Funkmast sendet 50 % schneller (setzt Solarzellen voraus)
    Funkverstaerker,
}

impl Tech {
    pub const ALL: [Tech; 6] = [Tech::Solarzellen, Tech::Hydroponik, Tech::Laderaum, Tech::Zielsysteme, Tech::Fertigbau, Tech::Funkverstaerker];

    pub fn name(self) -> &'static str {
        match self {
            Tech::Solarzellen => "Solarzellen II",
            Tech::Hydroponik => "Hydroponik",
            Tech::Laderaum => "Große Laderäume",
            Tech::Zielsysteme => "Zielsysteme",
            Tech::Fertigbau => "Fertigbau",
            Tech::Funkverstaerker => "Funkverstärker",
        }
    }
    pub fn effect(self) -> &'static str {
        match self {
            Tech::Solarzellen => "Solarfelder +50 % Strom",
            Tech::Hydroponik => "Gewächshäuser +50 % Versorgung",
            Tech::Laderaum => "Sammler laden +50 %",
            Tech::Zielsysteme => "Türme +30 % Schaden",
            Tech::Fertigbau => "Bauen +30 % schneller",
            Tech::Funkverstaerker => "Funkspruch +50 % schneller",
        }
    }
    pub fn cost(self) -> [u32; 2] {
        match self {
            Tech::Solarzellen | Tech::Hydroponik => [150, 40],
            Tech::Laderaum => [200, 30],
            Tech::Zielsysteme => [250, 80],
            Tech::Fertigbau => [300, 80],
            Tech::Funkverstaerker => [300, 150],
        }
    }
    /// Forschungszeit bei voller Leistung mit einem Labor (s)
    pub fn time(self) -> f32 {
        match self {
            Tech::Solarzellen | Tech::Hydroponik => 60.0,
            Tech::Laderaum => 75.0,
            Tech::Zielsysteme | Tech::Fertigbau => 90.0,
            Tech::Funkverstaerker => 120.0,
        }
    }
    pub fn needs(self) -> Option<Tech> {
        match self {
            Tech::Fertigbau => Some(Tech::Laderaum),
            Tech::Funkverstaerker => Some(Tech::Solarzellen),
            _ => None,
        }
    }
    /// Faktor der Wirkung, wenn erforscht
    fn factor(self) -> f32 {
        match self {
            Tech::Zielsysteme | Tech::Fertigbau => 1.3,
            _ => 1.5,
        }
    }
    pub fn idx(self) -> u8 {
        Tech::ALL.iter().position(|t| *t == self).unwrap_or(0) as u8
    }
}

/// Stand der Forschung (nur im Kolonie-Modus vorhanden)
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct Research {
    pub done: Vec<Tech>,
    /// laufendes Vorhaben und Fortschritt 0..1
    pub current: Option<(Tech, f32)>,
}

impl Research {
    pub fn has(&self, t: Tech) -> bool {
        self.done.contains(&t)
    }
    /// Kann `t` jetzt begonnen werden (Voraussetzung erfüllt, nichts läuft, nicht schon erforscht)?
    pub fn available(&self, t: Tech) -> bool {
        !self.has(t) && self.current.is_none() && t.needs().is_none_or(|n| self.has(n))
    }
}

/// Faktor einer Forschung für ein Team: 1, solange nicht erforscht (oder keine Kolonie)
pub fn boost(r: Option<&Research>, team: Team, t: Tech) -> f32 {
    if team == PLAYER && r.is_some_and(|r| r.has(t)) { t.factor() } else { 1.0 }
}

/// Tempo der Forschung: 0 ohne fertiges Labor, je weiteres Labor +50 % (höchstens drei zählen)
pub fn lab_rate(labs: usize) -> f32 {
    if labs == 0 { 0.0 } else { 1.0 + 0.5 * (labs.min(3) - 1) as f32 }
}

/// Startet ein Vorhaben, wenn möglich, und bezahlt es
pub fn start(r: &mut Research, stock: &mut Stock, t: Tech) -> bool {
    if !r.available(t) || !stock.can_afford(PLAYER, t.cost()) {
        return false;
    }
    stock.pay(PLAYER, t.cost());
    r.current = Some((t, 0.0));
    true
}

pub fn setup_research(mut commands: Commands, cfg: Res<MatchConfig>) {
    if cfg.kolonie && cfg.duell.is_none() && cfg.mission == 0 {
        commands.insert_resource(Research::default());
    }
}

/// Fortschritt der laufenden Forschung (Simulation)
pub fn research_tick(
    time: Res<Time>,
    research: Option<ResMut<Research>>,
    colony: Option<Res<Colony>>,
    labs: Query<(&Team, &Structure), Without<Construction>>,
) {
    let Some(mut r) = research else { return };
    let Some((tech, progress)) = r.current else { return };
    let n = labs.iter().filter(|(t, s)| **t == PLAYER && s.0 == BuildingKind::Labor).count();
    let rate = lab_rate(n) * crate::colony::rate(colony.as_deref(), PLAYER);
    let p = progress + time.delta_secs() * rate / tech.time();
    if p >= 1.0 {
        r.done.push(tech);
        r.current = None;
    } else {
        r.current = Some((tech, p));
    }
}

// ---------------------------------------------------------------- Anzeige

#[derive(Component)]
pub struct ResearchPanel;

#[derive(Component)]
pub struct TechButton(Tech);

#[derive(Component)]
pub struct TechText(Tech);

const ROW: Color = Color::srgba(0.14, 0.20, 0.28, 0.92);
const ROW_HOVER: Color = Color::srgba(0.20, 0.30, 0.42, 0.95);
const ROW_DONE: Color = Color::srgba(0.16, 0.32, 0.24, 0.92);
const ROW_RUN: Color = Color::srgba(0.22, 0.30, 0.45, 0.95);
const ROW_LOCKED: Color = Color::srgba(0.08, 0.09, 0.11, 0.90);

pub fn setup_research_panel(mut commands: Commands, cfg: Res<MatchConfig>) {
    if !cfg.kolonie || cfg.duell.is_some() || cfg.mission > 0 {
        return;
    }
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: px(TOP_BAR_H + 60.0),
                right: px(10),
                flex_direction: FlexDirection::Column,
                row_gap: px(3),
                padding: UiRect::all(px(6)),
                border_radius: BorderRadius::all(px(4)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.05, 0.07, 0.10, 0.75)),
            Visibility::Hidden,
            RelativeCursorPosition::default(),
            ResearchPanel,
        ))
        .with_children(|p| {
            p.spawn((
                Text::new("Forschung (Labor)"),
                TextFont { font_size: FontSize::Px(13.0), ..default() },
                TextColor(Color::srgb(0.55, 0.85, 1.0)),
            ));
            for t in Tech::ALL {
                p.spawn((
                    Node { width: px(250), padding: UiRect::axes(px(6), px(3)), border_radius: BorderRadius::all(px(3)), ..default() },
                    BackgroundColor(ROW),
                    RelativeCursorPosition::default(),
                    TechButton(t),
                    children![(
                        Text::new(""),
                        TextFont { font_size: FontSize::Px(11.5), ..default() },
                        TextColor(Color::srgb(0.88, 0.92, 0.96)),
                        TechText(t),
                    )],
                ));
            }
        });
}

fn row_text(r: &Research, t: Tech) -> String {
    let state = if r.has(t) {
        "erforscht".to_string()
    } else if let Some((c, p)) = r.current.filter(|(c, _)| *c == t) {
        let _ = c;
        format!("läuft {:.0} %", p * 100.0)
    } else if let Some(n) = t.needs().filter(|n| !r.has(*n)) {
        format!("braucht {}", n.name())
    } else {
        let [f, p] = t.cost();
        format!("{f}F {p}P, {:.0} s", t.time())
    };
    format!("{}: {}\n{}", t.name(), state, t.effect())
}

/// Fenster zeigen (mit fertigem Labor), Zeilen beschriften, Klicks starten ein Vorhaben
#[allow(clippy::too_many_arguments)]
pub fn research_panel(
    research: Option<ResMut<Research>>,
    mut stock: ResMut<Stock>,
    phase: Res<crate::frame::Phase>,
    labs: Query<(&Team, &Structure), Without<Construction>>,
    mut panel: Query<(&mut Visibility, &RelativeCursorPosition), With<ResearchPanel>>,
    mut rows: Query<(&TechButton, &RelativeCursorPosition, &mut BackgroundColor)>,
    mut texts: Query<(&TechText, &mut Text)>,
    mut clicks: MessageReader<MouseButtonInput>,
    mut sfx: MessageWriter<crate::audio::PlaySfx>,
) {
    let pressed = clicks.read().any(|c| c.button == MouseButton::Left && c.state == ButtonState::Pressed);
    let Some(mut r) = research else { return };
    let Ok((mut vis, rel)) = panel.single_mut() else { return };
    let has_lab = labs.iter().any(|(t, s)| *t == PLAYER && s.0 == BuildingKind::Labor);
    let show = has_lab && *phase == crate::frame::Phase::Playing;
    let want = if show { Visibility::Inherited } else { Visibility::Hidden };
    if *vis != want {
        *vis = want;
    }
    crate::input::OVER_PANEL.store(show && rel.cursor_over(), std::sync::atomic::Ordering::Relaxed);
    if !show {
        return;
    }
    let mut chosen = None;
    for (b, rel, mut bg) in &mut rows {
        let t = b.0;
        let over = rel.cursor_over();
        let ready = r.available(t) && stock.can_afford(PLAYER, t.cost());
        if over && pressed && ready {
            chosen = Some(t);
        }
        let running = r.current.is_some_and(|(c, _)| c == t);
        let color = if r.has(t) {
            ROW_DONE
        } else if running {
            ROW_RUN
        } else if !ready {
            ROW_LOCKED
        } else if over {
            ROW_HOVER
        } else {
            ROW
        };
        if bg.0 != color {
            bg.0 = color;
        }
    }
    if let Some(t) = chosen
        && start(&mut r, &mut stock, t)
    {
        sfx.write(crate::audio::PlaySfx::ui(crate::audio::Sfx::UiClick));
    }
    for (tt, mut text) in &mut texts {
        let s = row_text(&r, tt.0);
        if **text != s {
            **text = s;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn research_needs_lab_and_prerequisites() {
        let mut r = Research::default();
        let mut stock = Stock([[1000, 1000], [0, 0]]);
        assert!(!r.available(Tech::Funkverstaerker), "braucht erst Solarzellen");
        assert!(start(&mut r, &mut stock, Tech::Solarzellen));
        assert_eq!(stock.0[0], [850, 960]);
        assert!(!start(&mut r, &mut stock, Tech::Hydroponik), "nur ein Vorhaben gleichzeitig");
        r.done.push(Tech::Solarzellen);
        r.current = None;
        assert!(r.available(Tech::Funkverstaerker));
        let mut poor = Stock([[10, 0], [0, 0]]);
        assert!(!start(&mut r, &mut poor, Tech::Funkverstaerker), "zu teuer");
        assert_eq!(lab_rate(0), 0.0);
        assert_eq!(lab_rate(3), 2.0);
        assert_eq!(lab_rate(9), 2.0);
    }

    #[test]
    fn research_runs_only_with_a_finished_lab() {
        let mut app = App::new();
        app.init_resource::<Time>()
            .insert_resource(Research { done: vec![], current: Some((Tech::Solarzellen, 0.0)) })
            .add_systems(Update, research_tick);
        let run = |app: &mut App, secs: u32| {
            for _ in 0..secs {
                app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs(1));
                app.update();
            }
        };
        run(&mut app, 10);
        assert_eq!(app.world().resource::<Research>().current, Some((Tech::Solarzellen, 0.0)), "ohne Labor kein Fortschritt");
        let lab = app.world_mut().spawn((PLAYER, Structure(BuildingKind::Labor), Construction { progress: 0.5, dust: 0.0 })).id();
        run(&mut app, 10);
        assert_eq!(app.world().resource::<Research>().current, Some((Tech::Solarzellen, 0.0)), "Labor im Bau zählt nicht");
        app.world_mut().entity_mut(lab).remove::<Construction>();
        run(&mut app, 62);
        let r = app.world().resource::<Research>();
        assert!(r.has(Tech::Solarzellen) && r.current.is_none(), "{r:?}");
    }

    #[test]
    fn boosts_apply_only_to_the_player_after_research() {
        let r = Research { done: vec![Tech::Zielsysteme], current: None };
        assert_eq!(boost(Some(&r), PLAYER, Tech::Zielsysteme), 1.3);
        assert_eq!(boost(Some(&r), ENEMY, Tech::Zielsysteme), 1.0);
        assert_eq!(boost(Some(&r), PLAYER, Tech::Solarzellen), 1.0);
        assert_eq!(boost(None, PLAYER, Tech::Zielsysteme), 1.0);
    }
}
