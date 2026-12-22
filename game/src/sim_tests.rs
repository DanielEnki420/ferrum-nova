//! Simulationstests ohne Grafik: Spiellogik über simulierte Zeit laufen lassen
//! und prüfen, ob das Ergebnis stimmt.

use crate::ai::{enemy_ai, AiState};
use crate::components::*;
use crate::construction::{can_place, construct, place_buildings, PlaceRequest, Site};
use crate::fx::FxEvent;
use crate::models::ModelKit;
use crate::terrain::{self, fields};
use crate::units::{enqueue_builds, harvest, movement, separation, snapshot, BuildRequest, Snapshot};
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use std::time::Duration;

/// Minimal-App mit fester Schrittweite (0,1 s pro Update)
fn app() -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(100)))
        .insert_resource(Rng(0x2545_F491_4F6C_DD1D))
        .init_resource::<Outcome>()
        .init_resource::<Snapshot>()
        .init_resource::<AiState>()
        .add_message::<BuildRequest>()
        .add_message::<PlaceRequest>()
        .add_message::<FxEvent>();
    let mut meshes = Assets::<Mesh>::default();
    let mut mats = Assets::<StandardMaterial>::default();
    app.insert_resource(ModelKit::new(&mut meshes, &mut mats));
    app
}

fn spawn_hq(app: &mut App, team: Team, pos: Vec3) {
    app.world_mut().spawn((
        Transform::from_translation(terrain::on_ground(pos)),
        team,
        Health { hp: 3000.0, max: 3000.0 },
        Building { radius: 4.8 },
        Hq { queue: Vec::new(), progress: 0.0 },
        Depot,
    ));
}

fn spawn_fields(app: &mut App) {
    for (pos, kind, amount) in fields() {
        app.world_mut().spawn((Transform::from_translation(terrain::on_ground(pos)), ResourceNode { kind, amount, max: amount }));
    }
}

/// Ein Sammler mit voller Ladung fährt zur nahen Raffinerie statt zum weit entfernten HQ und lädt dort ab
#[test]
fn sammler_unloads_at_refinery() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    app.add_systems(Update, (snapshot, movement, harvest).chain());
    spawn_hq(&mut app, PLAYER, player_hq());
    spawn_fields(&mut app);

    // Raffinerie am Ferritfeld (-15, 15), gut 40 m vom HQ entfernt
    let refinery_pos = Vec3::new(-21.0, 0.0, 21.0);
    app.world_mut().spawn((
        Transform::from_translation(terrain::on_ground(refinery_pos)),
        PLAYER,
        Health { hp: 900.0, max: 900.0 },
        Building { radius: BuildingKind::Raffinerie.radius() },
        Structure(BuildingKind::Raffinerie),
        Depot,
    ));
    // gut 11 m vor der Raffinerie, außerhalb der Abladeschwelle
    let start = Vec3::new(-13.0, 0.0, 13.0);
    let sammler = app
        .world_mut()
        .spawn((
            Transform::from_translation(terrain::on_ground(start)),
            PLAYER,
            Health { hp: 160.0, max: 160.0 },
            Unit { kind: UnitKind::Sammler, speed: 7.0, radius: 1.3 },
            Heading(0.0),
            Harvester { state: HarvestState::Returning, node: None, cargo: HARVEST_LOAD, cargo_kind: ResKind::Ferrit, auto: false },
        ))
        .id();

    app.update();
    let target = app.world().get::<MoveTo>(sammler).expect("Sammler fährt los").0;
    assert!(
        flat(target).distance(flat(refinery_pos)) < 0.5,
        "Ziel sollte die Raffinerie sein, ist aber {target}"
    );

    // Höchstens 10 s Spielzeit bis zum Abladen
    for _ in 0..100 {
        app.update();
        if app.world().resource::<Stock>().0[0][0] > 0 {
            break;
        }
    }
    assert_eq!(app.world().resource::<Stock>().0[0][0], HARVEST_LOAD, "Ladung kam nicht an");
    let pos = app.world().get::<Transform>(sammler).unwrap().translation;
    assert!(flat(pos).distance(flat(refinery_pos)) < 8.0, "Sammler hat nicht an der Raffinerie abgeladen ({pos})");
}

/// Ein Sammler, der sein Feld selbst gewählt hat, entscheidet nach dem Abladen neu: Fehlt Ferrit,
/// wechselt er vom Plasma zum Ferrit. Ein befohlenes Feld behält er.
#[test]
fn sammler_switches_to_the_scarce_resource_after_unloading() {
    let run = |auto: bool| {
        let mut app = app();
        // reichlich Plasma, kein Ferrit: Ferrit ist der knappere Rohstoff
        app.insert_resource(Stock([[0, 900], [0, 0]]));
        app.add_systems(Update, harvest);
        spawn_hq(&mut app, PLAYER, player_hq());
        spawn_fields(&mut app);
        let plasma = {
            let mut q = app.world_mut().query::<(Entity, &ResourceNode)>();
            q.iter(app.world()).find(|(_, n)| n.kind == ResKind::Plasma).map(|(e, _)| e).unwrap()
        };
        let sammler = app
            .world_mut()
            .spawn((
                Transform::from_translation(terrain::on_ground(player_hq() + Vec3::new(4.0, 0.0, -4.0))),
                PLAYER,
                Harvester { state: HarvestState::Returning, node: Some(plasma), cargo: HARVEST_LOAD, cargo_kind: ResKind::Plasma, auto },
            ))
            .id();
        // abladen, dann neu wählen
        for _ in 0..3 {
            app.update();
        }
        let node = app.world().get::<Harvester>(sammler).unwrap().node.expect("hat ein Feld");
        app.world().get::<ResourceNode>(node).unwrap().kind
    };
    assert_eq!(run(true), ResKind::Ferrit, "selbst gewählt: wechselt zum knappen Ferrit");
    assert_eq!(run(false), ResKind::Plasma, "befohlen: bleibt am Plasma");
}

fn spawn_node(app: &mut App, pos: Vec3, kind: ResKind) -> Entity {
    app.world_mut().spawn((Transform::from_translation(terrain::on_ground(pos)), ResourceNode { kind, amount: 2000, max: 2000 })).id()
}

fn node_of(app: &App, e: Entity) -> Option<Entity> {
    app.world().get::<Harvester>(e).unwrap().node
}

/// Mehrere Sammler verteilen sich auf gleich gute Felder statt alle auf dasselbe
#[test]
fn sammler_spread_over_fields() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    app.add_systems(Update, harvest);
    spawn_hq(&mut app, PLAYER, player_hq());
    let a = spawn_node(&mut app, player_hq() + Vec3::new(20.0, 0.0, 0.0), ResKind::Ferrit);
    let b = spawn_node(&mut app, player_hq() + Vec3::new(0.0, 0.0, -20.0), ResKind::Ferrit);
    let crew: Vec<Entity> = (0..4).map(|i| unit(&mut app, PLAYER, UnitKind::Sammler, player_hq() + Vec3::new(i as f32, 0.0, 6.0), 1.0)).collect();
    app.update();
    let on = |n: Entity| crew.iter().filter(|e| node_of(&app, **e) == Some(n)).count();
    assert_eq!((on(a), on(b)), (2, 2), "Sammler nicht verteilt");
}

/// Leert ein Sammler ein Feld, während ein zweiter dort noch abbaut, sucht der zweite gleich ein
/// neues Feld, statt leer zur Abladestelle und zurück zu fahren
#[test]
fn sammler_without_cargo_does_not_drive_home_empty() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    app.add_systems(Update, harvest);
    spawn_hq(&mut app, PLAYER, player_hq());
    let spot = player_hq() + Vec3::new(20.0, 0.0, 0.0);
    let last = app.world_mut().spawn((Transform::from_translation(terrain::on_ground(spot)), ResourceNode { kind: ResKind::Ferrit, amount: HARVEST_LOAD, max: 2000 })).id();
    let next = spawn_node(&mut app, player_hq() + Vec3::new(0.0, 0.0, -20.0), ResKind::Ferrit);
    let crew: Vec<Entity> = (0..2).map(|i| unit(&mut app, PLAYER, UnitKind::Sammler, spot + Vec3::new(i as f32 * 2.0, 0.0, 2.0), 1.0)).collect();
    for e in &crew {
        let mut h = app.world_mut().get_mut::<Harvester>(*e).unwrap();
        h.node = Some(last);
        h.auto = true;
        h.state = HarvestState::Mining(HARVEST_TIME);
    }
    app.update();
    let h = |app: &App, e: Entity| {
        let h = app.world().get::<Harvester>(e).unwrap();
        (h.cargo, h.state)
    };
    let (full, empty): (Vec<Entity>, Vec<Entity>) = crew.iter().partition(|e| h(&app, **e).0 > 0);
    assert_eq!((full.len(), empty.len()), (1, 1), "genau einer bekommt den Rest");
    assert!(app.world().get_entity(last).is_err(), "leeres Feld verschwindet");
    assert!(!matches!(h(&app, empty[0]).1, HarvestState::Returning), "fährt leer zur Abladestelle");
    app.update();
    assert_eq!(node_of(&app, empty[0]), Some(next), "sucht kein neues Feld");
}

/// Bei gleich guten Feldern entscheidet die Lage, nicht die Reihenfolge, in der die Felder entstanden
/// sind (im Duell auf beiden Rechnern verschieden)
#[test]
fn field_choice_does_not_depend_on_spawn_order() {
    let pick = |reverse: bool| {
        let mut app = app();
        app.insert_resource(Stock([[0, 0], [0, 0]]));
        app.add_systems(Update, harvest);
        spawn_hq(&mut app, PLAYER, player_hq());
        let mut spots = vec![player_hq() + Vec3::new(20.0, 0.0, 0.0), player_hq() + Vec3::new(0.0, 0.0, -20.0)];
        if reverse {
            spots.reverse();
        }
        for p in spots {
            spawn_node(&mut app, p, ResKind::Ferrit);
        }
        let e = unit(&mut app, PLAYER, UnitKind::Sammler, player_hq() + Vec3::new(3.0, 0.0, -3.0), 1.0);
        app.update();
        let n = node_of(&app, e).expect("kein Feld");
        flat(pos_of(&app, n))
    };
    assert_eq!(pick(false), pick(true));
}

/// Das Feld zählt nach dem Weg zur nächsten Abladestelle: lieber das Feld an der Raffinerie als
/// das, das gerade am nächsten liegt, aber weit von jeder Abladestelle entfernt ist
#[test]
fn sammler_prefer_fields_near_a_depot() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    app.add_systems(Update, harvest);
    spawn_hq(&mut app, PLAYER, player_hq());
    let refinery = player_hq() + Vec3::new(60.0, 0.0, 0.0);
    app.world_mut().spawn((Transform::from_translation(refinery), PLAYER, Building { radius: 3.3 }, Depot));
    let at_refinery = spawn_node(&mut app, refinery + Vec3::new(0.0, 0.0, 7.0), ResKind::Ferrit);
    // 30 m vom Sammler, aber ebenso weit von HQ und Raffinerie
    let lonely = spawn_node(&mut app, player_hq() + Vec3::new(30.0, 0.0, -30.0), ResKind::Ferrit);
    let sammler = unit(&mut app, PLAYER, UnitKind::Sammler, player_hq() + Vec3::new(30.0, 0.0, 0.0), 1.0);
    app.update();
    assert_ne!(node_of(&app, sammler), Some(lonely), "nimmt das abgelegene Feld");
    assert_eq!(node_of(&app, sammler), Some(at_refinery));
}

/// Sammler brechen das Abbauen ab, wenn bewaffnete Gegner nahen, und meiden danach umkämpfte Felder
#[test]
fn sammler_flee_and_avoid_danger() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    app.add_systems(Update, harvest);
    spawn_hq(&mut app, PLAYER, player_hq());
    let near = spawn_node(&mut app, player_hq() + Vec3::new(18.0, 0.0, 0.0), ResKind::Ferrit);
    let far = spawn_node(&mut app, player_hq() + Vec3::new(0.0, 0.0, -35.0), ResKind::Ferrit);
    let sammler = unit(&mut app, PLAYER, UnitKind::Sammler, player_hq() + Vec3::new(16.0, 0.0, 0.0), 1.0);
    app.world_mut().get_mut::<Harvester>(sammler).unwrap().node = Some(near);
    app.world_mut().get_mut::<Harvester>(sammler).unwrap().state = HarvestState::Mining(0.5);
    let raider = unit(&mut app, ENEMY, UnitKind::Panzer, player_hq() + Vec3::new(24.0, 0.0, 0.0), 1.0);
    app.update();
    let h = app.world().get::<Harvester>(sammler).unwrap();
    assert_eq!((h.state, h.node), (HarvestState::Idle, None), "flieht nicht");
    let to = app.world().get::<MoveTo>(sammler).expect("fährt nicht weg").0;
    assert!(flat(to).distance(flat(player_hq())) < 1.0, "flieht nicht zum HQ");
    // an der Basis angekommen: das umkämpfte Feld meiden
    app.world_mut().entity_mut(sammler).remove::<MoveTo>();
    app.world_mut().get_mut::<Transform>(sammler).unwrap().translation = player_hq() + Vec3::new(5.0, 0.0, 5.0);
    app.update();
    assert_eq!(node_of(&app, sammler), Some(far), "fährt zurück ins Gefecht");
    // Gegner weg: wieder das nahe Feld
    app.world_mut().despawn(raider);
    app.world_mut().get_mut::<Harvester>(sammler).unwrap().state = HarvestState::Idle;
    app.update();
    assert_eq!(node_of(&app, sammler), Some(near));
}

/// Wird die Basis selbst angegriffen, fährt ein Sammler zu einem sicheren Feld davon, statt immer
/// wieder zur umkämpften Abladestelle zurück zu „fliehen“ und dort in der Schusslinie zu stehen
#[test]
fn sammler_leave_a_besieged_base_for_a_safe_field() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    app.add_systems(Update, harvest);
    spawn_hq(&mut app, PLAYER, player_hq());
    let safe = spawn_node(&mut app, player_hq() + Vec3::new(0.0, 0.0, -35.0), ResKind::Ferrit);
    let sammler = unit(&mut app, PLAYER, UnitKind::Sammler, player_hq() + Vec3::new(5.0, 0.0, 0.0), 1.0);
    let raider = unit(&mut app, ENEMY, UnitKind::Panzer, player_hq() + Vec3::new(14.0, 0.0, 0.0), 1.0);
    app.update();
    assert_eq!(node_of(&app, sammler), Some(safe), "wählt das sichere Feld nicht");
    for _ in 0..3 {
        app.update();
        let h = app.world().get::<Harvester>(sammler).unwrap();
        assert_eq!((h.state, h.node), (HarvestState::ToNode, Some(safe)), "kehrt zur belagerten Basis um");
    }
    // ist dagegen das Ziel umkämpft, kehrt er unterwegs um
    let field = pos_of(&app, safe);
    app.world_mut().get_mut::<Transform>(raider).unwrap().translation = field + Vec3::new(6.0, 0.0, 0.0);
    app.world_mut().get_mut::<Transform>(sammler).unwrap().translation = field + Vec3::new(-4.0, 0.0, 8.0);
    app.update();
    let h = app.world().get::<Harvester>(sammler).unwrap();
    assert_eq!((h.state, h.node), (HarvestState::Idle, None), "fährt ins Gefecht");
}

/// Eine Raffinerie im Bau nimmt noch nichts an: dann geht es zum HQ
#[test]
fn unfinished_refinery_is_ignored() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    app.add_systems(Update, harvest);
    spawn_hq(&mut app, PLAYER, player_hq());
    app.world_mut().spawn((
        Transform::from_translation(Vec3::new(-21.0, 0.0, 21.0)),
        PLAYER,
        Building { radius: 3.3 },
        Structure(BuildingKind::Raffinerie),
        Depot,
        Construction { progress: 0.5, dust: 0.0 },
    ));
    let sammler = app
        .world_mut()
        .spawn((
            Transform::from_translation(Vec3::new(-17.0, 0.0, 17.0)),
            PLAYER,
            Harvester { state: HarvestState::Returning, node: None, cargo: HARVEST_LOAD, cargo_kind: ResKind::Ferrit, auto: false },
        ))
        .id();
    app.update();
    let target = app.world().get::<MoveTo>(sammler).expect("Sammler fährt los").0;
    assert!(flat(target).distance(flat(player_hq())) < 0.5, "Ziel sollte das HQ sein, ist aber {target}");
}

