//! Baubare Gebäude: Platzieren mit Vorschau, Errichten, Funktion.
//!
//! - Der Spieler wählt ein Gebäude (Taste 7–9 oder Knopf). Eine durchscheinende Vorschau folgt
//!   der Maus, grün auf gültigem Platz, rot sonst. Linksklick baut, Shift hält den Baumodus,
//!   Rechtsklick oder Esc bricht ab.
//! - Gebaut wird nur in Reichweite eigener Gebäude, auf nicht zu steilem Boden und mit Abstand
//!   zu anderen Gebäuden und Rohstofffeldern. Die Kosten werden beim Platzieren bezahlt.
//! - Das Gebäude wächst dann aus dem Boden. Erst wenn es fertig ist, arbeitet es:
//!   Geschütztürme schießen, Raffinerien nehmen Ladungen an, Fabriken beschleunigen die Produktion.

use crate::components::*;
use crate::fx::FxEvent;
use crate::input::{ground_point, over_ui, MainCamera};
use crate::models::{self, ModelKit};
use crate::terrain;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use std::f32::consts::{PI, TAU};

/// So weit um eigene Gebäude darf gebaut werden (ab deren Rand)
pub const BUILD_RANGE: f32 = 24.0;

/// Bauauftrag (Spieler oder KI). Wird beim Ausführen noch einmal geprüft.
#[derive(Message)]
pub struct PlaceRequest {
    pub team: Team,
    pub kind: BuildingKind,
    pub pos: Vec3,
    /// Ausrichtung (Mauern und Tore), sonst Tor zur Kartenmitte
    pub rot: Option<Quat>,
}

/// Eigenes Gebäude abreißen (`to: None`) oder an eine neue Stelle versetzen
#[derive(Message)]
pub struct RebuildRequest {
    pub team: Team,
    pub building: Entity,
    pub to: Option<(Vec3, Option<Quat>)>,
}

/// Anteil der Baukosten, den ein Abriss zurückgibt
pub const REFUND: f32 = 0.5;
/// Versetzte Gebäude bauen sich ab dieser Fortschrittsmarke neu auf (halbe Bauzeit);
/// unfertige behalten ihren geringeren Fortschritt
pub const RELOCATE_PROGRESS: f32 = 0.5;

/// Versetztes fertiges Gebäude: der neue Aufbau gibt keine Lebenspunkte dazu (Versetzen ist keine
/// Reparatur). Fällt mit dem Ende des Aufbaus weg.
#[derive(Component)]
pub struct KeepsHp;

/// Erstattung beim Abriss
pub fn refund(kind: BuildingKind) -> [u32; 2] {
    kind.cost().map(|c| (c as f32 * REFUND) as u32)
}

/// Erstattung für ein Gebäude oder eine Baustelle: eine nie fertig gewordene Baustelle gibt alles
/// zurück. Ein versetztes Gebäude (`KeepsHp`) war schon fertig und gibt nur die Hälfte.
pub fn refund_for(kind: BuildingKind, site: bool, relocated: bool) -> [u32; 2] {
    if site && !relocated { kind.cost() } else { refund(kind) }
}

/// Baumodus des Spielers
#[derive(Resource, Default)]
pub struct Placing {
    pub kind: Option<BuildingKind>,
    /// Versetzen statt neu bauen: dieses eigene Gebäude
    pub moving: Option<(Entity, NetId)>,
    ghost: Option<(Entity, BuildingKind, bool)>,
    /// Dieser Mausklick gehörte dem Baumodus (nicht als Auswahl werten)
    pub block_click: bool,
    /// Mauer: Startpunkt der Linie
    line_start: Option<Vec3>,
    /// Mauer: Stücke und Gesamtkosten der aktuellen Linie (für die Hinweiszeile)
    pub line_info: Option<(usize, [u32; 2])>,
}

impl Placing {
    /// Gebäude zum Bauen wählen (Knopf oder Taste); noch einmal dasselbe hebt die Wahl auf.
    /// Ein angefangenes Versetzen oder eine angefangene Mauerlinie ist damit vorbei.
    pub fn choose(&mut self, kind: BuildingKind) {
        self.kind = if self.kind == Some(kind) && self.moving.is_none() { None } else { Some(kind) };
        self.line_start = None;
        self.moving = None;
    }
}

/// Blickrichtung neuer Gebäude: Tor zur Kartenmitte
pub fn facing(team: Team) -> Vec3 {
    if team == PLAYER { Vec3::new(1.0, 0.0, -1.0) } else { Vec3::new(-1.0, 0.0, 1.0) }.normalize()
}

/// Ein bestehendes Gebäude für die Platzprüfung
#[derive(Clone, Copy)]
pub struct Site {
    pub pos: Vec3,
    pub radius: f32,
    pub team: Team,
    pub wall: bool,
    pub gate: bool,
    /// Pionier: erweitert nur den Bauradius, belegt keinen Platz
    pub reach: bool,
}

