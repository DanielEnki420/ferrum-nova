//! Ton: Waffen, Treffer, Explosionen, Meldungen und Musik.
//!
//! Alle Klänge sind synthetisch erzeugt (tools/make_sounds.py) und liegen als Ogg Vorbis in
//! assets/sounds. Lautstärke nach Entfernung zum Blickpunkt der Kamera; damit große Gefechte
//! nicht übersteuern, gibt es Mindestabstände und eine Obergrenze gleichzeitiger Stimmen.
//! Im Browser startet der Ton erst nach dem ersten Klick (Autoplay-Regel, siehe index.html).

use crate::components::*;
use crate::era::Era;
use crate::fx::FxEvent;
use crate::input::CamRig;
use bevy::audio::{AudioSink, AudioSinkPlayback, PlaybackMode, Volume};
use bevy::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sfx {
    ShotLight,
    ShotMedium,
    ShotHeavy,
    ShotArtillery,
    Rocket,
    ImpactGround,
    ImpactArmor,
    ExplosionSmall,
    ExplosionBig,
    BuildPlace,
    BuildDone,
    UnitReady,
    UiClick,
    Ack,
    Select,
    Denied,
    Alert,
    Victory,
    Defeat,
    /// Aliens: Biss, Säurespucke, Schlag, Tod (vorhandene Klänge, verfremdet über das Tempo)
    Bite,
    Spit,
    Smash,
    Squish,
}

impl Sfx {
    const ALL: [Sfx; 23] = [
        Sfx::ShotLight,
        Sfx::ShotMedium,
        Sfx::ShotHeavy,
        Sfx::ShotArtillery,
        Sfx::Rocket,
        Sfx::ImpactGround,
        Sfx::ImpactArmor,
        Sfx::ExplosionSmall,
        Sfx::ExplosionBig,
        Sfx::BuildPlace,
        Sfx::BuildDone,
        Sfx::UnitReady,
        Sfx::UiClick,
        Sfx::Ack,
        Sfx::Select,
        Sfx::Denied,
        Sfx::Alert,
        Sfx::Victory,
        Sfx::Defeat,
        Sfx::Bite,
        Sfx::Spit,
        Sfx::Smash,
        Sfx::Squish,
    ];

    fn file(self) -> &'static str {
        match self {
            Sfx::ShotLight => "shot_light",
            Sfx::ShotMedium => "shot_medium",
            Sfx::ShotHeavy => "shot_heavy",
            Sfx::ShotArtillery => "shot_artillery",
            Sfx::Rocket => "rocket_launch",
            Sfx::ImpactGround => "impact_ground",
            Sfx::ImpactArmor => "impact_armor",
            Sfx::ExplosionSmall => "explosion_small",
            Sfx::ExplosionBig => "explosion_big",
            Sfx::BuildPlace => "build_place",
            Sfx::BuildDone => "build_done",
            Sfx::UnitReady => "unit_ready",
            Sfx::UiClick => "ui_click",
            Sfx::Ack => "ack",
            Sfx::Select => "select",
            Sfx::Denied => "denied",
            Sfx::Alert => "alert",
            Sfx::Victory => "victory",
            Sfx::Defeat => "defeat",
            Sfx::Bite => "impact_armor",
            Sfx::Spit => "rocket_launch",
            Sfx::Smash => "explosion_small",
            Sfx::Squish => "impact_ground",
        }
    }

    /// Abspieltempo: höher klingt kleiner und schriller, tiefer schwerer
    fn pitch(self) -> f32 {
        match self {
            Sfx::Bite => 1.9,
            Sfx::Spit => 1.7,
            Sfx::Smash => 0.6,
            Sfx::Squish => 0.55,
            _ => 1.0,
        }
    }

    /// Grundlautstärke, Mindestabstand zwischen zwei Starts (s), höchstens gleichzeitig
    fn mix(self) -> (f32, f32, usize) {
        match self {
            Sfx::ShotLight => (0.35, 0.06, 4),
            Sfx::ShotMedium => (0.55, 0.05, 6),
            Sfx::ShotHeavy => (0.7, 0.08, 4),
            Sfx::ShotArtillery => (0.75, 0.15, 3),
            Sfx::Rocket => (0.5, 0.08, 5),
            Sfx::ImpactGround => (0.4, 0.05, 6),
            Sfx::ImpactArmor => (0.35, 0.05, 6),
            Sfx::ExplosionSmall => (0.75, 0.08, 5),
            Sfx::ExplosionBig => (1.0, 0.2, 3),
            Sfx::BuildPlace => (0.5, 0.1, 2),
            Sfx::BuildDone => (0.5, 0.3, 2),
            Sfx::UnitReady => (0.4, 0.25, 2),
            Sfx::UiClick => (0.35, 0.03, 3),
            Sfx::Ack => (0.4, 0.15, 2),
            Sfx::Select => (0.3, 0.08, 2),
            Sfx::Denied => (0.45, 0.3, 1),
            Sfx::Alert => (0.55, 1.0, 1),
            Sfx::Victory | Sfx::Defeat => (0.8, 1.0, 1),
            Sfx::Bite => (0.3, 0.06, 4),
            Sfx::Spit => (0.45, 0.08, 4),
            Sfx::Smash => (0.7, 0.12, 3),
            Sfx::Squish => (0.6, 0.06, 5),
        }
    }

    /// Spielgeräusche hängen vom Ort ab, Meldungen nicht
    fn positional(self) -> bool {
        (self as usize) <= Sfx::ExplosionBig as usize || matches!(self, Sfx::Bite | Sfx::Spit | Sfx::Smash | Sfx::Squish)
    }
}