/// Die Gegner-KI errichtet im Lauf von gut fünf Minuten Raffinerie, Geschütztürme, Fabrik und
/// einen gesicherten Außenposten an einem weiteren Feld, alles an gültigen Plätzen und fertig
#[test]
fn ai_builds_its_base() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [5000, 5000]]));
    app.add_systems(Update, (enemy_ai, enqueue_builds, place_buildings, construct).chain());
    spawn_hq(&mut app, ENEMY, enemy_hq());
    spawn_hq(&mut app, PLAYER, player_hq());
    spawn_fields(&mut app);

    for _ in 0..3200 {
        app.update();
    }

    let world = app.world_mut();
    let mut q = world.query::<(&Team, &Structure, &Transform, Option<&Construction>)>();
    let built: Vec<(BuildingKind, Vec3, bool)> = q
        .iter(world)
        .filter(|(t, ..)| **t == ENEMY)
        .map(|(_, s, t, c)| (s.0, t.translation, c.is_none()))
        .collect();
    let count = |k: BuildingKind| built.iter().filter(|b| b.0 == k).count();
    assert_eq!(count(BuildingKind::Raffinerie), 2, "Raffinerien: {built:?}");
    assert!(count(BuildingKind::Geschuetzturm) >= 2, "Geschütztürme: {built:?}");
    assert_eq!(count(BuildingKind::Fabrik), 1, "Fabrik: {built:?}");
    assert!(built.iter().all(|b| b.2), "nicht alles fertig: {built:?}");

    // Jedes Gebäude stünde auch ohne sich selbst gültig (Abstand, Reichweite, Boden)
    let mut sq = world.query::<(&Transform, &Building, &Team)>();
    let sites: Vec<(Vec3, Site)> = sq
        .iter(world)
        .map(|(t, b, team)| (t.translation, Site { pos: t.translation, radius: b.radius, team: *team, wall: false, gate: false, reach: false }))
        .collect();
    let nodes: Vec<Vec3> = fields().map(|f| f.0).collect();
    for (kind, pos, _) in &built {
        let others: Vec<Site> = sites.iter().filter(|(p, _)| p.distance(*pos) > 0.01).map(|(_, s)| *s).collect();
        assert!(can_place(*kind, *pos, ENEMY, &others, &nodes), "{kind:?} bei {pos} steht ungültig");
    }
    // Die Raffinerien liegen näher an einem Feld als das HQ
    let nearest = |p: Vec3| nodes.iter().map(|n| flat(*n).distance(flat(p))).fold(f32::MAX, f32::min);
    for r in built.iter().filter(|b| b.0 == BuildingKind::Raffinerie) {
        assert!(nearest(r.1) < nearest(enemy_hq()), "Raffinerie bei {} liegt nicht näher am Feld", r.1);
    }
    // Der Außenposten weit vor dem HQ hat einen Geschützturm in der Nähe
    let outpost = built.iter().find(|b| b.0 == BuildingKind::Raffinerie && b.1.distance(enemy_hq()) > 30.0).expect("kein Außenposten").1;
    assert!(
        built.iter().any(|b| b.0 == BuildingKind::Geschuetzturm && b.1.distance(outpost) < 14.0),
        "Außenposten ohne Geschützturm: {built:?}"
    );
}

/// Kampagne: Gesperrte Gebäude (Mission 1: keine Fabrik, keine Raketentürme) blockieren die
/// Bauplanung der KI nicht; sie baut trotzdem ihren Außenposten mit zweiter Raffinerie
#[test]
fn ai_skips_locked_buildings() {
    use crate::campaign::{Unlocks, MISSIONS};
    let m = &MISSIONS[0];
    assert!(!m.enemy_buildings.contains(&BuildingKind::Fabrik) && !m.enemy_buildings.contains(&BuildingKind::Raketenturm));
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [5000, 5000]]));
    app.insert_resource(Unlocks {
        units: [m.units.to_vec(), m.enemy_units.to_vec()],
        buildings: [m.buildings.to_vec(), m.enemy_buildings.to_vec()],
    });
    app.add_message::<crate::construction::RebuildRequest>();
    let tried = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = tried.clone();
    let watch = move |mut reqs: MessageReader<PlaceRequest>| {
        log.lock().unwrap().extend(reqs.read().filter(|r| r.team == ENEMY).map(|r| r.kind));
    };
    app.add_systems(Update, (enemy_ai, watch, enqueue_builds, place_buildings, construct).chain());
    spawn_hq(&mut app, ENEMY, enemy_hq());
    spawn_hq(&mut app, PLAYER, player_hq());
    spawn_fields(&mut app);

    for _ in 0..3200 {
        app.update();
    }

    let tried = tried.lock().unwrap().clone();
    assert!(tried.iter().all(|k| m.enemy_buildings.contains(k)), "versucht Gesperrtes: {tried:?}");
    let world = app.world_mut();
    let mut q = world.query::<(&Team, &Structure)>();
    let refineries = q.iter(world).filter(|(t, s)| **t == ENEMY && s.0 == BuildingKind::Raffinerie).count();
    assert_eq!(refineries, 2, "kein Außenposten, versucht: {tried:?}");
}

/// Ein zerstörtes HQ zählt sofort als verloren, das Modell stürzt danach ein
/// und hinterlässt einen Trümmerhaufen
#[test]
fn destroyed_building_collapses_into_rubble() {
    use crate::fx::{update_collapse, Collapse, FxKit, Wreck};
    use crate::units::{check_outcome, deaths};
    let mut app = app();
    let mut meshes = Assets::<Mesh>::default();
    let mut mats = Assets::<StandardMaterial>::default();
    let mut images = Assets::<Image>::default();
    app.insert_resource(FxKit::new(&mut meshes, &mut mats, &mut images));
    app.add_systems(Update, (deaths, check_outcome, update_collapse).chain());
    spawn_hq(&mut app, PLAYER, player_hq());
    spawn_hq(&mut app, ENEMY, enemy_hq());
    let mut q = app.world_mut().query::<(&Team, &mut Health)>();
    for (team, mut h) in q.iter_mut(app.world_mut()) {
        if *team == PLAYER {
            h.hp = 0.0;
        }
    }

    app.update();
    assert_eq!(*app.world().resource::<Outcome>(), Outcome::Lost, "HQ-Verlust nicht erkannt");
    let world = app.world_mut();
    assert_eq!(world.query::<&Collapse>().iter(world).count(), 1, "kein Einsturz gestartet");

    // Einsturz dauert knapp drei Sekunden; die Animation rechnet mit höchstens 0,05 s je Schritt
    for _ in 0..80 {
        app.update();
    }
    let world = app.world_mut();
    assert_eq!(world.query::<&Collapse>().iter(world).count(), 0, "Einsturz endet nicht");
    assert_eq!(world.query::<&Wreck>().iter(world).count(), 1, "kein Trümmerhaufen");
}

// ---------------------------------------------------------------- Gegner-KI

use crate::ai::{ai_tactics, choose_unit, AiRetreat, AiRole, Seen, WavePhase};
use crate::units::repair;

/// Einheit ohne Modell, nur mit den Spielkomponenten
fn unit(app: &mut App, team: Team, kind: UnitKind, pos: Vec3, hp_frac: f32) -> Entity {
    let (hp, speed, radius, range) = match kind {
        UnitKind::Sammler => (160.0, 7.0, 1.3, 0.0),
        UnitKind::Pionier => (200.0, 6.5, 1.3, 0.0),
        UnitKind::Panzer => (220.0, 6.0, 1.4, 11.0),
        UnitKind::Werfer => (140.0, 4.8, 1.3, 19.0),
        UnitKind::Spaeher => (110.0, 10.0, 1.3, 12.0),
        UnitKind::Bollwerk => (520.0, 4.0, 1.9, 13.0),
        UnitKind::Haubitze => (150.0, 4.2, 1.5, 27.0),
        UnitKind::Schwaermer => (75.0, 9.0, 0.9, 1.4),
        UnitKind::Graber => (260.0, 6.0, 1.1, 1.6),
        UnitKind::Speier => (120.0, 5.5, 1.2, 15.0),
        UnitKind::Koloss => (950.0, 3.6, 2.0, 2.2),
    };
    let mut e = app.world_mut().spawn((
        Transform::from_translation(terrain::on_ground(pos)),
        team,
        Health { hp: hp * hp_frac, max: hp },
        Unit { kind, speed, radius },
        Heading(0.0),
    ));
    if kind == UnitKind::Sammler {
        e.insert(Harvester { state: HarvestState::Idle, node: None, cargo: 0, cargo_kind: ResKind::Ferrit, auto: false });
    } else {
        e.insert(Weapon { range, damage: 10.0, cooldown: 1.0, timer: 0.0, projectile_speed: 30.0, rocket: false, splash: 0.0, arc: 0.0 });
    }
    e.id()
}

fn pos_of(app: &App, e: Entity) -> Vec3 {
    app.world().get::<Transform>(e).unwrap().translation
}

/// Konter: gegen Geschütztürme Artillerie, gegen viel Panzerung Raketen und schwere Panzer
#[test]
fn ai_counters_what_it_sees() {
    let none = [0.0f32; 6];
    let mut army = [0usize; 6];
    army[UnitKind::Panzer.idx()] = 3;
    army[UnitKind::Werfer.idx()] = 2;
    army[UnitKind::Spaeher.idx()] = 1;
    assert_eq!(choose_unit(&army, &none, 3, true), UnitKind::Haubitze, "Türme mit Fabrik");
    assert_eq!(choose_unit(&army, &none, 3, false), UnitKind::Werfer, "Türme ohne Fabrik");
    let mut armor = [0.0f32; 6];
    armor[UnitKind::Bollwerk.idx()] = 4.0;
    armor[UnitKind::Panzer.idx()] = 4.0;
    let pick = choose_unit(&army, &armor, 0, true);
    assert!(matches!(pick, UnitKind::Bollwerk | UnitKind::Werfer), "gegen Panzerung: {pick:?}");
    let mut arty = [0.0f32; 6];
    arty[UnitKind::Haubitze.idx()] = 5.0;
    let mut no_scouts = army;
    no_scouts[UnitKind::Spaeher.idx()] = 0;
    assert_eq!(choose_unit(&no_scouts, &arty, 0, false), UnitKind::Spaeher, "gegen Artillerie");
}

/// Viele Sammler auf einem Feld: wer nicht nah genug herankommt, weil andere davor stehen,
/// baut trotzdem ab, statt für immer vor dem Feld zu warten
#[test]
fn crowded_field_does_not_stall_harvesters() {
    let mut app = nav_app();
    app.add_systems(Update, harvest.after(separation));
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    spawn_hq(&mut app, PLAYER, Vec3::new(-20.0, 0.0, 0.0));
    let field = Vec3::new(10.0, 0.0, 0.0);
    let node = app
        .world_mut()
        .spawn((Transform::from_translation(terrain::on_ground(field)), ResourceNode { kind: ResKind::Ferrit, amount: 100_000, max: 100_000 }))
        .id();
    let crew: Vec<Entity> = (0..12)
        .map(|i| {
            let e = unit(&mut app, PLAYER, UnitKind::Sammler, Vec3::new(-8.0, 0.0, i as f32 * 3.0 - 16.5), 1.0);
            let mut h = app.world_mut().get_mut::<Harvester>(e).unwrap();
            h.node = Some(node);
            h.state = HarvestState::ToNode;
            e
        })
        .collect();
    let mut loaded = vec![false; crew.len()];
    for _ in 0..900 {
        app.update();
        for (i, e) in crew.iter().enumerate() {
            let h = app.world().get::<Harvester>(*e).unwrap();
            if h.cargo > 0 || matches!(h.state, HarvestState::Mining(_)) {
                loaded[i] = true;
            }
        }
    }
    let stuck: Vec<String> = crew
        .iter()
        .zip(&loaded)
        .filter(|(_, l)| !**l)
        .map(|(e, _)| format!("{:.1} m vor dem Feld", flat(pos_of(&app, *e)).distance(field)))
        .collect();
    assert!(stuck.is_empty(), "Sammler kommen nie zum Abbauen: {stuck:?}");
}

/// Jedes Feld der Karte ist nah genug anfahrbar, dass ein Sammler dort abbauen kann
#[test]
fn every_field_can_be_mined() {
    // nur die kleine Karte: der Kartenmaßstab gilt für alle parallel laufenden Tests
    // (mittel und groß einzeln geprüft, ebenfalls frei)
    {
        let scale = 1.0;
        let mut app = nav_app();
        app.add_systems(Update, harvest.after(separation));
        app.insert_resource(Stock([[0, 0], [0, 0]]));
        spawn_hq(&mut app, PLAYER, player_hq());
        spawn_hq(&mut app, ENEMY, enemy_hq());
        let mut crew = Vec::new();
        for (i, (pos, kind, _)) in fields().enumerate() {
            let node = app
                .world_mut()
                .spawn((Transform::from_translation(terrain::on_ground(pos)), ResourceNode { kind, amount: 100_000, max: 100_000 }))
                .id();
            // vom näheren HQ aus losfahren, nebeneinander aufgereiht
            let (team, hq) = if pos.distance(player_hq()) < pos.distance(enemy_hq()) { (PLAYER, player_hq()) } else { (ENEMY, enemy_hq()) };
            let start = hq + (pos - hq).normalize() * 9.0 + Vec3::new(0.0, 0.0, (i % 3) as f32 * 0.5);
            let e = unit(&mut app, team, UnitKind::Sammler, start, 1.0);
            let mut h = app.world_mut().get_mut::<Harvester>(e).unwrap();
            h.node = Some(node);
            h.state = HarvestState::ToNode;
            crew.push((e, pos, false));
        }
        for _ in 0..(1500.0 * scale) as usize {
            app.update();
            for (e, _, ok) in &mut crew {
                let h = app.world().get::<Harvester>(*e).unwrap();
                *ok |= h.cargo > 0 || matches!(h.state, HarvestState::Mining(_));
            }
        }
        let stuck: Vec<String> = crew
            .iter()
            .filter(|c| !c.2)
            .map(|(e, f, _)| format!("Feld {f}: Sammler {:.1} m davor", flat(pos_of(&app, *e)).distance(flat(*f))))
            .collect();
        assert!(stuck.is_empty(), "Karte x{scale}: {stuck:?}");
    }
}

/// Sammler fliehen vor bewaffneten Gegnern zur Abladestelle
#[test]
fn harvester_flees_from_attackers() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    app.add_systems(Update, (snapshot, enemy_ai, movement).chain());
    spawn_hq(&mut app, ENEMY, enemy_hq());
    let field = Vec3::new(28.0, 0.0, -50.0);
    let sammler = unit(&mut app, ENEMY, UnitKind::Sammler, field + Vec3::new(2.0, 0.0, 0.0), 1.0);
    let raider = unit(&mut app, PLAYER, UnitKind::Panzer, field + Vec3::new(-6.0, 0.0, 0.0), 1.0);
    app.update();
    let target = app.world().get::<MoveTo>(sammler).expect("Sammler flieht nicht").0;
    assert!(flat(target).distance(flat(enemy_hq())) < 1.0, "flieht nicht zum HQ, sondern nach {target}");
    let d0 = flat(pos_of(&app, sammler)).distance(flat(pos_of(&app, raider)));
    for _ in 0..20 {
        app.update();
    }
    let d1 = flat(pos_of(&app, sammler)).distance(flat(pos_of(&app, raider)));
    assert!(d1 > d0 + 5.0, "Abstand wächst nicht: {d0} -> {d1}");
}

/// Greift der Spieler die Basis an, rückt die Reserve dorthin aus
#[test]
fn reserve_defends_base() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    app.add_systems(Update, (snapshot, enemy_ai).chain());
    spawn_hq(&mut app, ENEMY, enemy_hq());
    let rally = crate::ai::rally();
    let guards: Vec<Entity> = (0..3)
        .map(|i| {
            let e = unit(&mut app, ENEMY, UnitKind::Panzer, rally + Vec3::X * i as f32 * 3.0, 1.0);
            app.world_mut().entity_mut(e).insert(AiRole::Reserve);
            e
        })
        .collect();
    let raid = enemy_hq() + Vec3::new(-6.0, 0.0, 18.0);
    unit(&mut app, PLAYER, UnitKind::Panzer, raid, 1.0);
    app.update();
    assert!(app.world().resource::<AiState>().threat.is_some(), "Bedrohung nicht erkannt");
    for g in guards {
        assert_eq!(app.world().get::<AiRole>(g), Some(&AiRole::Defend));
        let to = app.world().get::<MoveTo>(g).expect("Verteidiger ohne Marschbefehl").0;
        assert!(flat(to).distance(flat(raid)) < 6.0, "Verteidiger fährt nach {to} statt zum Angreifer");
        assert!(app.world().get::<AttackMove>(g).is_some(), "Verteidiger fährt ohne Angriffsmarsch");
    }
}