pub fn can_place(kind: BuildingKind, pos: Vec3, team: Team, sites: &[Site], nodes: &[Vec3]) -> bool {
    let r = kind.radius();
    let lim = map_half() - 8.0;
    if pos.x.abs() > lim || pos.z.abs() > lim {
        return false;
    }
    // Bauen nur nahe eigener Gebäude (Mauern verlängern die Reichweite nicht)
    let near_base = sites
        .iter()
        .any(|s| s.team == team && !s.wall && flat(s.pos).distance(flat(pos)) < BUILD_RANGE + s.radius);
    if !near_base {
        return false;
    }
    let too_close = sites.iter().filter(|s| !s.reach).any(|s| {
        let own = s.team == team;
        let min = match (kind, s.wall, s.gate) {
            // Mauerstücke reihen sich aneinander, auch über Ecken
            (BuildingKind::Mauer, true, false) if own => 1.3,
            (BuildingKind::Mauer, true, true) if own => r + s.radius - 0.4,
            // ein Tor ersetzt eigene Mauerstücke
            (BuildingKind::Tor, true, false) if own => return false,
            _ if kind.is_wall() || s.wall => r + s.radius + 0.4,
            _ => r + s.radius + 1.5,
        };
        flat(s.pos).distance(flat(pos)) < min
    });
    if too_close {
        return false;
    }
    let node_gap = if kind.is_wall() { 3.0 } else { 4.0 };
    if nodes.iter().any(|n| flat(*n).distance(flat(pos)) < r + node_gap) {
        return false;
    }
    // Boden darf nicht zu uneben sein
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for i in 0..9 {
        let (a, d) = (TAU * i as f32 / 8.0, if i == 8 { 0.0 } else { r });
        let h = terrain::height(pos.x + a.cos() * d, pos.z + a.sin() * d);
        lo = lo.min(h);
        hi = hi.max(h);
    }
    hi - lo < 1.3
}

/// Freien Platz nahe `target` suchen (für die KI)
pub fn find_spot(kind: BuildingKind, target: Vec3, team: Team, sites: &[Site], nodes: &[Vec3]) -> Option<Vec3> {
    for ring in 0..8 {
        let d = ring as f32 * 2.0;
        let n = if ring == 0 { 1 } else { 6 + ring * 3 };
        for i in 0..n {
            let a = TAU * i as f32 / n as f32 + ring as f32 * 0.7;
            let p = target + Vec3::new(a.cos() * d, 0.0, a.sin() * d);
            if can_place(kind, p, team, sites, nodes) {
                return Some(p);
            }
        }
    }
    None
}

/// Neues Gebäude im Bau anlegen
pub fn spawn_structure(c: &mut Commands, kit: &ModelKit, team: Team, kind: BuildingKind, pos: Vec3, rot: Option<Quat>) -> Entity {
    structure(c, kit, team, kind, pos, rot, false)
}

/// Fertiges Gebäude ohne Bauphase (vorgebaute Stellungen in Missionen)
pub fn spawn_finished_structure(c: &mut Commands, kit: &ModelKit, team: Team, kind: BuildingKind, pos: Vec3, rot: Option<Quat>) -> Entity {
    structure(c, kit, team, kind, pos, rot, true)
}

fn structure(c: &mut Commands, kit: &ModelKit, team: Team, kind: BuildingKind, pos: Vec3, rot: Option<Quat>, finished: bool) -> Entity {
    let ground = terrain::on_ground(pos);
    let depth = kit.structures[kind.idx()][team.0 as usize].height;
    let tf = Transform::from_translation(ground).looking_to(-facing(team), Vec3::Y);
    let root = c
        .spawn((
            rot.map_or(tf, |r| tf.with_rotation(r)),
            Visibility::default(),
            team,
            Health { hp: if finished { kind.hp() } else { kind.hp() * 0.1 }, max: kind.hp() },
            Building { radius: kind.radius() },
            Structure(kind),
        ))
        .id();
    if !finished {
        c.entity(root).insert(Construction { progress: 0.0, dust: 0.0 });
    }
    let pivot = c.spawn((Transform::from_xyz(0.0, if finished { 0.0 } else { -depth }, 0.0), Visibility::default())).id();
    c.entity(root).add_child(pivot).insert(RisePivot { entity: pivot, depth });
    if let Some(head) = models::build_structure(c, kit, pivot, team, kind, None) {
        c.entity(root).insert(TurretRef(head));
    }
    match kind {
        BuildingKind::Geschuetzturm => {
            c.entity(root).insert(Weapon { range: 17.0, damage: 24.0, cooldown: 1.2, timer: 0.0, projectile_speed: 44.0, rocket: false, splash: 0.0, arc: 0.0 });
        }
        BuildingKind::Raffinerie => {
            c.entity(root).insert(Depot);
        }
        BuildingKind::Fabrik | BuildingKind::Wohnmodul | BuildingKind::Kraftwerk | BuildingKind::Solarfeld | BuildingKind::Gewaechshaus | BuildingKind::Funkmast | BuildingKind::Labor | BuildingKind::Radar => {}
        BuildingKind::Raketenturm => {
            c.entity(root).insert(Weapon { range: 24.0, damage: 30.0, cooldown: 2.2, timer: 0.0, projectile_speed: 22.0, rocket: true, splash: 2.5, arc: 0.0 });
        }
        BuildingKind::Mauer => {
            c.entity(root).insert(Wall);
        }
        BuildingKind::Tor => {
            c.entity(root).insert((Wall, Gate));
        }
    }
    root
}

