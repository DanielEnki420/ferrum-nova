//! Tests für das Duell: Befehle über den Lockstep, Determinismus zweier Simulationen.

use super::*;
use crate::ai::AiState;
use crate::fx::FxEvent;
use crate::models::ModelKit;
use crate::orders::{Alerts, MoveKind};
use crate::sim::{self, SimClock, SimHash, SimRules};
use crate::terrain::{self, fields};
use crate::units::Snapshot;
use bevy::ecs::system::RunSystemOnce;
use std::collections::VecDeque;

/// Kopflose Partie im Duell-Modus mit Startaufstellung wie im Spiel
fn duel_app() -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(SimRules { duel: true })
        .insert_resource(Rng(0x2545_F491_4F6C_DD1D))
        .insert_resource(Stock([[1500, 600], [1500, 600]]))
        .init_resource::<Outcome>()
        .init_resource::<Snapshot>()
        .init_resource::<AiState>()
        .init_resource::<crate::nav::NavGrid>()
        .init_resource::<crate::nav::PathQueue>()
        .init_resource::<Alerts>()
        .init_resource::<crate::halkyon::Eclipse>()
        .init_resource::<crate::frame::Stats>()
        .add_message::<crate::units::BuildRequest>()
        .add_message::<crate::construction::PlaceRequest>()
        .add_message::<FxEvent>()
        .add_message::<crate::audio::PlaySfx>();
    let mut meshes = Assets::<Mesh>::default();
    let mut mats = Assets::<StandardMaterial>::default();
    let kit = ModelKit::new(&mut meshes, &mut mats);
    sim::add_sim(&mut app);
    {
        let world = app.world_mut();
        let mut queue = bevy::ecs::world::CommandQueue::default();
        let mut c = Commands::new(&mut queue, world);
        for (pos, kind, amount) in fields() {
            c.spawn((Transform::from_translation(terrain::on_ground(pos)), Visibility::default(), ResourceNode { kind, amount, max: amount }));
        }
        crate::world::spawn_start_forces(&mut c, &kit, true);
        queue.apply(world);
    }
    app.insert_resource(kit);
    app
}

/// Befehle, die ein „Spieler“ abhängig vom Spielstand gibt (auf beiden Rechnern gleich berechnet)
fn script(world: &mut World, team: Team, tick: u32) -> Vec<Cmd> {
    let mut cmds = Vec::new();
    let mut q = world.query::<(&NetId, &Team, &Unit, Has<Weapon>)>();
    let mut own: Vec<(NetId, bool)> = q.iter(world).filter(|r| *r.1 == team).map(|r| (*r.0, r.3)).collect();
    own.sort();
    let armed: Vec<NetId> = own.iter().filter(|r| r.1).map(|r| r.0).collect();
    let target_hq = if team == PLAYER { enemy_hq() } else { player_hq() };
    let home = if team == PLAYER { player_hq() } else { enemy_hq() };
    let dir = if team == PLAYER { Vec3::new(1.0, 0.0, -1.0) } else { Vec3::new(-1.0, 0.0, 1.0) };
    if tick.is_multiple_of(25) {
        cmds.push(Cmd::Produce { kind: if tick.is_multiple_of(75) { UnitKind::Spaeher } else { UnitKind::Panzer } });
    }
    if tick == 30 {
        cmds.push(Cmd::Place { kind: BuildingKind::Geschuetzturm, pos: home + dir * 12.0 + Vec3::new(3.0, 0.0, 3.0), rot: None });
    }
    if tick == 45 {
        cmds.push(Cmd::Place { kind: BuildingKind::Raffinerie, pos: home + Vec3::new(dir.x * -2.0, 0.0, dir.z * 14.0), rot: None });
    }
    if tick == 60 && !armed.is_empty() {
        // Frontlinie quer zur Karte
        let mid = home + dir * 25.0;
        let side = Vec3::new(dir.z, 0.0, -dir.x) * 6.0;
        cmds.push(Cmd::Move { units: armed.clone(), target: mid, line: Some((mid - side, mid + side)), kind: MoveKind::Move, queue: false });
    }
    if tick >= 300 && tick.is_multiple_of(100) && !armed.is_empty() {
        cmds.push(Cmd::Move { units: armed.clone(), target: target_hq, line: None, kind: MoveKind::AttackMove, queue: false });
    }
    if tick == 500 && armed.len() > 2 {
        cmds.push(Cmd::Hold { units: armed[..1].to_vec() });
        cmds.push(Cmd::Stop { units: armed[1..2].to_vec() });
    }
    cmds
}

#[derive(Component)]
struct Noise;

/// Was auf einem echten Rechner nebenbei passiert und die Simulation nicht verändern darf:
/// Optik-Entities kommen und gehen (andere Entity-IDs), Auswahl und Nebel wechseln, Kinder werden
/// angehängt und fremde Komponenten wandern auf Sim-Entities (andere Tabellenreihenfolge).
fn noise(world: &mut World, step: u32) {
    for i in 0..(step % 7) {
        world.spawn((Transform::from_xyz(i as f32, 0.0, 0.0), Visibility::default()));
    }
    let mut junk = world.query_filtered::<Entity, (Without<NetId>, Without<Health>, Without<Projectile>, Without<ResourceNode>, Without<ChildOf>, Without<Children>, With<Visibility>)>();
    let doomed: Vec<Entity> = junk.iter(world).step_by(3).collect();
    for e in doomed {
        world.despawn(e);
    }
    let mut units = world.query_filtered::<(Entity, Has<Selected>, Has<Noise>), With<Unit>>();
    let list: Vec<_> = units.iter(world).collect();
    for (i, (e, sel, noisy)) in list.into_iter().enumerate() {
        if (i as u32 + step).is_multiple_of(3) {
            if sel {
                world.entity_mut(e).remove::<Selected>();
            } else {
                world.entity_mut(e).insert(Selected);
            }
        }
        if (i as u32 + step).is_multiple_of(5) {
            if noisy {
                world.entity_mut(e).remove::<Noise>();
            } else {
                world.entity_mut(e).insert((Noise, Fogged));
            }
        }
    }
    let mut buildings = world.query_filtered::<Entity, (With<Building>, Without<Noise>)>();
    if let Some(b) = buildings.iter(world).nth((step % 3) as usize) {
        world.entity_mut(b).insert(Noise).with_child(Transform::default());
    }
}

struct Peer {
    app: App,
    team: Team,
    ls: Lockstep,
    hashes: Vec<(u32, u64)>,
    /// Befehle, die noch auf einen freien Tick warten
    pending: Vec<Cmd>,
    /// Tick, für den die Eingaben schon erzeugt wurden
    scripted: Option<u32>,
}