/// Eine Welle sammelt sich, rückt geschlossen vor und zieht sich zurück, wenn sie zu schwach wird
#[test]
fn wave_gathers_advances_and_retreats() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    app.add_systems(Update, (snapshot, enemy_ai, movement, separation).chain());
    spawn_hq(&mut app, ENEMY, enemy_hq());
    spawn_hq(&mut app, PLAYER, player_hq());
    app.world_mut().resource_mut::<AiState>().next_attack = 0.0;
    let rally = crate::ai::rally();
    let kinds = [UnitKind::Panzer, UnitKind::Panzer, UnitKind::Werfer, UnitKind::Bollwerk, UnitKind::Spaeher];
    let army: Vec<Entity> = kinds
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let e = unit(&mut app, ENEMY, *k, rally + Vec3::new(i as f32 * 2.5 - 5.0, 0.0, 0.0), 1.0);
            // der Späher ist schon Reserve, sonst würde er Kundschafter
            app.world_mut().entity_mut(e).insert(AiRole::Reserve);
            e
        })
        .collect();
    app.update();
    {
        let ai = app.world().resource::<AiState>();
        let w = ai.wave.as_ref().expect("keine Welle gebildet");
        assert_eq!(w.members.len(), 5);
        assert_eq!(w.phase, WavePhase::Gather);
    }
    for _ in 0..300 {
        app.update();
    }
    let ai = app.world().resource::<AiState>();
    assert_eq!(ai.wave.as_ref().map(|w| w.phase), Some(WavePhase::Advance), "Welle rückt nicht vor");
    let pts: Vec<Vec3> = army.iter().map(|e| flat(pos_of(&app, *e))).collect();
    let centroid = pts.iter().sum::<Vec3>() / pts.len() as f32;
    assert!(centroid.distance(flat(enemy_hq())) > flat(rally).distance(flat(enemy_hq())) + 15.0, "Welle kommt nicht voran: {centroid}");
    let spread = pts.iter().map(|p| p.distance(centroid)).fold(0.0, f32::max);
    assert!(spread < 14.0, "Welle zerfasert: größter Abstand {spread}");

    // schwere Verluste: Rückzug
    for e in &army[..4] {
        app.world_mut().get_mut::<Health>(*e).unwrap().hp *= 0.1;
    }
    for _ in 0..10 {
        app.update();
    }
    assert!(app.world().resource::<AiState>().wave.is_none(), "Welle löst sich nicht auf");
    for e in &army {
        assert_eq!(app.world().get::<AiRole>(*e), Some(&AiRole::Reserve));
        let to = app.world().get::<MoveTo>(*e).expect("kein Rückzugsbefehl").0;
        assert!(flat(to).distance(flat(rally)) < 8.0, "Rückzug nach {to} statt zum Sammelpunkt");
    }
}

/// Reserve, die ein paar Meter neben ihrem Platz steht (Nachbarn lassen sie nicht ganz hin), wird
/// nicht immer wieder losgeschickt: sonst schiebt sie sich endlos fest, gilt als angekommen und
/// bekommt den nächsten Fahrbefehl
#[test]
fn reserve_near_its_spot_is_left_alone() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    app.add_systems(Update, (snapshot, enemy_ai).chain());
    spawn_hq(&mut app, ENEMY, enemy_hq());
    spawn_hq(&mut app, PLAYER, player_hq());
    app.world_mut().resource_mut::<AiState>().next_attack = f32::INFINITY;
    let near = unit(&mut app, ENEMY, UnitKind::Panzer, Vec3::ZERO, 1.0);
    let far = unit(&mut app, ENEMY, UnitKind::Panzer, Vec3::ZERO, 1.0);
    for (e, off) in [(near, 6.0), (far, 12.0)] {
        let spot = crate::ai::rally() + crate::ai::jitter(e);
        app.world_mut().entity_mut(e).insert((AiRole::Reserve, Transform::from_translation(spot + Vec3::new(off, 0.0, 0.0))));
    }
    for _ in 0..30 {
        app.update();
    }
    assert!(app.world().get::<MoveTo>(near).is_none(), "6 m neben dem Platz: wird wieder losgeschickt");
    assert!(app.world().get::<MoveTo>(far).is_some(), "12 m neben dem Platz: muss zurück");
}

/// Schwer beschädigte Einheiten fahren zum HQ und werden dort repariert
#[test]
fn damaged_unit_retreats_and_repairs() {
    let mut app = app();
    app.add_systems(Update, (snapshot, ai_tactics, movement, repair).chain());
    spawn_hq(&mut app, ENEMY, enemy_hq());
    let tank = unit(&mut app, ENEMY, UnitKind::Panzer, enemy_hq() + Vec3::new(-25.0, 0.0, 25.0), 0.2);
    app.update();
    assert!(app.world().get::<AiRetreat>(tank).is_some(), "kein Rückzug");
    for _ in 0..500 {
        app.update();
    }
    let h = app.world().get::<Health>(tank).unwrap();
    assert!(h.hp / h.max > 0.85, "nicht repariert: {}/{}", h.hp, h.max);
    assert!(app.world().get::<AiRetreat>(tank).is_none(), "bleibt im Rückzug");
    assert!(flat(pos_of(&app, tank)).distance(flat(enemy_hq())) < crate::units::REPAIR_RANGE);
}

/// Haubitzen weichen bewaffneten Gegnern aus, die ihnen zu nahe kommen
#[test]
fn howitzer_keeps_distance() {
    let mut app = app();
    app.add_systems(Update, (snapshot, ai_tactics, movement).chain());
    let gun = unit(&mut app, ENEMY, UnitKind::Haubitze, Vec3::new(20.0, 0.0, -20.0), 1.0);
    let raider = unit(&mut app, PLAYER, UnitKind::Spaeher, Vec3::new(14.0, 0.0, -16.0), 1.0);
    let d0 = flat(pos_of(&app, gun)).distance(flat(pos_of(&app, raider)));
    for _ in 0..25 {
        app.update();
    }
    let d1 = flat(pos_of(&app, gun)).distance(flat(pos_of(&app, raider)));
    assert!(d1 > d0 + 3.0 && d1 > 9.0, "Haubitze weicht nicht aus: {d0} -> {d1}");
}

/// Der Späher erkundet die Karte, und die KI merkt sich, was er sieht
#[test]
fn scout_explores_and_remembers() {
    let mut app = app();
    app.insert_resource(Stock([[0, 0], [0, 0]]));
    app.add_systems(Update, (snapshot, enemy_ai, movement).chain());
    spawn_hq(&mut app, ENEMY, enemy_hq());
    spawn_hq(&mut app, PLAYER, player_hq());
    let scout = unit(&mut app, ENEMY, UnitKind::Spaeher, enemy_hq() + Vec3::new(-6.0, 0.0, 6.0), 1.0);
    // ein Spielerturm am mittleren Ferritfeld, weit außer Sicht der Basis
    let turret = app
        .world_mut()
        .spawn((
            Transform::from_translation(terrain::on_ground(Vec3::new(8.0, 0.0, -8.0))),
            PLAYER,
            Health { hp: 500.0, max: 500.0 },
            Building { radius: 1.9 },
            Structure(BuildingKind::Geschuetzturm),
        ))
        .id();
    app.update();
    assert_eq!(app.world().get::<AiRole>(scout), Some(&AiRole::Scout));
    assert!(!app.world().resource::<AiState>().intel.contains_key(&turret), "Turm schon vor dem Erkunden bekannt");
    for _ in 0..900 {
        app.update();
    }
    let ai = app.world().resource::<AiState>();
    let s = ai.intel.get(&turret).expect("Späher hat den Turm nicht entdeckt");
    assert_eq!(s.what, Seen::Structure(BuildingKind::Geschuetzturm));
    assert!(ai.scout_leg >= 3, "Späher kommt nicht herum: {} Wegpunkte", ai.scout_leg);
}

/// Ganze Partie im Zeitraffer (bis 15 Minuten) gegen einen Spieler, der sich nur mit vier
/// Geschütztürmen verteidigt: Die KI baut ihre Wirtschaft aus, erkundet,
/// greift in Wellen an und setzt der Spielerbasis zu
/// Partie gegen einen Spieler, der nur seine Startarmee und vier Geschütztürme hat
fn match_app(diff: Option<crate::frame::Difficulty>) -> App {
    use crate::fx::{update_collapse, FxKit};
    use crate::units::{auto_target, check_outcome, combat, deaths, production, projectiles};
    use crate::world::spawn_unit;
    let mut app = app();
    let mut meshes = Assets::<Mesh>::default();
    let mut mats = Assets::<StandardMaterial>::default();
    let mut images = Assets::<Image>::default();
    app.insert_resource(FxKit::new(&mut meshes, &mut mats, &mut images));
    app.insert_resource(Stock([[400, 150], [400, 150]]));
    app.add_systems(
        Update,
        (
            (enemy_ai, ai_tactics, enqueue_builds, place_buildings, construct).chain(),
            (snapshot, auto_target, combat, movement, separation, harvest, projectiles, production, repair, deaths, check_outcome, update_collapse).chain(),
        )
            .chain(),
    );
    spawn_hq(&mut app, PLAYER, player_hq());
    spawn_hq(&mut app, ENEMY, enemy_hq());
    spawn_fields(&mut app);
    app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
        let mut c = world.commands();
        for i in 0..2 {
            let o = i as f32 * 2.8;
            spawn_unit(&mut c, &kit, PLAYER, UnitKind::Sammler, player_hq() + Vec3::new(7.0 + o, 0.0, -7.0));
            spawn_unit(&mut c, &kit, ENEMY, UnitKind::Sammler, enemy_hq() + Vec3::new(-7.0 - o, 0.0, 7.0));
        }
        for i in 0..3 {
            let o = i as f32 * 2.8;
            spawn_unit(&mut c, &kit, PLAYER, UnitKind::Panzer, player_hq() + Vec3::new(9.0 + o, 0.0, -1.0));
            spawn_unit(&mut c, &kit, ENEMY, UnitKind::Panzer, enemy_hq() + Vec3::new(-9.0 - o, 0.0, 1.0));
        }
    });
    app.world_mut().flush();
    // Verteidigungsring aus fertigen Geschütztürmen vor dem Spieler-HQ
    app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
        let mut c = world.commands();
        for (x, z) in [(12.0, -2.0), (2.0, -12.0), (14.0, -14.0), (-4.0, -8.0)] {
            let e = crate::construction::spawn_structure(&mut c, &kit, PLAYER, BuildingKind::Geschuetzturm, player_hq() + Vec3::new(x, 0.0, z), None);
            let hp = BuildingKind::Geschuetzturm.hp();
            c.entity(e).remove::<Construction>().insert(Health { hp, max: hp });
        }
    });
    app.world_mut().flush();

    if let Some(d) = diff {
        let (first, wave) = d.first_attack();
        let mut ai = app.world_mut().resource_mut::<AiState>();
        ai.next_attack = first;
        ai.wave_size = wave;
        ai.pace = d.pace();
        app.insert_resource(crate::frame::MatchConfig { difficulty: d, ..default() });
    }
    app
}

/// Vergleich der Schwierigkeitsstufen (zum Abstimmen, läuft nur auf Wunsch):
/// `cargo test --release difficulty_pressure -- --ignored --nocapture`
#[test]
#[ignore]
fn difficulty_pressure() {
    use crate::frame::Difficulty;
    for d in Difficulty::ALL {
        let mut app = match_app(Some(d));
        let (mut first_wave, mut waves, mut was_wave, mut army10) = (None, 0, false, 0);
        for step in 0..9000 {
            app.update();
            if step % 10 != 0 {
                continue;
            }
            let world = app.world_mut();
            let now = world.resource::<AiState>().elapsed;
            let has_wave = world.resource::<AiState>().wave.is_some();
            if has_wave && !was_wave {
                waves += 1;
                first_wave.get_or_insert(now);
            }
            was_wave = has_wave;
            if step == 6000 {
                let mut q = world.query::<(&Team, &Unit)>();
                army10 = q.iter(world).filter(|(t, u)| **t == ENEMY && u.kind != UnitKind::Sammler).count();
            }
            if *world.resource::<Outcome>() != Outcome::Running {
                break;
            }
        }
        let world = app.world_mut();
        let mut hq = world.query::<(&Team, &Health, &Hq)>();
        let player_hq = hq.iter(world).find(|(t, ..)| **t == PLAYER).map(|(_, h, _)| h.hp / h.max);
        let min = world.resource::<AiState>().elapsed / 60.0;
        let outcome = *world.resource::<Outcome>();
        println!(
            "{:7} erste Welle {:>5.0} s, Wellen {waves:>2}, Armee nach 10 min {army10:>2}, nach {min:.1} min {outcome:?}, Spieler-HQ {player_hq:?}",
            d.name(),
            first_wave.unwrap_or(-1.0),
        );
    }
}

#[test]
fn full_match_ai_builds_up_and_attacks() {
    let mut app = match_app(None);
    let (mut waves, mut max_harv, mut was_wave) = (0, 0, false);
    let mut kinds_built = std::collections::HashSet::new();
    for step in 0..9000 {
        app.update();
        if step % 10 != 0 {
            continue;
        }
        let world = app.world_mut();
        let has_wave = world.resource::<AiState>().wave.is_some();
        if has_wave && !was_wave {
            waves += 1;
        }
        was_wave = has_wave;
        let mut q = world.query::<(&Team, &Unit)>();
        let harv = q.iter(world).filter(|(t, u)| **t == ENEMY && u.kind == UnitKind::Sammler).count();
        max_harv = max_harv.max(harv);
        for (t, u) in q.iter(world) {
            if *t == ENEMY {
                kinds_built.insert(u.kind);
            }
        }
        if *world.resource::<Outcome>() != Outcome::Running {
            break;
        }
    }
    let world = app.world_mut();
    let outcome = *world.resource::<Outcome>();
    let mut hq = world.query::<(&Team, &Health, &Hq)>();
    let player_hq = hq.iter(world).find(|(t, ..)| **t == PLAYER).map(|(_, h, _)| h.hp / h.max);
    let minutes = world.resource::<AiState>().elapsed / 60.0;
    println!("Nach {minutes:.1} min: Wellen {waves}, Sammler max {max_harv}, Typen {kinds_built:?}, Ausgang {outcome:?}, Spieler-HQ {player_hq:?}");
    assert!(max_harv >= 5, "Wirtschaft wächst nicht: höchstens {max_harv} Sammler");
    assert!(waves >= 1, "keine Angriffswelle");
    assert!(kinds_built.contains(&UnitKind::Spaeher), "kein Späher gebaut");
    assert!(
        outcome == Outcome::Lost || player_hq.is_some_and(|f| f < 0.8),
        "Angriffe zeigen keine Wirkung: Ausgang {outcome:?}, Spieler-HQ {player_hq:?}"
    );
}

// ---------------------------------------------------------------------------
// Steuerung: Formation, Befehlsschlange, Patrouille, Stellung halten, Sammelpunkt
// ---------------------------------------------------------------------------

use crate::orders::*;

/// Befehle wie aus der Eingabe absetzen
fn order(app: &mut App, f: impl FnOnce(&mut Commands)) {
    let world = app.world_mut();
    let mut c = world.commands();
    f(&mut c);
    world.flush();
}

fn member(app: &App, e: Entity) -> Member {
    let u = app.world().get::<Unit>(e).unwrap();
    Member {
        e,
        pos: pos_of(app, e),
        speed: u.speed,
        radius: u.radius,
        armed: app.world().get::<Weapon>(e).is_some(),
        harvester: app.world().get::<Harvester>(e).is_some(),
    }
}

/// Formation: genug Abstand, mittig um das Ziel; Frontlinie über die ganze Breite; Wege kreuzen sich nicht
#[test]
fn formation_slots_line_up_without_crossing() {
    let slots = formation_slots(6, Vec3::ZERO, Vec3::Z, None, 3.0, false);
    assert_eq!(slots.len(), 6);
    for i in 0..6 {
        for j in i + 1..6 {
            assert!(slots[i].distance(slots[j]) >= 2.99, "Plätze zu eng: {:?}", slots);
        }
    }
    let mean = slots.iter().sum::<Vec3>() / 6.0;
    assert!(mean.length() < 0.01, "Formation nicht mittig: {mean}");

    // 4 Einheiten auf einer 12-m-Linie: eine Reihe von Ende zu Ende
    let line = formation_slots(4, Vec3::ZERO, Vec3::Z, Some(12.0), 3.0, true);
    assert!(line.iter().all(|s| s.z.abs() < 0.01), "nicht auf der Linie: {line:?}");
    let max_x = line.iter().map(|s| s.x.abs()).fold(0.0, f32::max);
    assert!((max_x - 6.0).abs() < 0.01, "Linie nicht voll genutzt: {line:?}");

    // Einheiten nebeneinander: Reihenfolge quer zur Fahrtrichtung bleibt erhalten
    let units: Vec<Vec3> = [5.0, -3.0, 1.0, -7.0].iter().map(|x| Vec3::new(*x, 0.0, -20.0)).collect();
    let a = assign_slots(&units, &line, Vec3::Z);
    let mut used = a.clone();
    used.sort();
    assert_eq!(used, vec![0, 1, 2, 3], "keine Eins-zu-eins-Zuordnung");
    for i in 0..4 {
        for j in 0..4 {
            if units[i].x < units[j].x {
                assert!(line[a[i]].x < line[a[j]].x, "Wege kreuzen sich");
            }
        }
    }
}

/// Shift+Rechtsklick: Ziele werden nacheinander angefahren
#[test]
fn shift_queue_follows_waypoints() {
    let mut app = app();
    app.add_systems(Update, (snapshot, follow_orders, movement).chain());
    let tank = unit(&mut app, PLAYER, UnitKind::Panzer, Vec3::ZERO, 1.0);
    let a = Vec3::new(12.0, 0.0, 0.0);
    let b = Vec3::new(12.0, 0.0, 12.0);
    let m = member(&app, tank);
    order(&mut app, |c| {
        issue_group_move(c, &[m], a, None, MoveKind::Move, false);
        issue_group_move(c, &[m], b, None, MoveKind::Move, true);
    });
    assert_eq!(app.world().get::<Waypoints>(tank).map(|w| w.0.len()), Some(1));
    let mut near_a = f32::MAX;
    for _ in 0..120 {
        app.update();
        near_a = near_a.min(flat(pos_of(&app, tank)).distance(a));
    }
    assert!(near_a < 1.0, "erstes Ziel nicht erreicht: {near_a}");
    assert!(flat(pos_of(&app, tank)).distance(b) < 1.0, "zweites Ziel nicht erreicht");
    assert!(app.world().get::<Waypoints>(tank).is_none(), "Befehlsschlange nicht abgearbeitet");
}

