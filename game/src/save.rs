//! Speichern und Laden im Kolonie-Modus (Schritt 5 im Konzept, docs/konzept-kolonie.md)
//!
//! Ein Spielstand hält den logischen Zustand: Gebäude, Einheiten, Rohstofffelder, Vorräte,
//! Statistik, Kolonie, Finsternis-Uhr, das erkundete Gelände und ein paar Werte der Gegner-KI.
//! Befehle, Ziele und Pfade werden nicht gespeichert: nach dem Laden stehen die Einheiten, Sammler
//! fahren von selbst wieder zu den Feldern, VAARs Einheiten sammeln sich an ihrem Treffpunkt.
//!
//! Gespeichert wird nur zwischen den Wellen, sonst ließe sich eine laufende Welle durch Laden
//! auflösen: von Hand im Pausemenü und automatisch nach jeder überstandenen Finsternis.
//! Ein Sieg löscht den Stand; nach einer Niederlage bleibt er, man kann ab der letzten
//! Finsternis weiterspielen.
//!
//! Ablage: im Browser localStorage (ein Stand ist höchstens einige zehn KB groß, IndexedDB lohnt nicht),
//! auf dem Rechner eine Datei unter ~/.ferrum-nova. Der vorige gültige Stand bleibt als
//! Sicherung, eine Prüfsumme erkennt beschädigte Stände.

use bevy::prelude::*;

use crate::ai::AiState;
use crate::colony::Colony;
use crate::components::*;
use crate::construction::{spawn_finished_structure, spawn_structure};
use crate::frame::{Difficulty, MapSize, MatchConfig, Stats};
use crate::halkyon::{self, Eclipse};
use crate::models::ModelKit;
use crate::research::{Research, Tech};

const MAGIC: &[u8; 4] = b"FNK1";
/// 2: mit Forschung (research.rs), 3: mit Zufriedenheit, 4: mit Gegnerwahl (Aliens),
/// 5: mit Alien-Nestern, 6: mit Versetzen-Merker, 7: mit erkundetem Gelände; ältere Stände
/// bleiben lesbar
const VERSION: u8 = 7;
const KEY: &str = "ferrum-nova-kolonie";
const BACKUP: &str = "ferrum-nova-kolonie-alt";

const BUILDINGS: [BuildingKind; 13] = [
    BuildingKind::Raffinerie,
    BuildingKind::Fabrik,
    BuildingKind::Geschuetzturm,
    BuildingKind::Raketenturm,
    BuildingKind::Mauer,
    BuildingKind::Tor,
    BuildingKind::Wohnmodul,
    BuildingKind::Kraftwerk,
    BuildingKind::Solarfeld,
    BuildingKind::Gewaechshaus,
    BuildingKind::Funkmast,
    BuildingKind::Labor,
    BuildingKind::Radar,
];

#[derive(Clone, Debug, PartialEq)]
pub struct SavedStructure {
    pub team: Team,
    pub kind: BuildingKind,
    pub pos: Vec3,
    pub rot: Quat,
    pub hp: f32,
    /// Baufortschritt, None = fertig
    pub progress: Option<f32>,
    /// Versetzt: baut sich ohne Heilen wieder auf (construction::KeepsHp, ab Version 6)
    pub keeps_hp: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SavedHq {
    pub team: Team,
    pub pos: Vec3,
    pub hp: f32,
    pub queue: Vec<UnitKind>,
    pub progress: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SavedUnit {
    pub team: Team,
    pub kind: UnitKind,
    pub pos: Vec3,
    pub yaw: f32,
    pub hp: f32,
    /// Ladung eines Sammlers
    pub cargo: u32,
    pub plasma: bool,
}

/// Ein Spielstand
#[derive(Clone, Debug, PartialEq, Default)]
pub struct SaveData {
    pub size: MapSize,
    pub difficulty: Difficulty,
    pub clock: f32,
    pub stock: [[u32; 2]; 2],
    pub time: f32,
    pub units_built: [u32; 2],
    pub units_lost: [u32; 2],
    pub structures_built: [u32; 2],
    pub structures_lost: [u32; 2],
    pub gathered: [[u32; 2]; 2],
    pub colonists: f32,
    pub max_colonists: f32,
    pub transmit: f32,
    pub grow: f32,
    pub ai_elapsed: f32,
    pub ai_build_cd: f32,
    pub scout_leg: u32,
    /// Rohstofffelder: Lage und Restmenge
    pub nodes: Vec<(Vec3, u32)>,
    pub hqs: Vec<SavedHq>,
    pub structures: Vec<SavedStructure>,
    pub units: Vec<SavedUnit>,
    /// Forschung: erledigt und laufend
    pub research_done: Vec<Tech>,
    pub research_current: Option<(Tech, f32)>,
    /// Zufriedenheit und Trauer (colony.rs)
    pub mood: f32,
    pub grief: f32,
    /// Gegner: Aliens statt VAAR (aliens.rs)
    pub aliens: bool,
    /// Alien-Nester: Lage, Lebenspunkte, Stärke (None: Stand von vor den Nestern, neu anlegen)
    pub nests: Option<Vec<(Vec3, f32, f32)>>,
    /// Erkundetes Gelände je Zelle (fog::FogGrid); leer: Stand von vor Version 7
    pub explored: Vec<bool>,
}

impl SaveData {
    /// Überstandene Finsternisse (für den Knopf „Kolonie fortsetzen")
    pub fn waves(&self) -> u32 {
        halkyon::finished(self.clock)
    }
}

// ---------------------------------------------------------------- Format

#[derive(Default)]
struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
    fn vec3(&mut self, v: Vec3) {
        self.f32(v.x);
        self.f32(v.y);
        self.f32(v.z);
    }
    fn pair(&mut self, v: [u32; 2]) {
        self.u32(v[0]);
        self.u32(v[1]);
    }
}

struct R<'a> {
    b: &'a [u8],
    i: usize,
}