impl Peer {
    fn new(team: Team) -> Self {
        Peer { app: duel_app(), team, ls: Lockstep::new(), hashes: Vec::new(), pending: Vec::new(), scripted: None }
    }
    fn tick(&self) -> u32 {
        self.app.world().resource::<SimClock>().tick
    }
    /// Einen Tick versuchen; Nachrichten an den Mitspieler landen in `out`
    fn try_tick(&mut self, out: &mut VecDeque<Vec<u8>>) -> bool {
        let t = self.tick();
        if self.scripted != Some(t) {
            self.scripted = Some(t);
            let cmds = script(self.app.world_mut(), self.team, t);
            self.pending.extend(cmds);
        }
        out.extend(self.ls.fill(self.team, t, &mut self.pending));
        let Some(cmds) = self.ls.take(t) else { return false };
        self.app.world_mut().resource_mut::<TickCmds>().0 = cmds;
        sim::run_tick(self.app.world_mut());
        if let Some((ht, h)) = self.app.world().resource::<SimHash>().latest
            && ht == t
        {
            self.hashes.push((ht, h));
            out.push_back(self.ls.own_hash(self.team, ht, h));
        }
        true
    }
}

/// Zwei Rechner, unterschiedlich schnell, einer mit Optik-Rauschen und verzögerter Leitung:
/// Am Ende stimmen alle Prüfsummen überein, und es wurde wirklich gekämpft.
#[test]
fn two_simulations_stay_in_sync_over_the_lockstep() {
    run_pair(false);
}

/// Wie oben, aber beide Seiten ändern ihre Eingabeverzögerung ständig und unabhängig
/// voneinander (2 bis 8 Ticks, wie bei schwankendem Ping): Die Spielstände bleiben gleich.
#[test]
fn changing_delays_keep_the_simulations_in_sync() {
    run_pair(true);
}

fn run_pair(vary: bool) {
    let mut a = Peer::new(PLAYER);
    let mut b = Peer::new(ENEMY);
    // Leitungen mit Verzögerung (Nachrichten bleiben in Reihenfolge, wie beim WebSocket)
    let (mut a_to_b, mut b_to_a): (VecDeque<(u32, Vec<u8>)>, VecDeque<(u32, Vec<u8>)>) = (VecDeque::new(), VecDeque::new());
    let end = 3000;
    let mut step = 0u32;
    let mut stalls = 0;
    while a.tick() < end || b.tick() < end {
        step += 1;
        if vary {
            a.ls.delay = MIN_DELAY + (step / 97) % (MAX_DELAY - MIN_DELAY + 1);
            b.ls.delay = MAX_DELAY - (step / 61) % (MAX_DELAY - MIN_DELAY + 1);
        }
        // A: ein Tick je Schritt, B: unregelmäßig (wie wechselnde Bildraten)
        let mut out = VecDeque::new();
        if a.tick() < end && !a.try_tick(&mut out) {
            stalls += 1;
        }
        a_to_b.extend(out.drain(..).map(|m| (step + 3, m)));
        let runs = match step % 4 {
            0 => 0,
            1 => 2,
            _ => 1,
        };
        for _ in 0..runs {
            if b.tick() < end && !b.try_tick(&mut out) {
                stalls += 1;
                break;
            }
        }
        b_to_a.extend(out.drain(..).map(|m| (step + 1, m)));
        noise(b.app.world_mut(), step);
        // ankommende Nachrichten
        while a_to_b.front().is_some_and(|(at, _)| *at <= step) {
            let (_, m) = a_to_b.pop_front().unwrap();
            assert_ne!(b.ls.receive(PLAYER, &m), Event::Bad);
        }
        while b_to_a.front().is_some_and(|(at, _)| *at <= step) {
            let (_, m) = b_to_a.pop_front().unwrap();
            assert_ne!(a.ls.receive(ENEMY, &m), Event::Bad);
        }
        assert!(step < end * 4, "Lockstep hängt fest");
    }
    assert!(stalls > 0, "die Verzögerung sollte Wartezeiten erzeugen");
    assert_eq!(a.ls.desync, None, "A meldet Desync");
    assert_eq!(b.ls.desync, None, "B meldet Desync");
    assert_eq!(a.hashes.len(), (end / sim::HASH_EVERY) as usize);
    assert_eq!(a.hashes, b.hashes, "Prüfsummen weichen ab");
    let (ha, hb) = (sim::state_hash(a.app.world_mut()), sim::state_hash(b.app.world_mut()));
    assert_eq!(ha, hb);
    // Es ist auch etwas passiert: Einheiten gebaut, Gebäude errichtet, Verluste
    let stats = a.app.world().resource::<crate::frame::Stats>();
    eprintln!("Statistik: {stats:?}");
    assert!(stats.units_built.iter().all(|n| *n > 3), "gebaut: {:?}", stats.units_built);
    assert!(stats.units_lost.iter().sum::<u32>() > 0, "keine Verluste: {:?}", stats.units_lost);
    assert!(stats.structures_built.iter().all(|n| *n >= 1), "Gebäude: {:?}", stats.structures_built);
}

/// Ohne Rauschen, aber mit Rauschen auf beiden Seiten verschieden: jede Störung allein ändert nichts
#[test]
fn noise_alone_does_not_change_the_outcome() {
    let run = |noisy: bool| -> u64 {
        let mut app = duel_app();
        for t in 0..1200u32 {
            let mut cmds: Vec<(Team, Cmd)> = Vec::new();
            for team in [PLAYER, ENEMY] {
                cmds.extend(script(app.world_mut(), team, t).into_iter().map(|c| (team, c)));
            }
            app.world_mut().resource_mut::<TickCmds>().0 = cmds;
            sim::run_tick(app.world_mut());
            if noisy {
                noise(app.world_mut(), t);
            }
        }
        sim::state_hash(app.world_mut())
    };
    assert_eq!(run(false), run(true));
}

/// Ein Tick läuft erst, wenn die Befehle beider Seiten da sind
#[test]
fn tick_waits_for_both_sides() {
    let mut a = Lockstep::new();
    let mut b = Lockstep::new();
    // die ersten DELAY Ticks sind vorbelegt
    for t in 0..DELAY {
        assert!(a.take(t).is_some());
    }
    let m = a.schedule(PLAYER, DELAY, vec![Cmd::Produce { kind: UnitKind::Panzer }]).unwrap();
    assert!(a.schedule(PLAYER, DELAY, vec![]).is_none(), "zweimal derselbe Tick");
    assert!(a.take(DELAY).is_none(), "Befehle des Mitspielers fehlen");
    let reply = b.schedule(ENEMY, DELAY, vec![Cmd::Surrender]).unwrap();
    assert_eq!(a.receive(ENEMY, &reply), Event::Nothing);
    assert_eq!(b.receive(PLAYER, &m), Event::Nothing);
    let got_a = a.take(DELAY).expect("vollständig");
    assert_eq!(got_a, vec![(PLAYER, Cmd::Produce { kind: UnitKind::Panzer }), (ENEMY, Cmd::Surrender)]);
    for t in 0..DELAY {
        b.take(t);
    }
    assert_eq!(b.take(DELAY).unwrap(), got_a, "beide sehen dieselbe Reihenfolge");
    assert_eq!(a.peer_tick, Some(DELAY));
    // Prüfsummen: gleich = kein Desync, verschieden = Desync
    let h = b.own_hash(ENEMY, 20, 7);
    a.receive(ENEMY, &h);
    a.own_hash(PLAYER, 20, 7);
    assert_eq!(a.desync, None);
    let h = b.own_hash(ENEMY, 40, 8);
    a.own_hash(PLAYER, 40, 9);
    a.receive(ENEMY, &h);
    assert_eq!(a.desync, Some(40));
    // Unsinn wird erkannt
    assert_eq!(a.receive(ENEMY, &[2, 1]), Event::Bad);
    assert_eq!(a.receive(ENEMY, &Lockstep::hello()), Event::Hello(BUILD_ID));
}