type SiteQuery<'w, 's> = Query<'w, 's, (&'static Transform, &'static Building, &'static Team, Has<Wall>, Has<Gate>)>;
/// Einheiten, die den Bauradius erweitern (Pioniere, siehe `Site::reach`)
pub type PioneerQuery<'w, 's> = Query<'w, 's, (&'static Transform, &'static Team, &'static Unit), Without<Building>>;

fn collect_sites(q: &SiteQuery, pioneers: &PioneerQuery) -> Vec<Site> {
    let mut list: Vec<Site> = q.iter().map(|(t, b, team, wall, gate)| Site { pos: t.translation, radius: b.radius, team: *team, wall, gate, reach: false }).collect();
    list.extend(
        pioneers
            .iter()
            .filter(|(_, _, u)| u.kind == UnitKind::Pionier)
            .map(|(t, team, _)| Site { pos: t.translation, radius: 0.0, team: *team, wall: false, gate: false, reach: true }),
    );
    list
}

/// Mittelpunkte der 2-m-Mauerstücke von `a` Richtung `b` und das tatsächliche Linienende
pub fn wall_segments(a: Vec3, b: Vec3) -> (Vec<Vec3>, Vec3) {
    let d = flat(b - a);
    let len = d.length();
    if len < 0.5 {
        return (vec![a], a);
    }
    let dir = d / len;
    let n = ((len / 2.0).round() as usize).max(1);
    let centers = (0..n).map(|i| a + dir * (1.0 + 2.0 * i as f32)).collect();
    (centers, a + dir * (2.0 * n as f32))
}

/// So nah muss der Mauszeiger an einem Mauerende sein, damit eine neue Linie dort ansetzt
const SNAP: f32 = 2.5;

/// Nächstes Ende eines eigenen Mauerstücks in Reichweite, sonst der Punkt selbst
fn snap_to_wall_end(p: Vec3, me: Team, walls: &Query<(&Transform, &Team, &Structure), With<Building>>) -> Vec3 {
    let ends = walls
        .iter()
        .filter(|(_, team, s)| **team == me && s.0 == BuildingKind::Mauer)
        .flat_map(|(t, _, _)| wall_ends(t.translation, t.rotation));
    nearest_within(p, ends, SNAP).unwrap_or(p)
}

/// Die beiden Enden eines Mauerstücks (Mitte ± 1 m entlang der lokalen X-Achse)
pub fn wall_ends(center: Vec3, rot: Quat) -> [Vec3; 2] {
    let d = flat(rot * Vec3::X).normalize_or(Vec3::X);
    [center + d, center - d]
}

/// Mauerstücke, die über ihre Enden mit dem Stück `start` verbunden sind (einschließlich `start`).
/// `pieces`: Mitte und Ausrichtung je Stück.
pub fn connected_walls(start: usize, pieces: &[(Vec3, Quat)]) -> Vec<usize> {
    const TOUCH: f32 = 0.6;
    let ends: Vec<[Vec3; 2]> = pieces.iter().map(|(c, r)| wall_ends(*c, *r)).collect();
    let touch = |a: usize, b: usize| ends[a].iter().any(|p| ends[b].iter().any(|q| flat(*p).distance(flat(*q)) < TOUCH));
    let mut found = vec![start];
    let mut seen = vec![false; pieces.len()];
    seen[start] = true;
    let mut i = 0;
    while i < found.len() {
        let a = found[i];
        for (b, seen_b) in seen.iter_mut().enumerate() {
            if !*seen_b && touch(a, b) {
                *seen_b = true;
                found.push(b);
            }
        }
        i += 1;
    }
    found
}

fn nearest_within(p: Vec3, pts: impl Iterator<Item = Vec3>, max: f32) -> Option<Vec3> {
    pts.map(|q| (flat(q).distance(flat(p)), q))
        .filter(|(d, _)| *d < max)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, q)| Vec3::new(q.x, p.y, q.z))
}

/// Ausrichtung eines Mauerstücks entlang `dir` (lokale X-Achse)
pub fn along(dir: Vec3) -> Quat {
    let d = flat(dir).normalize_or(Vec3::X);
    Quat::from_rotation_y((-d.z).atan2(d.x))
}

/// Ausgewähltes eigenes Gebäude: Entf/Rücktaste reißt es ab, O versetzt es
pub fn building_actions(
    keys: Res<ButtonInput<KeyCode>>,
    mut placing: ResMut<Placing>,
    mut outbox: ResMut<crate::net::cmd::Outbox>,
    selected: Query<(Entity, &NetId, &Team, &Structure), (With<Selected>, Without<Hq>, Without<Unit>)>,
) {
    if placing.kind.is_some() || crate::input::modifiers(&keys).1 {
        return;
    }
    let me = crate::net::me();
    let own: Vec<_> = selected.iter().filter(|r| *r.2 == me).collect();
    if keys.any_just_pressed([KeyCode::Delete, KeyCode::Backspace]) {
        // alle ausgewählten auf einmal (z. B. eine ganze Mauerlinie per Doppelklick)
        for (_, id, _, _) in &own {
            outbox.push(crate::net::cmd::Cmd::Demolish { building: **id });
        }
        return;
    }
    // Versetzen nur für ein einzelnes Gebäude
    let [(e, id, _, s)] = own[..] else { return };
    if keys.just_pressed(KeyCode::KeyO) {
        placing.kind = Some(s.0);
        placing.moving = Some((e, *id));
        placing.line_start = None;
    }
}