/// Patrouille: pendelt zwischen Start und Ziel
#[test]
fn patrol_goes_back_and_forth() {
    let mut app = app();
    app.add_systems(Update, (snapshot, follow_orders, movement).chain());
    let tank = unit(&mut app, PLAYER, UnitKind::Panzer, Vec3::ZERO, 1.0);
    let b = Vec3::new(15.0, 0.0, 0.0);
    let m = member(&app, tank);
    order(&mut app, |c| issue_group_move(c, &[m], b, None, MoveKind::Patrol, false));
    let (mut at_b, mut back_at_a) = (false, false);
    for _ in 0..200 {
        app.update();
        let p = flat(pos_of(&app, tank));
        if p.distance(b) < 1.5 {
            at_b = true;
        }
        if at_b && p.length() < 1.5 {
            back_at_a = true;
        }
    }
    assert!(at_b && back_at_a, "Patrouille pendelt nicht (Ziel {at_b}, zurück {back_at_a})");
    assert!(app.world().get::<AttackMove>(tank).is_some(), "Patrouille greift unterwegs nicht an");
}

/// Shift+Alt+Rechtsklick: die Patrouille aus der Befehlsschlange pendelt zwischen dem vorigen
/// Ziel und ihrem Punkt, statt nur einmal im Angriffsmarsch hinzufahren
#[test]
fn queued_patrol_patrols() {
    let mut app = app();
    app.add_systems(Update, (snapshot, follow_orders, movement).chain());
    let tank = unit(&mut app, PLAYER, UnitKind::Panzer, Vec3::ZERO, 1.0);
    let a = Vec3::new(12.0, 0.0, 0.0);
    let b = Vec3::new(12.0, 0.0, 14.0);
    let m = member(&app, tank);
    order(&mut app, |c| {
        issue_group_move(c, &[m], a, None, MoveKind::Move, false);
        issue_group_move(c, &[m], b, None, MoveKind::Patrol, true);
    });
    let (mut at_b, mut back_at_a) = (false, false);
    for _ in 0..300 {
        app.update();
        let p = flat(pos_of(&app, tank));
        at_b |= p.distance(b) < 1.5;
        back_at_a |= at_b && p.distance(a) < 1.5;
    }
    assert!(at_b && back_at_a, "Patrouille aus der Schlange pendelt nicht (Ziel {at_b}, zurück {back_at_a})");
    let p = app.world().get::<Patrol>(tank).expect("keine Patrouille");
    assert!(flat(p.a).distance(a) < 1.5 || flat(p.b).distance(a) < 1.5, "pendelt nicht ab dem vorigen Ziel: {p:?}");
}

/// Stellung halten: kein Nachfahren auf Gegner außer Reichweite; ohne Halten fährt die Einheit hin
#[test]
fn hold_position_does_not_chase() {
    let mut app = app();
    app.add_systems(Update, (snapshot, crate::units::auto_target, movement).chain());
    let holder = unit(&mut app, PLAYER, UnitKind::Panzer, Vec3::ZERO, 1.0);
    app.world_mut().entity_mut(holder).insert(HoldPosition);
    unit(&mut app, ENEMY, UnitKind::Panzer, Vec3::new(14.0, 0.0, 0.0), 1.0);
    let free = unit(&mut app, PLAYER, UnitKind::Panzer, Vec3::new(0.0, 0.0, 40.0), 1.0);
    unit(&mut app, ENEMY, UnitKind::Panzer, Vec3::new(14.0, 0.0, 40.0), 1.0);
    let (h0, f0) = (pos_of(&app, holder), pos_of(&app, free));
    for _ in 0..30 {
        app.update();
    }
    assert!(flat(pos_of(&app, holder) - h0).length() < 0.1, "haltende Einheit ist losgefahren");
    assert!(flat(pos_of(&app, free) - f0).length() > 1.0, "freie Einheit greift nicht an");
}

/// Gruppen fahren im Tempo der langsamsten Einheit und drehen sich am Ziel in Blickrichtung
#[test]
fn group_moves_at_slowest_speed_and_faces_forward() {
    let mut app = app();
    app.add_systems(Update, (snapshot, follow_orders, movement, face_on_arrival).chain());
    let fast = unit(&mut app, PLAYER, UnitKind::Spaeher, Vec3::new(-2.0, 0.0, 0.0), 1.0);
    let slow = unit(&mut app, PLAYER, UnitKind::Bollwerk, Vec3::new(2.0, 0.0, 0.0), 1.0);
    let goal = Vec3::new(0.0, 0.0, -40.0);
    let ms = [member(&app, fast), member(&app, slow)];
    order(&mut app, |c| issue_group_move(c, &ms, goal, None, MoveKind::Move, false));
    for _ in 0..40 {
        app.update();
    }
    let (df, ds) = (flat(pos_of(&app, fast)).distance(goal), flat(pos_of(&app, slow)).distance(goal));
    assert!((df - ds).abs() < 2.0, "Gruppe zieht sich auseinander: {df} / {ds}");
    for _ in 0..200 {
        app.update();
    }
    for e in [fast, slow] {
        assert!(flat(pos_of(&app, e)).distance(goal) < 4.0, "Ziel nicht erreicht");
        assert!(app.world().get::<GroupSpeed>(e).is_none(), "Gruppentempo bleibt nach Ankunft");
        let h = app.world().get::<Heading>(e).unwrap().0;
        let want = Heading::from_dir(Vec3::NEG_Z).0;
        let diff = (h - want + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        assert!(diff.abs() < 0.1, "nicht in Marschrichtung ausgerichtet: {diff}");
    }
}

/// Stopp hebt alle Befehle auf
#[test]
fn stop_clears_all_orders() {
    let mut app = app();
    let tank = unit(&mut app, PLAYER, UnitKind::Panzer, Vec3::ZERO, 1.0);
    let m = member(&app, tank);
    order(&mut app, |c| {
        issue_group_move(c, &[m], Vec3::new(10.0, 0.0, 0.0), None, MoveKind::Patrol, false);
        issue_group_move(c, &[m], Vec3::new(20.0, 0.0, 0.0), None, MoveKind::Move, true);
    });
    assert!(app.world().get::<Patrol>(tank).is_some() && app.world().get::<Waypoints>(tank).is_some());
    order(&mut app, |c| clear_orders(&mut c.entity(tank)));
    let w = app.world();
    assert!(w.get::<MoveTo>(tank).is_none() && w.get::<Patrol>(tank).is_none() && w.get::<Waypoints>(tank).is_none() && w.get::<AttackMove>(tank).is_none());
}

/// Sammelpunkt: neue Kampfeinheiten fahren hin, neue Sammler bauen am Sammelfeld ab
#[test]
fn rally_point_directs_new_units() {
    let mut app = app();
    app.add_systems(Update, crate::units::production);
    spawn_hq(&mut app, PLAYER, player_hq());
    spawn_fields(&mut app);
    let node = app.world_mut().query_filtered::<Entity, With<ResourceNode>>().iter(app.world()).next().unwrap();
    let rally = Vec3::new(-30.0, 0.0, 30.0);
    let hq = app.world_mut().query_filtered::<Entity, With<Hq>>().iter(app.world()).next().unwrap();
    app.world_mut().entity_mut(hq).insert(Rally { pos: rally, node: None });
    {
        let mut h = app.world_mut().get_mut::<Hq>(hq).unwrap();
        h.queue = vec![UnitKind::Panzer];
        h.progress = 1000.0;
    }
    app.update();
    let mut q = app.world_mut().query::<(&Unit, &MoveTo)>();
    let (u, mv) = q.iter(app.world()).next().expect("keine Einheit gebaut");
    assert_eq!(u.kind, UnitKind::Panzer);
    assert!(mv.0.distance(rally) < 0.01, "fährt nicht zum Sammelpunkt");

    app.world_mut().entity_mut(hq).insert(Rally { pos: rally, node: Some(node) });
    {
        let mut h = app.world_mut().get_mut::<Hq>(hq).unwrap();
        h.queue = vec![UnitKind::Sammler];
        h.progress = 1000.0;
    }
    app.update();
    let mut q = app.world_mut().query::<&Harvester>();
    let h = q.iter(app.world()).next().expect("kein Sammler gebaut");
    assert_eq!(h.node, Some(node));
    assert_eq!(h.state, HarvestState::ToNode);
}

/// Angriffsmeldungen: nahe Treffer zählen als ein Angriff, die Leertaste springt nur zu frischen
#[test]
fn alerts_merge_and_expire() {
    let mut a = Alerts::default();
    a.hit(Vec3::new(0.0, 0.0, 0.0));
    a.hit(Vec3::new(3.0, 0.0, 0.0));
    assert_eq!(a.pings.len(), 1);
    a.hit(Vec3::new(40.0, 0.0, 0.0));
    assert_eq!(a.pings.len(), 2);
    assert_eq!(a.recent(), Some(Vec3::new(40.0, 0.0, 0.0)));
    a.tick(ALERT_SHOW + 1.0);
    assert!(a.recent().is_none());
    assert!(a.pings.is_empty());
}

/// Mauerstücke von `a` nach `b` direkt in die Welt setzen (fertig gebaut)
fn spawn_wall_line(app: &mut App, team: Team, a: Vec3, b: Vec3) -> Vec<Entity> {
    let (segs, _) = crate::construction::wall_segments(a, b);
    segs.into_iter()
        .map(|p| {
            app.world_mut()
                .spawn((
                    Transform::from_translation(terrain::on_ground(p)),
                    team,
                    Health { hp: 450.0, max: 450.0 },
                    Building { radius: BuildingKind::Mauer.radius() },
                    Structure(BuildingKind::Mauer),
                    Wall,
                ))
                .id()
        })
        .collect()
}

fn nav_app() -> App {
    let mut app = app();
    app.init_resource::<crate::nav::NavGrid>()
        .init_resource::<crate::nav::PathQueue>()
        .add_systems(Update, (snapshot, crate::nav::update_grid, crate::nav::plan_paths, movement, separation).chain());
    app
}

/// Ein Panzer fährt um eine Mauer herum statt hindurch und kommt am Ziel an
#[test]
fn unit_drives_around_a_wall() {
    let mut app = nav_app();
    spawn_wall_line(&mut app, ENEMY, Vec3::new(0.0, 0.0, -10.0), Vec3::new(0.0, 0.0, 10.0));
    let tank = app
        .world_mut()
        .spawn((
            Transform::from_translation(terrain::on_ground(Vec3::new(-8.0, 0.0, 0.0))),
            PLAYER,
            Health { hp: 220.0, max: 220.0 },
            Unit { kind: UnitKind::Panzer, speed: 6.0, radius: 1.4 },
            Heading(0.0),
            MoveTo(Vec3::new(8.0, 0.0, 0.0)),
        ))
        .id();
    let mut closest_to_wall = f32::MAX;
    for _ in 0..300 {
        app.update();
        let p = app.world().get::<Transform>(tank).expect("Panzer").translation;
        if p.z.abs() < 10.0 {
            closest_to_wall = closest_to_wall.min(p.x.abs());
        }
    }
    let p = app.world().get::<Transform>(tank).expect("Panzer").translation;
    assert!(flat(p).distance(Vec3::new(8.0, 0.0, 0.0)) < 1.5, "nicht angekommen: {p}");
    assert!(closest_to_wall > 1.2, "durch die Mauer gefahren (Abstand {closest_to_wall})");
}

/// Patrouille mit versperrtem Endpunkt (z. B. ein Formationsplatz in einem Gebäude): die Einheit
/// hält am nächsten erreichbaren Punkt und kehrt dort um, statt für immer davor zu stehen
#[test]
fn patrol_turns_around_at_a_blocked_end() {
    let mut app = nav_app();
    app.add_systems(Update, follow_orders.before(snapshot));
    let b = Vec3::new(12.0, 0.0, 0.0);
    app.world_mut().spawn((
        Transform::from_translation(terrain::on_ground(b)),
        PLAYER,
        Health { hp: 1000.0, max: 1000.0 },
        Building { radius: BuildingKind::Fabrik.radius() },
        Structure(BuildingKind::Fabrik),
    ));
    let a = Vec3::new(-15.0, 0.0, 0.0);
    let tank = unit(&mut app, PLAYER, UnitKind::Panzer, a, 1.0);
    let m = member(&app, tank);
    order(&mut app, |c| issue_group_move(c, &[m], b, None, MoveKind::Patrol, false));
    let (mut near_b, mut back) = (f32::MAX, false);
    for _ in 0..600 {
        app.update();
        let p = flat(pos_of(&app, tank));
        near_b = near_b.min(p.distance(b));
        if near_b < 9.0 && p.distance(a) < 3.0 {
            back = true;
        }
    }
    assert!(near_b < 9.0, "nicht bis zur Fabrik gekommen: {near_b}");
    assert!(back, "steht vor dem versperrten Endpunkt fest (am nächsten {near_b:.1} m), bei {}", pos_of(&app, tank));
}

/// Viele lange Umwege auf einmal: reicht das Budget eines Takts nicht, kommt die Suche im
/// nächsten Takt dran, statt als abgeschnittener Weg „Ziel unerreichbar“ zu melden
#[test]
fn path_budget_never_truncates_routes() {
    let mut app = app();
    app.init_resource::<crate::nav::NavGrid>()
        .init_resource::<crate::nav::PathQueue>()
        .add_systems(Update, (snapshot, crate::nav::update_grid, crate::nav::plan_paths).chain());
    // lange Mauer mit Lücke nur am Rand: jeder Weg ist ein großer Umweg
    spawn_wall_line(&mut app, ENEMY, Vec3::new(0.0, 0.0, -60.0), Vec3::new(0.0, 0.0, 50.0));
    app.update();
    let goal = Vec3::new(30.0, 0.0, 30.0);
    let crew: Vec<Entity> = (0..40).map(|i| unit(&mut app, PLAYER, UnitKind::Panzer, Vec3::new(-30.0 - (i % 8) as f32 * 3.0, 0.0, -20.0 + (i / 8) as f32 * 3.0), 1.0)).collect();
    {
        let w = app.world_mut();
        let mut q = w.resource_mut::<crate::nav::PathQueue>();
        for e in &crew {
            q.request(*e, goal);
        }
    }
    for _ in 0..40 {
        app.update();
    }
    for e in &crew {
        let p = app.world().get::<crate::nav::Path>(*e).expect("kein Weg berechnet");
        assert!(p.reached, "Weg abgeschnitten, endet bei {:?}", p.corners.last());
    }
}

/// Ein Ziel hinter einer geschlossenen Mauer: die Einheit im Angriffsmarsch nimmt ein Mauerstück ins Visier
#[test]
fn attack_move_breaches_closed_wall() {
    let mut app = nav_app();
    let center = Vec3::new(10.0, 0.0, 0.0);
    let mut ring = Vec::new();
    for k in 0..4 {
        let corners = [Vec3::new(-7.0, 0.0, -7.0), Vec3::new(7.0, 0.0, -7.0), Vec3::new(7.0, 0.0, 7.0), Vec3::new(-7.0, 0.0, 7.0)];
        ring.extend(spawn_wall_line(&mut app, ENEMY, center + corners[k], center + corners[(k + 1) % 4]));
    }
    let tank = app
        .world_mut()
        .spawn((
            Transform::from_translation(terrain::on_ground(Vec3::new(-14.0, 0.0, 0.0))),
            PLAYER,
            Health { hp: 220.0, max: 220.0 },
            Unit { kind: UnitKind::Panzer, speed: 6.0, radius: 1.4 },
            Heading(0.0),
            Weapon { range: 11.0, damage: 18.0, cooldown: 1.1, timer: 0.0, projectile_speed: 38.0, rocket: false, splash: 0.0, arc: 0.0 },
            MoveTo(center),
            AttackMove,
        ))
        .id();
    for _ in 0..20 {
        app.update();
    }
    let target = app.world().get::<AttackTarget>(tank).map(|a| a.0);
    assert!(target.is_some_and(|t| ring.contains(&t)), "kein Mauerstück als Ziel: {target:?}");
}

/// Ein fertiger Raketenturm sucht sich selbst ein Ziel auf 22 m (außer Reichweite eines Geschützturms) und trifft
#[test]
fn rocket_tower_hits_at_long_range() {
    use crate::units::{auto_target, combat, projectiles};
    let mut app = app();
    app.add_systems(Update, (snapshot, auto_target, combat, projectiles).chain());
    let pos = Vec3::new(0.0, 0.0, 0.0);
    app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
        let mut c = world.commands();
        let e = crate::construction::spawn_structure(&mut c, &kit, PLAYER, BuildingKind::Raketenturm, pos, None);
        let hp = BuildingKind::Raketenturm.hp();
        c.entity(e).remove::<Construction>().insert(Health { hp, max: hp });
    });
    app.world_mut().flush();
    let target = app
        .world_mut()
        .spawn((
            Transform::from_translation(terrain::on_ground(pos + Vec3::new(22.0, 0.0, 0.0))),
            ENEMY,
            Health { hp: 220.0, max: 220.0 },
            Unit { kind: UnitKind::Panzer, speed: 6.0, radius: 1.4 },
            Heading(0.0),
        ))
        .id();
    // Abstand 22 m minus Radius 1,4 m liegt außerhalb der Geschützturm-Reichweite (17 m)
    for _ in 0..80 {
        app.update();
    }
    let hp = app.world().get::<Health>(target).expect("Ziel").hp;
    assert!(hp < 220.0 - 50.0, "Raketenturm hat kaum getroffen: {hp}");
}