/// Handschlag über die Speicher-Leitung: Sitzplätze, Hallo, Start
#[test]
fn handshake_over_memory_link() {
    use link::{Link, MemLink};
    let (mut la, mut lb) = MemLink::pair();
    let mut na = Net::duel("raum".into(), "k".into());
    let mut nb = Net::duel("raum".into(), "k".into());
    for _ in 0..3 {
        for (net, l) in [(&mut na, &mut la), (&mut nb, &mut lb)] {
            let mut out = Vec::new();
            for inc in l.poll() {
                net.handle(inc, &mut out);
            }
            for m in out {
                l.send(m);
            }
        }
    }
    assert_eq!(na.status, Status::Running);
    assert_eq!(nb.status, Status::Running);
    // Mitspieler geht
    let mut out = Vec::new();
    na.handle(link::Incoming::Text("{\"t\":\"peer\",\"here\":false}".into()), &mut out);
    assert_eq!(na.status, Status::PeerLeft);
    nb.handle(link::Incoming::Text("{\"t\": \"full\"}".into()), &mut out);
    assert!(matches!(nb.status, Status::Failed(_)));
    set_me(PLAYER);
}

/// Die weiche Darstellung zwischen zwei Ticks stellt die Sim-Lage danach exakt wieder her
#[test]
fn interpolation_restores_sim_positions_exactly() {
    let mut app = duel_app();
    for t in 0..80 {
        let cmds = script(app.world_mut(), PLAYER, t).into_iter().map(|c| (PLAYER, c)).collect();
        app.world_mut().resource_mut::<TickCmds>().0 = cmds;
        sim::run_tick(app.world_mut());
    }
    let before = sim::state_hash(app.world_mut());
    app.world_mut().resource_mut::<SimClock>().alpha = 0.37;
    app.world_mut().run_system_once(sim::interp_apply).unwrap();
    let mut q = app.world_mut().query_filtered::<&Transform, With<Unit>>();
    let moved = q.iter(app.world()).count();
    assert!(moved > 0);
    app.world_mut().run_system_once(sim::interp_restore).unwrap();
    assert_eq!(sim::state_hash(app.world_mut()), before);
}

/// Verzögerung aus der Antwortzeit: kurzer Ping → wenig Puffer, langer Ping → mehr,
/// runter erst nach ruhigen 3 Sekunden, Ping-Nachrichten kommen zurück
#[test]
fn delay_follows_the_measured_ping() {
    let mut n = Net::duel("r".into(), "k".into());
    assert_eq!(n.wanted_delay(), DELAY, "ohne Messung bleibt es beim Start");
    for _ in 0..30 {
        n.note_rtt(0.030);
    }
    assert_eq!(n.wanted_delay(), MIN_DELAY, "30 ms Ping: 2 Ticks");
    n.status = Status::Running;
    n.now = 10.0;
    n.adapt_delay();
    assert_eq!(n.lockstep.delay, DELAY, "nicht sofort kleiner");
    n.now = 13.5;
    n.adapt_delay();
    assert_eq!(n.lockstep.delay, DELAY - 1, "nach 3 s einen Tick kleiner");
    for _ in 0..30 {
        n.note_rtt(0.400);
    }
    n.adapt_delay();
    assert!(n.lockstep.delay >= 6, "400 ms Ping: sofort mehr Puffer, war {}", n.lockstep.delay);
    // Ping → Pong
    let mut out = Vec::new();
    n.handle(link::Incoming::Binary(Lockstep::ping(1.25)), &mut out);
    assert_eq!(out, vec![Lockstep::pong(1.25)]);
    let mut m = Net::duel("r".into(), "k".into());
    m.now = 1.30;
    m.handle(link::Incoming::Binary(Lockstep::pong(1.25)), &mut out);
    assert!((m.rtt.unwrap() - 0.05).abs() < 1e-9);
}

/// Befehle für erledigte oder weit entfernte Ticks werden verworfen (kein Speicherüberlauf)
#[test]
fn ticks_outside_the_window_are_refused() {
    let mut a = Lockstep::new();
    let mut b = Lockstep::new();
    let far = b.schedule(ENEMY, 5000, vec![]).unwrap();
    assert_eq!(a.receive(ENEMY, &far), Event::Bad);
    let ok = b.schedule(ENEMY, DELAY, vec![]).unwrap();
    assert_eq!(a.receive(ENEMY, &ok), Event::Nothing);
    for t in 0..DELAY {
        assert!(a.take(t).is_some());
    }
    let old = b.schedule(ENEMY, 1, vec![Cmd::Surrender]);
    assert!(old.is_none() || a.receive(ENEMY, &old.unwrap()) == Event::Bad, "erledigter Tick");
    let mut w = Writer::default();
    w.u8(MSG_CMDS);
    w.u32(1);
    assert_eq!(a.receive(ENEMY, &w.0), Event::Bad);
}

/// Ein fertiges Gebäude direkt in die Partie setzen und seine NetId holen
fn build_here(app: &mut App, team: Team, kind: BuildingKind, pos: Vec3) -> (Entity, NetId) {
    let e = app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
        let mut queue = bevy::ecs::world::CommandQueue::default();
        let mut c = Commands::new(&mut queue, world);
        let e = crate::construction::spawn_finished_structure(&mut c, &kit, team, kind, pos, None);
        queue.apply(world);
        e
    });
    run(app, vec![]);
    let id = *app.world().get::<NetId>(e).expect("NetId");
    (e, id)
}

fn run(app: &mut App, cmds: Vec<(Team, Cmd)>) {
    app.world_mut().resource_mut::<TickCmds>().0 = cmds;
    sim::run_tick(app.world_mut());
}

fn structures_of(app: &mut App, kind: BuildingKind) -> Vec<(Vec3, Team, Option<f32>)> {
    let mut q = app.world_mut().query::<(&Transform, &Team, &Structure, Option<&crate::components::Construction>)>();
    q.iter(app.world()).filter(|r| r.2 .0 == kind).map(|r| (r.0.translation, *r.1, r.3.map(|c| c.progress))).collect()
}