/// Baumodus des Spielers: Tasten, Vorschau, Klick
#[allow(clippy::too_many_arguments)]
pub fn placement_input(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    window: Query<&Window, With<PrimaryWindow>>,
    cam: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    // Auswahlkarten unten links zählen wie die Leisten: ein Klick darauf baut nichts
    (ui_scale, cards): (Res<UiScale>, Query<&bevy::ui::RelativeCursorPosition, Or<(With<crate::hud::SelCard>, With<crate::hud::ClickShield>)>>),
    kit: Res<ModelKit>,
    stock: Res<Stock>,
    mut placing: ResMut<Placing>,
    mut outbox: ResMut<crate::net::cmd::Outbox>,
    sites: SiteQuery,
    pioneers: PioneerQuery,
    walls: Query<(&Transform, &Team, &Structure), With<Building>>,
    nodes: Query<&Transform, With<ResourceNode>>,
    mut ghosts: Query<(&mut Transform, &mut Visibility), (Without<Building>, Without<ResourceNode>, Without<Unit>)>,
    mut gizmos: Gizmos,
) {
    let me = crate::net::me();
    for (key, kind) in [
        (KeyCode::KeyG, BuildingKind::Geschuetzturm),
        (KeyCode::KeyH, BuildingKind::Raffinerie),
        (KeyCode::KeyJ, BuildingKind::Fabrik),
        (KeyCode::KeyK, BuildingKind::Mauer),
        (KeyCode::KeyI, BuildingKind::Tor),
        (KeyCode::KeyU, BuildingKind::Raketenturm),
        (KeyCode::Period, BuildingKind::Wohnmodul),
        (KeyCode::Digit0, BuildingKind::Kraftwerk),
        (KeyCode::Comma, BuildingKind::Solarfeld),
        // auf deutschen Tastaturen die Taste "-"
        (KeyCode::Slash, BuildingKind::Gewaechshaus),
        // auf deutschen Tastaturen die Taste "Ö"
        (KeyCode::Semicolon, BuildingKind::Funkmast),
        // auf deutschen Tastaturen die Taste "Ä"
        (KeyCode::Quote, BuildingKind::Labor),
        // auf deutschen Tastaturen die Taste "Ü"
        (KeyCode::BracketLeft, BuildingKind::Radar),
    ] {
        // Strg/Cmd+Taste gehört dem Browser (Cmd+H, Strg+0, Cmd+, ...)
        if keys.just_pressed(key) && !crate::input::modifiers(&keys).1 {
            placing.choose(kind);
        }
    }
    if placing.kind.is_some() && (keys.just_pressed(KeyCode::Escape) || mouse.just_pressed(MouseButton::Right)) {
        // Mauer: erst die angefangene Linie verwerfen, dann den Baumodus
        if placing.line_start.is_some() {
            placing.line_start = None;
        } else {
            placing.kind = None;
        }
        placing.block_click = true;
    }
    placing.line_info = None;

    // Versetzen: das Gebäude muss noch stehen
    let moving = placing.moving.and_then(|(e, id)| walls.get(e).ok().map(|(t, _, _)| (id, t.translation, t.rotation)));
    if placing.moving.is_some() && moving.is_none() {
        placing.moving = None;
        placing.kind = None;
    }
    let Some(kind) = placing.kind else {
        placing.line_start = None;
        placing.moving = None;
        if let Some((g, _, _)) = placing.ghost.take() {
            commands.entity(g).try_despawn();
        }
        return;
    };

    let (Ok(win), Ok((camera, cam_t))) = (window.single(), cam.single()) else { return };
    let point = win
        .cursor_position()
        .filter(|c| !cards.iter().any(|r| r.cursor_over()) && !over_ui(win, *c, ui_scale.0))
        .and_then(|c| ground_point(camera, cam_t, c));

    let mut site_list = collect_sites(&sites, &pioneers);
    // beim Versetzen zählt die alte Stelle nicht als belegt
    if let Some((_, old, _)) = moving {
        site_list.retain(|s| flat(s.pos).distance(flat(old)) > 0.01);
    }
    let node_list: Vec<Vec3> = nodes.iter().map(|t| t.translation).collect();
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);

    // Bauradius um eigene Gebäude
    for s in site_list.iter().filter(|s| s.team == me && !s.wall) {
        // Pioniere: eigener, grünlicher Kreis
        let c = terrain::on_ground(s.pos) + Vec3::Y * 0.3;
        let col = if s.reach { Color::srgba(0.55, 1.0, 0.6, 0.3) } else { Color::srgba(0.5, 0.8, 1.0, 0.25) };
        gizmos.circle(Isometry3d::new(c, Quat::from_rotation_x(PI / 2.0)), BUILD_RANGE + s.radius, col);
    }

    // --- Mauer: Linie von Klick zu Klick, Vorschau als Umrisse
    if kind == BuildingKind::Mauer && moving.is_none() {
        if let Some((g, _, _)) = placing.ghost.take() {
            commands.entity(g).try_despawn();
        }
        let Some(p) = point else { return };
        // an Enden eigener Mauern einrasten, damit Linien und Ecken geschlossen anschließen
        let raw = p;
        let p = snap_to_wall_end(p, me, &walls);
        if flat(p).distance(flat(raw)) > 1e-3 {
            // eingerastet: Ring am Mauerende
            gizmos.circle(Isometry3d::new(terrain::on_ground(p) + Vec3::Y * 0.3, Quat::from_rotation_x(PI / 2.0)), 0.7, Color::srgb(0.4, 1.0, 0.5));
        }
        let start = placing.line_start;
        let (segs, end) = match start {
            Some(a) => wall_segments(a, p),
            None => (vec![p], p),
        };
        let rot = along(start.map_or(Vec3::X, |a| p - a));
        // Gültigkeit Stück für Stück, Kosten laufen mit
        let mut sim = site_list.clone();
        let mut budget = stock.0[me.0 as usize];
        let cost = kind.cost();
        let mut ok = Vec::new();
        for c in &segs {
            let afford = budget[0] >= cost[0] && budget[1] >= cost[1];
            let valid = afford && can_place(kind, *c, me, &sim, &node_list);
            if valid {
                budget[0] -= cost[0];
                budget[1] -= cost[1];
                sim.push(Site { pos: *c, radius: kind.radius(), team: me, wall: true, gate: false, reach: false });
            }
            ok.push(valid);
            let col = if valid { Color::srgb(0.4, 1.0, 0.5) } else { Color::srgb(1.0, 0.35, 0.3) };
            let base = terrain::on_ground(*c);
            for h in [0.15, 1.9] {
                gizmos.rect(Isometry3d::new(base + Vec3::Y * h, rot * Quat::from_rotation_x(PI / 2.0)), Vec2::new(2.0, 0.8), col);
            }
        }
        let n_ok = ok.iter().filter(|v| **v).count();
        placing.line_info = Some((n_ok, [cost[0] * n_ok as u32, cost[1] * n_ok as u32]));
        if mouse.just_pressed(MouseButton::Left) {
            placing.block_click = true;
            match start {
                None => placing.line_start = Some(p),
                Some(_) => {
                    for (c, valid) in segs.iter().zip(&ok) {
                        if *valid {
                            outbox.push(crate::net::cmd::Cmd::Place { kind, pos: *c, rot: Some(rot) });
                        }
                    }
                    // Shift: am Ende weiterziehen, sonst fertig
                    if shift {
                        placing.line_start = Some(end);
                    } else {
                        placing.line_start = None;
                        placing.kind = None;
                    }
                }
            }
        }
        return;
    }

    // Tor: am nächsten eigenen Mauerstück einrasten und dessen Richtung übernehmen
    let (point, rot) = match (kind, point) {
        (BuildingKind::Tor, Some(p)) => {
            let snap = walls
                .iter()
                .filter(|(t, team, s)| **team == me && s.0 == BuildingKind::Mauer && flat(t.translation).distance(flat(p)) < 3.0)
                .min_by(|a, b| flat(a.0.translation).distance(flat(p)).total_cmp(&flat(b.0.translation).distance(flat(p))));
            match snap {
                Some((t, _, _)) => (Some(t.translation), Some(t.rotation)),
                None => (Some(p), None),
            }
        }
        _ => (point, None),
    };
    // versetzte Gebäude behalten ihre Ausrichtung (ein Tor nimmt die der Mauer)
    let rot = rot.or(moving.map(|(_, _, r)| r));

    let valid = point.is_some_and(|p| can_place(kind, p, me, &site_list, &node_list) && (moving.is_some() || stock.can_afford(me, kind.cost())));
    // Radar: späterer Sichtkreis, damit man den Platz danach wählen kann
    if kind == BuildingKind::Radar
        && let Some(p) = point
    {
        let c = terrain::on_ground(p) + Vec3::Y * 0.4;
        let col = if valid { Color::srgba(1.0, 0.75, 0.3, 0.55) } else { Color::srgba(1.0, 0.35, 0.3, 0.35) };
        gizmos.circle(Isometry3d::new(c, Quat::from_rotation_x(PI / 2.0)), crate::fog::RADAR_SIGHT, col).resolution(96);
    }

    // Vorschau neu aufbauen, wenn sich Typ oder Gültigkeit ändert
    let default_rot = Transform::default().looking_to(-facing(me), Vec3::Y).rotation;
    if placing.ghost.is_none_or(|(_, k, v)| k != kind || v != valid) {
        if let Some((g, _, _)) = placing.ghost.take() {
            commands.entity(g).try_despawn();
        }
        let root = commands
            .spawn((
                Transform::from_translation(terrain::on_ground(point.unwrap_or_default())).with_rotation(rot.unwrap_or(default_rot)),
                if point.is_some() { Visibility::Visible } else { Visibility::Hidden },
            ))
            .id();
        let mat = &kit.ghost[if valid { 0 } else { 1 }];
        models::build_structure(&mut commands, &kit, root, me, kind, Some(mat));
        placing.ghost = Some((root, kind, valid));
    } else if let Some((g, _, _)) = placing.ghost
        && let Ok((mut t, mut vis)) = ghosts.get_mut(g)
    {
        match point {
            Some(p) => {
                t.translation = terrain::on_ground(p);
                t.rotation = rot.unwrap_or(default_rot);
                *vis = Visibility::Visible;
            }
            None => *vis = Visibility::Hidden,
        }
    }

    let Some(p) = point else { return };
    let col = if valid { Color::srgb(0.4, 1.0, 0.5) } else { Color::srgb(1.0, 0.35, 0.3) };
    let ground = terrain::on_ground(p) + Vec3::Y * 0.2;
    gizmos.circle(Isometry3d::new(ground, Quat::from_rotation_x(PI / 2.0)), kind.radius(), col);

    if mouse.just_pressed(MouseButton::Left) {
        placing.block_click = true;
        if valid {
            if let Some((id, _, _)) = moving {
                outbox.push(crate::net::cmd::Cmd::Relocate { building: id, pos: p, rot });
                placing.kind = None;
                placing.moving = None;
            } else {
                outbox.push(crate::net::cmd::Cmd::Place { kind, pos: p, rot });
                if !shift {
                    placing.kind = None;
                }
            }
        }
    }
}