/// Kolonie-Modus: VAARs Späher erkundet die Spielerbasis, schießt aber nicht (sonst gäbe es schon
/// vor der ersten Welle Gefechte und die Meldung "Wir werden angegriffen!"). Im Gefecht schießt er.
#[test]
fn colony_scout_holds_fire() {
    use crate::ai::AiRole;
    use crate::units::{auto_target, snapshot};
    use crate::world::spawn_unit;
    for colony in [true, false] {
        let mut app = app();
        app.world_mut().resource_mut::<AiState>().colony = colony;
        app.add_systems(Update, (snapshot, auto_target).chain());
        let scout = app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
            let mut c = world.commands();
            spawn_unit(&mut c, &kit, PLAYER, UnitKind::Panzer, player_hq() + Vec3::new(12.0, 0.0, -12.0));
            let s = spawn_unit(&mut c, &kit, ENEMY, UnitKind::Spaeher, player_hq() + Vec3::new(16.0, 0.0, -12.0));
            c.entity(s).insert(AiRole::Scout);
            s
        });
        app.world_mut().flush();
        for _ in 0..3 {
            app.update();
        }
        let fires = app.world().get::<AttackTarget>(scout).is_some();
        assert_eq!(fires, !colony, "Kolonie {colony}: Späher schießt {fires}");
    }
}

/// Eine stehende Einheit, die ein Ziel von selbst angreift, verfolgt es nicht endlos: Entfernt
/// sich das Ziel weit von ihrem Platz, gibt sie auf und kehrt zurück. Sonst jagen die Panzer an
/// der Basis VAARs Späher bis in deren Stellung.
#[test]
fn idle_units_do_not_chase_forever() {
    use crate::units::{auto_target, snapshot};
    use crate::world::spawn_unit;
    let mut app = app();
    app.add_systems(Update, (snapshot, auto_target, movement).chain());
    let home = player_hq() + Vec3::new(12.0, 0.0, -12.0);
    let (tank, scout) = app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
        let mut c = world.commands();
        let t = spawn_unit(&mut c, &kit, PLAYER, UnitKind::Panzer, home);
        let s = spawn_unit(&mut c, &kit, ENEMY, UnitKind::Spaeher, home + Vec3::new(14.0, 0.0, 0.0));
        (t, s)
    });
    app.world_mut().flush();
    // der Späher fährt quer über die Karte davon
    app.world_mut().entity_mut(scout).insert(MoveTo(enemy_hq()));
    let mut farthest: f32 = 0.0;
    for _ in 0..300 {
        app.update();
        let p = app.world().get::<Transform>(tank).unwrap().translation;
        farthest = farthest.max(flat(p).distance(flat(home)));
    }
    let end = app.world().get::<Transform>(tank).unwrap().translation;
    assert!(farthest < 30.0, "Panzer hat das Ziel {farthest:.0} m weit verfolgt");
    assert!(flat(end).distance(flat(home)) < 4.0, "Panzer ist nicht zurückgekehrt ({end})");
}

/// Kolonie gegen die Aliens: Mit der Finsternis kommt eine Welle aus der Gegend der fehlenden
/// VAAR-Basis, sie zieht zur Kolonie, und ist sie besiegt, ist die Welle vorbei
#[test]
fn alien_wave_comes_with_the_eclipse() {
    use crate::aliens::{alien_waves, wave_mix};
    use crate::halkyon::{until_next, Eclipse};
    let mut app = app();
    {
        let mut ai = app.world_mut().resource_mut::<AiState>();
        ai.aliens = true;
        ai.colony = true;
    }
    app.insert_resource(Eclipse { clock: 5.0, shade: 0.0 });
    app.add_systems(Update, (snapshot, alien_waves).chain());
    spawn_hq(&mut app, PLAYER, player_hq());
    // vor der Finsternis: nichts (10 Takte, damit der Befehlstakt genau mit dem Start zusammenfällt)
    for _ in 0..10 {
        app.update();
    }
    assert!(app.world().resource::<AiState>().wave.is_none());
    // die Finsternis beginnt
    app.world_mut().resource_mut::<Eclipse>().clock = until_next(0.0) + 1.0;
    app.update();
    let members = app.world().resource::<AiState>().wave.as_ref().expect("Welle").members.clone();
    let pace = app.world().resource::<AiState>().pace;
    // ohne Nester: nur ein Viertel der Welle, vom Kartenrand
    let size = ((crate::colony::wave_size(1, &pace) as f32 * crate::aliens::hive_factor(&[])).round() as usize).max(1);
    let (swarm, speier, koloss) = wave_mix(1, size);
    assert_eq!(members.len(), swarm + speier + koloss);
    for e in &members {
        let u = app.world().get::<Unit>(*e).unwrap();
        assert!(u.kind.is_alien());
        let p = app.world().get::<Transform>(*e).unwrap().translation;
        assert!(flat(p).distance(flat(enemy_hq())) < 15.0, "Alien startet bei {p}");
    }
    // sie ziehen los: zum HQ der Kolonie
    for _ in 0..12 {
        app.update();
    }
    assert!(members.iter().all(|e| app.world().get::<MoveTo>(*e).is_some()), "Aliens bleiben stehen");
    // dieselbe Finsternis bringt keine zweite Welle
    let count = app.world_mut().query::<&Unit>().iter(app.world()).count();
    for _ in 0..20 {
        app.update();
    }
    assert_eq!(app.world_mut().query::<&Unit>().iter(app.world()).count(), count);
    // besiegt: die Welle ist vorbei
    for e in members {
        app.world_mut().entity_mut(e).despawn();
    }
    for _ in 0..12 {
        app.update();
    }
    assert!(app.world().resource::<AiState>().wave.is_none());
}

/// Gegen die Aliens gibt es kein gegnerisches HQ: die Partie gilt deshalb nicht als gewonnen
#[test]
fn colony_against_aliens_is_not_won_without_enemy_hq() {
    use crate::units::check_outcome;
    for aliens in [true, false] {
        let mut app = app();
        app.insert_resource(crate::frame::MatchConfig { kolonie: true, aliens, ..default() });
        app.add_systems(Update, check_outcome);
        spawn_hq(&mut app, PLAYER, player_hq());
        app.update();
        let want = if aliens { Outcome::Running } else { Outcome::Won };
        assert_eq!(*app.world().resource::<Outcome>(), want, "Aliens {aliens}");
    }
}

/// Ein Schwärmer beißt im Nahkampf: Schaden ohne sichtbares Geschoss
#[test]
fn schwaermer_bites_in_melee() {
    use crate::units::{auto_target, combat, projectiles};
    use crate::world::spawn_unit;
    let mut app = app();
    app.add_systems(Update, (snapshot, auto_target, combat, projectiles).chain());
    let home = player_hq() + Vec3::new(12.0, 0.0, -12.0);
    let (tank, bug) = app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
        let mut c = world.commands();
        let t = spawn_unit(&mut c, &kit, PLAYER, UnitKind::Panzer, home);
        let b = spawn_unit(&mut c, &kit, ENEMY, UnitKind::Schwaermer, home + Vec3::new(2.5, 0.0, 0.0));
        (t, b)
    });
    app.world_mut().flush();
    let mut hidden = false;
    for _ in 0..30 {
        app.update();
        let w = app.world_mut();
        let mut q = w.query::<(&crate::components::Projectile, &Visibility)>();
        hidden |= q.iter(w).any(|(p, v)| p.team == ENEMY && *v == Visibility::Hidden);
    }
    let hp = app.world().get::<Health>(tank).unwrap().hp;
    assert!(hp < 220.0, "Panzer unverletzt");
    assert!(hidden, "Biss als unsichtbares Geschoss");
    assert!(app.world().get::<Health>(bug).unwrap().hp < 75.0, "Panzer wehrt sich");
}


/// Nester: Wächter stehen bereit, die Welle kommt aus den Nestern, sie wachsen nach jeder
/// Finsternis, und ohne Nester sind die Wellen klein
#[test]
fn nests_send_waves_grow_and_shrink_them() {
    use crate::aliens::{alien_waves, nest_count, spawn_nests, Nest, NestGuard};
    use crate::halkyon::{until_next, Eclipse};
    let mut app = app();
    {
        let mut ai = app.world_mut().resource_mut::<AiState>();
        ai.aliens = true;
        ai.colony = true;
    }
    app.insert_resource(Eclipse { clock: 5.0, shade: 0.0 });
    app.add_systems(Update, (snapshot, alien_waves).chain());
    spawn_hq(&mut app, PLAYER, player_hq());
    app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| spawn_nests(&mut world.commands(), &kit, 1.0));
    app.world_mut().flush();
    let nests: Vec<(Entity, Vec3)> = app.world_mut().query::<(Entity, &Transform, &Nest)>().iter(app.world()).map(|(e, t, _)| (e, t.translation)).collect();
    assert_eq!(nests.len(), nest_count());
    assert!(nests.iter().all(|(_, p)| flat(*p).distance(flat(player_hq())) > 60.0), "Nester zu nah an der Kolonie");
    let guards = app.world_mut().query::<&NestGuard>().iter(app.world()).count();
    assert_eq!(guards, 3 * nests.len(), "drei Wächter je Nest");
    app.update();
    // Finsternis: die Welle kommt aus den Nestern
    app.world_mut().resource_mut::<Eclipse>().clock = until_next(0.0) + 1.0;
    app.update();
    let members = app.world().resource::<AiState>().wave.as_ref().expect("Welle").members.clone();
    let full = members.len();
    for e in &members {
        let p = app.world().get::<Transform>(*e).unwrap().translation;
        assert!(nests.iter().any(|(_, n)| flat(*n).distance(flat(p)) < 14.0), "Alien nicht am Nest: {p}");
    }
    // Finsternis vorbei: die Nester wachsen (Wächter werden aufgefüllt, ab Stärke 1,5 einer mehr)
    for e in members {
        app.world_mut().entity_mut(e).despawn();
    }
    app.world_mut().resource_mut::<Eclipse>().clock = until_next(0.0) + 200.0;
    for _ in 0..12 {
        app.update();
    }
    assert!(app.world().resource::<AiState>().wave.is_none());
    let levels: Vec<f32> = app.world_mut().query::<&Nest>().iter(app.world()).map(|n| n.level).collect();
    assert!(levels.iter().all(|l| *l > 1.0), "Nester wachsen nicht: {levels:?}");
    // alle Nester zerstört: die nächste Welle ist deutlich kleiner und kommt vom Kartenrand
    for (e, _) in &nests {
        app.world_mut().entity_mut(*e).despawn();
    }
    let next = crate::halkyon::begun(until_next(0.0) + 200.0);
    let mut t = until_next(0.0) + 200.0;
    while crate::halkyon::begun(t) == next || until_next(t) > 0.0 {
        t += 1.0;
    }
    app.world_mut().resource_mut::<Eclipse>().clock = t;
    app.update();
    let small = app.world().resource::<AiState>().wave.as_ref().expect("zweite Welle").members.clone();
    assert!(small.len() < full, "ohne Nester gleich groß: {} gegen {full}", small.len());
    for e in &small {
        let p = app.world().get::<Transform>(*e).unwrap().translation;
        assert!(flat(p).distance(flat(enemy_hq())) < 15.0);
    }
}

/// Wächter greifen an, wer ihrem Nest zu nahe kommt, aber nicht, wer weit weg ist
#[test]
fn guards_defend_their_nest() {
    use crate::aliens::{alien_waves, spawn_nest_with_guards, NestGuard};
    use crate::halkyon::Eclipse;
    use crate::world::spawn_unit;
    for (dist, alarm) in [(14.0, true), (45.0, false)] {
        let mut app = app();
        app.world_mut().resource_mut::<AiState>().aliens = true;
        app.insert_resource(Eclipse { clock: 5.0, shade: 0.0 });
        app.add_systems(Update, (snapshot, alien_waves).chain());
        let home = enemy_hq();
        app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
            let mut c = world.commands();
            spawn_nest_with_guards(&mut c, &kit, home, 1.0, 1400.0);
            spawn_unit(&mut c, &kit, PLAYER, UnitKind::Panzer, home + Vec3::new(-dist, 0.0, 0.0));
        });
        app.world_mut().flush();
        for _ in 0..15 {
            app.update();
        }
        let w = app.world_mut();
        let attacking = w.query::<(&NestGuard, Option<&AttackTarget>)>().iter(w).filter(|(_, a)| a.is_some()).count();
        assert_eq!(attacking > 0, alarm, "Abstand {dist}: {attacking} Wächter greifen an");
    }
}