/// Abriss: nur eigene Gebäude, halbe Kosten zurück, doppelte Befehle erstatten nicht doppelt,
/// das Hauptquartier lässt sich nicht abreißen
#[test]
fn demolish_refunds_half_once() {
    let mut app = duel_app();
    let pos = player_hq() + Vec3::new(12.0, 0.0, -2.0);
    let (_, tower) = build_here(&mut app, PLAYER, BuildingKind::Geschuetzturm, pos);
    let before = app.world().resource::<Stock>().0;
    // der Gegner darf fremde Gebäude nicht abreißen
    run(&mut app, vec![(ENEMY, Cmd::Demolish { building: tower })]);
    assert_eq!(structures_of(&mut app, BuildingKind::Geschuetzturm).len(), 1);
    run(&mut app, vec![(PLAYER, Cmd::Demolish { building: tower }), (PLAYER, Cmd::Demolish { building: tower })]);
    assert!(structures_of(&mut app, BuildingKind::Geschuetzturm).is_empty());
    let after = app.world().resource::<Stock>().0;
    let back = crate::construction::refund(BuildingKind::Geschuetzturm);
    assert_eq!(back, [60, 20]);
    assert_eq!(after[0][0], before[0][0] + back[0]);
    assert_eq!(after[0][1], before[0][1] + back[1]);
    assert_eq!(after[1], before[1]);
    // Hauptquartier bleibt stehen
    let mut q = app.world_mut().query_filtered::<(&NetId, &Team), With<Hq>>();
    let hq = *q.iter(app.world()).find(|r| *r.1 == PLAYER).expect("HQ").0;
    run(&mut app, vec![(PLAYER, Cmd::Demolish { building: hq })]);
    let mut q = app.world_mut().query_filtered::<&Team, With<Hq>>();
    assert!(q.iter(app.world()).any(|t| *t == PLAYER));
}

/// Die Prüfsumme erkennt auch abweichende Rohstoffmengen und eine anders gefüllte Bauschleife
/// gleicher Länge (Gegenprüfung F06)
#[test]
fn checksum_covers_node_amounts_and_queue_contents() {
    let mut app = duel_app();
    run(&mut app, vec![]);
    let before = sim::state_hash(app.world_mut());
    {
        let world = app.world_mut();
        let mut q = world.query_filtered::<&mut ResourceNode, With<NetId>>();
        let mut node = q.iter_mut(world).find(|n| n.amount > 0).expect("Rohstofffeld mit NetId");
        node.amount -= 1;
    }
    assert_ne!(sim::state_hash(app.world_mut()), before, "Rohstoffmenge fehlt in der Prüfsumme");

    let mut app = duel_app();
    run(&mut app, vec![]);
    let set_queue = |app: &mut App, kind: UnitKind| {
        let world = app.world_mut();
        let mut q = world.query::<(&mut Hq, &Team)>();
        let (mut hq, _) = q.iter_mut(world).find(|r| *r.1 == PLAYER).expect("HQ");
        hq.queue = vec![kind];
        sim::state_hash(world)
    };
    let a = set_queue(&mut app, UnitKind::Sammler);
    let b = set_queue(&mut app, UnitKind::Panzer);
    assert_ne!(a, b, "Inhalt der Bauschleife fehlt in der Prüfsumme");

    // der Versetzt-Marker einer Baustelle
    let mut app = duel_app();
    let pos = player_hq() + Vec3::new(12.0, 0.0, -2.0);
    run(&mut app, vec![(PLAYER, Cmd::Place { kind: BuildingKind::Geschuetzturm, pos, rot: None })]);
    let mut q = app.world_mut().query_filtered::<Entity, (With<Construction>, With<NetId>)>();
    let site = q.iter(app.world()).next().expect("Baustelle mit NetId");
    let plain = sim::state_hash(app.world_mut());
    app.world_mut().entity_mut(site).insert(crate::construction::KeepsHp);
    assert_ne!(sim::state_hash(app.world_mut()), plain, "Versetzt-Marker fehlt in der Prüfsumme");
}

/// Mauer und Tor im selben Tick an dieselbe Stelle: das Tor ersetzt auch die eben erst gesetzte
/// Mauer (sonst stehen beide übereinander und das Tor ist versperrt)
#[test]
fn gate_replaces_wall_placed_in_the_same_tick() {
    let mut app = duel_app();
    let pos = player_hq() + Vec3::new(12.0, 0.0, -2.0);
    run(
        &mut app,
        vec![
            (PLAYER, Cmd::Place { kind: BuildingKind::Mauer, pos, rot: None }),
            (PLAYER, Cmd::Place { kind: BuildingKind::Tor, pos, rot: None }),
        ],
    );
    assert_eq!(structures_of(&mut app, BuildingKind::Tor).len(), 1, "Tor wurde nicht gebaut");
    assert!(structures_of(&mut app, BuildingKind::Mauer).is_empty(), "Mauer unter dem Tor: {:?}", structures_of(&mut app, BuildingKind::Mauer));
}

/// Dasselbe beim Versetzen: Mauer und Tor im selben Tick an dieselbe neue Stelle
#[test]
fn gate_relocated_onto_a_wall_moved_in_the_same_tick_replaces_it() {
    let mut app = duel_app();
    let wall_at = player_hq() + Vec3::new(12.0, 0.0, -2.0);
    let gate_at = player_hq() + Vec3::new(-12.0, 0.0, -2.0);
    let to = player_hq() + Vec3::new(2.0, 0.0, -13.0);
    let (_, wall) = build_here(&mut app, PLAYER, BuildingKind::Mauer, wall_at);
    let (_, gate) = build_here(&mut app, PLAYER, BuildingKind::Tor, gate_at);
    run(
        &mut app,
        vec![
            (PLAYER, Cmd::Relocate { building: wall, pos: to, rot: None }),
            (PLAYER, Cmd::Relocate { building: gate, pos: to, rot: None }),
        ],
    );
    let gates = structures_of(&mut app, BuildingKind::Tor);
    assert!(gates.iter().any(|g| flat(g.0).distance(flat(to)) < 0.01), "Tor nicht versetzt: {gates:?}");
    let walls = structures_of(&mut app, BuildingKind::Mauer);
    assert!(!walls.iter().any(|w| flat(w.0).distance(flat(to)) < 3.6), "Mauer unter dem Tor: {walls:?}");
}

/// Abgebrochene Baustelle: alles zurück. Ein versetztes Gebäude war schon fertig und
/// gibt beim Abbruch des Wiederaufbaus nur die Hälfte (sonst wäre Versetzen + Abbrechen ein
/// voller Rückkauf).
#[test]
fn cancelled_sites_refund_in_full() {
    let mut app = duel_app();
    let kind = BuildingKind::Geschuetzturm;
    let pos = player_hq() + Vec3::new(12.0, 0.0, -2.0);
    let before = app.world().resource::<Stock>().0;
    run(&mut app, vec![(PLAYER, Cmd::Place { kind, pos, rot: None })]);
    run(&mut app, vec![]);
    let mut q = app.world_mut().query_filtered::<(&NetId, &Structure), With<Construction>>();
    let site = *q.iter(app.world()).find(|r| r.1.0 == kind).expect("Baustelle").0;
    assert_ne!(app.world().resource::<Stock>().0, before, "Bau kostet");
    run(&mut app, vec![(PLAYER, Cmd::Demolish { building: site })]);
    assert!(structures_of(&mut app, kind).is_empty());
    assert_eq!(app.world().resource::<Stock>().0, before, "abgebrochene Baustelle: volle Erstattung");

    // fertig gebaut, versetzt, Wiederaufbau abgebrochen: nur die Hälfte
    let (_, tower) = build_here(&mut app, PLAYER, kind, pos);
    let to = player_hq() + Vec3::new(2.0, 0.0, -13.0);
    run(&mut app, vec![(PLAYER, Cmd::Relocate { building: tower, pos: to, rot: None })]);
    run(&mut app, vec![]);
    let mut q = app.world_mut().query_filtered::<(&NetId, &Structure), With<Construction>>();
    let moved = *q.iter(app.world()).find(|r| r.1.0 == kind).expect("versetzt").0;
    let before = app.world().resource::<Stock>().0;
    run(&mut app, vec![(PLAYER, Cmd::Demolish { building: moved })]);
    let after = app.world().resource::<Stock>().0;
    let back = crate::construction::refund(kind);
    assert_eq!([after[0][0] - before[0][0], after[0][1] - before[0][1]], back, "versetztes Gebäude: halbe Erstattung");
}