/// Einen Klang abspielen; `pos` = Ort im Spiel (leiser mit Entfernung), sonst überall gleich laut
#[derive(Message, Clone, Copy)]
pub struct PlaySfx {
    pub sfx: Sfx,
    pub pos: Option<Vec3>,
}

impl PlaySfx {
    pub fn ui(sfx: Sfx) -> Self {
        Self { sfx, pos: None }
    }
}

/// Ton- und Musik-Einstellung des Spielers (bleibt im Browser gespeichert)
#[derive(Resource, Clone, Copy, PartialEq, Eq, Debug)]
pub struct SoundPrefs {
    pub sfx: bool,
    pub music: bool,
}

impl SoundPrefs {
    pub fn load() -> Self {
        let mut p = SoundPrefs { sfx: true, music: true };
        if let Some(v) = storage_get("ferrum-nova-sound") {
            p.sfx = !v.contains("sfx=0");
            p.music = !v.contains("music=0");
        }
        p
    }
    fn save(self) {
        storage_set("ferrum-nova-sound", &format!("sfx={}&music={}", self.sfx as u8, self.music as u8));
    }
}

/// localStorage, falls verfügbar (in eingebetteten Seiten kann der Zugriff verboten sein)
pub(crate) fn storage_get(_key: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()?.local_storage().ok()??.get_item(_key).ok()?
    }
    #[cfg(not(target_arch = "wasm32"))]
    None
}

pub(crate) fn storage_set(_key: &str, _value: &str) {
    #[cfg(target_arch = "wasm32")]
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = s.set_item(_key, _value);
    }
}

/// Klänge je Zeitalter (Jetzt, 2000, 1996). Ein Satz wird erst geladen, wenn sein Zeitalter
/// das erste Mal dran ist: Wer nie per Zeitsprung reist, lädt die anderen nicht herunter.
#[derive(Resource, Default)]
pub struct Sounds {
    banks: [Vec<Handle<AudioSource>>; 3],
    music: [Option<Handle<AudioSource>>; 3],
    /// Neue Versuche für fehlgeschlagene Dateien, je Datei gezählt
    retries: crate::splat::Retries,
}

fn era_slot(era: Era) -> usize {
    match era {
        Era::Now => 0,
        Era::Y2000 => 1,
        Era::Retro => 2,
    }
}