/// Kolonie-Balance (zum Abstimmen, läuft nur auf Wunsch): ganze Kolonie-Partien auf der mittleren
/// Karte gegen VAAR und gegen die Aliens, je Schwierigkeit. Der Spieler baut nichts selbst; er
/// beginnt mit vier Türmen und drei Panzern und bekommt nach jeder Finsternis einen Turm und zwei
/// Panzer dazu (wie ein Spieler, der stetig in die Abwehr steckt). Seine Panzer greifen jeden
/// Gegner an, der dem HQ auf 35 m nahe kommt. Mit `RAID=1` zerstört er nach der dritten
/// Finsternis das stärkste Nest (wie ein Spieler, der die Nester angreift). Je Welle: Wert der Angreifer,
/// eigene Verluste und Zustand des HQ.
/// `cargo test --release colony_balance -- --ignored --nocapture --test-threads=1`
#[test]
#[ignore]
fn colony_balance() {
    use crate::frame::{Difficulty, MatchConfig};
    use crate::halkyon::{finished, tick_clock, Eclipse, FIRST};
    use crate::units::{auto_target, check_outcome, combat, deaths, production, projectiles};
    let foe = std::env::var("FOE").unwrap_or_default();
    let raid = std::env::var("RAID").is_ok_and(|v| v == "1");
    // STUCK=1: mit Wegsuche rechnen und Hänger der Aliens zählen
    let stuck_check = std::env::var("STUCK").is_ok_and(|v| v == "1");
    let diffs: Vec<Difficulty> = match std::env::var("DIFF").as_deref() {
        Ok("leicht") => vec![Difficulty::Leicht],
        Ok("normal") => vec![Difficulty::Normal],
        Ok("schwer") => vec![Difficulty::Schwer],
        _ => Difficulty::ALL.to_vec(),
    };
    set_map_scale(1.5);
    for aliens in [false, true] {
        if (foe == "aliens" && !aliens) || (foe == "vaar" && aliens) {
            continue;
        }
        for &d in &diffs {
            let mut app = app();
            let mut meshes = Assets::<Mesh>::default();
            let mut mats = Assets::<StandardMaterial>::default();
            let mut images = Assets::<Image>::default();
            app.insert_resource(crate::fx::FxKit::new(&mut meshes, &mut mats, &mut images))
                .insert_resource(Stock([[400, 150], [400, 150]]))
                .insert_resource(Eclipse { clock: FIRST - crate::colony::BUILD_TIME, shade: 0.0 })
                .insert_resource(crate::colony::Colony::new(true))
                .insert_resource(MatchConfig { difficulty: d, kolonie: true, aliens, ..default() })
                .add_message::<crate::audio::PlaySfx>();
            {
                let mut ai = app.world_mut().resource_mut::<AiState>();
                ai.colony = true;
                ai.aliens = aliens;
                ai.next_attack = f32::INFINITY;
                ai.wave_size = d.first_attack().1;
                ai.pace = d.pace();
            }
            app.add_systems(
                Update,
                (
                    tick_clock,
                    (enemy_ai, crate::ai::ai_tactics, crate::aliens::alien_waves, enqueue_builds, place_buildings, construct).chain(),
                    (snapshot, auto_target, combat, crate::aliens::face_prey, crate::aliens::dig, movement, separation, harvest, projectiles, production, crate::units::repair, deaths, check_outcome, crate::fx::update_collapse).chain(),
                )
                    .chain(),
            );
            if stuck_check {
                app.init_resource::<crate::nav::NavGrid>().init_resource::<crate::nav::PathQueue>();
                app.add_systems(Update, crate::nav::update_grid.after(snapshot).before(auto_target));
                app.add_systems(Update, (crate::orders::follow_orders, crate::nav::plan_paths).chain().after(combat).before(movement));
            }
            let mut last_pos: std::collections::HashMap<Entity, Vec3> = Default::default();
            let mut stuck: std::collections::BTreeMap<String, u32> = Default::default();
            spawn_hq(&mut app, PLAYER, player_hq());
            spawn_fields(&mut app);
            let ring = |i: usize, r: f32| {
                let a = i as f32 * 2.399 - 0.8;
                player_hq() + Vec3::new(a.cos(), 0.0, a.sin()) * r
            };
            let reinforce = |app: &mut App, turrets: std::ops::Range<usize>, tanks: std::ops::Range<usize>| {
                app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
                    let mut c = world.commands();
                    for i in turrets {
                        let e = crate::construction::spawn_structure(&mut c, &kit, PLAYER, BuildingKind::Geschuetzturm, ring(i, 13.0 + (i / 6) as f32 * 4.0), None);
                        let hp = BuildingKind::Geschuetzturm.hp();
                        c.entity(e).remove::<Construction>().insert(Health { hp, max: hp });
                    }
                    for i in tanks {
                        crate::world::spawn_unit(&mut c, &kit, PLAYER, UnitKind::Panzer, ring(i, 8.0));
                    }
                });
                app.world_mut().flush();
            };
            reinforce(&mut app, 0..4, 0..3);
            if aliens {
                app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| crate::aliens::spawn_nests(&mut world.commands(), &kit, 1.0));
            } else {
                spawn_hq(&mut app, ENEMY, enemy_hq());
                app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
                    let mut c = world.commands();
                    for i in 0..2 {
                        crate::world::spawn_unit(&mut c, &kit, ENEMY, UnitKind::Sammler, enemy_hq() + Vec3::new(-7.0 - i as f32 * 2.8, 0.0, 7.0));
                    }
                    for i in 0..3 {
                        crate::world::spawn_unit(&mut c, &kit, ENEMY, UnitKind::Panzer, enemy_hq() + Vec3::new(-9.0 - i as f32 * 2.8, 0.0, 1.0));
                    }
                });
            }
            app.world_mut().flush();
            let value = |k: [u32; 2]| (k[0] + k[1]) as f32;
            let player_value = |w: &mut World| {
                let units: f32 = w.query::<(&Team, &Unit)>().iter(w).filter(|(t, _)| **t == PLAYER).map(|(_, u)| value(u.kind.cost())).sum();
                let towers: f32 = w.query::<(&Team, &Structure)>().iter(w).filter(|(t, _)| **t == PLAYER).map(|(_, s)| value(s.0.cost())).sum();
                units + towers
            };
            let (mut seen_finished, mut added) = (0, 4usize);
            let mut wave_start: Option<(f32, f32, usize, f32)> = None;
            let mut lines = Vec::new();
            for step in 0..36_000 {
                app.update();
                if step % 10 != 0 {
                    continue;
                }
                if stuck_check && step % 100 == 0 {
                    let w = app.world_mut();
                    let targets: std::collections::HashMap<Entity, (Vec3, f32)> = w
                        .query::<(Entity, &Transform, Option<&Building>, Option<&Unit>)>()
                        .iter(w)
                        .map(|(e, t, b, u)| (e, (t.translation, b.map_or(u.map_or(1.0, |u| u.radius), |b| b.radius))))
                        .collect();
                    let mut now = std::collections::HashMap::new();
                    for (e, t, team, u, mv, atk, wpn) in w.query::<(Entity, &Transform, &Team, &Unit, Option<&MoveTo>, Option<&AttackTarget>, Option<&Weapon>)>().iter(w) {
                        now.insert(e, t.translation);
                        if *team != ENEMY || (mv.is_none() && atk.is_none()) {
                            continue;
                        }
                        let Some(prev) = last_pos.get(&e) else { continue };
                        if flat(*prev).distance(flat(t.translation)) > 1.0 {
                            continue;
                        }
                        let what = match (atk.and_then(|a| targets.get(&a.0)), wpn) {
                            (Some((tp, tr)), Some(wp)) => {
                                let d = flat(*tp).distance(flat(t.translation)) - tr;
                                if d <= wp.range {
                                    continue;
                                }
                                format!("Angriff, {:.0} m zu weit", d - wp.range)
                            }
                            _ => "Fahrt".to_string(),
                        };
                        *stuck.entry(format!("{:?}: {what}", u.kind)).or_default() += 1;
                    }
                    last_pos = now;
                }
                let w = app.world_mut();
                let clock = w.resource::<Eclipse>().clock;
                let wave = w.resource::<AiState>().wave.as_ref().map(|wv| wv.members.clone());
                match (&wave, wave_start) {
                    (Some(m), None) => {
                        let sent: f32 = m.iter().filter_map(|e| w.get::<Unit>(*e)).map(|u| value(u.kind.cost())).sum();
                        let hq = w.query::<(&Team, &Health, &Hq)>().iter(w).find(|(t, ..)| **t == PLAYER).map_or(0.0, |(_, h, _)| h.hp);
                        if sent > 0.0 {
                            wave_start = Some((clock, sent, m.len(), player_value(w) + hq));
                            let mut mix = std::collections::BTreeMap::new();
                            for u in m.iter().filter_map(|e| w.get::<Unit>(*e)) {
                                *mix.entry(u.kind.name()).or_insert(0) += 1;
                            }
                            let army: Vec<_> = w.query::<(&Team, &Unit)>().iter(w).filter(|(t, u)| **t == ENEMY && u.kind != UnitKind::Sammler).map(|(_, u)| u.kind.name()).collect();
                            lines.push(format!("  ab {clock:>5.0} s: {mix:?}, Gegner gesamt {}", army.len()));
                        }
                    }
                    (None, Some((t0, sent, n, before))) => {
                        let hq = w.query::<(&Team, &Health, &Hq)>().iter(w).find(|(t, ..)| **t == PLAYER).map_or(0.0, |(_, h, _)| h.hp);
                        let lost = before - player_value(w) - hq;
                        lines.push(format!(
                            "  Welle {:>2}: {n:>2} Einheiten, Wert {sent:>5.0}, Kampf {:>4.0} s, Verlust {lost:>5.0}, HQ {hq:>4.0}",
                            crate::halkyon::begun(t0),
                            clock - t0
                        ));
                        wave_start = None;
                    }
                    _ => {}
                }
                // einfache Verteidigung: freie Panzer greifen den nächsten Gegner nahe am HQ an
                if step % 20 == 0 {
                    let enemies: Vec<(Entity, Vec3)> = w
                        .query::<(Entity, &Team, &Transform, &Unit)>()
                        .iter(w)
                        .filter(|(_, t, tf, _)| **t == ENEMY && flat(tf.translation).distance(flat(player_hq())) < 35.0)
                        .map(|(e, _, tf, _)| (e, tf.translation))
                        .collect();
                    let idle: Vec<(Entity, Vec3)> = w
                        .query_filtered::<(Entity, &Team, &Transform), (With<Unit>, Without<AttackTarget>)>()
                        .iter(w)
                        .filter(|(_, t, _)| **t == PLAYER)
                        .map(|(e, _, tf)| (e, tf.translation))
                        .collect();
                    for (e, p) in idle {
                        if let Some((t, _)) = enemies.iter().min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p))) {
                            w.entity_mut(e).insert(AttackTarget(*t));
                        }
                    }
                }
                let f = finished(clock);
                if f > seen_finished {
                    seen_finished = f;
                    reinforce(&mut app, added..added + 1, added * 2..added * 2 + 2);
                    added += 1;
                    if raid && f == 3 {
                        let w = app.world_mut();
                        let nest = w.query::<(Entity, &crate::aliens::Nest)>().iter(w).max_by(|a, b| a.1.level.total_cmp(&b.1.level)).map(|(e, _)| e);
                        if let Some(e) = nest {
                            w.get_mut::<Health>(e).unwrap().hp = 0.0;
                        }
                    }
                }
                let w = app.world_mut();
                if *w.resource::<Outcome>() != Outcome::Running || crate::halkyon::finished(w.resource::<Eclipse>().clock) >= crate::colony::GOAL {
                    break;
                }
            }
            let w = app.world_mut();
            let outcome = *w.resource::<Outcome>();
            let clock = w.resource::<Eclipse>().clock;
            if let Some((t0, sent, n, _)) = wave_start {
                lines.push(format!("  Welle {:>2}: {n:>2} Einheiten, Wert {sent:>5.0}, Ende nach {:>4.0} s ({outcome:?})", crate::halkyon::begun(t0), clock - t0));
            }
            let nests: Vec<f32> = w.query::<&crate::aliens::Nest>().iter(w).map(|n| n.level).collect();
            println!(
                "{} {:7}: {outcome:?} nach Finsternis {}, Nester {nests:?}",
                if aliens { "Aliens" } else { "VAAR  " },
                d.name(),
                crate::halkyon::begun(clock)
            );
            for l in lines {
                println!("{l}");
            }
            if stuck_check {
                println!("  Hänger der Gegner (je 10-s-Fenster): {stuck:?}");
            }
        }
    }
    set_map_scale(1.0);
}

/// Pionier: erweitert den Bauradius (nur für das eigene Team), belegt selbst keinen Platz
#[test]
fn pioneer_extends_build_range() {
    use crate::construction::{can_place, Site, BUILD_RANGE};
    let hq = Site { pos: player_hq(), radius: 4.8, team: PLAYER, wall: false, gate: false, reach: false };
    let far = player_hq() + Vec3::new(BUILD_RANGE + 20.0, 0.0, -10.0);
    let pioneer = |team| Site { pos: far, radius: 0.0, team, wall: false, gate: false, reach: true };
    let kind = BuildingKind::Geschuetzturm;
    assert!(!can_place(kind, far, PLAYER, &[hq], &[]), "ohne Pionier zu weit weg");
    assert!(can_place(kind, far, PLAYER, &[hq, pioneer(PLAYER)], &[]), "neben dem eigenen Pionier");
    assert!(can_place(kind, far + Vec3::X * 2.0, PLAYER, &[hq, pioneer(PLAYER)], &[]), "der Pionier selbst blockiert nicht");
    assert!(!can_place(kind, far, PLAYER, &[hq, pioneer(ENEMY)], &[]), "fremder Pionier hilft nicht");
}

/// Pionier: Baustellen daneben wachsen doppelt so schnell, beschädigte Gebäude werden repariert
#[test]
fn pioneer_speeds_up_and_repairs() {
    use crate::construction::{construct, pioneer_repair, spawn_structure, PIONEER_REPAIR};
    use crate::world::spawn_unit;
    let mut app = app();
    app.add_message::<crate::audio::PlaySfx>();
    app.add_systems(Update, (construct, pioneer_repair));
    let a = player_hq() + Vec3::new(20.0, 0.0, -20.0);
    let b = player_hq() + Vec3::new(-25.0, 0.0, 15.0);
    let (site_a, site_b) = app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
        let mut c = world.commands();
        let sa = spawn_structure(&mut c, &kit, PLAYER, BuildingKind::Raffinerie, a, None);
        let sb = spawn_structure(&mut c, &kit, PLAYER, BuildingKind::Raffinerie, b, None);
        spawn_unit(&mut c, &kit, PLAYER, UnitKind::Pionier, a + Vec3::new(5.0, 0.0, 0.0));
        (sa, sb)
    });
    app.world_mut().flush();
    for _ in 0..30 {
        app.update();
    }
    let progress = |app: &App, e| app.world().get::<Construction>(e).map_or(1.0, |c| c.progress);
    let (pa, pb) = (progress(&app, site_a), progress(&app, site_b));
    assert!(pa > 1.8 * pb, "mit Pionier {pa:.3}, ohne {pb:.3}");
    // fertig bauen, dann beschädigen: der Pionier repariert
    app.world_mut().entity_mut(site_a).remove::<Construction>();
    let max = app.world().get::<Health>(site_a).unwrap().max;
    app.world_mut().get_mut::<Health>(site_a).unwrap().hp = max - 100.0;
    for _ in 0..21 {
        app.update();
    }
    let hp = app.world().get::<Health>(site_a).unwrap().hp;
    assert!(hp > max - 100.0 + PIONEER_REPAIR * 1.5, "repariert nicht: {hp} von {max}");
    assert!(app.world().get::<crate::construction::Repairing>(site_a).is_some(), "keine Schweißfunken");
}

/// Das HQ baut Pioniere (nicht nur im Menü, auch über den Bauauftrag)
#[test]
fn hq_builds_a_pioneer() {
    use crate::units::{enqueue_builds, production};
    let mut app = app();
    app.insert_resource(Stock([[400, 150], [400, 150]]));
    app.init_resource::<crate::campaign::Unlocks>();
    app.add_systems(Update, (enqueue_builds, production).chain());
    spawn_hq(&mut app, PLAYER, player_hq());
    app.world_mut().write_message(BuildRequest { team: PLAYER, kind: UnitKind::Pionier });
    for _ in 0..80 {
        app.update();
    }
    let w = app.world_mut();
    let n = w.query::<&Unit>().iter(w).filter(|u| u.kind == UnitKind::Pionier).count();
    assert_eq!(n, 1, "kein Pionier gebaut");
    assert_eq!(w.resource::<Stock>().0[0][0], 400 - 120);
}

/// Radar: ein fertiges Radar sieht weit, eine Radar-Baustelle nur ihre Umgebung
#[test]
fn radar_sees_far() {
    use crate::construction::spawn_structure;
    use crate::fog::RADAR_SIGHT;
    use crate::sim::{update_sight, SimClock, SimSight};
    let mut app = app();
    app.init_resource::<SimClock>();
    app.init_resource::<SimSight>();
    app.add_systems(Update, update_sight);
    let at = player_hq() + Vec3::new(10.0, 0.0, -10.0);
    let radar = app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
        let mut c = world.commands();
        spawn_structure(&mut c, &kit, PLAYER, BuildingKind::Radar, at, None)
    });
    app.world_mut().flush();
    let far = at + Vec3::new(RADAR_SIGHT - 5.0, 0.0, 0.0);
    app.update();
    assert!(!app.world().resource::<SimSight>().sees(PLAYER, far), "Baustelle sieht schon weit");
    app.world_mut().entity_mut(radar).remove::<Construction>();
    app.world_mut().resource_mut::<SimSight>().ready = false;
    app.update();
    assert!(app.world().resource::<SimSight>().sees(PLAYER, far), "fertiges Radar sieht nicht weit");
}

/// Graber: unter der Erde nicht angreifbar, zieht unter einer Mauer hindurch, wird vom Radar
/// geortet und taucht am Ziel auf, um es anzugreifen
#[test]
fn graber_digs_under_walls_and_surfaces() {
    use crate::aliens::{dig, Burrowed, Detected};
    use crate::construction::spawn_structure;
    use crate::world::spawn_unit;
    let mut app = app();
    app.add_systems(Update, (snapshot, dig).chain());
    spawn_hq(&mut app, PLAYER, player_hq());
    let start = player_hq() + Vec3::new(30.0, 0.0, -30.0);
    let hq = app.world_mut().query_filtered::<Entity, With<Hq>>().single(app.world()).unwrap();
    let (digger, radar) = app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
        let mut c = world.commands();
        // Mauerstück quer auf dem Weg
        let mid = (start + player_hq()) * 0.5;
        for k in -3..=3 {
            spawn_structure(&mut c, &kit, PLAYER, BuildingKind::Mauer, mid + Vec3::new(k as f32 * 1.4, 0.0, k as f32 * 1.4), None);
        }
        let r = spawn_structure(&mut c, &kit, PLAYER, BuildingKind::Radar, player_hq() + Vec3::new(-8.0, 0.0, 8.0), None);
        let d = spawn_unit(&mut c, &kit, ENEMY, UnitKind::Graber, start);
        c.entity(d).insert(Burrowed { target: hq });
        (d, r)
    });
    app.world_mut().flush();
    app.world_mut().entity_mut(radar).remove::<Construction>();
    let mut detected = false;
    let mut steps = 0;
    while app.world().get::<Burrowed>(digger).is_some() && steps < 300 {
        app.update();
        steps += 1;
        assert!(app.world().resource::<Snapshot>().get(&digger).is_none() || app.world().get::<Burrowed>(digger).is_none(), "eingegraben angreifbar");
        detected |= app.world().get::<Detected>(digger).is_some();
    }
    assert!(app.world().get::<Burrowed>(digger).is_none(), "taucht nicht auf");
    let pos = app.world().get::<Transform>(digger).unwrap().translation;
    assert!(flat(pos).distance(flat(player_hq())) < 4.8 + 3.0, "taucht zu weit weg auf: {pos}");
    assert_eq!(app.world().get::<AttackTarget>(digger).map(|t| t.0), Some(hq), "greift das Ziel nicht an");
    assert!(detected, "das Radar ortet ihn nicht");
    // ab der vierten Finsternis gehören Graber zur Welle
    assert_eq!(crate::aliens::graber_count(3, 20), 0);
    assert!(crate::aliens::graber_count(4, 20) >= 1);
}

/// Ein selbst gewähltes Gebäudeziel wird aufgegeben, sobald eine feindliche Einheit in Reichweite
/// ist: sonst schießen Panzer auf eine Fabrik, während Gegner sie zerlegen
#[test]
fn units_switch_from_buildings_to_attackers() {
    use crate::units::auto_target;
    let mut app = app();
    app.add_systems(Update, (snapshot, auto_target).chain());
    let tank = unit(&mut app, PLAYER, UnitKind::Panzer, Vec3::new(0.0, 0.0, 0.0), 1.0);
    app.world_mut().entity_mut(tank).insert((MoveTo(Vec3::new(60.0, 0.0, 0.0)), AttackMove));
    let factory = app
        .world_mut()
        .spawn((Transform::from_translation(terrain::on_ground(Vec3::new(10.0, 0.0, 0.0))), ENEMY, Health { hp: 900.0, max: 900.0 }, Building { radius: 2.5 }, Structure(BuildingKind::Fabrik)))
        .id();
    app.update();
    assert_eq!(app.world().get::<AttackTarget>(tank).map(|a| a.0), Some(factory), "nimmt die Fabrik");
    let raider = unit(&mut app, ENEMY, UnitKind::Panzer, Vec3::new(-8.0, 0.0, 3.0), 1.0);
    app.update();
    app.update();
    assert_eq!(app.world().get::<AttackTarget>(tank).map(|a| a.0), Some(raider), "bleibt an der Fabrik");
    // ein befohlenes Ziel bleibt
    app.world_mut().entity_mut(tank).remove::<AutoTarget>().insert(AttackTarget(factory));
    app.update();
    assert_eq!(app.world().get::<AttackTarget>(tank).map(|a| a.0), Some(factory), "Befehl übergangen");
}