/// Versetzen: kostenlos, das Gebäude baut sich am neuen Platz ab halber Bauzeit auf;
/// auf einen belegten Platz oder von fremder Hand geht es nicht
#[test]
fn relocate_moves_and_rebuilds() {
    let mut app = duel_app();
    let pos = player_hq() + Vec3::new(12.0, 0.0, -2.0);
    let (_, tower) = build_here(&mut app, PLAYER, BuildingKind::Geschuetzturm, pos);
    let before = app.world().resource::<Stock>().0;
    // auf das Hauptquartier: verweigert
    run(&mut app, vec![(PLAYER, Cmd::Relocate { building: tower, pos: player_hq(), rot: None })]);
    // vom Gegner: verweigert
    let to = player_hq() + Vec3::new(2.0, 0.0, -13.0);
    run(&mut app, vec![(ENEMY, Cmd::Relocate { building: tower, pos: to, rot: None })]);
    let towers = structures_of(&mut app, BuildingKind::Geschuetzturm);
    assert_eq!(towers.len(), 1);
    assert!(flat(towers[0].0).distance(flat(pos)) < 0.01);
    run(&mut app, vec![(PLAYER, Cmd::Relocate { building: tower, pos: to, rot: None })]);
    let towers = structures_of(&mut app, BuildingKind::Geschuetzturm);
    assert_eq!(towers.len(), 1, "{towers:?}");
    assert!(flat(towers[0].0).distance(flat(to)) < 0.01);
    assert!(towers[0].2.is_some_and(|p| (0.5..0.6).contains(&p)), "Baufortschritt {:?}", towers[0].2);
    assert_eq!(app.world().resource::<Stock>().0, before);
}

/// Versetzen spart keine Bauzeit: ein Gebäude, das erst begonnen ist, fängt am neuen Platz nicht
/// bei der Hälfte an
#[test]
fn relocating_an_unfinished_building_does_not_skip_construction() {
    let mut app = duel_app();
    let pos = player_hq() + Vec3::new(12.0, 0.0, -2.0);
    run(&mut app, vec![(PLAYER, Cmd::Place { kind: BuildingKind::Geschuetzturm, pos, rot: None })]);
    let towers = structures_of(&mut app, BuildingKind::Geschuetzturm);
    let started = towers.iter().find(|t| flat(t.0).distance(flat(pos)) < 0.01).and_then(|t| t.2).expect("im Bau");
    assert!(started < 0.1, "gerade erst begonnen: {started}");
    let mut q = app.world_mut().query::<(&NetId, &Transform, &Structure)>();
    let id = *q.iter(app.world()).find(|r| r.2.0 == BuildingKind::Geschuetzturm && flat(r.1.translation).distance(flat(pos)) < 0.01).expect("Turm").0;
    let to = player_hq() + Vec3::new(2.0, 0.0, -13.0);
    run(&mut app, vec![(PLAYER, Cmd::Relocate { building: id, pos: to, rot: None })]);
    let towers = structures_of(&mut app, BuildingKind::Geschuetzturm);
    let moved = towers.iter().find(|t| flat(t.0).distance(flat(to)) < 0.01).expect("versetzt");
    assert!(moved.2.is_some_and(|p| p < 0.1), "Baufortschritt nach dem Versetzen: {:?}", moved.2);
}

/// Versetzen ist keine Reparatur: ein beschädigtes Gebäude kommt mit seinen alten Lebenspunkten an
#[test]
fn relocating_does_not_heal() {
    let mut app = duel_app();
    let pos = player_hq() + Vec3::new(12.0, 0.0, -2.0);
    let (e, tower) = build_here(&mut app, PLAYER, BuildingKind::Geschuetzturm, pos);
    let max = app.world().get::<Health>(e).unwrap().max;
    app.world_mut().get_mut::<Health>(e).unwrap().hp = max * 0.1;
    let to = player_hq() + Vec3::new(2.0, 0.0, -13.0);
    run(&mut app, vec![(PLAYER, Cmd::Relocate { building: tower, pos: to, rot: None })]);
    // bis der Aufbau fertig ist
    for _ in 0..2000 {
        run(&mut app, vec![]);
    }
    let mut q = app.world_mut().query::<(&Transform, &Structure, &Health, Has<Construction>)>();
    let (_, _, h, building) = q.iter(app.world()).find(|r| r.1.0 == BuildingKind::Geschuetzturm && flat(r.0.translation).distance(flat(to)) < 0.01).expect("versetzt");
    assert!(!building, "Aufbau fertig");
    assert!((h.hp / max - 0.1).abs() < 1e-3, "Lebenspunkte nach dem Versetzen: {:.0} %", h.hp / max * 100.0);
}

/// Zwei gleich beschädigte Gebäude neben einem Pionier: Welches er repariert, hängt nicht davon ab,
/// in welcher Reihenfolge Bevy die Gebäude intern speichert (auf beiden Rechnern dasselbe)
#[test]
fn pioneer_picks_the_same_building_on_both_machines() {
    let repaired = |marked: bool| -> Vec<f32> {
        let mut app = duel_app();
        let base = player_hq() + Vec3::new(14.0, 0.0, -2.0);
        let (a, _) = build_here(&mut app, PLAYER, BuildingKind::Geschuetzturm, base);
        let (b, _) = build_here(&mut app, PLAYER, BuildingKind::Geschuetzturm, base + Vec3::new(0.0, 0.0, -7.0));
        for e in [a, b] {
            app.world_mut().get_mut::<Health>(e).unwrap().hp *= 0.5;
        }
        if marked {
            // nur die interne Speicherreihenfolge ändert sich, nicht die Simulation
            app.world_mut().entity_mut(a).insert(Noise);
        }
        app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
            let mut queue = bevy::ecs::world::CommandQueue::default();
            let mut c = Commands::new(&mut queue, world);
            crate::world::spawn_unit(&mut c, &kit, PLAYER, UnitKind::Pionier, base + Vec3::new(4.0, 0.0, -3.5));
            queue.apply(world);
        });
        // ein Tick: genau einer bekommt Lebenspunkte (danach wechselt der Pionier zum schwächeren)
        run(&mut app, vec![]);
        [a, b].iter().map(|e| app.world().get::<Health>(*e).unwrap().hp).collect()
    };
    let plain = repaired(false);
    assert!(plain[0] != plain[1], "genau einer wird repariert: {plain:?}");
    assert_eq!(plain, repaired(true));
}