#[derive(Component)]
pub struct Voice(Sfx);

/// Musik eines Zeitalters; es spielt nur die des aktuellen
#[derive(Component)]
pub struct MusicTrack(Era);

const MUSIC_VOLUME: f32 = 0.32;

/// Klänge und Musik des aktuellen Zeitalters laden, sobald es das erste Mal dran ist
pub fn load_era_audio(mut commands: Commands, assets: Res<AssetServer>, prefs: Res<SoundPrefs>, era: Res<Era>, mut sounds: ResMut<Sounds>) {
    let slot = era_slot(*era);
    if !sounds.banks[slot].is_empty() {
        return;
    }
    let dir = ["", "y2000/", "retro/"][slot];
    sounds.banks[slot] = Sfx::ALL.iter().map(|s| assets.load(format!("sounds/{dir}{}.ogg", s.file()))).collect();
    let music = assets.load(format!("sounds/{dir}music.ogg"));
    sounds.music[slot] = Some(music.clone());
    commands.spawn((
        AudioPlayer::new(music),
        PlaybackSettings { mode: PlaybackMode::Loop, volume: Volume::Linear(MUSIC_VOLUME), paused: !prefs.music, ..default() },
        MusicTrack(*era),
    ));
}

/// Fehlgeschlagene Klänge und Musik neu anfordern wie die Geländetexturen: Ein Aussetzer im Netz
/// soll nicht für das ganze Spiel einen Klang kosten. Die Musik startet, sobald sie da ist.
pub fn retry_audio(server: Res<AssetServer>, time: Res<Time<Real>>, mut sounds: ResMut<Sounds>, mut failures: MessageReader<bevy::asset::AssetLoadFailedEvent<AudioSource>>) {
    for f in failures.read() {
        sounds.retries.settled(&f.path);
    }
    let Sounds { banks, music, retries } = &mut *sounds;
    let files = banks.iter().flatten().chain(music.iter().flatten());
    let (again, gone) = retries.step(&server, files, time.elapsed_secs());
    if again > 0 {
        warn!("Klänge: {again} Datei(en) nicht geladen, neuer Versuch");
    }
    if !gone.is_empty() {
        warn!("Klänge: {} Datei(en) fehlen, das Spiel läuft ohne sie", gone.len());
    }
}

/// Effekt-Ereignisse in Geräusche übersetzen
pub fn fx_sounds(mut fx: MessageReader<FxEvent>, mut out: MessageWriter<PlaySfx>) {
    for ev in fx.read() {
        let (sfx, pos) = match *ev {
            FxEvent::Muzzle { pos, caliber, .. } => (
                match caliber {
                    Caliber::Light => Sfx::ShotLight,
                    Caliber::Medium => Sfx::ShotMedium,
                    Caliber::Heavy => Sfx::ShotHeavy,
                    Caliber::Artillery => Sfx::ShotArtillery,
                    Caliber::Rocket => Sfx::Rocket,
                    Caliber::Acid => Sfx::Spit,
                    Caliber::Bite | Caliber::Smash => continue,
                },
                pos,
            ),
            FxEvent::Launch { pos, .. } => (Sfx::Rocket, pos),
            FxEvent::Impact { pos, caliber, surface } => (
                match (caliber, surface) {
                    (Caliber::Bite, _) => Sfx::Bite,
                    (Caliber::Smash, _) => Sfx::Smash,
                    (Caliber::Acid, _) => Sfx::Squish,
                    (Caliber::Artillery | Caliber::Rocket, _) => Sfx::ExplosionSmall,
                    (_, Surface::Armor) => Sfx::ImpactArmor,
                    _ => Sfx::ImpactGround,
                },
                pos,
            ),
            FxEvent::Death { pos, big, .. } => (if big { Sfx::ExplosionBig } else { Sfx::ExplosionSmall }, pos),
            FxEvent::Splat { pos, .. } => (Sfx::Squish, pos),
            _ => continue,
        };
        out.write(PlaySfx { sfx, pos: Some(pos) });
    }
}