/// Stehende Einheiten helfen Nachbarn, die gerade kämpfen, auch wenn der Gegner noch außerhalb
/// ihrer eigenen Sicht ist
#[test]
fn idle_units_help_fighting_neighbours() {
    use crate::units::auto_target;
    let mut app = app();
    app.add_systems(Update, (snapshot, auto_target).chain());
    let front = unit(&mut app, PLAYER, UnitKind::Panzer, Vec3::new(0.0, 0.0, 0.0), 1.0);
    let back = unit(&mut app, PLAYER, UnitKind::Panzer, Vec3::new(12.0, 0.0, 0.0), 1.0);
    let held = unit(&mut app, PLAYER, UnitKind::Panzer, Vec3::new(10.0, 0.0, 5.0), 1.0);
    app.world_mut().entity_mut(held).insert(HoldPosition);
    let raider = unit(&mut app, ENEMY, UnitKind::Panzer, Vec3::new(-14.0, 0.0, 0.0), 1.0);
    app.update();
    assert_eq!(app.world().get::<AttackTarget>(front).map(|a| a.0), Some(raider));
    app.update();
    assert_eq!(app.world().get::<AttackTarget>(back).map(|a| a.0), Some(raider), "hilft nicht");
    assert!(app.world().get::<Leash>(back).is_some(), "ohne Leine verfolgt er beliebig weit");
    assert!(app.world().get::<AttackTarget>(held).is_none(), "verlässt die gehaltene Stellung");
}

/// Hänger suchen (läuft nur auf Wunsch): eine Partie mit Wegsuche und Spielerangriffen; meldet
/// Einheiten, die mit Fahr- oder Angriffsbefehl 10 s lang kaum vorankommen.
/// `cargo test --release stuck_units_report -- --ignored --nocapture`
#[test]
#[ignore]
fn stuck_units_report() {
    use crate::orders::{follow_orders, issue_group_move, Member};
    use crate::units::{auto_target, combat};
    use crate::world::spawn_unit;
    use std::collections::HashMap as Map;
    for (seed, diff) in [crate::frame::Difficulty::Leicht, crate::frame::Difficulty::Normal].into_iter().enumerate() {
        let mut app = match_app(Some(diff));
        app.init_resource::<crate::nav::NavGrid>().init_resource::<crate::nav::PathQueue>();
        app.add_systems(Update, crate::nav::update_grid.after(snapshot).before(auto_target));
        app.add_systems(Update, (follow_orders, crate::nav::plan_paths).chain().after(combat).before(movement));
        app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
            let mut c = world.commands();
            let kinds = [UnitKind::Panzer, UnitKind::Panzer, UnitKind::Werfer, UnitKind::Werfer, UnitKind::Bollwerk, UnitKind::Haubitze, UnitKind::Spaeher, UnitKind::Panzer];
            for (i, k) in kinds.iter().enumerate() {
                spawn_unit(&mut c, &kit, PLAYER, *k, player_hq() + Vec3::new(-6.0 + (i % 4) as f32 * 3.0, 0.0, 8.0 + (i / 4) as f32 * 3.0));
            }
        });
        app.world_mut().flush();
        // Lage und Ziel (Fahrziel bzw. Angriffsziel) bei der letzten Messung
        let mut last: Map<Entity, (Vec3, Option<Vec3>, Option<Entity>)> = Map::new();
        let mut stuck: Map<String, u32> = Map::new();
        let mut examples: Vec<String> = Vec::new();
        for step in 0..9000 {
            // Spieler: ab 2 min alle 60 s Angriffsmarsch der ganzen Armee aufs gegnerische HQ
            if step >= 1200 && step % 600 == 0 {
                let mut q = app.world_mut().query::<(Entity, &Transform, &Team, &Unit, Has<Weapon>, Has<Harvester>)>();
                let ms: Vec<Member> = q
                    .iter(app.world())
                    .filter(|(_, _, t, u, w, _)| **t == PLAYER && *w && !u.kind.is_worker())
                    .map(|(e, t, _, u, w, h)| Member { e, pos: t.translation, speed: u.speed, radius: u.radius, armed: w, harvester: h })
                    .collect();
                if !ms.is_empty() {
                    let mut c = app.world_mut().commands();
                    issue_group_move(&mut c, &ms, enemy_hq(), None, crate::orders::MoveKind::AttackMove, false);
                    app.world_mut().flush();
                }
            }
            app.update();
            if *app.world().resource::<Outcome>() != Outcome::Running {
                println!("seed {seed}: Ende nach {} s: {:?}", step / 10, app.world().resource::<Outcome>());
                break;
            }
            if step % 100 != 0 {
                continue;
            }
            // gerade erteilte Befehle nicht als Hänger zählen
            if step >= 1200 && step % 600 == 0 {
                last.clear();
            }
            let snap_pos: Map<Entity, (Vec3, f32, bool, bool, Team)> = {
                let mut q = app.world_mut().query::<(Entity, &Transform, &Team, Option<&Building>, Option<&Structure>, Option<&Unit>)>();
                q.iter(app.world())
                    .map(|(e, t, team, b, s, u)| {
                        let wall = s.is_some_and(|s| matches!(s.0, BuildingKind::Mauer | BuildingKind::Tor));
                        (e, (t.translation, b.map_or(u.map_or(1.0, |u| u.radius), |b| b.radius), b.is_some(), wall, *team))
                    })
                    .collect()
            };
            let now_units: Vec<(Entity, Vec3)> = {
                let mut q = app.world_mut().query_filtered::<(Entity, &Transform), With<Unit>>();
                q.iter(app.world()).map(|(e, t)| (e, t.translation)).collect()
            };
            let now_units: Vec<(&Entity, &Vec3)> = now_units.iter().map(|(e, p)| (e, p)).collect();
            let mut q = app.world_mut().query::<(Entity, &Transform, &Team, &Unit, Option<&MoveTo>, Option<&AttackTarget>, Option<&Weapon>, Option<&crate::nav::Path>, Has<AttackMove>, Option<&crate::ai::AiRole>)>();
            let mut now: Map<Entity, (Vec3, Option<Vec3>, Option<Entity>)> = Map::new();
            for (e, t, team, u, mv, atk, w, path, amove, role) in q.iter(app.world()) {
                now.insert(e, (t.translation, mv.map(|m| m.0), atk.map(|a| a.0)));
                // Sammler fahren in ~10 s eine ganze Runde: im 10-s-Fenster kein Maß für Hänger
                if (mv.is_none() && atk.is_none()) || u.kind == UnitKind::Sammler {
                    continue;
                }
                let Some((prev, prev_goal, prev_target)) = last.get(&e) else { continue };
                if flat(t.translation).distance(flat(*prev)) > 1.0 {
                    continue;
                }
                // nur wer schon bei der letzten Messung dasselbe Ziel hatte: ein gerade erteilter
                // Befehl ist kein Hänger
                let same_goal = match (mv, prev_goal) {
                    (Some(m), Some(pg)) => flat(m.0 - *pg).length() < 2.0,
                    _ => false,
                };
                let same_target = atk.is_some_and(|a| Some(a.0) == *prev_target);
                if !same_goal && !same_target {
                    continue;
                }
                let (what, detail) = match (atk, w) {
                    (Some(a), Some(w)) => {
                        let Some((tp, tr, tb, tw, _)) = snap_pos.get(&a.0) else { continue };
                        let d = flat(*tp).distance(flat(t.translation)) - tr;
                        if d <= w.range {
                            continue; // schießt
                        }
                        let tk = if *tw { "Mauer" } else if *tb { "Gebäude" } else { "Einheit" };
                        (format!("Angriff auf {tk}{}", if amove { " (Marsch)" } else { "" }), format!("Abstand {d:.1} > Reichweite {:.1}", w.range))
                    }
                    _ => {
                        let g = mv.map(|m| m.0).unwrap_or_default();
                        (format!("Fahrt{}", if amove { " (Marsch)" } else { "" }), format!("Ziel {:.1} m entfernt", flat(g).distance(flat(t.translation))))
                    }
                };
                let who = format!("{} {:?}{}", if *team == PLAYER { "Spieler" } else { "KI" }, u.kind, role.map_or(String::new(), |r| format!(" [{r:?}]")));
                let key = format!("{who}: {what}");
                *stuck.entry(key.clone()).or_default() += 1;
                if examples.len() < 40 {
                    let near = snap_pos
                        .values()
                        .filter(|(_, _, b, _, _)| *b)
                        .map(|(bp, br, _, wall, bt)| (flat(*bp).distance(flat(t.translation)) - br, *wall, *bt == *team))
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map_or(String::new(), |(d, w, own)| format!(", nächstes {}{} {d:.1} m", if own { "eigenes " } else { "fremdes " }, if w { "Mauerstück" } else { "Gebäude" }));
                    let crowd = now_units.iter().filter(|(oe, op)| **oe != e && flat(**op).distance(flat(t.translation)) < 3.5).count();
                    let p = path.map_or("kein Weg".to_string(), |p| format!("Weg {} Ecken, erreichbar {}", p.corners.len(), p.reached)) + &near + &format!(", {crowd} Einheiten in 3,5 m");
                    examples.push(format!("  t={:>4}s {key}, {detail}, bei ({:.0},{:.0}), {p}", step / 10, t.translation.x, t.translation.z));
                }
            }
            last = now;
        }
        println!("seed {seed}: Hänger (je 10-s-Fenster):");
        let mut list: Vec<_> = stuck.into_iter().collect();
        list.sort_by_key(|e| std::cmp::Reverse(e.1));
        for (k, n) in list.iter().take(20) {
            println!("  {n:>4} × {k}");
        }
        for ex in &examples {
            println!("{ex}");
        }
    }
}

/// Nahkämpfer erreichen Gebäude: Das Wegnetz lässt sie nur bis kurz vor den Rand, ihre Reichweite
/// muss trotzdem genügen. Sonst stehen sie vor dem Ziel und greifen nie an.
#[test]
fn melee_units_reach_buildings() {
    use crate::units::{combat, projectiles};
    use crate::world::spawn_unit;
    for kind in [UnitKind::Schwaermer, UnitKind::Graber, UnitKind::Koloss, UnitKind::Panzer] {
        let mut app = nav_app();
        app.add_systems(Update, (combat, projectiles).chain().after(snapshot).before(movement));
        spawn_hq(&mut app, PLAYER, player_hq());
        let hq = {
            let mut q = app.world_mut().query_filtered::<Entity, With<Hq>>();
            q.single(app.world()).unwrap()
        };
        let e = app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
            let mut c = world.commands();
            let e = spawn_unit(&mut c, &kit, ENEMY, kind, player_hq() + Vec3::new(18.0, 0.0, -14.0));
            c.entity(e).insert(AttackTarget(hq));
            e
        });
        app.world_mut().flush();
        for _ in 0..300 {
            app.update();
        }
        let hp = app.world().get::<Health>(hq).unwrap().hp;
        let d = flat(pos_of(&app, e)).distance(flat(player_hq())) - 4.8;
        assert!(hp < 3000.0, "{kind:?} greift das HQ nicht an: steht {d:.2} m vor dem Rand");
    }
}

/// Ein Zielpunkt dicht an einem Gebäude ist nicht ganz erreichbar: die Einheit hält trotzdem an,
/// statt endlos gegen den Rand zu schieben
#[test]
fn unit_stops_when_goal_is_hugging_a_building() {
    let mut app = nav_app();
    let b = Vec3::new(0.0, 0.0, 0.0);
    app.world_mut().spawn((Transform::from_translation(terrain::on_ground(b)), ENEMY, Health { hp: 500.0, max: 500.0 }, Building { radius: 3.0 }, Structure(BuildingKind::Fabrik)));
    let tank = unit(&mut app, ENEMY, UnitKind::Werfer, Vec3::new(14.0, 0.0, 0.0), 1.0);
    app.world_mut().entity_mut(tank).insert(MoveTo(Vec3::new(3.6, 0.0, 0.0)));
    for _ in 0..150 {
        app.update();
    }
    let d = flat(pos_of(&app, tank)).distance(Vec3::new(3.6, 0.0, 0.0));
    assert!(app.world().get::<MoveTo>(tank).is_none(), "schiebt nach 15 s noch ({d:.1} m vor dem Ziel)");
    assert!(d < 3.6, "hält zu früh an: {d:.1} m");
}

/// Fernkämpfer greifen ein Gebäude hinter einem anderen an: sie fahren an den Rand heran, bis sie in
/// Reichweite sind, statt am gesperrten Mittelpunkt knapp außer Reichweite hängen zu bleiben
#[test]
fn ranged_units_reach_building_targets() {
    use crate::units::{combat, projectiles};
    use crate::world::spawn_unit;
    for kind in [UnitKind::Werfer, UnitKind::Panzer, UnitKind::Haubitze, UnitKind::Schwaermer] {
        let mut app = nav_app();
        app.add_systems(Update, (combat, projectiles).chain().after(snapshot).before(movement));
        // Ziel hinter einem großen eigenen Gebäude (aus Sicht der Angreifer)
        spawn_hq(&mut app, PLAYER, Vec3::new(0.0, 0.0, 0.0));
        let target = app
            .world_mut()
            .spawn((Transform::from_translation(terrain::on_ground(Vec3::new(-9.0, 0.0, 0.0))), PLAYER, Health { hp: 600.0, max: 600.0 }, Building { radius: 2.5 }, Structure(BuildingKind::Fabrik)))
            .id();
        let e = app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
            let mut c = world.commands();
            let e = spawn_unit(&mut c, &kit, ENEMY, kind, Vec3::new(40.0, 0.0, 3.0));
            c.entity(e).insert(AttackTarget(target));
            e
        });
        app.world_mut().flush();
        for _ in 0..400 {
            app.update();
        }
        let hp = app.world().get::<Health>(target).map_or(0.0, |h| h.hp);
        let p = pos_of(&app, e);
        assert!(hp < 600.0, "{kind:?} trifft das Gebäude nicht, steht bei ({:.1},{:.1})", p.x, p.z);
    }
}

/// Leistung im großen Gefecht: je Seite viele Einheiten mit Wegsuche, Zeit je System und Tick.
/// `cargo test big_battle_timing -- --ignored --nocapture` (N=Einheiten je Seite, FAR=1 große Karte,
/// SCALE=2.0 noch größer)
#[test]
#[ignore]
fn big_battle_timing() {
    use crate::orders::{follow_orders, issue_group_move, Member};
    use crate::units::{auto_target, combat, deaths, projectiles};
    use crate::world::spawn_unit;
    let n: usize = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(120);
    // FAR=1: große Kolonie-Karte, beide Seiten starten an ihrem Rand (lange Wege wie bei einer Welle)
    let far = std::env::var("FAR").is_ok_and(|v| v == "1");
    if far {
        set_map_scale(std::env::var("SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1.5));
    }
    let mut app = app();
    let mut meshes = Assets::<Mesh>::default();
    let mut mats = Assets::<StandardMaterial>::default();
    let mut images = Assets::<Image>::default();
    app.insert_resource(crate::fx::FxKit::new(&mut meshes, &mut mats, &mut images));
    app.init_resource::<crate::nav::NavGrid>().init_resource::<crate::nav::PathQueue>();
    app.insert_resource(Stock([[2000, 1000], [2000, 1000]]));
    spawn_hq(&mut app, PLAYER, player_hq());
    spawn_hq(&mut app, ENEMY, enemy_hq());
    spawn_fields(&mut app);
    let kinds = [UnitKind::Panzer, UnitKind::Panzer, UnitKind::Werfer, UnitKind::Bollwerk, UnitKind::Haubitze, UnitKind::Spaeher];
    app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
        let mut c = world.commands();
        let k = if far { 0.85 } else { 0.35 };
        for (team, base) in [(PLAYER, player_hq() * k), (ENEMY, enemy_hq() * k)] {
            for i in 0..n {
                let off = Vec3::new((i % 12) as f32 * 3.0 - 16.0, 0.0, (i / 12) as f32 * 3.0 - 10.0);
                spawn_unit(&mut c, &kit, team, kinds[i % kinds.len()], base + off);
            }
        }
    });
    app.world_mut().flush();
    for (team, goal) in [(PLAYER, enemy_hq()), (ENEMY, player_hq())] {
        let mut q = app.world_mut().query::<(Entity, &Transform, &Team, &Unit, Has<Weapon>)>();
        let ms: Vec<Member> = q
            .iter(app.world())
            .filter(|r| *r.2 == team)
            .map(|(e, t, _, u, w)| Member { e, pos: t.translation, speed: u.speed, radius: u.radius, armed: w, harvester: false })
            .collect();
        let mut c = app.world_mut().commands();
        issue_group_move(&mut c, &ms, goal, None, crate::orders::MoveKind::AttackMove, false);
        app.world_mut().flush();
    }
    let world = app.world_mut();
    let systems = [
        ("snapshot", world.register_system(snapshot)),
        ("update_grid", world.register_system(crate::nav::update_grid)),
        ("enemy_ai", world.register_system(crate::ai::enemy_ai)),
        ("ai_tactics", world.register_system(crate::ai::ai_tactics)),
        ("auto_target", world.register_system(auto_target)),
        ("combat", world.register_system(combat)),
        ("follow_orders", world.register_system(follow_orders)),
        ("plan_paths", world.register_system(crate::nav::plan_paths)),
        ("movement", world.register_system(movement)),
        ("separation", world.register_system(separation)),
        ("projectiles", world.register_system(projectiles)),
        ("deaths", world.register_system(deaths)),
    ];
    let mut spent = vec![std::time::Duration::ZERO; systems.len()];
    let mut worst = vec![std::time::Duration::ZERO; systems.len()];
    let ticks = 600;
    let mut alive_mid = 0;
    for tick in 0..ticks {
        world.resource_mut::<Time>().advance_by(std::time::Duration::from_secs_f32(crate::sim::DT));
        for (i, (_, id)) in systems.iter().enumerate() {
            let t0 = std::time::Instant::now();
            world.run_system(*id).unwrap();
            let el = t0.elapsed();
            spent[i] += el;
            worst[i] = worst[i].max(el);
        }
        world.flush();
        if tick == ticks / 2 {
            alive_mid = world.query::<&Unit>().iter(world).count();
        }
    }
    let total: std::time::Duration = spent.iter().sum();
    println!("{n} Einheiten je Seite, {ticks} Ticks, Mitte noch {alive_mid} am Leben");
    println!("gesamt {:.2} ms je Tick", total.as_secs_f64() * 1000.0 / ticks as f64);
    let mut rows: Vec<_> = systems.iter().map(|s| s.0).zip(spent).zip(worst).collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.0 .1));
    for ((name, d), w) in rows {
        println!("  {name:<14} {:>7.3} ms, schlimmster Tick {:>7.2} ms", d.as_secs_f64() * 1000.0 / ticks as f64, w.as_secs_f64() * 1000.0);
    }
    set_map_scale(1.0);
}