/// Neue Mauerlinien rasten an Mauerenden ein: Ende eines Stücks liegt 1 m von der Mitte entlang der Linie
#[test]
fn wall_ends_lie_on_the_line() {
    let a = Vec3::new(0.0, 0.0, 0.0);
    let b = Vec3::new(0.0, 0.0, 6.0);
    let (segs, end) = crate::construction::wall_segments(a, b);
    let rot = crate::construction::along(b - a);
    let last = crate::construction::wall_ends(*segs.last().expect("Stück"), rot);
    assert!(last.iter().any(|p| p.distance(end) < 1e-4), "{last:?} vs {end}");
    let first = crate::construction::wall_ends(segs[0], rot);
    assert!(first.iter().any(|p| p.distance(a) < 1e-4));
}

/// Doppelklick auf ein Mauerstück wählt die verbundene Mauer: zwei Linien mit gemeinsamer Ecke
/// gehören zusammen, ein abseits stehendes Stück nicht
#[test]
fn connected_walls_follow_the_line_around_corners() {
    use crate::construction::{along, connected_walls, wall_segments};
    let mut pieces = Vec::new();
    let (a, b, c) = (Vec3::ZERO, Vec3::new(8.0, 0.0, 0.0), Vec3::new(8.0, 0.0, 6.0));
    for (from, to) in [(a, b), (b, c)] {
        let (segs, _) = wall_segments(from, to);
        pieces.extend(segs.into_iter().map(|s| (s, along(to - from))));
    }
    let line = pieces.len();
    pieces.push((Vec3::new(-10.0, 0.0, 5.0), Quat::IDENTITY));
    let mut found = connected_walls(0, &pieces);
    found.sort();
    assert_eq!(found, (0..line).collect::<Vec<_>>());
    assert_eq!(connected_walls(line, &pieces), vec![line]);
}

/// Kleiner Zufallsgenerator nur für die Chaos-Tests (unabhängig von der Simulation)
struct Chaos(u64);

impl Chaos {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn f32(&mut self) -> f32 {
        match self.below(12) {
            0 => f32::NAN,
            1 => f32::INFINITY,
            2 => f32::NEG_INFINITY,
            3 => 1e30,
            4 => -0.0,
            _ => (self.below(4000) as f32 - 2000.0) * 0.1,
        }
    }
    fn vec3(&mut self) -> Vec3 {
        if self.below(2) == 0 {
            // nahe einer Basis, damit auch gültige Bauplätze dabei sind
            let base = if self.below(2) == 0 { player_hq() } else { enemy_hq() };
            base + Vec3::new(self.below(50) as f32 - 25.0, 0.0, self.below(50) as f32 - 25.0)
        } else {
            Vec3::new(self.f32(), self.f32(), self.f32())
        }
    }
    fn rot(&mut self) -> Option<Quat> {
        match self.below(4) {
            0 => None,
            1 => Some(Quat::from_array([0.0; 4])),
            2 => Some(Quat::from_array([self.f32(), self.f32(), self.f32(), self.f32()])),
            _ => Some(Quat::from_rotation_y(self.below(628) as f32 * 0.01)),
        }
    }
    /// Meist eine echte NetId (eigene, fremde, Gebäude, Rohstoffe), manchmal eine erfundene
    fn id(&mut self, real: &[NetId]) -> NetId {
        if real.is_empty() || self.below(6) == 0 { NetId(self.next() as u32) } else { real[self.below(real.len())] }
    }
    fn ids(&mut self, real: &[NetId]) -> Vec<NetId> {
        (0..self.below(9)).map(|_| self.id(real)).collect()
    }
    fn cmd(&mut self, real: &[NetId]) -> Cmd {
        let kinds = [MoveKind::Move, MoveKind::AttackMove, MoveKind::Patrol];
        match self.below(13) {
            0 | 1 => Cmd::Move {
                units: self.ids(real),
                target: self.vec3(),
                line: if self.below(3) == 0 { Some((self.vec3(), self.vec3())) } else { None },
                kind: kinds[self.below(3)],
                queue: self.below(2) == 0,
            },
            2 => Cmd::Attack { units: self.ids(real), target: self.id(real), queue: self.below(3) == 0 },
            3 => Cmd::Harvest { units: self.ids(real), node: self.id(real), queue: self.below(3) == 0 },
            4 => Cmd::Stop { units: self.ids(real) },
            5 => Cmd::Hold { units: self.ids(real) },
            6 => Cmd::Rally { hq: self.id(real), pos: self.vec3(), node: if self.below(2) == 0 { Some(self.id(real)) } else { None } },
            7 | 8 => Cmd::Produce { kind: cmd::UNIT_KINDS[self.below(cmd::UNIT_KINDS.len())] },
            9 | 10 => Cmd::Place { kind: cmd::BUILDING_KINDS[self.below(cmd::BUILDING_KINDS.len())], pos: self.vec3(), rot: self.rot() },
            11 => Cmd::Demolish { building: self.id(real) },
            _ => Cmd::Relocate { building: self.id(real), pos: self.vec3(), rot: self.rot() },
        }
    }
}


/// Zufällige Bytes vom anderen Rechner: werden abgelehnt oder gelesen, aber nie zum Absturz
#[test]
fn random_bytes_never_crash_the_decoder() {
    let mut rng = Chaos(0x9E37_79B9_7F4A_7C15);
    let valid = cmd::encode(&(0..40).map(|_| rng.cmd(&[NetId(1), NetId(2)])).collect::<Vec<_>>());
    for _ in 0..20_000 {
        let mut data: Vec<u8> = if rng.below(2) == 0 {
            (0..rng.below(64)).map(|_| rng.next() as u8).collect()
        } else {
            // gültige Daten mit einzelnen kaputten Bytes und abgeschnitten
            let mut d = valid.clone();
            for _ in 0..1 + rng.below(4) {
                let i = rng.below(d.len());
                d[i] = rng.next() as u8;
            }
            d.truncate(rng.below(d.len() + 1));
            d
        };
        data.shrink_to_fit();
        let _ = cmd::decode(&data);
    }
}

/// Unsinnige Befehle beider Seiten (fremde und erfundene Ziele, NaN, unendliche Punkte, kaputte
/// Drehungen) bringen die Partie nicht zum Absturz, und beide Rechner bleiben gleich
#[test]
fn nonsense_commands_neither_crash_nor_desync() {
    let play = |seed: u64| -> (u64, usize, usize) {
        let mut app = duel_app();
        let mut rng = Chaos(seed);
        let count = |app: &mut App| {
            let mut u = app.world_mut().query::<&Unit>();
            let mut b = app.world_mut().query::<&Structure>();
            (u.iter(app.world()).count(), b.iter(app.world()).count())
        };
        let (units0, buildings0) = count(&mut app);
        let (mut units_max, mut buildings_max) = (units0, buildings0);
        for _ in 0..1500u32 {
            let mut q = app.world_mut().query::<&NetId>();
            let mut real: Vec<NetId> = q.iter(app.world()).copied().collect();
            real.sort();
            let mut cmds = Vec::new();
            for team in [PLAYER, ENEMY] {
                for _ in 0..rng.below(4) {
                    cmds.push((team, rng.cmd(&real)));
                }
            }
            app.world_mut().resource_mut::<TickCmds>().0 = cmds;
            sim::run_tick(app.world_mut());
            let (u, b) = count(&mut app);
            units_max = units_max.max(u);
            buildings_max = buildings_max.max(b);
        }
        (sim::state_hash(app.world_mut()), units_max - units0, buildings_max - buildings0)
    };
    for seed in [1, 0xDEAD_BEEF, 0x1234_5678_9ABC] {
        let (hash, units, buildings) = play(seed);
        assert_eq!(hash, play(seed).0, "Seed {seed:#x}: Simulationen laufen auseinander");
        // die Befehle wirken auch: es wird gebaut, produziert, gekämpft
        assert!(units > 0 && buildings > 0, "Seed {seed:#x}: Befehle ohne Wirkung (+{units} Einheiten, +{buildings} Gebäude)");
        println!("Seed {seed:#x}: bis zu +{units} Einheiten, +{buildings} Gebäude");
    }
}