/// Bauaufträge prüfen, bezahlen und ausführen
pub fn place_buildings(
    mut commands: Commands,
    mut reqs: MessageReader<PlaceRequest>,
    mut stock: ResMut<Stock>,
    kit: Res<ModelKit>,
    sites: SiteQuery,
    pioneers: PioneerQuery,
    walls: Query<(Entity, &Transform, &Team, &Structure)>,
    nodes: Query<&Transform, With<ResourceNode>>,
    mut fx: MessageWriter<FxEvent>,
    unlocks: Option<Res<crate::campaign::Unlocks>>,
) {
    let mut site_list = collect_sites(&sites, &pioneers);
    let node_list: Vec<Vec3> = nodes.iter().map(|t| t.translation).collect();
    let mut masts: Vec<Team> = walls.iter().filter(|w| w.3.0 == BuildingKind::Funkmast).map(|w| *w.2).collect();
    // in diesem Tick gesetzte Mauerstücke (für ein Tor im selben Tick)
    let mut fresh_walls: Vec<(Entity, Vec3, Team)> = Vec::new();
    for r in reqs.read() {
        if unlocks.as_ref().is_some_and(|u| !u.building(r.team, r.kind)) {
            continue;
        }
        // nur ein Funkmast je Seite (Kolonie-Siegziel)
        if r.kind == BuildingKind::Funkmast && masts.contains(&r.team) {
            continue;
        }
        if !stock.can_afford(r.team, r.kind.cost()) || !can_place(r.kind, r.pos, r.team, &site_list, &node_list) {
            continue;
        }
        stock.pay(r.team, r.kind.cost());
        // Ein Tor ersetzt die eigenen Mauerstücke an seiner Stelle, auch die eben in diesem
        // Tick gesetzten (die Abfrage kennt sie noch nicht)
        if r.kind == BuildingKind::Tor {
            let old = walls.iter().filter(|w| w.3.0 == BuildingKind::Mauer).map(|(e, t, team, _)| (e, t.translation, *team));
            for (e, p, team) in old.chain(fresh_walls.iter().copied()).collect::<Vec<_>>() {
                if team == r.team && flat(p).distance(flat(r.pos)) < 3.6 {
                    commands.entity(e).try_despawn();
                    site_list.retain(|site| flat(site.pos).distance(flat(p)) > 0.01);
                }
            }
        }
        let e = spawn_structure(&mut commands, &kit, r.team, r.kind, r.pos, r.rot);
        if r.kind == BuildingKind::Mauer {
            fresh_walls.push((e, r.pos, r.team));
        }
        if r.kind == BuildingKind::Funkmast {
            masts.push(r.team);
        }
        site_list.push(Site { pos: r.pos, radius: r.kind.radius(), team: r.team, wall: r.kind.is_wall(), gate: r.kind == BuildingKind::Tor, reach: false });
        fx.write(FxEvent::BuildDust { pos: terrain::on_ground(r.pos), radius: r.kind.radius() });
    }
}