impl R<'_> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.i)?;
        self.i += 1;
        Some(v)
    }
    fn u32(&mut self) -> Option<u32> {
        let s = self.b.get(self.i..self.i + 4)?;
        self.i += 4;
        Some(u32::from_le_bytes(s.try_into().ok()?))
    }
    fn f32(&mut self) -> Option<f32> {
        let v = f32::from_bits(self.u32()?);
        v.is_finite().then_some(v)
    }
    fn vec3(&mut self) -> Option<Vec3> {
        Some(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }
    fn pair(&mut self) -> Option<[u32; 2]> {
        Some([self.u32()?, self.u32()?])
    }
    fn team(&mut self) -> Option<Team> {
        match self.u8()? {
            0 => Some(PLAYER),
            1 => Some(ENEMY),
            _ => None,
        }
    }
    /// Anzahl mit Obergrenze, damit ein kaputter Stand keinen Riesenspeicher anfordert
    fn count(&mut self) -> Option<usize> {
        let n = self.u32()? as usize;
        (n <= 5000).then_some(n)
    }
    fn unit_kind(&mut self) -> Option<UnitKind> {
        UnitKind::SAVED.get(self.u8()? as usize).copied()
    }
}

fn unit_idx(k: UnitKind) -> u8 {
    UnitKind::SAVED.iter().position(|u| *u == k).unwrap_or(0) as u8
}

/// FNV-1a, genügt gegen abgeschnittene oder verfälschte Stände
fn checksum(b: &[u8]) -> u32 {
    b.iter().fold(0x811c_9dc5u32, |h, x| (h ^ *x as u32).wrapping_mul(0x0100_0193))
}

pub fn encode(d: &SaveData) -> Vec<u8> {
    encode_as(d, VERSION)
}

/// Im Format von Version 5 bis 7 schreiben (5 und 6 nur für Tests der Abwärtskompatibilität). Die
/// Felder älterer Versionen (Forschung, Zufriedenheit, Gegnerwahl, Nester) schreibt es immer;
/// Tests für Version 1 bis 4 schneiden sie selbst ab.
fn encode_as(d: &SaveData, version: u8) -> Vec<u8> {
    debug_assert!(version >= 5, "encode_as schreibt nur ab Version 5");
    let mut w = W::default();
    w.0.extend_from_slice(MAGIC);
    w.u8(version);
    w.u8(MapSize::ALL.iter().position(|s| *s == d.size).unwrap_or(0) as u8);
    w.u8(Difficulty::ALL.iter().position(|s| *s == d.difficulty).unwrap_or(1) as u8);
    w.f32(d.clock);
    w.pair(d.stock[0]);
    w.pair(d.stock[1]);
    w.f32(d.time);
    for v in [d.units_built, d.units_lost, d.structures_built, d.structures_lost, d.gathered[0], d.gathered[1]] {
        w.pair(v);
    }
    for v in [d.colonists, d.max_colonists, d.transmit, d.grow, d.ai_elapsed, d.ai_build_cd] {
        w.f32(v);
    }
    w.u32(d.scout_leg);
    w.u32(d.nodes.len() as u32);
    for (p, a) in &d.nodes {
        w.vec3(*p);
        w.u32(*a);
    }
    w.u32(d.hqs.len() as u32);
    for h in &d.hqs {
        w.u8(h.team.0);
        w.vec3(h.pos);
        w.f32(h.hp);
        w.f32(h.progress);
        w.u32(h.queue.len() as u32);
        for k in &h.queue {
            w.u8(unit_idx(*k));
        }
    }
    w.u32(d.structures.len() as u32);
    for s in &d.structures {
        w.u8(s.team.0);
        w.u8(BUILDINGS.iter().position(|k| *k == s.kind).unwrap_or(0) as u8);
        w.vec3(s.pos);
        for v in s.rot.to_array() {
            w.f32(v);
        }
        w.f32(s.hp);
        w.f32(s.progress.unwrap_or(-1.0));
        if version >= 6 {
            w.u8(s.keeps_hp as u8);
        }
    }
    w.u32(d.units.len() as u32);
    for u in &d.units {
        w.u8(u.team.0);
        w.u8(unit_idx(u.kind));
        w.vec3(u.pos);
        w.f32(u.yaw);
        w.f32(u.hp);
        w.u32(u.cargo);
        w.u8(u.plasma as u8);
    }
    w.u32(d.research_done.len() as u32);
    for t in &d.research_done {
        w.u8(t.idx());
    }
    match d.research_current {
        Some((t, p)) => {
            w.u8(1);
            w.u8(t.idx());
            w.f32(p);
        }
        None => w.u8(0),
    }
    w.f32(d.mood);
    w.f32(d.grief);
    w.u8(d.aliens as u8);
    let nests = d.nests.as_deref().unwrap_or_default();
    w.u32(nests.len() as u32);
    for (p, hp, level) in nests {
        w.vec3(*p);
        w.f32(*hp);
        w.f32(*level);
    }
    if version >= 7 {
        // ein Bit je Zelle
        w.u32(d.explored.len() as u32);
        for c in d.explored.chunks(8) {
            w.u8(c.iter().enumerate().fold(0, |b, (i, e)| b | (*e as u8) << i));
        }
    }
    let sum = checksum(&w.0);
    w.u32(sum);
    w.0
}