/// Kopflose Einzelspieler-Partie mit dem echten Simulationsplan: Kolonie (gegen VAAR oder Aliens)
/// oder eine Kampagnen-Mission
fn solo_app(aliens: bool, mission: u8) -> App {
    use crate::frame::{Difficulty, MatchConfig};
    let mut app = duel_app();
    let colony = mission == 0;
    let cfg = MatchConfig { difficulty: Difficulty::Normal, kolonie: colony, aliens, mission, ..default() };
    app.insert_resource(SimRules { duel: false })
        .insert_resource(cfg)
        .init_resource::<crate::campaign::Unlocks>()
        .insert_resource(crate::halkyon::Eclipse::default());
    app.world_mut().run_system_once(crate::colony::setup_colony).unwrap();
    if colony {
        app.insert_resource(crate::research::Research::default());
        // Finsternis und Wellen bald, damit auch die Alien-Angriffe drankommen
        app.world_mut().resource_mut::<crate::halkyon::Eclipse>().clock = crate::halkyon::start_of(1) - 20.0;
    } else {
        app.world_mut().run_system_once(crate::campaign::setup_mission).unwrap();
    }
    {
        let mut ai = app.world_mut().resource_mut::<AiState>();
        ai.colony = colony;
        ai.aliens = aliens;
        ai.next_attack = 30.0;
        ai.pace = Difficulty::Normal.pace();
    }
    // ohne VAAR (Aliens): kein gegnerisches HQ und keine gegnerische Startarmee
    if aliens {
        let mut q = app.world_mut().query::<(Entity, &Team)>();
        let enemy: Vec<Entity> = q.iter(app.world()).filter(|r| *r.1 == ENEMY).map(|r| r.0).collect();
        for e in enemy {
            app.world_mut().despawn(e);
        }
    }
    app
}

/// Einzelspiel unter Beschuss: unsinnige und gültige Befehle des Spielers, Forschung, Gegner-KI,
/// Alien-Wellen, Kolonie und Kampagnen-Ziele laufen zusammen, ohne Absturz und ohne kaputte Zahlen
#[test]
fn solo_modes_survive_nonsense_commands() {
    let modes: [(bool, u8); 6] = [(false, 0), (true, 0), (false, 1), (false, 2), (false, 3), (false, 4)];
    for (i, (aliens, mission)) in modes.into_iter().enumerate() {
        let mut app = solo_app(aliens, mission);
        let mut rng = Chaos(0xC0FFEE + i as u64);
        let mut aliens_seen = 0;
        for _ in 0..3000u32 {
            let mut q = app.world_mut().query::<&NetId>();
            let mut real: Vec<NetId> = q.iter(app.world()).copied().collect();
            real.sort();
            let cmds: Vec<(Team, Cmd)> = (0..rng.below(4)).map(|_| (PLAYER, rng.cmd(&real))).collect();
            app.world_mut().resource_mut::<TickCmds>().0 = cmds;
            if rng.below(50) == 0 {
                let t = crate::research::Tech::ALL[rng.below(6)];
                app.world_mut().resource_scope(|world, mut stock: Mut<Stock>| {
                    if let Some(mut r) = world.get_resource_mut::<crate::research::Research>() {
                        crate::research::start(&mut r, &mut stock, t);
                    }
                });
            }
            sim::run_tick(app.world_mut());
            let mut q = app.world_mut().query::<&Unit>();
            aliens_seen = aliens_seen.max(q.iter(app.world()).filter(|u| u.kind.is_alien()).count());
            if *app.world().resource::<Outcome>() != Outcome::Running {
                break;
            }
        }
        if aliens {
            assert!(aliens_seen > 0, "Modus {i}: keine Alien-Welle gekommen");
        }
        // keine NaN-Positionen oder -Lebenspunkte, kein übergelaufener Vorrat
        let mut q = app.world_mut().query::<(&Transform, Option<&Health>)>();
        for (t, h) in q.iter(app.world()) {
            assert!(t.translation.is_finite(), "Modus {i}: Position {:?}", t.translation);
            assert!(h.is_none_or(|h| h.hp.is_finite() && h.max.is_finite()), "Modus {i}: Lebenspunkte");
        }
        let stock = app.world().resource::<Stock>().0;
        assert!(stock.iter().flatten().all(|v| *v < 1_000_000), "Modus {i}: Vorrat {stock:?}");
        let mut units = app.world_mut().query::<&Unit>();
        println!("Modus {i} (Aliens {aliens}, Mission {mission}): {} Einheiten, bis zu {aliens_seen} Aliens, Ausgang {:?}, Vorrat {stock:?}", units.iter(app.world()).count(), app.world().resource::<Outcome>());
    }
}

// ---------------------------------------------------------------- Verdachtspunkte aus der Codex-Gegenprüfung

/// Zweimal versetzt, das zweite Mal noch während des Wiederaufbaus: heilt trotzdem nicht
#[test]
fn relocating_twice_does_not_heal() {
    let mut app = duel_app();
    let kind = BuildingKind::Geschuetzturm;
    let a = player_hq() + Vec3::new(12.0, 0.0, -2.0);
    let b = player_hq() + Vec3::new(2.0, 0.0, -13.0);
    let (e, tower) = build_here(&mut app, PLAYER, kind, a);
    let max = app.world().get::<Health>(e).unwrap().max;
    app.world_mut().get_mut::<Health>(e).unwrap().hp = max * 0.1;
    run(&mut app, vec![(PLAYER, Cmd::Relocate { building: tower, pos: b, rot: None })]);
    for _ in 0..5 {
        run(&mut app, vec![]);
    }
    let mut q = app.world_mut().query::<(&NetId, &Transform, &Structure)>();
    let moved = *q.iter(app.world()).find(|r| r.2.0 == kind && flat(r.1.translation).distance(flat(b)) < 0.01).expect("versetzt").0;
    run(&mut app, vec![(PLAYER, Cmd::Relocate { building: moved, pos: a, rot: None })]);
    for _ in 0..2000 {
        run(&mut app, vec![]);
    }
    let mut q = app.world_mut().query::<(&Transform, &Structure, &Health, Has<Construction>)>();
    let (_, _, h, building) = q.iter(app.world()).find(|r| r.1.0 == kind && flat(r.0.translation).distance(flat(a)) < 0.01).expect("zurückversetzt");
    assert!(!building, "Aufbau fertig");
    assert!((h.hp / max - 0.1).abs() < 1e-3, "Lebenspunkte nach zweimal Versetzen: {:.0} %", h.hp / max * 100.0);
}

