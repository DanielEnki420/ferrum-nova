//! Ferrum Nova – ein kleines Echtzeitstrategie-Spiel in Rust + Bevy.
//! Läuft nativ (Windows/macOS/Linux) und als WebAssembly im Browser.

// In Bevy üblich: Systeme mit vielen Parametern und komplexen Query-Typen
#![allow(clippy::too_many_arguments, clippy::type_complexity)]

mod ai;
mod aliens;
mod atmo;
mod audio;
mod buildings;
mod campaign;
mod colony;
mod components;
mod construction;
mod era;
mod frame;
mod fog;
mod fx;
mod halkyon;
mod hud;
mod input;
mod minimap;
mod models;
mod nav;
mod net;
mod orders;
mod resources;
mod sim;
mod sky;
mod splat;
mod terrain;
mod units;
mod vaar;
mod vegetation;
mod vehicles;
mod world;
mod save;
mod research;
#[cfg(test)]
mod sim_tests;

use bevy::prelude::*;
use components::*;

fn main() {
    let config = frame::MatchConfig::load();
    // vor allem anderen: Gelände, Wegenetz und Sicht richten sich nach der Kartengröße
    components::set_map_scale(config.map_scale());
    let low_mem = low_memory_mode();
    let mut app = App::new();
    app
        .set_error_handler(bevy::ecs::error::warn)
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Ferrum Nova".into(),
                // Im Browser: an das <canvas id="game"> der Webseite binden
                canvas: Some("#game".into()),
                fit_canvas_to_parent: true,
                prevent_default_event_handling: true,
                ..default()
            }),
            ..default()
        }).set(AssetPlugin {
            // Im Browser keine .meta-Dateien anfragen (spart 404-Anfragen)
            meta_check: bevy::asset::AssetMetaCheck::Never,
            ..default()
        }));
    // Standardschrift für alle Texte: vollständige Fira Mono (mit Umlauten, SIL Open Font License,
    // game/fonts). Bevys eingebaute Teilmenge kennt nur ASCII.
    app.world_mut()
        .resource_mut::<Assets<Font>>()
        .insert(AssetId::default(), Font::from_bytes(include_bytes!("../fonts/FiraMono-Regular.ttf").to_vec()))
        .expect("Standardschrift");
    app
        .add_plugins(MaterialPlugin::<splat::TerrainMaterial>::default())
        .add_plugins(MaterialPlugin::<vegetation::WindMaterial>::default())
        .add_plugins(UiMaterialPlugin::<era::RetroMaterial>::default())
        .insert_resource(era::Era::load())
        .insert_resource(era::LowMem(low_mem))
        .insert_resource(era::MaxDensity(max_density()))
        .add_plugins(bevy::diagnostic::FrameTimeDiagnosticsPlugin::default())
        .insert_resource(ClearColor(input::HAZE))
        .insert_resource(bevy::light::DirectionalLightShadowMap { size: if low_mem { 2048 } else { 4096 } })
        .insert_resource(Rng(0x2545_F491_4F6C_DD1D))
        .insert_resource(Stock([[200, 50], [200, 50]]))
        .init_resource::<Outcome>()
        .insert_resource(vaar::VaarMemory::load(&config))
        .init_resource::<vaar::VaarObs>()
        .insert_resource(sim::SimRules { duel: config.duell.is_some() })
        .insert_resource(match &config.duell {
            Some((room, key)) => net::Net::duel(room.clone(), key.clone()),
            None => net::Net::solo(),
        })
        .insert_resource(config)
        .insert_resource(audio::SoundPrefs::load())
        .init_resource::<audio::Sounds>()
        .add_message::<audio::PlaySfx>()
        .init_resource::<frame::Phase>()
        .init_resource::<fog::FogGrid>()
        .init_resource::<halkyon::Eclipse>()
        .init_resource::<frame::Stats>()
        .init_resource::<frame::HelpShown>()
        .init_resource::<frame::CampaignShown>()
        .init_resource::<campaign::Unlocks>()
        .init_resource::<units::Snapshot>()
        .init_resource::<input::CamRig>()
        .init_resource::<input::DragState>()
        .init_resource::<input::ControlGroups>()
        .init_resource::<input::Hover>()
        .init_resource::<input::ClickMode>()
        .init_resource::<nav::NavGrid>()
        .init_resource::<nav::PathQueue>()
        .init_resource::<orders::Alerts>()
        .init_resource::<ai::AiState>()
        .init_resource::<construction::Placing>()
        .add_message::<units::BuildRequest>()
        .add_message::<construction::PlaceRequest>()
        .add_message::<fx::FxEvent>()
        .add_systems(Startup, fog::setup_fog.before(world::setup_world).before(vegetation::setup_vegetation))
        .add_systems(Startup, (world::setup_world, input::setup_camera, hud::setup_hud, hud::setup_perf, minimap::setup_minimap, splat::load_terrain_textures, vegetation::setup_vegetation, atmo::setup_atmo, frame::setup_frame, frame::autostart))
        .add_systems(Startup, (colony::setup_colony, colony::setup_colony_hud.after(hud::setup_hud)))
        .add_systems(Startup, (research::setup_research, research::setup_research_panel.after(hud::setup_hud)))
        // Spielstand: vor dem Weltaufbau lesen, danach aufbauen (save.rs)
        .add_systems(Startup, (save::prepare_load.before(world::setup_world), save::apply_load.after(world::setup_world).after(colony::setup_colony).after(frame::autostart).after(research::setup_research), save::setup_save_ui.after(frame::setup_frame)))
        .add_systems(Update, colony::update_colony_hud)
        .add_systems(Startup, (campaign::setup_mission.after(world::setup_world), campaign::setup_mission_hud.after(hud::setup_hud), halkyon::setup_eclipse_hud.after(hud::setup_hud), vaar::setup_vaar_hud.after(hud::setup_hud)))
        // Eingabe: erzeugt Befehle (net::cmd::Outbox), danach rechnet der Takt die Ticks
        .add_systems(
            Update,
            (
                (
                    input::camera_control,
                    construction::building_actions,
                    construction::placement_input,
                    input::mouse_commands,
                    input::toggle_click_mode,
                    input::order_hotkeys,
                    input::control_groups,
                    input::select_army,
                    hud::build_hotkeys,
                    minimap::minimap_input,
                )
                    .chain()
                    .run_if(|p: Res<frame::Phase>| *p == frame::Phase::Playing),
                sim::drive,
            )
                .chain()
                .run_if(frame::playing),
        )
        .add_systems(Update, (net::poll, net::track_stall, sim::update_sight.run_if(|s: Res<sim::SimSight>| !s.ready)))
        .add_systems(First, sim::interp_restore)
        .add_systems(PostUpdate, sim::interp_apply.before(bevy::transform::TransformSystems::Propagate))
        .add_systems(
            Update,
            (
                input::hover,
                input::draw_overlays,
                input::draw_orders,
                orders::draw_markers,
                // wie die übrige Eingabe nicht unter dem Pausenmenü (im Duell läuft das Spiel dabei weiter)
                hud::build_buttons.run_if(frame::hud_input),
                frame::pause_keys.before(construction::placement_input),
                (frame::frame_buttons, frame::update_frame, frame::duel_flow),
                (save::save_game.after(frame::frame_buttons), research::research_panel.before(input::camera_control)),
                frame::menu_camera,
                campaign::enforce_unlocks,
                frame::hide_loading,
                (fog::update_fog, fog::hide_enemies).chain(),
                (audio::load_era_audio, audio::retry_audio, audio::fx_sounds, audio::game_sounds, audio::play_sounds, audio::apply_prefs).chain(),
                hud::update_hud,
                hud::update_selection_panel,
                hud::selection_cards.run_if(frame::hud_input),
                hud::scale_ui,
                hud::update_perf,
                minimap::update_minimap,
                splat::finish_terrain,
            ),
        )
        .add_systems(Update, (vaar::observe, vaar::conclude, vaar::taunts).chain().after(sim::drive).run_if(sim::solo))
        .add_systems(Update, ((era::era_keys, era::apply_era).chain(), (halkyon::update_eclipse, halkyon::eclipse_lights).chain().before(fog::update_fog)))
        // Optik: läuft auch nach Spielende weiter, damit Explosionen ausklingen
        .add_systems(
            Update,
            (
                fx::damage_smoke,
                fx::spawn_effects,
                fx::update_fx,
                fx::update_wrecks,
                fx::update_collapse,
                fx::ambient_fx,
                units::spin_wheels,
                (aliens::walk, aliens::pulse_nests),
                units::vehicle_visuals,
                models::pulse_lights,
                models::pulse_beacons,
                buildings::spin,
                construction::gate_doors,
                resources::shrink_nodes,
                resources::rise,
                input::update_shadows,
                input::update_focus,
                atmo::attach_field_glow,
                atmo::pulse_field_glow,
                atmo::update_dust,
            )
                .chain(),
        );
    sim::add_sim(&mut app);
    net::connect(&mut app);
    app.run();
}