pub fn decode(b: &[u8]) -> Option<SaveData> {
    let body = b.get(..b.len().checked_sub(4)?)?;
    let sum = u32::from_le_bytes(b.get(body.len()..)?.try_into().ok()?);
    if sum != checksum(body) || body.get(..4)? != MAGIC {
        return None;
    }
    let mut r = R { b: body, i: 4 };
    let version = r.u8()?;
    if !(1..=VERSION).contains(&version) {
        return None;
    }
    let mut d = SaveData {
        size: *MapSize::ALL.get(r.u8()? as usize)?,
        difficulty: *Difficulty::ALL.get(r.u8()? as usize)?,
        clock: r.f32()?,
        stock: [r.pair()?, r.pair()?],
        time: r.f32()?,
        units_built: r.pair()?,
        units_lost: r.pair()?,
        structures_built: r.pair()?,
        structures_lost: r.pair()?,
        gathered: [r.pair()?, r.pair()?],
        colonists: r.f32()?,
        max_colonists: r.f32()?,
        transmit: r.f32()?,
        grow: r.f32()?,
        ai_elapsed: r.f32()?,
        ai_build_cd: r.f32()?,
        scout_leg: r.u32()?,
        ..default()
    };
    for _ in 0..r.count()? {
        d.nodes.push((r.vec3()?, r.u32()?));
    }
    for _ in 0..r.count()? {
        let (team, pos, hp, progress) = (r.team()?, r.vec3()?, r.f32()?, r.f32()?);
        let mut queue = Vec::new();
        for _ in 0..r.count()? {
            queue.push(r.unit_kind()?);
        }
        d.hqs.push(SavedHq { team, pos, hp, queue, progress });
    }
    for _ in 0..r.count()? {
        let team = r.team()?;
        let kind = *BUILDINGS.get(r.u8()? as usize)?;
        let pos = r.vec3()?;
        let rot = Quat::from_array([r.f32()?, r.f32()?, r.f32()?, r.f32()?]).normalize();
        let hp = r.f32()?;
        let p = r.f32()?;
        // Vor Version 6 lässt sich ein versetztes Gebäude im Wiederaufbau nicht von einer normalen
        // Baustelle unterscheiden. Entscheidung: als normale Baustelle laden. Es heilt dann beim
        // Aufbau und gibt beim Abbrechen die vollen Kosten zurück. Das betrifft nur Stände, die
        // mitten im Versetzen gespeichert wurden, und höchstens einmal je Gebäude; die Hälfte für
        // alle alten Baustellen träfe dagegen jede gewöhnliche Baustelle.
        let keeps_hp = version >= 6 && r.u8()? == 1;
        d.structures.push(SavedStructure { team, kind, pos, rot, hp, progress: (p >= 0.0).then_some(p), keeps_hp });
    }
    for _ in 0..r.count()? {
        d.units.push(SavedUnit {
            team: r.team()?,
            kind: r.unit_kind()?,
            pos: r.vec3()?,
            yaw: r.f32()?,
            hp: r.f32()?,
            cargo: r.u32()?,
            plasma: r.u8()? != 0,
        });
    }
    if version >= 2 {
        let tech = |r: &mut R| Tech::ALL.get(r.u8()? as usize).copied();
        for _ in 0..r.count()? {
            d.research_done.push(tech(&mut r)?);
        }
        if r.u8()? == 1 {
            d.research_current = Some((tech(&mut r)?, r.f32()?.clamp(0.0, 1.0)));
        }
    }
    (d.mood, d.grief) = if version >= 3 { (r.f32()?.clamp(0.0, 100.0), r.f32()?.max(0.0)) } else { (crate::colony::START_MOOD, 0.0) };
    d.aliens = version >= 4 && r.u8()? == 1;
    if version >= 5 {
        let mut nests = Vec::new();
        for _ in 0..r.count()? {
            nests.push((r.vec3()?, r.f32()?.clamp(1.0, crate::aliens::NEST_HP), r.f32()?.clamp(1.0, 2.0)));
        }
        d.nests = Some(nests);
    }
    if version >= 7 {
        let n = r.u32()? as usize;
        // reicht der Rest nicht, ist der Stand kaputt (und fordert keinen Riesenspeicher an)
        let bits = body.get(r.i..r.i.checked_add(n.div_ceil(8))?)?;
        r.i += bits.len();
        d.explored = (0..n).map(|i| bits[i / 8] >> (i % 8) & 1 == 1).collect();
    }
    // ohne eigenes HQ ist der Stand unbrauchbar
    (r.i == body.len() && d.hqs.iter().any(|h| h.team == PLAYER)).then_some(d)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim().as_bytes();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    s.chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}

// ---------------------------------------------------------------- Ablage

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn file(key: &str) -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(std::path::PathBuf::from(home).join(".ferrum-nova").join(format!("{key}.sav")))
}

/// Tests legen ihre Stände in einen eigenen Ordner, nie zu den echten Spielständen
#[cfg(all(not(target_arch = "wasm32"), test))]
fn file(key: &str) -> Option<std::path::PathBuf> {
    Some(std::env::temp_dir().join(format!("ferrum-nova-test-{}", std::process::id())).join(format!("{key}.sav")))
}

fn store_get(key: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()?.local_storage().ok()??.get_item(key).ok()?
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::fs::read_to_string(file(key)?).ok()
    }
}

fn store_set(key: &str, value: &str) -> Result<(), String> {
    #[cfg(target_arch = "wasm32")]
    {
        let s = web_sys::window().and_then(|w| w.local_storage().ok().flatten()).ok_or("kein Speicher")?;
        s.set_item(key, value).map_err(|e| format!("{e:?}"))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let f = file(key).ok_or("kein Heimatordner")?;
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(f, value).map_err(|e| e.to_string())
    }
}

fn store_remove(key: &str) {
    #[cfg(target_arch = "wasm32")]
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = s.remove_item(key);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(f) = file(key) {
        let _ = std::fs::remove_file(f);
    }
}

fn read(key: &str) -> Option<SaveData> {
    decode(&unhex(&store_get(key)?)?)
}

/// Gültiger Spielstand, sonst die Sicherung
pub fn load() -> Option<SaveData> {
    read(KEY).or_else(|| read(BACKUP))
}

/// Schreibt den Stand; der bisherige gültige Stand wird zur Sicherung
pub fn store(d: &SaveData) -> Result<(), String> {
    if let Some(old) = store_get(KEY).filter(|s| unhex(s).and_then(|b| decode(&b)).is_some()) {
        let _ = store_set(BACKUP, &old);
    }
    store_set(KEY, &hex(&encode(d)))
}

pub fn delete() {
    store_remove(KEY);
    store_remove(BACKUP);
}

/// Adresse zum Fortsetzen: Größe und Schwierigkeit kommen aus dem Stand
pub fn continue_config(d: &SaveData) -> MatchConfig {
    MatchConfig { difficulty: d.difficulty, size: d.size, size_set: true, autostart: true, kolonie: true, laden: true, mission: 0, duell: None, aliens: d.aliens, welle: 0 }
}

// ---------------------------------------------------------------- Spiel

/// Gespeichert werden darf nur zwischen den Wellen
pub fn can_save(ai: &AiState, clock: f32) -> bool {
    ai.wave.is_none() && halkyon::begun(clock) == halkyon::finished(clock)
}