/// Abriss und Versetzen eigener Gebäude (nicht das Hauptquartier)
#[allow(clippy::too_many_arguments)]
pub fn rebuild(
    mut commands: Commands,
    mut reqs: MessageReader<RebuildRequest>,
    mut stock: ResMut<Stock>,
    kit: Res<ModelKit>,
    sites: SiteQuery,
    pioneers: PioneerQuery,
    buildings: Query<(&Transform, &Team, &Structure, &Health, Option<&Construction>, Has<KeepsHp>), Without<Hq>>,
    walls: Query<(Entity, &Transform, &Team, &Structure)>,
    nodes: Query<&Transform, With<ResourceNode>>,
    mut fx: MessageWriter<FxEvent>,
) {
    let mut site_list: Option<Vec<Site>> = None;
    let node_list: Vec<Vec3> = nodes.iter().map(|t| t.translation).collect();
    // jedes Gebäude höchstens einmal je Tick (doppelte Befehle dürfen nicht doppelt erstatten)
    let mut done: Vec<Entity> = Vec::new();
    let mut fresh_walls: Vec<(Entity, Vec3, Team)> = Vec::new();
    for r in reqs.read() {
        if done.contains(&r.building) {
            continue;
        }
        let Ok((t, team, s, hp, building, keeps_hp)) = buildings.get(r.building) else { continue };
        if *team != r.team {
            continue;
        }
        let kind = s.0;
        let old = t.translation;
        let list = site_list.get_or_insert_with(|| collect_sites(&sites, &pioneers));
        match r.to {
            None => {
                let back = refund_for(kind, building.is_some(), keeps_hp);
                for (i, v) in back.iter().enumerate() {
                    stock.0[team.0 as usize][i] += v;
                }
                list.retain(|site| flat(site.pos).distance(flat(old)) > 0.01);
            }
            Some((to, rot)) => {
                // Platz prüfen, als stünde das Gebäude nicht mehr an der alten Stelle
                let without: Vec<Site> = list.iter().copied().filter(|x| flat(x.pos).distance(flat(old)) > 0.01).collect();
                if !can_place(kind, to, r.team, &without, &node_list) {
                    continue;
                }
                *list = without;
                // Ein Tor ersetzt die eigenen Mauerstücke an seiner neuen Stelle, auch die eben in
                // diesem Tick dorthin versetzten (die Abfrage kennt sie noch nicht)
                if kind == BuildingKind::Tor {
                    let old = walls.iter().filter(|w| w.3.0 == BuildingKind::Mauer).map(|(e, wt, wteam, _)| (e, wt.translation, *wteam));
                    for (e, p, wteam) in old.chain(fresh_walls.iter().copied()).collect::<Vec<_>>() {
                        if wteam == r.team && !done.contains(&e) && flat(p).distance(flat(to)) < 3.6 {
                            commands.entity(e).try_despawn();
                            done.push(e);
                            list.retain(|site| flat(site.pos).distance(flat(p)) > 0.01);
                        }
                    }
                }
                let e = spawn_structure(&mut commands, &kit, r.team, kind, to, Some(rot.unwrap_or(t.rotation)));
                if kind == BuildingKind::Mauer {
                    fresh_walls.push((e, to, r.team));
                }
                // neu ab halber Bauzeit, ein weniger weit gebautes ab seinem Stand (Versetzen spart keine Bauzeit)
                let progress = building.map_or(RELOCATE_PROGRESS, |c| c.progress.min(RELOCATE_PROGRESS));
                commands.entity(e).insert((Construction { progress, dust: 0.0 }, Health { hp: hp.hp.min(hp.max), max: hp.max }));
                // auch beim erneuten Versetzen während des Wiederaufbaus (sonst heilt zweimal Versetzen)
                if building.is_none() || keeps_hp {
                    commands.entity(e).insert(KeepsHp);
                }
                list.push(Site { pos: to, radius: kind.radius(), team: r.team, wall: kind.is_wall(), gate: kind == BuildingKind::Tor, reach: false });
                fx.write(FxEvent::BuildDust { pos: terrain::on_ground(to), radius: kind.radius() });
            }
        }
        // (beim Versetzen ist die alte Stelle schon frei; hier aufzuräumen löschte sonst den neuen
        // Platz, wenn ein Gebäude auf seine eigene Stelle versetzt wird)
        commands.entity(r.building).try_despawn();
        done.push(r.building);
        fx.write(FxEvent::BuildDust { pos: old, radius: kind.radius() });
    }
}