/// Meldungen an den Spieler: Bau begonnen/fertig, Einheit bereit, Befehl bestätigt, Alarm, Spielende
pub fn game_sounds(
    mut out: MessageWriter<PlaySfx>,
    placed: Query<&Team, Added<Construction>>,
    mut finished: RemovedComponents<Construction>,
    buildings: Query<&Team, With<Building>>,
    new_units: Query<&Team, Added<Unit>>,
    markers: Query<(), Added<crate::orders::Marker>>,
    selected: Query<&Team, Added<Selected>>,
    alerts: Res<crate::orders::Alerts>,
    outcome: Res<Outcome>,
    mut state: Local<(bool, usize, Option<Outcome>)>,
) {
    let (started, pings, last_outcome) = &mut *state;
    if placed.iter().any(|t| *t == crate::net::me()) {
        out.write(PlaySfx::ui(Sfx::BuildPlace));
    }
    if finished.read().any(|e| buildings.get(e).is_ok_and(|t| *t == crate::net::me())) {
        out.write(PlaySfx::ui(Sfx::BuildDone));
    }
    // Die Startarmee meldet sich nicht
    if *started && new_units.iter().any(|t| *t == crate::net::me()) {
        out.write(PlaySfx::ui(Sfx::UnitReady));
    }
    *started = true;
    if !markers.is_empty() {
        out.write(PlaySfx::ui(Sfx::Ack));
    } else if selected.iter().any(|t| *t == crate::net::me()) {
        out.write(PlaySfx::ui(Sfx::Select));
    }
    if alerts.pings.len() > *pings {
        out.write(PlaySfx::ui(Sfx::Alert));
    }
    *pings = alerts.pings.len();
    if *last_outcome != Some(*outcome) {
        // Sieg oder Niederlage aus Sicht dieses Rechners (der Gast im Duell sieht es umgekehrt)
        match outcome.won_for(crate::net::me()) {
            Some(true) => {
                out.write(PlaySfx::ui(Sfx::Victory));
            }
            Some(false) => {
                out.write(PlaySfx::ui(Sfx::Defeat));
            }
            None => {}
        }
        *last_outcome = Some(*outcome);
    }
}

/// Klänge starten: Entfernung, Mindestabstand, Stimmenzahl
pub fn play_sounds(
    mut commands: Commands,
    mut requests: MessageReader<PlaySfx>,
    sounds: Res<Sounds>,
    prefs: Res<SoundPrefs>,
    rig: Res<CamRig>,
    time: Res<Time<Real>>,
    voices: Query<&Voice>,
    mut rng: ResMut<Rng>,
    era: Res<Era>,
    mut last: Local<Vec<f32>>,
    sources: Res<Assets<AudioSource>>,
) {
    let bank = &sounds.banks[era_slot(*era)];
    if bank.is_empty() {
        requests.clear();
        return;
    }
    if !prefs.sfx {
        requests.clear();
        return;
    }
    if last.is_empty() {
        last.resize(Sfx::ALL.len(), -10.0);
    }
    let now = time.elapsed_secs();
    let mut active = vec![0usize; Sfx::ALL.len()];
    for v in &voices {
        active[v.0 as usize] += 1;
    }
    let mut total: usize = active.iter().sum();
    for r in requests.read() {
        let i = r.sfx as usize;
        let (base, gap, max) = r.sfx.mix();
        // nur geladene Klänge: eine Stimme ohne Datei wartete und belegte ihren Platz (bei einem
        // Ladefehler für immer); ein Klang vor dem Laden fällt weg, statt verspätet zu kommen
        if now - last[i] < gap || active[i] >= max || total >= 24 || !sources.contains(&bank[i]) {
            continue;
        }
        let mut volume = base;
        if r.sfx.positional() {
            let Some(p) = r.pos else { continue };
            // Hörer schwebt über dem Blickpunkt; weiter herausgezoomt hört man alles etwas leiser
            let d = flat(p).distance(flat(rig.focus));
            let reach = 22.0 + rig.dist * 0.25;
            volume *= 1.0 / (1.0 + (d / reach).powi(2)) * (1.15 - rig.dist / 220.0);
            if volume < 0.03 {
                continue;
            }
        }
        last[i] = now;
        active[i] += 1;
        total += 1;
        let speed = r.sfx.pitch() * if r.sfx.positional() { rng.range(0.92, 1.08) } else { 1.0 };
        commands.spawn((
            AudioPlayer::new(bank[i].clone()),
            PlaybackSettings { mode: PlaybackMode::Despawn, volume: Volume::Linear(volume), speed, ..default() },
            Voice(r.sfx),
        ));
    }
}