/// Pausemenü: Knopf „Speichern" gedrückt (frame.rs)
#[derive(Resource)]
pub struct SaveWanted;

/// Stand, der beim Start geladen wird (vor `world::setup_world` gelesen, das dann keine
/// Startarmeen baut)
#[derive(Resource)]
pub struct PendingLoad(pub SaveData);

/// Hinweiszeile im Pausemenü
#[derive(Component)]
pub struct SaveStatus;

/// Läuft vor `world::setup_world`: Stand lesen, wenn die Adresse `laden=1` verlangt
pub fn prepare_load(mut commands: Commands, cfg: Res<MatchConfig>) {
    if !(cfg.kolonie && cfg.laden) {
        return;
    }
    // Die Welt wird in der Kartengröße der Adresse gebaut; ein Stand anderer Größe passt nicht
    if let Some(d) = load().filter(|d| d.size.scale() == map_scale()) {
        commands.insert_resource(PendingLoad(d));
    }
}

/// Baut die gespeicherte Partie auf (nach `world::setup_world` und `colony::setup_colony`)
#[allow(clippy::too_many_arguments)]
pub fn apply_load(
    mut commands: Commands,
    pending: Option<Res<PendingLoad>>,
    kit: Res<ModelKit>,
    mut nodes: Query<(Entity, &Transform, &mut ResourceNode)>,
    fog: Option<ResMut<crate::fog::FogGrid>>,
    colony: Option<ResMut<Colony>>,
    mut stock: ResMut<Stock>,
    mut stats: ResMut<Stats>,
    mut ai: ResMut<AiState>,
    mut eclipse: ResMut<Eclipse>,
    research: Option<ResMut<Research>>,
) {
    let Some(p) = pending else { return };
    let d = &p.0;
    commands.remove_resource::<PendingLoad>();
    for (e, t, mut n) in &mut nodes {
        let here = t.translation;
        match d.nodes.iter().find(|(p, a)| *a > 0 && p.xz().distance(here.xz()) < 1.0) {
            Some((_, a)) => n.amount = (*a).min(n.max),
            // leergeräumte Felder gibt es im Spiel nicht mehr (units::harvest); als leere Hülle
            // sperrten sie weiter ihren Bauplatz
            None => commands.entity(e).try_despawn(),
        }
    }
    if let Some(mut f) = fog {
        f.restore(&d.explored);
    }
    for h in &d.hqs {
        let e = crate::world::spawn_hq(&mut commands, &kit, h.team, h.pos);
        commands.entity(e).insert((Health { hp: h.hp, max: 3000.0 }, Hq { queue: h.queue.clone(), progress: h.progress }));
    }
    // Nester mit frischen Wächtern; ein Stand von vor den Nestern bekommt die Anfangsnester
    if d.aliens {
        match &d.nests {
            Some(list) => {
                for (p, hp, level) in list {
                    crate::aliens::spawn_nest_with_guards(&mut commands, &kit, *p, *level, *hp);
                }
            }
            None => crate::aliens::spawn_nests(&mut commands, &kit, 1.0),
        }
    }
    for s in &d.structures {
        let e = match s.progress {
            None => spawn_finished_structure(&mut commands, &kit, s.team, s.kind, s.pos, Some(s.rot)),
            Some(p) => {
                let e = spawn_structure(&mut commands, &kit, s.team, s.kind, s.pos, Some(s.rot));
                commands.entity(e).insert(Construction { progress: p, dust: 0.0 });
                if s.keeps_hp {
                    commands.entity(e).insert(crate::construction::KeepsHp);
                }
                e
            }
        };
        commands.entity(e).insert(Health { hp: s.hp, max: s.kind.hp() });
    }
    for u in &d.units {
        let e = crate::world::spawn_unit(&mut commands, &kit, u.team, u.kind, u.pos);
        let ground = crate::terrain::on_ground(u.pos);
        let mut ec = commands.entity(e);
        ec.insert((Transform::from_translation(ground).with_rotation(Quat::from_rotation_y(u.yaw)), Heading(u.yaw)));
        ec.insert(Health { hp: u.hp, max: max_hp(u.kind) });
        if u.kind == UnitKind::Sammler {
            let kind = if u.plasma { ResKind::Plasma } else { ResKind::Ferrit };
            // mit Ladung fährt der Sammler erst zum Lager, sonst sucht er sich ein Feld
            let state = if u.cargo > 0 { HarvestState::Returning } else { HarvestState::Idle };
            ec.insert(Harvester { state, node: None, cargo: u.cargo, cargo_kind: kind, auto: false });
        }
    }
    stock.0 = d.stock;
    *stats = Stats {
        time: d.time,
        units_built: d.units_built,
        units_lost: d.units_lost,
        structures_built: d.structures_built,
        structures_lost: d.structures_lost,
        gathered: d.gathered,
        ..default()
    };
    if let Some(mut c) = colony {
        c.colonists = d.colonists;
        c.max_colonists = d.max_colonists;
        c.transmit = d.transmit;
        c.grow = d.grow;
        c.mood = d.mood;
        c.grief = d.grief;
        // schon bekannte Verluste nicht noch einmal betrauern
        c.losses_seen = d.structures_lost[PLAYER.0 as usize] * 3 + d.units_lost[PLAYER.0 as usize];
    }
    ai.elapsed = d.ai_elapsed;
    ai.build_cd = d.ai_build_cd;
    ai.scout_leg = d.scout_leg as usize;
    eclipse.clock = d.clock;
    eclipse.shade = halkyon::shade_at(d.clock);
    if let Some(mut r) = research {
        *r = Research { done: d.research_done.clone(), current: d.research_current };
    }
}

/// Volle Lebenspunkte je Einheit (wie in `world::spawn_unit`; ein Test hält beide gleich)
fn max_hp(kind: UnitKind) -> f32 {
    match kind {
        UnitKind::Sammler => 160.0,
        UnitKind::Pionier => 200.0,
        UnitKind::Panzer => 220.0,
        UnitKind::Werfer => 140.0,
        UnitKind::Spaeher => 110.0,
        UnitKind::Bollwerk => 520.0,
        UnitKind::Haubitze => 150.0,
        UnitKind::Schwaermer => 75.0,
        UnitKind::Graber => 260.0,
        UnitKind::Speier => 120.0,
        UnitKind::Koloss => 950.0,
    }
}