// ------------------------------------------------------------------ Befehle und Kampf im Zusammenspiel

/// Befehle, Kampf, Wegsuche und Sammler in der Reihenfolge des Spiels
fn order_app() -> App {
    use crate::fx::FxKit;
    let mut app = app();
    let (mut meshes, mut mats, mut images) = (Assets::<Mesh>::default(), Assets::<StandardMaterial>::default(), Assets::<Image>::default());
    app.insert_resource(FxKit::new(&mut meshes, &mut mats, &mut images))
        .insert_resource(Stock([[0, 0], [0, 0]]))
        .init_resource::<crate::nav::NavGrid>()
        .init_resource::<crate::nav::PathQueue>()
        .init_resource::<crate::net::cmd::TickCmds>()
        .add_message::<crate::construction::RebuildRequest>()
        .add_systems(
            Update,
            (
                crate::net::cmd::apply_cmds,
                snapshot,
                crate::nav::update_grid,
                crate::units::auto_target,
                crate::units::combat,
                follow_orders,
                crate::nav::plan_paths,
                movement,
                separation,
                harvest,
                crate::units::projectiles,
                crate::units::deaths,
                crate::fx::update_collapse,
            )
                .chain(),
        );
    app
}

fn give(app: &mut App, cmd: crate::net::cmd::Cmd) {
    app.world_mut().resource_mut::<crate::net::cmd::TickCmds>().0.push((PLAYER, cmd));
}

fn march(x: f32, kind: MoveKind, queue: bool) -> crate::net::cmd::Cmd {
    crate::net::cmd::Cmd::Move { units: vec![NetId(1)], target: Vec3::new(x, 0.0, 0.0), line: None, kind, queue }
}

/// Einheit des Spielers mit NetId 1, die nicht stirbt
fn ordered_unit(app: &mut App, kind: UnitKind, pos: Vec3) -> Entity {
    let e = unit(app, PLAYER, kind, pos, 1.0);
    app.world_mut().entity_mut(e).insert((NetId(1), Health { hp: 5000.0, max: 5000.0 }));
    e
}

/// Unbewaffneter Gegner als Zielscheibe
fn dummy(app: &mut App, pos: Vec3, hp: f32) -> Entity {
    let e = unit(app, ENEMY, UnitKind::Pionier, pos, 1.0);
    app.world_mut().entity_mut(e).remove::<Weapon>().insert(Health { hp, max: hp });
    e
}

fn alive(app: &App, e: Entity) -> bool {
    app.world().get_entity(e).is_ok()
}

/// Gefecht am ersten Wegpunkt: danach geht der angehängte Angriffsmarsch bis zum Ziel weiter,
/// auch nach einem zweiten Gefecht unterwegs (früher zog die alte Leine die Einheit zurück)
#[test]
fn queued_attack_march_survives_fights_on_the_way() {
    let mut app = order_app();
    let tank = ordered_unit(&mut app, UnitKind::Panzer, Vec3::new(-40.0, 0.0, 0.0));
    let (a, b) = (dummy(&mut app, Vec3::new(-15.0, 0.0, 0.0), 60.0), dummy(&mut app, Vec3::new(12.0, 0.0, 0.0), 60.0));
    give(&mut app, march(-25.0, MoveKind::Move, false));
    give(&mut app, march(30.0, MoveKind::AttackMove, true));
    for _ in 0..700 {
        app.update();
    }
    assert!(!alive(&app, a) && !alive(&app, b));
    let end = flat(pos_of(&app, tank));
    assert!(end.distance(Vec3::new(30.0, 0.0, 0.0)) < 3.0, "Marsch abgebrochen bei {end}");
}

/// Stehende Einheiten verfolgen weiterhin nur ein Stück und kehren an ihren Platz zurück
#[test]
fn standing_units_still_return_to_their_post() {
    let mut app = order_app();
    let start = Vec3::new(-30.0, 0.0, 0.0);
    let tank = ordered_unit(&mut app, UnitKind::Panzer, start);
    let bait = dummy(&mut app, start + Vec3::new(12.0, 0.0, 0.0), 50_000.0);
    app.world_mut().get_mut::<Unit>(bait).unwrap().speed = 9.0;
    app.world_mut().entity_mut(bait).insert(MoveTo(Vec3::new(60.0, 0.0, 0.0)));
    let mut far = 0.0f32;
    for _ in 0..500 {
        app.update();
        far = far.max(pos_of(&app, tank).distance(start));
    }
    let end = flat(pos_of(&app, tank)).distance(start);
    assert!(far > 5.0 && far < LEASH + 5.0 && end < 3.0, "weitester Abstand {far:.1}, am Ende {end:.1}");
}

/// Angriffsbefehl auf ein eingemauertes Gebäude: nach dem Durchbruch fällt auch das Gebäude
#[test]
fn attack_order_continues_after_breaching_the_wall() {
    let mut app = order_app();
    let center = Vec3::new(10.0, 0.0, 0.0);
    let corner = |k: usize| center + [Vec3::new(-13.0, 0.0, -13.0), Vec3::new(13.0, 0.0, -13.0), Vec3::new(13.0, 0.0, 13.0), Vec3::new(-13.0, 0.0, 13.0)][k % 4];
    for k in 0..4 {
        for e in spawn_wall_line(&mut app, ENEMY, corner(k), corner(k + 1)) {
            app.world_mut().get_mut::<Health>(e).unwrap().hp = 40.0;
        }
    }
    let house = app
        .world_mut()
        .spawn((Transform::from_translation(terrain::on_ground(center)), ENEMY, Health { hp: 200.0, max: 200.0 }, Building { radius: 2.5 }, Structure(BuildingKind::Wohnmodul), NetId(9)))
        .id();
    let tank = ordered_unit(&mut app, UnitKind::Panzer, Vec3::new(-25.0, 0.0, 0.0));
    give(&mut app, crate::net::cmd::Cmd::Attack { units: vec![NetId(1)], target: NetId(9), queue: false });
    for _ in 0..900 {
        app.update();
        if !alive(&app, house) {
            break;
        }
    }
    assert!(!alive(&app, house), "Angriff nach dem Mauerdurchbruch vergessen");
    app.update();
    assert!(app.world().get::<Breach>(tank).is_none());
}

/// Shift + Rechtsklick auf Gegner und Felder hängt an, statt den laufenden Befehl zu ersetzen
#[test]
fn attack_and_harvest_orders_can_be_queued() {
    use crate::net::cmd::Cmd;
    let mut app = order_app();
    let tank = ordered_unit(&mut app, UnitKind::Panzer, Vec3::new(-40.0, 0.0, 0.0));
    // außer Sicht der Wegpunkte, damit ihn nur der Befehl findet
    let foe = dummy(&mut app, Vec3::new(20.0, 0.0, 30.0), 60.0);
    app.world_mut().entity_mut(foe).insert(NetId(9));
    give(&mut app, march(-20.0, MoveKind::Move, false));
    give(&mut app, Cmd::Attack { units: vec![NetId(1)], target: NetId(9), queue: true });
    give(&mut app, march(-10.0, MoveKind::Move, true));
    app.update();
    assert!(app.world().get::<MoveTo>(tank).is_some() && app.world().get::<AttackTarget>(tank).is_none(), "laufender Befehl ersetzt");
    for _ in 0..900 {
        app.update();
    }
    assert!(!alive(&app, foe), "angehängter Angriff nicht ausgeführt");
    assert!(flat(pos_of(&app, tank)).distance(Vec3::new(-10.0, 0.0, 0.0)) < 3.0, "Befehl nach dem Angriff fehlt");

    let mut app = order_app();
    spawn_hq(&mut app, PLAYER, player_hq());
    let node = spawn_node(&mut app, player_hq() + Vec3::new(14.0, 0.0, 0.0), ResKind::Ferrit);
    app.world_mut().entity_mut(node).insert(NetId(9));
    let s = ordered_unit(&mut app, UnitKind::Sammler, player_hq() + Vec3::new(25.0, 0.0, 0.0));
    let stop = player_hq() + Vec3::new(35.0, 0.0, 0.0);
    give(&mut app, Cmd::Move { units: vec![NetId(1)], target: stop, line: None, kind: MoveKind::Move, queue: false });
    give(&mut app, Cmd::Harvest { units: vec![NetId(1)], node: NetId(9), queue: true });
    let mut near = f32::MAX;
    for _ in 0..500 {
        app.update();
        near = near.min(flat(pos_of(&app, s)).distance(flat(stop)));
    }
    assert!(near < 2.0, "erst zum Wegpunkt (kam nur auf {near:.1} m heran)");
    let h = app.world().get::<Harvester>(s).unwrap();
    assert!(h.node == Some(node) && !h.auto && app.world().resource::<Stock>().0[0][0] > 0, "dann das befohlene Feld");
}

/// Ein beladener Sammler, der auf ein anderes Feld soll, lädt erst ab
#[test]
fn harvester_keeps_its_cargo_when_sent_to_another_field() {
    let mut app = order_app();
    spawn_hq(&mut app, PLAYER, player_hq());
    let node = spawn_node(&mut app, player_hq() + Vec3::new(14.0, 0.0, 0.0), ResKind::Plasma);
    app.world_mut().entity_mut(node).insert(NetId(9));
    let s = ordered_unit(&mut app, UnitKind::Sammler, player_hq() + Vec3::new(20.0, 0.0, -8.0));
    app.world_mut().entity_mut(s).insert(Harvester { state: HarvestState::Returning, node: None, cargo: 20, cargo_kind: ResKind::Ferrit, auto: true });
    give(&mut app, crate::net::cmd::Cmd::Harvest { units: vec![NetId(1)], node: NetId(9), queue: false });
    for _ in 0..400 {
        app.update();
        if app.world().resource::<Stock>().0[0][1] > 0 {
            break;
        }
    }
    let stock = app.world().resource::<Stock>().0[0];
    assert!(stock[0] == 20 && stock[1] > 0, "Ladung verloren oder Feld vergessen: {stock:?}");
}

/// „Stopp" hält einen Sammler an, bis er wieder einen Befehl bekommt
#[test]
fn stopped_harvester_waits_for_orders() {
    use crate::net::cmd::Cmd;
    let mut app = order_app();
    spawn_hq(&mut app, PLAYER, player_hq());
    let node = spawn_node(&mut app, player_hq() + Vec3::new(40.0, 0.0, 0.0), ResKind::Ferrit);
    app.world_mut().entity_mut(node).insert(NetId(9));
    let s = ordered_unit(&mut app, UnitKind::Sammler, player_hq() + Vec3::new(12.0, 0.0, 0.0));
    for _ in 0..10 {
        app.update();
    }
    give(&mut app, Cmd::Stop { units: vec![NetId(1)] });
    app.update();
    let p = pos_of(&app, s);
    for _ in 0..100 {
        app.update();
    }
    assert!(pos_of(&app, s).distance(p) < 0.5, "fährt nach „Stopp“ weiter");
    give(&mut app, Cmd::Harvest { units: vec![NetId(1)], node: NetId(9), queue: false });
    for _ in 0..300 {
        app.update();
    }
    assert!(app.world().resource::<Stock>().0[0][0] > 0, "baut nach neuem Befehl nicht ab");
}

/// Waffen laden auch ohne Ziel nach
#[test]
fn weapons_reload_without_a_target() {
    let mut app = order_app();
    let tank = ordered_unit(&mut app, UnitKind::Panzer, Vec3::ZERO);
    app.world_mut().get_mut::<Weapon>(tank).unwrap().timer = 1.0;
    for _ in 0..15 {
        app.update();
    }
    assert_eq!(app.world().get::<Weapon>(tank).unwrap().timer, 0.0);
}

/// Ein Turm hängt nicht an einem Ziel knapp außer Reichweite, wenn ein anderes näher steht
#[test]
fn turret_ignores_targets_just_out_of_range() {
    let mut app = order_app();
    app.world_mut().resource_scope(|world, kit: Mut<ModelKit>| {
        crate::construction::spawn_finished_structure(&mut world.commands(), &kit, PLAYER, BuildingKind::Geschuetzturm, Vec3::ZERO, None);
    });
    app.world_mut().flush();
    let range = { app.world_mut().query_filtered::<&Weapon, With<Structure>>().single(app.world()).unwrap().range };
    // erst in Reichweite, dann einen halben Meter zu weit weg
    let far = dummy(&mut app, Vec3::new(range, 0.0, 0.0), 5000.0);
    let edge = range + app.world().get::<Unit>(far).unwrap().radius + 0.5;
    for _ in 0..5 {
        app.update();
    }
    app.world_mut().get_mut::<Transform>(far).unwrap().translation = terrain::on_ground(Vec3::new(edge, 0.0, 0.0));
    let near = dummy(&mut app, Vec3::new(0.0, 0.0, 9.0), 200.0);
    for _ in 0..150 {
        app.update();
    }
    assert!(app.world().get::<Health>(near).is_none_or(|h| h.hp < 200.0), "Turm schießt nicht auf den Gegner vor ihm");
}

/// Ein Bauknopf beendet ein angefangenes Versetzen, sonst würde das alte Gebäude dorthin versetzt
#[test]
fn choosing_a_building_ends_relocating() {
    let mut p = crate::construction::Placing::default();
    let old = (Entity::PLACEHOLDER, NetId(5));
    (p.kind, p.moving) = (Some(BuildingKind::Fabrik), Some(old));
    p.choose(BuildingKind::Geschuetzturm);
    assert!(p.kind == Some(BuildingKind::Geschuetzturm) && p.moving.is_none());
    p.choose(BuildingKind::Geschuetzturm);
    assert_eq!(p.kind, None, "noch einmal derselbe Knopf hebt die Wahl auf");
    // dieselbe Art wie das versetzte Gebäude: neu bauen
    (p.kind, p.moving) = (Some(BuildingKind::Fabrik), Some(old));
    p.choose(BuildingKind::Fabrik);
    assert!(p.kind == Some(BuildingKind::Fabrik) && p.moving.is_none());
}

/// Der Funkmast ist gesperrt, solange einer steht; versetzen lässt er sich trotzdem
#[test]
fn locked_buildings_can_still_be_relocated() {
    use crate::construction::Placing;
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).init_resource::<Placing>().init_resource::<crate::campaign::Unlocks>().add_systems(Update, crate::campaign::enforce_unlocks);
    app.world_mut().resource_mut::<crate::campaign::Unlocks>().buildings[0] = vec![BuildingKind::Fabrik];
    let mast = app.world_mut().spawn_empty().id();
    app.world_mut().resource_mut::<Placing>().kind = Some(BuildingKind::Funkmast);
    app.update();
    assert_eq!(app.world().resource::<Placing>().kind, None, "neu bauen geht nicht");
    {
        let mut p = app.world_mut().resource_mut::<Placing>();
        (p.kind, p.moving) = (Some(BuildingKind::Funkmast), Some((mast, NetId(5))));
    }
    app.update();
    assert_eq!(app.world().resource::<Placing>().kind, Some(BuildingKind::Funkmast));
}