/// Gebäude wachsen aus dem Boden; Staub steigt auf, die Lebenspunkte füllen sich
#[allow(clippy::too_many_arguments)]
pub fn construct(
    mut commands: Commands,
    time: Res<Time>,
    mut rng: ResMut<Rng>,
    mut q: Query<(Entity, &mut Construction, &mut Health, &Structure, &RisePivot, &Transform, &Team, Has<KeepsHp>)>,
    mut pivots: Query<&mut Transform, (Without<Construction>, Without<Unit>)>,
    pioneers: Query<(&Transform, &Team, &Unit), (Without<Construction>, Without<Building>)>,
    mut fx: MessageWriter<FxEvent>,
    (colony, research): (Option<Res<crate::colony::Colony>>, Option<Res<crate::research::Research>>),
) {
    let dt = time.delta_secs();
    let helpers: Vec<(Team, Vec3)> = pioneers.iter().filter(|(_, _, u)| u.kind == UnitKind::Pionier).map(|(t, team, _)| (*team, t.translation)).collect();
    for (e, mut c, mut hp, s, rise, t, team, keeps_hp) in &mut q {
        let mut fast = crate::research::boost(research.as_deref(), *team, crate::research::Tech::Fertigbau);
        // ein eigener Pionier daneben verdoppelt das Bautempo
        if near_pioneer(&helpers, *team, t.translation, s.0.radius()) {
            fast *= PIONEER_BOOST;
        }
        let step = dt * crate::colony::rate(colony.as_deref(), *team) * fast / s.0.build_time();
        c.progress = (c.progress + step).min(1.0);
        if !keeps_hp {
            hp.hp = (hp.hp + hp.max * 0.9 * step).min(hp.max);
        }
        let k = c.progress;
        let ease = 1.0 - (1.0 - k) * (1.0 - k);
        if let Ok(mut pt) = pivots.get_mut(rise.entity) {
            pt.translation.y = -rise.depth * (1.0 - ease);
        }
        c.dust -= dt;
        if c.dust <= 0.0 {
            c.dust = 0.18;
            let r = s.0.radius();
            let a = rng.range(0.0, TAU);
            let off = Vec3::new(a.cos() * r * 0.9, 0.3, a.sin() * r * 0.9);
            fx.write(FxEvent::Puff { pos: t.translation + off, dark: false });
        }
        if c.progress >= 1.0 {
            commands.entity(e).remove::<(Construction, KeepsHp)>();
            fx.write(FxEvent::BuildDust { pos: t.translation, radius: s.0.radius() });
        }
    }
}