type SaveQueries<'w, 's> = (
    Query<'w, 's, (&'static Transform, &'static ResourceNode)>,
    Query<'w, 's, (&'static Transform, &'static Team, &'static Health, &'static Hq)>,
    Query<'w, 's, (&'static Transform, &'static Team, &'static Health, &'static Structure, Option<&'static Construction>, Has<crate::construction::KeepsHp>)>,
    Query<'w, 's, (&'static Transform, &'static Team, &'static Health, &'static Unit, &'static Heading, Option<&'static Harvester>)>,
    Query<'w, 's, (&'static Transform, &'static Health, &'static crate::aliens::Nest)>,
    Option<Res<'w, crate::fog::FogGrid>>,
);

/// Knöpfe: „Speichern" nur in der Kolonie, „Kolonie fortsetzen" nur mit gültigem Stand
pub fn setup_save_ui(
    cfg: Res<MatchConfig>,
    mut colony_only: Query<&mut Node, (With<crate::frame::ColonyOnly>, Without<crate::frame::ContinueOnly>)>,
    mut continue_only: Query<&mut Node, (With<crate::frame::ContinueOnly>, Without<crate::frame::ColonyOnly>)>,
    mut status: Query<&mut Text, With<SaveStatus>>,
) {
    let show = |on: bool| if on { Display::Flex } else { Display::None };
    for mut n in &mut colony_only {
        n.display = show(cfg.kolonie);
    }
    let saved = if cfg.duell.is_none() { load() } else { None };
    for mut n in &mut continue_only {
        n.display = show(saved.is_some());
    }
    if let Some(d) = saved.filter(|_| cfg.kolonie) {
        for mut t in &mut status {
            **t = format!("Letzter Stand: {} Wellen überstanden.", d.waves());
        }
    }
}

/// Hält den aktuellen Zustand fest
#[allow(clippy::too_many_arguments)]
fn snapshot(cfg: &MatchConfig, eclipse: &Eclipse, stock: &Stock, stats: &Stats, c: &Colony, ai: &AiState, q: &SaveQueries, research: Option<&Research>) -> SaveData {
    let alive = |h: &Health| h.hp > 0.0;
    SaveData {
        size: cfg.map_size(),
        difficulty: cfg.difficulty,
        clock: eclipse.clock,
        stock: stock.0,
        time: stats.time,
        units_built: stats.units_built,
        units_lost: stats.units_lost,
        structures_built: stats.structures_built,
        structures_lost: stats.structures_lost,
        gathered: stats.gathered,
        colonists: c.colonists,
        max_colonists: c.max_colonists,
        transmit: c.transmit,
        grow: c.grow,
        ai_elapsed: ai.elapsed,
        ai_build_cd: ai.build_cd,
        scout_leg: ai.scout_leg as u32,
        nodes: q.0.iter().map(|(t, n)| (t.translation, n.amount)).collect(),
        hqs: q
            .1
            .iter()
            .filter(|(_, _, h, _)| alive(h))
            .map(|(t, team, h, hq)| SavedHq { team: *team, pos: t.translation, hp: h.hp, queue: hq.queue.clone(), progress: hq.progress })
            .collect(),
        structures: q
            .2
            .iter()
            .filter(|(_, _, h, _, _, _)| alive(h))
            .map(|(t, team, h, s, c, keeps_hp)| SavedStructure { team: *team, kind: s.0, pos: t.translation, rot: t.rotation, hp: h.hp, progress: c.map(|c| c.progress), keeps_hp: keeps_hp && c.is_some() })
            .collect(),
        units: q
            .3
            .iter()
            // Aliens nicht: Wellen gibt es beim Speichern keine, Wächter entstehen beim Laden neu
            .filter(|(_, _, h, u, _, _)| alive(h) && !u.kind.is_alien())
            .map(|(t, team, h, u, head, harv)| SavedUnit {
                team: *team,
                kind: u.kind,
                pos: t.translation,
                yaw: head.0,
                hp: h.hp,
                cargo: harv.map_or(0, |h| h.cargo),
                plasma: harv.is_some_and(|h| h.cargo_kind == ResKind::Plasma),
            })
            .collect(),
        research_done: research.map(|r| r.done.clone()).unwrap_or_default(),
        research_current: research.and_then(|r| r.current),
        mood: c.mood,
        grief: c.grief,
        aliens: ai.aliens,
        nests: Some(q.4.iter().filter(|(_, h, _)| alive(h)).map(|(t, h, n)| (t.translation, h.hp, n.level)).collect()),
        explored: q.5.as_ref().map(|f| f.explored_cells().to_vec()).unwrap_or_default(),
    }
}

/// Speichert auf Wunsch (Pausemenü) und nach jeder überstandenen Finsternis; ein Sieg löscht
/// den Stand.
#[allow(clippy::too_many_arguments)]
pub fn save_game(
    mut commands: Commands,
    wanted: Option<Res<SaveWanted>>,
    cfg: Res<MatchConfig>,
    colony: Option<Res<Colony>>,
    (eclipse, ai, outcome, stock, stats): (Res<Eclipse>, Res<AiState>, Res<Outcome>, Res<Stock>, Res<Stats>),
    q: SaveQueries,
    research: Option<Res<Research>>,
    mut status: Query<&mut Text, With<SaveStatus>>,
    mut last_auto: Local<Option<u32>>,
    mut won: Local<bool>,
) {
    let manual = wanted.is_some();
    if manual {
        commands.remove_resource::<SaveWanted>();
    }
    let Some(c) = colony.filter(|c| c.active) else { return };
    // Wellentest (`?welle=N`): weder speichern noch automatisch sichern noch nach einem Sieg
    // löschen, die echten Spielstände bleiben unangetastet
    if cfg.welle > 0 {
        if manual {
            for mut t in &mut status {
                **t = "Im Wellentest wird nicht gespeichert, deine Spielstände bleiben unverändert.".to_string();
            }
        }
        return;
    }
    if *outcome == Outcome::Won {
        if !*won {
            *won = true;
            delete();
        }
        return;
    }
    if *outcome != Outcome::Running {
        return;
    }
    let done = halkyon::finished(eclipse.clock);
    // beim Start (auch nach dem Laden) nicht gleich speichern
    let last = *last_auto.get_or_insert(done);
    let ok = can_save(&ai, eclipse.clock);
    let auto = done > last && ok;
    if !manual && !auto {
        return;
    }
    let msg = if !ok {
        "Speichern geht nur zwischen den Wellen.".to_string()
    } else {
        match store(&snapshot(&cfg, &eclipse, &stock, &stats, &c, &ai, &q, research.as_deref())) {
            Ok(()) => {
                *last_auto = Some(done);
                format!("Gespeichert ({} von {} Wellen überstanden).{}", done.min(c.goal), c.goal, if auto { " Automatisch nach der Finsternis." } else { "" })
            }
            Err(e) => {
                warn!("Speichern fehlgeschlagen: {e}");
                *last_auto = Some(done);
                "Speichern fehlgeschlagen (Speicher des Browsers voll oder gesperrt).".to_string()
            }
        }
    };
    for mut t in &mut status {
        **t = msg.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SaveData {
        SaveData {
            size: MapSize::Gross,
            difficulty: Difficulty::Schwer,
            clock: 1234.5,
            stock: [[810, 220], [400, 90]],
            time: 1500.0,
            units_built: [12, 30],
            units_lost: [4, 28],
            structures_built: [20, 9],
            structures_lost: [1, 3],
            gathered: [[5000, 900], [3000, 400]],
            colonists: 37.0,
            max_colonists: 41.0,
            transmit: 0.25,
            grow: 3.5,
            ai_elapsed: 1490.0,
            ai_build_cd: 7.0,
            scout_leg: 5,
            nodes: vec![(Vec3::new(-28.0, 0.4, 50.0), 1200), (Vec3::ZERO, 0)],
            hqs: vec![
                SavedHq { team: PLAYER, pos: Vec3::new(-60.0, 0.0, 60.0), hp: 2500.0, queue: vec![UnitKind::Panzer, UnitKind::Sammler], progress: 3.0 },
                SavedHq { team: ENEMY, pos: Vec3::new(60.0, 0.0, -60.0), hp: 3000.0, queue: vec![], progress: 0.0 },
            ],
            structures: BUILDINGS
                .iter()
                .enumerate()
                .map(|(i, k)| SavedStructure {
                    team: if i % 2 == 0 { PLAYER } else { ENEMY },
                    kind: *k,
                    pos: Vec3::new(i as f32, 0.5, -(i as f32)),
                    rot: Quat::from_rotation_y(i as f32 * 0.3),
                    hp: 100.0 + i as f32,
                    progress: (i % 3 == 0).then_some(0.4),
                    keeps_hp: i % 6 == 0,
                })
                .collect(),
            units: UnitKind::SAVED
                .iter()
                .map(|k| SavedUnit { team: PLAYER, kind: *k, pos: Vec3::new(1.0, 2.0, 3.0), yaw: 0.7, hp: 80.0, cargo: 12, plasma: true })
                .collect(),
            research_done: vec![Tech::Solarzellen, Tech::Funkverstaerker],
            research_current: Some((Tech::Fertigbau, 0.5)),
            mood: 72.5,
            grief: 4.0,
            aliens: true,
            nests: Some(vec![(Vec3::new(60.0, 0.5, -60.0), 900.0, 1.5)]),
            // keine durch 8 teilbare Länge: auch die letzten Zellen müssen stimmen
            explored: (0..1003).map(|i| i % 3 == 0 || i > 990).collect(),
        }
    }

    /// Speichern im Pausemenü, Autosave nach einer Finsternis und Sieg nacheinander durchspielen;
    /// gibt die beiden Speicherplätze danach zurück
    fn play_saves(welle: u32) -> (Option<String>, Option<String>) {
        store_set(KEY, "echter-stand").unwrap();
        store_set(BACKUP, "echte-sicherung").unwrap();
        let mut app = App::new();
        app.insert_resource(MatchConfig { kolonie: true, aliens: true, welle, ..default() })
            .insert_resource(Colony::new(true))
            .insert_resource(Eclipse::default())
            .insert_resource(AiState::default())
            .insert_resource(Outcome::Running)
            .insert_resource(Stock([[500, 100], [0, 0]]))
            .insert_resource(Stats::default())
            .add_systems(Update, save_game);
        // Pausemenü: „Speichern"
        app.world_mut().insert_resource(SaveWanted);
        app.update();
        // Finsternis überstanden: Autosave
        app.world_mut().resource_mut::<Eclipse>().clock = halkyon::start_of(2) - 1.0;
        app.update();
        // Sieg: Stand löschen
        *app.world_mut().resource_mut::<Outcome>() = Outcome::Won;
        app.update();
        (store_get(KEY), store_get(BACKUP))
    }

    #[test]
    fn wave_test_leaves_save_slots_alone() {
        // Gegenprobe ohne Wellentest: Speichern belegt beide Plätze, der Sieg löscht sie
        assert_eq!(play_saves(0), (None, None), "normale Partie speichert und löscht nach dem Sieg");
        // Wellentest: beide Plätze unverändert
        assert_eq!(
            play_saves(4),
            (Some("echter-stand".to_string()), Some("echte-sicherung".to_string())),
            "Wellentest darf die echten Spielstände nicht anfassen"
        );
        delete();
    }

    /// Zustand der Welt wie beim Speichern festhalten
    fn grab(world: &mut World) -> SaveData {
        use bevy::ecs::system::RunSystemOnce;
        #[allow(clippy::too_many_arguments)]
        fn sys(cfg: Res<MatchConfig>, e: Res<Eclipse>, s: Res<Stock>, st: Res<Stats>, c: Res<Colony>, ai: Res<AiState>, q: SaveQueries, r: Option<Res<Research>>) -> SaveData {
            snapshot(&cfg, &e, &s, &st, &c, &ai, &q, r.as_deref())
        }
        world.run_system_once(sys).unwrap()
    }

    /// Leere Kolonie-Welt mit Rohstofffeldern
    fn colony_world() -> App {
        let mut app = App::new();
        let (mut meshes, mut mats) = (Assets::<Mesh>::default(), Assets::<StandardMaterial>::default());
        app.insert_resource(ModelKit::new(&mut meshes, &mut mats))
            .insert_resource(MatchConfig { kolonie: true, aliens: true, difficulty: Difficulty::Schwer, ..default() })
            .insert_resource(Eclipse::default())
            .insert_resource(Stock([[0, 0], [0, 0]]))
            .insert_resource(Stats::default())
            .insert_resource(Colony::new(true))
            .insert_resource(AiState { colony: true, aliens: true, ..default() })
            .insert_resource(Research::default());
        for (pos, kind, amount) in crate::terrain::fields() {
            app.world_mut().spawn((Transform::from_translation(crate::terrain::on_ground(pos)), ResourceNode { kind, amount, max: amount }));
        }
        app
    }

    /// Eine Partie mit allem, was es gibt, speichern, in eine leere Welt laden und wieder
    /// speichern: Es kommt dasselbe heraus
    #[test]
    fn saved_colony_loads_back_identically() {
        let mut a = colony_world();
        a.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
            let mut c = world.commands();
            let hq = crate::world::spawn_hq(&mut c, &kit, PLAYER, crate::components::player_hq());
            c.entity(hq).insert((Health { hp: 2100.0, max: 3000.0 }, Hq { queue: vec![UnitKind::Pionier, UnitKind::Sammler], progress: 4.5 }));
            for (i, k) in BUILDINGS.iter().enumerate() {
                let pos = Vec3::new(-30.0 + (i % 5) as f32 * 9.0, 0.0, 20.0 + (i / 5) as f32 * 9.0);
                let e = if i % 3 == 0 {
                    let e = spawn_structure(&mut c, &kit, PLAYER, *k, pos, Some(Quat::from_rotation_y(0.5)));
                    c.entity(e).insert(Construction { progress: 0.4, dust: 0.0 });
                    // versetzt: baut sich ohne Heilen wieder auf
                    if i % 2 == 0 {
                        c.entity(e).insert(crate::construction::KeepsHp);
                    }
                    e
                } else {
                    spawn_finished_structure(&mut c, &kit, PLAYER, *k, pos, Some(Quat::from_rotation_y(0.5)))
                };
                c.entity(e).insert(Health { hp: k.hp() * 0.6, max: k.hp() });
            }
            for (i, k) in UnitKind::SAVED.iter().filter(|k| !k.is_alien()).enumerate() {
                let e = crate::world::spawn_unit(&mut c, &kit, PLAYER, *k, Vec3::new(-10.0 + i as f32 * 3.0, 0.0, 40.0));
                c.entity(e).insert(Health { hp: 50.0 + i as f32, max: 999.0 });
                if *k == UnitKind::Sammler {
                    c.entity(e).insert(Harvester { state: HarvestState::Returning, node: None, cargo: 15, cargo_kind: ResKind::Plasma, auto: true });
                }
            }
            crate::aliens::spawn_nest(&mut c, &kit, Vec3::new(40.0, 0.0, -40.0), 1.75, 700.0);
        });
        a.world_mut().flush();
        {
            let w = a.world_mut();
            w.resource_mut::<Stock>().0 = [[1234, 321], [0, 0]];
            w.resource_mut::<Eclipse>().clock = 777.0;
            let mut q = w.query::<&mut ResourceNode>();
            for mut n in q.iter_mut(w) {
                n.amount /= 3;
            }
            *w.resource_mut::<Research>() = Research { done: vec![Tech::Laderaum], current: Some((Tech::Zielsysteme, 0.25)) };
        }
        let first = grab(a.world_mut());
        let bytes = encode(&first);
        let mut b = colony_world();
        b.insert_resource(PendingLoad(decode(&bytes).expect("lesbar")));
        {
            use bevy::ecs::system::RunSystemOnce;
            b.world_mut().run_system_once(apply_load).unwrap();
        }
        b.world_mut().flush();
        let second = grab(b.world_mut());
        // Vergleich unabhängig von der Reihenfolge der Abfragen
        let norm = |mut d: SaveData| {
            d.structures.iter_mut().for_each(|s| s.rot = Quat::IDENTITY);
            d.structures.sort_by(|x, y| x.pos.x.total_cmp(&y.pos.x).then(x.pos.z.total_cmp(&y.pos.z)));
            d.units.iter_mut().for_each(|u| u.pos = Vec3::new(u.pos.x, 0.0, u.pos.z));
            d.units.sort_by(|x, y| x.pos.x.total_cmp(&y.pos.x));
            d.nodes.sort_by(|x, y| x.0.x.total_cmp(&y.0.x).then(x.0.z.total_cmp(&y.0.z)));
            d
        };
        let (first, second) = (norm(first), norm(second));
        assert_eq!(first.units, second.units, "Einheiten");
        assert_eq!(first.structures, second.structures, "Gebäude");
        assert_eq!(first.hqs, second.hqs, "HQ");
        assert_eq!(first.nests, second.nests, "Nester");
        assert_eq!(first.nodes, second.nodes, "Felder");
        assert_eq!(first, second);
    }

    /// Geladene Einheiten bekommen dieselben vollen Lebenspunkte wie frisch gebaute
    #[test]
    fn loaded_units_have_the_same_max_hp_as_new_ones() {
        let mut app = colony_world();
        let spawned: Vec<(UnitKind, Entity)> = app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
            let mut c = world.commands();
            UnitKind::SAVED.iter().map(|k| (*k, crate::world::spawn_unit(&mut c, &kit, PLAYER, *k, Vec3::ZERO))).collect()
        });
        app.world_mut().flush();
        for (k, e) in spawned {
            assert_eq!(app.world().get::<Health>(e).unwrap().max, max_hp(k), "{k:?}");
        }
    }

    #[test]
    fn save_roundtrip_keeps_everything() {
        let d = sample();
        let back = decode(&unhex(&hex(&encode(&d))).unwrap()).expect("Stand lesbar");
        // Quaternionen werden beim Lesen normiert: auf Rundung vergleichen
        for (a, b) in d.structures.iter().zip(&back.structures) {
            assert!(a.rot.angle_between(b.rot) < 1e-4);
        }
        let strip = |mut d: SaveData| {
            d.structures.iter_mut().for_each(|s| s.rot = Quat::IDENTITY);
            d
        };
        assert_eq!(strip(back), strip(d));
    }

    #[test]
    fn version_1_saves_still_load_without_research() {
        // Version 1 = Stand ohne Forschungsteil: so schreiben, wie die alte Fassung es tat
        let mut d = sample();
        d.research_done.clear();
        d.research_current = None;
        (d.mood, d.grief) = (crate::colony::START_MOOD, 0.0);
        d.aliens = false;
        d.nests = None;
        d.explored.clear();
        d.structures.iter_mut().for_each(|s| s.keeps_hp = false);
        let mut b = encode_as(&d, 5);
        b.truncate(b.len() - 4 - 4 - 1 - 8 - 5); // Prüfsumme, Nester (4), Gegner (1), Zufriedenheit (8) und leeren Forschungsteil (5) weg
        b[4] = 1;
        let sum = checksum(&b);
        b.extend_from_slice(&sum.to_le_bytes());
        // Drehungen werden beim Lesen normiert: ohne sie vergleichen
        let strip = |mut d: SaveData| {
            d.structures.iter_mut().for_each(|s| s.rot = Quat::IDENTITY);
            d
        };
        assert_eq!(decode(&b).map(strip), Some(strip(d)));
    }

    /// Spielstände von vor dem erkundeten Gelände (Version 6) und von vor dem Versetzen-Merker
    /// (Version 5) laden weiter
    #[test]
    fn version_5_and_6_saves_still_load() {
        let strip = |mut d: SaveData| {
            d.structures.iter_mut().for_each(|s| s.rot = Quat::IDENTITY);
            d
        };
        let mut d = sample();
        d.explored.clear();
        assert_eq!(decode(&encode_as(&d, 6)).map(strip), Some(strip(d.clone())));
        d.structures.iter_mut().for_each(|s| s.keeps_hp = false);
        assert_eq!(decode(&encode_as(&d, 5)).map(strip), Some(strip(d)));
    }

    /// Ein leergeräumtes Feld bleibt nach dem Laden weg (sonst sperrt es seinen Bauplatz),
    /// erkundetes Gelände bleibt erkundet
    #[test]
    fn emptied_fields_and_explored_ground_survive_loading() {
        use bevy::ecs::system::RunSystemOnce;
        let hq = crate::components::player_hq();
        let far = Vec3::new(30.0, 0.0, -10.0);
        let mut a = colony_world();
        a.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
            crate::world::spawn_hq(&mut world.commands(), &kit, PLAYER, hq);
        });
        a.world_mut().flush();
        let mut fog = crate::fog::FogGrid::default();
        fog.reveal(far, 8.0);
        a.insert_resource(fog);
        let mut q = a.world_mut().query_filtered::<(Entity, &Transform), With<ResourceNode>>();
        let dist = |t: &Transform| t.translation.distance(hq);
        let (nearest, _) = q.iter(a.world()).min_by(|x, y| dist(x.1).total_cmp(&dist(y.1))).unwrap();
        a.world_mut().despawn(nearest);
        let mut stand = grab(a.world_mut());
        let left = stand.nodes.len();
        // Stände aus älteren Versionen enthalten solche Felder noch mit Menge 0
        let gone = crate::terrain::fields().map(|f| f.0).find(|p| !stand.nodes.iter().any(|(n, _)| n.xz().distance(p.xz()) < 1.0)).unwrap();
        for old_save in [false, true] {
            if old_save {
                stand.nodes.push((gone, 0));
            }
            let mut b = colony_world();
            b.init_resource::<crate::fog::FogGrid>();
            b.insert_resource(PendingLoad(decode(&encode(&stand)).expect("lesbar")));
            b.world_mut().run_system_once(apply_load).unwrap();
            b.world_mut().flush();
            let mut q = b.world_mut().query::<&ResourceNode>();
            assert_eq!(q.iter(b.world()).count(), left, "leeres Feld ist wieder da (alter Stand: {old_save})");
            assert!(q.iter(b.world()).all(|n| n.amount > 0));
            let fog = b.world().resource::<crate::fog::FogGrid>();
            assert!(fog.explored(far) && !fog.explored(-far), "erkundetes Gelände fehlt nach dem Laden");
        }
    }

    #[test]
    fn damaged_saves_are_rejected() {
        let b = encode(&sample());
        assert!(decode(&b).is_some());
        // ein verändertes Byte, abgeschnitten, leer, andere Version
        let mut bad = b.clone();
        bad[40] ^= 1;
        assert!(decode(&bad).is_none());
        assert!(decode(&b[..b.len() - 9]).is_none());
        assert!(decode(&[]).is_none());
        assert!(unhex("abc").is_none());
        let mut d = sample();
        d.hqs.retain(|h| h.team != PLAYER);
        assert!(decode(&encode(&d)).is_none(), "ohne eigenes HQ kein Stand");
    }

    #[test]
    fn saving_only_between_waves() {
        let mut ai = AiState::default();
        let day = halkyon::FIRST - 10.0;
        assert!(can_save(&ai, day));
        assert!(!can_save(&ai, halkyon::FIRST + 5.0), "nicht während der Finsternis");
        assert!(can_save(&ai, halkyon::FIRST + halkyon::LENGTH + 5.0));
        ai.wave = Some(crate::ai::Wave { members: vec![], phase: crate::ai::WavePhase::Gather, target: Vec3::ZERO, start_value: 0.0, timer: 0.0 });
        assert!(!can_save(&ai, day), "nicht während einer Welle");
    }

    #[test]
    fn continue_uses_size_and_difficulty_of_the_save() {
        let c = continue_config(&sample());
        assert_eq!((c.size, c.difficulty, c.kolonie, c.laden, c.autostart), (MapSize::Gross, Difficulty::Schwer, true, true, true));
    }
}