/// Zwei Gebäude im selben Tick auf denselben Platz versetzt: nur eines darf dort landen
#[test]
fn two_buildings_cannot_move_onto_the_same_spot() {
    let mut app = duel_app();
    let kind = BuildingKind::Geschuetzturm;
    let a = player_hq() + Vec3::new(12.0, 0.0, -2.0);
    let b = player_hq() + Vec3::new(2.0, 0.0, -13.0);
    let target = player_hq() + Vec3::new(9.0, 0.0, -12.0);
    let (_, first) = build_here(&mut app, PLAYER, kind, a);
    let (_, second) = build_here(&mut app, PLAYER, kind, b);
    let moves = [first, second].map(|id| (PLAYER, Cmd::Relocate { building: id, pos: target, rot: None }));
    run(&mut app, moves.to_vec());
    let there = structures_of(&mut app, kind).into_iter().filter(|s| flat(s.0).distance(flat(target)) < 0.01).count();
    assert_eq!(there, 1, "Gebäude am selben Platz: {:?}", structures_of(&mut app, kind));
}

/// Zwei im selben Tick gesetzte Baustellen: welche ein Gegner zuerst angreift, hängt nicht davon ab,
/// welche internen Nummern (Entity) Bevy gerade vergibt – die sind auf beiden Rechnern verschieden
#[test]
fn fresh_sites_get_the_same_net_ids_and_target_on_both_peers() {
    let outcome = |reverse: bool| -> (Vec<(i32, i32, u32)>, Vec3) {
        let mut app = duel_app();
        let a = player_hq() + Vec3::new(12.0, 0.0, -2.0);
        let b = a - Vec3::Z * 10.0;
        let world = app.world_mut();
        // freie Entity-Nummern in anderer Reihenfolge hinterlassen
        let mut spare: Vec<Entity> = (0..512).map(|_| world.spawn_empty().id()).collect();
        if reverse {
            spare.reverse();
        }
        for e in spare {
            world.despawn(e);
        }
        let mut units = world.query::<(Entity, &Team, &Unit, &mut Transform)>();
        let mut attacker = None;
        for (e, team, unit, mut t) in units.iter_mut(world) {
            if *team == PLAYER {
                t.translation.x += 50.0;
            } else if unit.kind == UnitKind::Panzer && attacker.is_none() {
                attacker = Some(e);
                t.translation = a.midpoint(b);
            }
        }
        let place = |pos| (PLAYER, Cmd::Place { kind: BuildingKind::Geschuetzturm, pos, rot: None });
        run(&mut app, vec![place(a), place(b)]);
        // schon nach dem ersten Tick haben beide Baustellen ihre NetId
        let mut q = app.world_mut().query::<(&NetId, &Transform, &Structure)>();
        let mut ids: Vec<(i32, i32, u32)> = q.iter(app.world()).filter(|r| r.2.0 == BuildingKind::Geschuetzturm).map(|r| (r.1.translation.x as i32, r.1.translation.z as i32, r.0.0)).collect();
        ids.sort();
        assert_eq!(ids.len(), 2, "nach dem ersten Tick: {ids:?}");
        run(&mut app, vec![]);
        let target = app.world().get::<AttackTarget>(attacker.unwrap()).map(|t| t.0);
        let at = target.map(|t| flat(app.world().get::<Transform>(t).unwrap().translation)).unwrap_or(Vec3::NAN);
        (ids, at)
    };
    let (ids_a, at_a) = outcome(false);
    let (ids_b, at_b) = outcome(true);
    let a = flat(player_hq() + Vec3::new(12.0, 0.0, -2.0));
    let b = a - Vec3::Z * 10.0;
    assert!(at_a.distance(a) < 0.01 || at_a.distance(b) < 0.01, "Ziel ist keine der Baustellen: {at_a}");
    assert_eq!(ids_a, ids_b, "Baustellen bekommen andere NetIds");
    assert!(at_a.distance(at_b) < 0.01, "anderes Ziel: {at_a} gegen {at_b}");
}

/// Ein einstürzendes Gebäude zählt nicht mehr zur Prüfsumme: Die Einsturzanimation läuft je Bild,
/// also auf beiden Rechnern verschieden schnell
#[test]
fn collapsing_buildings_do_not_enter_the_checksum() {
    let mut app = duel_app();
    let pos = player_hq() + Vec3::new(12.0, 0.0, -2.0);
    let (e, _) = build_here(&mut app, PLAYER, BuildingKind::Geschuetzturm, pos);
    app.world_mut().get_mut::<Health>(e).unwrap().hp = 0.0;
    run(&mut app, vec![]);
    assert!(app.world().get::<crate::fx::Collapse>(e).is_some(), "Einsturz begonnen");
    let before = crate::sim::state_hash(app.world_mut());
    // ein Bild Einsturzanimation auf nur einem Rechner
    app.world_mut().get_mut::<Transform>(e).unwrap().translation.y -= 0.3;
    assert_eq!(crate::sim::state_hash(app.world_mut()), before, "Einsturz verändert die Prüfsumme");
}

/// Ein Gebäude wird auf seine eigene Stelle versetzt, ein zweites im selben Tick ebenfalls dorthin:
/// nur eines darf dort stehen
#[test]
fn moving_onto_a_building_relocated_in_place_is_refused() {
    let mut app = duel_app();
    let kind = BuildingKind::Geschuetzturm;
    let a = player_hq() + Vec3::new(12.0, 0.0, -2.0);
    let b = player_hq() + Vec3::new(2.0, 0.0, -13.0);
    let (_, first) = build_here(&mut app, PLAYER, kind, a);
    let (_, second) = build_here(&mut app, PLAYER, kind, b);
    let moves = [first, second].map(|id| (PLAYER, Cmd::Relocate { building: id, pos: a, rot: None }));
    run(&mut app, moves.to_vec());
    let at_a = structures_of(&mut app, kind).into_iter().filter(|s| flat(s.0).distance(flat(a)) < 0.01).count();
    assert_eq!(at_a, 1, "Gebäude an derselben Stelle: {:?}", structures_of(&mut app, kind));
    // das erste wurde wirklich an Ort und Stelle versetzt (baut sich ohne Heilen neu auf),
    // das zweite steht unverändert
    let mut q = app.world_mut().query::<(&Transform, &Structure, Has<Construction>, Has<crate::construction::KeepsHp>)>();
    let rows: Vec<_> = q.iter(app.world()).filter(|r| r.1.0 == kind).map(|r| (flat(r.0.translation), r.2, r.3)).collect();
    assert!(rows.iter().any(|r| r.0.distance(flat(a)) < 0.01 && r.1 && r.2), "kein Wiederaufbau an Ort und Stelle: {rows:?}");
    assert!(rows.iter().any(|r| r.0.distance(flat(b)) < 0.01 && !r.1), "zweites Gebäude verändert: {rows:?}");
}