/// So nah (ab dem Gebäuderand) muss ein Pionier stehen, um zu helfen oder zu reparieren
pub const PIONEER_REACH: f32 = 6.0;
/// Bautempo neben einem Pionier
pub const PIONEER_BOOST: f32 = 2.0;
/// Reparatur durch einen Pionier (Lebenspunkte je Sekunde)
pub const PIONEER_REPAIR: f32 = 20.0;

fn near_pioneer(helpers: &[(Team, Vec3)], team: Team, pos: Vec3, radius: f32) -> bool {
    helpers.iter().any(|(t, p)| *t == team && flat(*p).distance(flat(pos)) < radius + PIONEER_REACH)
}

/// Gebäude, das gerade von einem Pionier repariert wird (für die Schweißfunken)
#[derive(Component)]
pub struct Repairing;

/// Jeder Pionier repariert das am stärksten beschädigte fertige eigene Gebäude in seiner Nähe
#[allow(clippy::type_complexity)]
pub fn pioneer_repair(
    mut commands: Commands,
    time: Res<Time>,
    pioneers: Query<(&Transform, &Team, &Unit), Without<Building>>,
    mut buildings: Query<(Entity, &Transform, &Team, &Building, &mut Health, Has<Repairing>, Option<&NetId>), (Without<Construction>, Without<Unit>)>,
) {
    let mut targets: Vec<Entity> = Vec::new();
    for (pt, pteam, u) in &pioneers {
        if u.kind != UnitKind::Pionier {
            continue;
        }
        let best = buildings
            .iter()
            .filter(|(_, t, team, b, h, ..)| *team == pteam && h.hp < h.max && flat(t.translation).distance(flat(pt.translation)) < b.radius + PIONEER_REACH)
            // bei Gleichstand die kleinere NetId: auf beiden Rechnern dasselbe Gebäude (Duell)
            .min_by(|a, b| (a.4.hp / a.4.max).total_cmp(&(b.4.hp / b.4.max)).then(a.6.cmp(&b.6)))
            .map(|(e, ..)| e);
        if let Some(e) = best {
            targets.push(e);
        }
    }
    let dt = time.delta_secs();
    for (e, _, _, _, mut h, marked, _) in &mut buildings {
        let helpers = targets.iter().filter(|t| **t == e).count();
        if helpers > 0 {
            h.hp = (h.hp + PIONEER_REPAIR * helpers as f32 * dt).min(h.max);
        }
        let busy = helpers > 0 && h.hp < h.max;
        if busy && !marked {
            commands.entity(e).insert(Repairing);
        } else if !busy && marked {
            commands.entity(e).remove::<Repairing>();
        }
    }
}

/// Geschützköpfe drehen sich zum Ziel, sonst schwenken sie langsam
pub fn structure_aim(
    time: Res<Time>,
    snap: Res<crate::units::Snapshot>,
    roots: Query<(&Transform, &TurretRef, Option<&AttackTarget>), (With<Structure>, Without<Construction>)>,
    mut heads: Query<&mut Transform, (With<GunHead>, Without<Structure>)>,
) {
    let dt = time.delta_secs();
    let now = time.elapsed_secs();
    for (t, tref, atk) in &roots {
        let Ok(mut ht) = heads.get_mut(tref.0) else { continue };
        let (root_yaw, _, _) = t.rotation.to_euler(EulerRot::YXZ);
        let want = match atk.and_then(|a| snap.get(&a.0)) {
            Some(tgt) => {
                let to = flat(tgt.pos - t.translation);
                Heading::from_dir(to).0 - root_yaw
            }
            // Wache: langsam hin und her schwenken
            None => (now * 0.25 + t.translation.x).sin() * 0.9,
        };
        let (cur, _, _) = ht.rotation.to_euler(EulerRot::YXZ);
        let diff = (want - cur + PI).rem_euclid(TAU) - PI;
        let speed = if atk.is_some() { 2.2 } else { 0.4 };
        ht.rotation = Quat::from_rotation_y(cur + diff.clamp(-speed * dt, speed * dt));
    }
}

/// Tore öffnen sich, wenn eigene Einheiten nahe sind: der Flügel fährt in den Boden
pub fn gate_doors(
    time: Res<Time>,
    mut doors: Query<(&mut models::GateDoor, &mut Transform, &ChildOf)>,
    pivots: Query<&ChildOf, Without<models::GateDoor>>,
    roots: Query<(&Transform, &Team), (With<Gate>, Without<models::GateDoor>, Without<Construction>)>,
    units: Query<(&Transform, &Team), (With<Unit>, Without<models::GateDoor>)>,
) {
    let dt = time.delta_secs();
    for (mut door, mut t, parent) in &mut doors {
        let Ok(root) = pivots.get(parent.parent()) else { continue };
        let Ok((rt, team)) = roots.get(root.parent()) else { continue };
        let near = units.iter().any(|(ut, ut_team)| ut_team == team && flat(ut.translation).distance(flat(rt.translation)) < 7.5);
        let target = if near { 1.0 } else { 0.0 };
        let speed = if near { 1.6 } else { 0.8 };
        door.open += (target - door.open).clamp(-speed * dt, speed * dt);
        t.translation.y = -2.1 * door.open;
    }
}