/// Musik an/aus (und die des aktuellen Zeitalters) übernehmen und Einstellung speichern
pub fn apply_prefs(prefs: Res<SoundPrefs>, era: Res<Era>, music: Query<(&AudioSink, &MusicTrack)>, mut saved: Local<Option<SoundPrefs>>) {
    for (sink, track) in &music {
        let on = prefs.music && track.0 == *era;
        if on && sink.is_paused() {
            sink.play();
        } else if !on && !sink.is_paused() {
            sink.pause();
        }
    }
    if saved.is_some_and(|s| s != *prefs) {
        prefs.save();
    }
    *saved = Some(*prefs);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn era_sounds_load_only_when_needed() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::audio::AudioPlugin::default()))
            .insert_resource(SoundPrefs { sfx: true, music: false })
            .insert_resource(Era::Now)
            .init_resource::<Sounds>()
            .add_systems(Update, load_era_audio);
        app.update();
        app.update();
        let loaded = |app: &App| app.world().resource::<Sounds>().banks.iter().map(|b| !b.is_empty()).collect::<Vec<_>>();
        assert_eq!(loaded(&app), [true, false, false], "zu Beginn nur die Klänge von heute");
        let tracks = |app: &mut App| app.world_mut().query::<&MusicTrack>().iter(app.world()).count();
        assert_eq!(tracks(&mut app), 1);
        *app.world_mut().resource_mut::<Era>() = Era::Retro;
        app.update();
        *app.world_mut().resource_mut::<Era>() = Era::Now;
        app.update();
        assert_eq!(loaded(&app), [true, false, true], "1996 erst nach dem Zeitsprung");
        assert_eq!(tracks(&mut app), 2, "jede Musik nur einmal");
    }

    /// Bleiben die Dateien weg, gibt das Spiel nach allen Versuchen auf, statt ewig zu warten
    #[test]
    fn missing_sounds_give_up_after_all_retries() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin { file_path: "gibt-es-nicht".into(), ..default() }, bevy::audio::AudioPlugin::default()))
            .insert_resource(SoundPrefs { sfx: true, music: false })
            .insert_resource(Era::Now)
            .init_resource::<Sounds>()
            .add_systems(Update, (load_era_audio, retry_audio).chain());
        for _ in 0..3000 {
            app.update();
            if app.world().resource::<Sounds>().retries.gave_up() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("nicht aufgegeben");
    }

    /// Jede Datei hat ihr eigenes Budget an neuen Versuchen: Ist eine endgültig verloren, bekommt
    /// eine später ausfallende trotzdem ihre Versuche (Gegenprüfung F02)
    #[test]
    fn late_failed_sound_gets_its_own_retries() {
        let dir = std::env::temp_dir().join(format!("ferrum-late-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
            bevy::audio::AudioPlugin::default(),
        ))
        .init_resource::<Sounds>()
        .add_systems(Update, retry_audio);
        let server = app.world().resource::<AssetServer>().clone();
        let step = |app: &mut App| {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        // die erste Datei fehlt für immer: alle Versuche verbraucht
        let first: Handle<AudioSource> = server.load("first.ogg");
        app.world_mut().resource_mut::<Sounds>().banks[0].push(first.clone());
        // erst weiter, wenn die erste Datei ihr Budget verbraucht hat
        let spent = |app: &App| app.world().resource::<Sounds>().retries.gave_up();
        for _ in 0..1500 {
            if spent(&app) {
                break;
            }
            step(&mut app);
        }
        assert!(spent(&app), "erste Datei nicht aufgegeben");
        // eine zweite fällt später aus und ist beim nächsten Versuch da
        let second: Handle<AudioSource> = server.load("second.ogg");
        app.world_mut().resource_mut::<Sounds>().banks[0].push(second.clone());
        for _ in 0..500 {
            step(&mut app);
            if server.load_state(&second).is_failed() {
                break;
            }
        }
        assert!(server.load_state(&second).is_failed(), "zweiter Klang muss zunächst fehlen");
        std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/sounds/music.ogg"), dir.join("second.ogg")).unwrap();
        let mut loaded = false;
        for _ in 0..1500 {
            step(&mut app);
            if server.load_state(&second).is_loaded() {
                loaded = true;
                break;
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(loaded, "später ausgefallener Klang wird nicht neu angefordert");
    }

    /// Ein Klang, dessen Datei (noch) nicht geladen ist, belegt keinen der Stimmenplätze: Bevy würde
    /// mit ihm warten, und schlägt das Laden fehl, bliebe der Platz für immer belegt
    #[test]
    fn unloaded_sounds_take_no_voice() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::audio::AudioPlugin::default()))
            .add_message::<PlaySfx>()
            .insert_resource(SoundPrefs { sfx: true, music: false })
            .insert_resource(Era::Now)
            .insert_resource(crate::input::CamRig::default())
            .insert_resource(crate::components::Rng(7))
            .init_resource::<Sounds>()
            .add_systems(Update, play_sounds);
        let server = app.world().resource::<AssetServer>().clone();
        app.world_mut().resource_mut::<Sounds>().banks[0] = Sfx::ALL.iter().map(|_| server.load("sounds/gibt-es-nicht.ogg")).collect();
        for _ in 0..30 {
            app.world_mut().write_message(PlaySfx::ui(Sfx::UiClick));
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let voices = app.world_mut().query::<&Voice>().iter(app.world()).count();
        assert_eq!(voices, 0, "wartende Stimmen ohne Klang");
    }

    /// Fehlen die Klänge beim ersten Versuch (Netzaussetzer), werden sie neu angefordert und sind danach da
    #[test]
    fn failed_sounds_are_requested_again() {
        let dir = std::env::temp_dir().join(format!("ferrum-sounds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sounds")).unwrap();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
            bevy::audio::AudioPlugin::default(),
        ))
        .insert_resource(SoundPrefs { sfx: true, music: false })
        .insert_resource(Era::Now)
        .init_resource::<Sounds>()
        .add_systems(Update, (load_era_audio, retry_audio).chain());
        let server = app.world().resource::<AssetServer>().clone();
        let state = |app: &App| {
            let s = app.world().resource::<Sounds>();
            let all: Vec<_> = s.banks[0].iter().chain(s.music[0].iter()).collect();
            (all.iter().filter(|h| server.load_state(**h).is_failed()).count(), all.iter().filter(|h| server.load_state(**h).is_loaded()).count(), all.len())
        };
        let settle = |app: &mut App, done: &dyn Fn(&App) -> bool| {
            for _ in 0..2000 {
                app.update();
                if done(app) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            false
        };
        assert!(settle(&mut app, &|a| state(a).0 > 0), "ohne Dateien schlägt das Laden fehl");
        let src = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/sounds");
        for f in Sfx::ALL.iter().map(|s| format!("{}.ogg", s.file())).chain(["music.ogg".to_string()]) {
            std::fs::copy(format!("{src}/{f}"), dir.join("sounds").join(&f)).unwrap();
        }
        let ok = settle(&mut app, &|a| {
            let (_, loaded, all) = state(a);
            loaded == all
        });
        let (failed, loaded, all) = state(&app);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok, "nach dem Neuladen sind alle Klänge da: {loaded} von {all} geladen, {failed} fehlgeschlagen");
    }
}