/// Speichersparmodus (siehe `era::LowMem`): in Safari, das die Seite bei hohem Speicherverbrauch
/// neu lädt (nicht Chrome/Edge/Firefox, die sich teils auch "Safari" nennen). Mit `?spar=1` bzw.
/// `?spar=0` in der Adresse lässt er sich in jedem Browser ein- oder ausschalten.
fn low_memory_mode() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let Some(win) = web_sys::window() else { return false };
        let search = win.location().search().unwrap_or_default();
        if search.contains("spar=1") {
            return true;
        }
        if search.contains("spar=0") {
            return false;
        }
        let ua = win.navigator().user_agent().ok().unwrap_or_default();
        ua.contains("Safari") && !["Chrome", "Chromium", "CriOS", "FxiOS", "Edg", "Android"].iter().any(|x| ua.contains(x))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        false
    }
}

/// Höchste Pixeldichte des 3D-Bilds (siehe `era::MaxDensity`): `?scharf=1` = volle Dichte,
/// `?dichte=1.25` = eigener Wert (0,5 bis 4)
fn max_density() -> f32 {
    #[cfg(target_arch = "wasm32")]
    {
        let search = web_sys::window().and_then(|w| w.location().search().ok()).unwrap_or_default();
        density_from_query(&search)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        era::MaxDensity::DEFAULT
    }
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
fn density_from_query(search: &str) -> f32 {
    let mut out = era::MaxDensity::DEFAULT;
    for kv in search.trim_start_matches('?').split('&') {
        match kv.split_once('=') {
            Some(("scharf", "1")) => out = f32::INFINITY,
            Some(("dichte", v)) => {
                if let Ok(d) = v.parse::<f32>() {
                    out = d.clamp(0.5, 4.0);
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod density_tests {
    use super::density_from_query;

    #[test]
    fn density_comes_from_the_address() {
        assert_eq!(density_from_query(""), 1.5);
        assert_eq!(density_from_query("?d=schwer&auto=1"), 1.5);
        assert_eq!(density_from_query("?scharf=1"), f32::INFINITY);
        assert_eq!(density_from_query("?auto=1&dichte=1.25"), 1.25);
        assert_eq!(density_from_query("?dichte=9"), 4.0);
        assert_eq!(density_from_query("?dichte=abc"), 1.5);
    }
}
