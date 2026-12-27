//! ParaWorld Editor, a world editor built with Bevy.
// The crate is named like the program.
#![allow(non_snake_case)]
mod window_icon;
mod autosave;
mod history;
mod brush_presets;
mod shaping;
mod shaping_ui;
mod area_ops;
mod area_tool;
mod zone_layers;
mod points;
mod combine;
mod tools;
mod chunk_file;
mod parts;
mod collections;
mod palettes;
mod pen;
#[cfg(test)]
mod tool_check;
use wildstar_formats::area;
use wildstar_formats::zone::{MapDiscovery, ZoneTileCoords};
mod area_ui;
mod area_save;
mod zone_props;
mod npc_data;
mod terrain_tools;
mod terrain_layers;
mod cross_tile;
mod data_tool;
mod view_aids;
mod view_filters;
mod teleport;
mod regions;
mod heightmap;
mod terrain_extras;
mod npc_write;
mod world_db;
mod mcp;
mod mcp_tools;
mod bezgelor_npcs;
mod material_ui;
mod own_materials;
mod adjust;
mod erosion;
mod figures;
mod ground_preview;
mod ridge;
mod river_course;
mod patch;
mod parat;
mod own_map;
mod plants_ui;
mod play;
mod setup;
mod npc;
mod perf;
mod places;
mod client_data;
mod props;
mod m3_layers;
mod m3_skin;
mod prop_viewer;
mod terrain_splat;
mod splat_demo;
mod streaming;
mod terrain;
mod terrain_edit;
mod terrain_paint;
mod terrain_bundle;
mod clutter;
mod clutter_field;
mod clutter_native;
#[allow(dead_code)] // diffing of the former preview, kept with its tests
mod clutter_rebuild;
mod clutter_wind;
mod clutter_paint;
mod terrain_material;
mod texture_size;
mod layer_loader;
mod water;
mod prop_anim;
mod prop_edit;
mod prop_sets;
mod prop_snap;
mod glb;
mod godot_project;
mod debug_client;
mod thumbnails;
mod prop_tint;
mod shot;
mod slice_view;
mod sky;
mod sky_dome;
mod sky_cloud;
mod sky_model;
mod sky_fog;
mod world_color;
mod paraworld_icons;
mod brush_profile;
mod brush_decal;
mod new_area;
mod zone_sky;
mod zone_map;
mod water_tool;
mod zone_content;
mod file_menu;
mod ui_shell;
mod minimap;
mod originals;
mod strew;
mod style;
mod kit_line;
mod kit_links;
mod kit_palette;
mod own_kits;
mod landform;
mod room;
mod landform_ui;
use bevy::prelude::*;
use bevy::pbr::ExtendedMaterial;
use bevy::light::CascadeShadowConfigBuilder;
use bevy::camera::{CameraOutputMode, Hdr, Viewport};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::render::render_resource::BlendState;
use bevy::render::view::Msaa;
use std::path::Path;
use bevy_egui::{egui, EguiContexts, EguiGlobalSettings, EguiPlugin,
               EguiPrimaryContextPass, PrimaryEguiContext};

const PANEL: egui::Color32 = egui::Color32::from_rgb(228, 221, 205);
const PAPER: egui::Color32 = egui::Color32::from_rgb(243, 236, 222);
const EDGE: egui::Color32 = egui::Color32::from_rgb(147, 135, 125);
const INK: egui::Color32 = egui::Color32::from_rgb(65, 58, 54);

#[derive(Resource)]
struct ParaWorldState {
    /// Lets an AI client use the editor.
    mcp: mcp::Host,
    /// Step of the history now, and at the last save. The tools compare with the
    /// loaded tiles and know nothing of a save.
    change: u64,
    saved_change: Option<u64>,
    sky_unsaved: bool,
    file: file_menu::FileMenu,
    zone_sky: zone_sky::ZoneSky,
    zone_content: zone_content::ZoneContent,
    water_tool: water_tool::WaterTool,
    active: &'static str,
    /// "In Game" was pressed.
    play_requested: bool,
    /// "Teleport" was pressed.
    teleport_requested: bool,
    check_open: bool,
    check_lines: Vec<play::CheckLine>,
    /// A named place chosen in the Teleport menu (name, world position).
    teleport_to: Option<(String,[f32;3])>,
    /// What the 3D view shows.
    view: view_filters::ViewFilters,
    /// Toolbar choice waiting to be handed to the prop editor.
    prop_tool: Option<prop_edit::Mode>,
    sculpt_tool: &'static str,
    paint_tool: &'static str,
    /// Step the texture size brush lays down.
    texture_size: texture_size::Brush,
    brush_size: f32, power: f32, hardness: f32, falloff: f32,
    mode: usize,
    circle: usize,
    restricted: bool,
    custom_tip: bool,
    splat: terrain_tools::SplatRules,
    auto_splat_requested: bool,
    splat_heights_requested: bool,
    /// The brush of this frame, to be given to the neighbouring tiles too.
    /// Dabs of this frame that the neighbouring tiles have to get too.
    dabs: Vec<cross_tile::Dab>,
    stroke: shaping::Stroke,
    tool_memory: tools::Memory,
    /// Path point held by the mouse.
    path_drag: Option<usize>,
    follow_rules: bool,
    area: area_tool::AreaTool,
    originals: originals::Originals,
    points: points::PointTool,
    landform: landform_ui::LandformTool,
    zone_layers: zone_layers::Panel,
    /// Where a stamp would land, for the preview: centre and radius.
    stamp_preview: Option<(Vec2, f32)>,

    stamp_drag_start: Option<egui::Pos2>,
    /// Slider height when the stamp drag began, and the ground height under the click.
    stamp_drag_base: f32,
    stamp_ground: f32,
    /// While dragging: centre, ground height and signed height of the stamp.
    stamp_live: Option<(Vec2, f32, f32)>,
    clutter_preview_enabled: bool,
    clutter_native_mode: bool,
    clutter_brush_enabled: bool,
    clutter_brush_action: u8,
    clutter_auto_refresh: bool,
    clutter_preview_request: u64,
    clutter_model_path: String,
    clutter_layer: usize,
    clutter_selector: u8,
    /// Texture (WorldLayer id) the clutter brush paints, 0 = the slot above.
    clutter_layer_id: u32,
    clutter_search: String,
    clutter_density: u32,
    clutter_instance_limit: u32,
    clutter_view_distance: f32,
    clutter_lod_distance: f32,
    clutter_wind_enabled: bool,
    clutter_wind_strength: f32,
    clutter_wind_speed: f32,
    clutter_wind_direction: Vec2,
    grid: bool, texture_index: usize,
    tint: terrain_splat::TintSettings,
    search: String,
    palettes: palettes::Palettes,
    pen: pen::Pen,
    status: String,
    raw_view: bool,
    open_file_dialog: bool,
    /// Model picked in "Open file...", until unsaved work is dealt with.
    chosen_model: Option<String>,
    /// "Save as .ParaT": the next save writes there instead of the AREA.
    parat_target: Option<std::path::PathBuf>,
    parat_save_dialog: bool,
    parat_new_map: bool,
    parat_add_material: bool,
    materials_window: material_ui::MaterialWindow,
    plants_window: plants_ui::PlantsWindow,
    /// A `.ParaT` map folder that is about to be opened.
    own_map: Option<wildstar_formats::zone::MapDiscovery>,
    /// Place of a new tile in the open `.ParaT` map.
    add_tile: Option<ZoneTileCoords>,
    new_area_dialog: bool,
    new_area_options: new_area::Options,
    pending_model_load: Option<String>,
    /// Save into the game folder without a dialog ("Save to Game", Ctrl+S).
    save_to_game: bool,
    /// Outcome of the last save, shown until dismissed: (succeeded, text).
    save_report: Option<(bool, String)>,
    /// Set by "Open Model": only then may the model viewer replace a loaded area.
    replace_with_model: bool,
    open_zone_dialog: bool,
    change_client_root: bool,
    area_path: String,
    pending_load: Option<String>,
    area_inspector: bool,
    selected_cell: usize,
    weight_research_report: Option<area::weight_research::AreaWeightResearch>,
    dock_visible: bool,
    show_map: bool,
    show_debug: bool,
    render_window: bool,
    asset_window: bool,
    help_window: bool,
    ui_zoom: f32,
    dock_tab: usize,
    time_of_day: f32,
    native_fog_preview: bool,
    sky_color_grading: bool,
    sky_hdr_bloom: bool,
    sky_light_shafts: bool,
    /// Show the additive `Art\Light\Atmospherics` cards placed in the area.
    atmospheric_cards: bool,
    /// Play the idle clip of placed M3 props.
    animate_props: bool,
    /// Frame time and object counts, written by `perf::measure`.
    perf_text: String,
    sky_fxaa: bool,
    /// Render-preview controls: never write to native .sky/.area assets.
    shadow_preview_enabled: bool,
    ambient_light_scale: f32,
    /// Strength of the additive layer tint on ground plants (client factor 2).
    clutter_tint_add: f32,
    /// "Change" in the clutter palette writes all four presets of the texture.
    clutter_change_all: bool,
    sun_light_scale: f32,
    terrain_view: usize,
    area_standalone: bool,
    terrain_save_dialog: bool,
    terrain_bundle_dialog: bool,
    terrain_undo_request: bool,
    terrain_redo_request: bool,
    /// Steps the history window asked for: below zero is undo.
    history_jump: i32,
    show_history: bool,
    brushes: brush_presets::Library,
    /// Painting takes away instead of adding, like holding Shift.
    eraser: bool,
    /// Height and slope under the mouse, for the status bar.
    cursor_info: Option<String>,
    /// What the camera looks at, for panels that place things there.
    view_focus: Vec2,
    open_custom_tip_dialog: bool,
    data: data_tool::DataTool,
    aids: view_aids::ViewAids,
    adjust: adjust::Slider,
    ground_preview: ground_preview::Wanted,
    regions: regions::Regions,
    extras: terrain_extras::Extras,
    custom_tip_tex: Option<(u64, egui::TextureHandle)>,
}
impl Default for ParaWorldState {
    fn default() -> Self {
        Self {
            mcp: Default::default(),
            change: 0,
            saved_change: None,
            sky_unsaved: false,
            file: Default::default(),
            zone_sky: Default::default(),
            zone_content: Default::default(),
            water_tool: Default::default(),
            data: Default::default(),
            // PARAWORLD_AIDS=slope,data,grid turns overlays on for screenshots.
            aids: {
                let set = std::env::var("PARAWORLD_AIDS").unwrap_or_default();
                view_aids::ViewAids { figure_height: 1.8, slope: set.contains("slope"), data: set.contains("data"),
                    change: set.contains("change"), masks: set.contains("masks"),
                    grid: if set.contains("grid") { 32 } else { 0 },
                    contour: if set.contains("contour") { 5 } else { 0 }, ..Default::default() }
            },
            adjust: Default::default(), ground_preview: Default::default(), regions: Default::default(), extras: Default::default(),
            active: "Terrain Sculpt",
            play_requested: false,
            teleport_requested: false,
            check_open: false,
            check_lines: Vec::new(),
            teleport_to: None,
            view: Default::default(),
            prop_tool: None,
            sculpt_tool: "Height Brush",
            paint_tool: "Texture Brush", texture_size: texture_size::Brush::default(),
            brush_size: 0.75, power: 1.0, hardness: 0.58, falloff: 0.58,
            circle: 0, restricted: false, custom_tip: false,
            splat: terrain_tools::SplatRules { layers: [0; 4], low_top: -965.0, high_bottom: -945.0, blend: 4.0, cliff_slope: 35.0 },
            auto_splat_requested: false, splat_heights_requested: false, dabs: Vec::new(),
            stroke: Default::default(), path_drag: None, follow_rules: false, stamp_preview: None, tool_memory: Default::default(),
            area: area_tool::AreaTool::new(),
            originals: Default::default(),
            points: points::PointTool::default(),
            landform: Default::default(),
            zone_layers: Default::default(),
            stamp_drag_start: None, stamp_drag_base: 0.0, stamp_ground: 0.0, stamp_live: None,
            clutter_preview_enabled: true,
            clutter_native_mode: true,
            clutter_brush_enabled: false,
            clutter_brush_action: 0,
            clutter_auto_refresh: true,
            clutter_preview_request: 0,
            clutter_model_path: String::new(),
            clutter_layer: 0,
            clutter_selector: 0,
            clutter_layer_id: 0,
            clutter_search: String::new(),
            clutter_density: 24,
            clutter_instance_limit: 2048,
            clutter_view_distance: 128.0,
            clutter_lod_distance: 90.0,
            clutter_wind_enabled: true,
            clutter_wind_strength: 0.13,
            clutter_wind_speed: 1.5,
            clutter_wind_direction: Vec2::new(0.8,0.6),
            grid: false, texture_index: 0,
            tint: terrain_splat::TintSettings {
                debug_mode: if std::env::var("PARAWORLD_AIDS").is_ok_and(|v| v.contains("clay")) { terrain_splat::CLAY } else { 0 },
                ..Default::default()
            },
            search: String::new(),
            palettes: Default::default(),
            pen: Default::default(),
            status: concat!("ParaWorld Editor ", env!("CARGO_PKG_VERSION"), " Alpha").to_string(),
            raw_view: true,
            open_file_dialog: false,
            chosen_model: None,
            parat_target: None,
            parat_save_dialog: false,
            parat_new_map: false,
            parat_add_material: false,
            materials_window: Default::default(),
            plants_window: Default::default(),
            own_map: None,
            add_tile: None,
            new_area_dialog: false,
            new_area_options: new_area::Options::default(),
            pending_model_load: None,
            replace_with_model: false,
            save_to_game: false,
            save_report: None,
            open_zone_dialog: false,
            change_client_root: false,
            area_path: String::new(),
            pending_load: None,
            area_inspector: false,
            selected_cell: 0,
            weight_research_report: None,
            dock_visible: true,
            show_map: true,
            show_debug: false,
            render_window: false,
            asset_window: false,
            help_window: false,
            ui_zoom: 1.0,
            // For screenshots; see `ui_shell` for the numbers.
            dock_tab: std::env::var("PARAWORLD_TOOL").ok().and_then(|v| v.parse().ok()).unwrap_or(0),
            mode: std::env::var("PARAWORLD_SCULPT").ok().and_then(|v| v.parse().ok()).unwrap_or(0),
            time_of_day: 12.0,
            native_fog_preview: false,
            sky_color_grading: true,
            sky_hdr_bloom: true,
            sky_light_shafts: true,
            atmospheric_cards: true,
            animate_props: true,
            perf_text: String::new(),
            sky_fxaa: true,
            shadow_preview_enabled: false,
            ambient_light_scale: 1.0,
            clutter_tint_add: 2.0,
            clutter_change_all: true,
            sun_light_scale: 1.0,
            terrain_view: 5,
            area_standalone: std::env::var_os("PARAWORLD_ZONE").is_none(),
            terrain_save_dialog: false,
            terrain_bundle_dialog: false,
            terrain_undo_request: false,
            terrain_redo_request: false,
            history_jump: 0,
            show_history: false,
            brushes: Default::default(),
            eraser: false,
            cursor_info: None,
            view_focus: Vec2::ZERO,
            open_custom_tip_dialog: false,
            custom_tip_tex: None,
        }
    }
}

#[derive(Component)]
struct ParaWorldCamera;

#[derive(Resource,Default)]
struct LoadedArea {
    tile: Option<area::RawArea>,
    preview_model: Option<String>,
    mesh_entity: Option<Entity>,
    props: Vec<area::AreaProp>,
    prop_entities: Vec<Entity>,
    prop_issue: Option<String>,
    last_preview: (usize, usize),
    terrain_albedo: Option<Handle<Image>>,
    terrain_normal: Option<Handle<Image>>,
    /// The terrain material carries runtime splat data (see `terrain_splat`).
    terrain_splat: bool,
    water_entity: Option<Entity>,
    water_count: usize,
    layer_status: String,
    layer_notes: Vec<String>,
    missing_textures: Vec<String>,
}
#[derive(Resource)]
pub struct OrbitCamera {
    pub eye: Vec3,
    pub focus: Vec3,
    pub distance: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub fly_speed: f32,
    pub is_first_person: bool,
    pub rect: Option<[f32; 4]>,
    pub ui_pixels_per_point: f32,
}
impl OrbitCamera {
    /// Returns the world origin position where rendering and world streaming are centered.
    pub fn origin(&self) -> Vec3 {
        if self.is_first_person {
            self.eye
        } else {
            self.focus
        }
    }

    /// Normalized forward direction vector of the camera.
    pub fn forward_direction(&self) -> Vec3 {
        let p = if self.is_first_person {
            self.pitch.clamp(-1.52, 1.52)
        } else {
            self.pitch.clamp(0.05, 1.50)
        };
        let cos_p = p.cos();
        Vec3::new(
            -self.yaw.sin() * cos_p,
            p.sin(),
            -self.yaw.cos() * cos_p,
        ).normalize()
    }
}
impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            eye: Vec3::new(0.0, 100.0, 0.0),
            focus: Vec3::ZERO,
            distance: 730.0,
            yaw: 0.0,
            pitch: -0.2,
            fly_speed: 80.0,
            is_first_person: true,
            rect: None,
            ui_pixels_per_point: 1.0,
        }
    }
}
fn setup_scene(mut commands: Commands, mut state: ResMut<ParaWorldState>,
               mut client: ResMut<client_data::ClientFiles>) {
    // Keep egui on a separate full-window camera, not on the terrain camera.
    // Because ParaWorldCamera uses Hdr (Rgba16Float), this Camera2d has its own
    // intermediate ViewTarget: it must clear that intermediate target to
    // transparent (Color::NONE) each frame and composite onto the swapchain
    // with premultiplied alpha without clearing ParaWorldCamera's swapchain output.
    commands.spawn((
        Camera2d,
        Msaa::Off,
        Camera {
            order: 1,
            clear_color: ClearColorConfig::Custom(Color::NONE),
            output_mode: CameraOutputMode::Write {
                blend_state: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                clear_color: ClearColorConfig::None,
            },
            ..default()
        },
        PrimaryEguiContext,
        // Otherwise it also draws the lines of the 3D view, flat and in the wrong place.
        bevy::camera::visibility::RenderLayers::none(),
    ));
    commands.spawn((
        ParaWorldCamera,
        Hdr,
        Msaa::Off,
        Tonemapping::None,
        DebandDither::Disabled,
        Camera3d {
            depth_texture_usages: (
                bevy::render::render_resource::TextureUsages::RENDER_ATTACHMENT
                    | bevy::render::render_resource::TextureUsages::TEXTURE_BINDING
            ).into(),
            ..default()
        },
        Projection::Perspective(PerspectiveProjection {
            near: 0.5,
            far: 50_000.0,
            ..default()
        }),
        sky_fog::SkyFog::default(),
        world_color::WorldColor::default(),
        world_color::WorldColorLuts::default(),
        DistanceFog {
            color: Color::srgb(0.7, 0.8, 0.9),
            falloff: FogFalloff::Linear { start: 100.0, end: 2000.0 },
            ..default()
        },
        Camera {
            order: 0,
            clear_color: ClearColorConfig::Custom(Color::srgb(0.15, 0.2, 0.3)),
            ..default()
        },
        Transform::from_xyz(450.,500.,550.).looking_at(Vec3::ZERO,Vec3::Y),
    ));
    commands.spawn((
        sky::ParaWorldSun,
        DirectionalLight {
            illuminance: 8500.0,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(100.,650.,150.).looking_at(Vec3::ZERO,Vec3::Y),
        // Three cascades cover near props and terrain without drawing
        // a single wastefully huge shadow map over streamed zones.
        CascadeShadowConfigBuilder {
            num_cascades: 3,
            first_cascade_far_bound: 96.0,
            maximum_distance: 600.0,
            ..default()
        }.build(),
    ));
    let mut root_arg=None;
    let mut area_arg=None;
    let mut args=std::env::args().skip(1);
    while let Some(arg)=args.next(){
        match arg.as_str(){
            "--client-root" | "--root"=>root_arg=args.next(),
            "--area"=>area_arg=args.next(),
            "--model" => state.pending_model_load = args.next(),
            "--native-fog" => state.native_fog_preview = true,
            "--no-sky-grade" => state.sky_color_grading = false,
            "--no-bloom" => state.sky_hdr_bloom = false,
            "--no-light-shafts" => state.sky_light_shafts = false,
            "--no-ray-cards" => state.atmospheric_cards = false,
            "--no-prop-anim" => state.animate_props = false,
            "--no-fxaa" => state.sky_fxaa = false,
            "--shadows" => state.shadow_preview_enabled = true,
            "--time-of-day" => {
                match args.next().and_then(|value| value.parse::<f32>().ok()) {
                    Some(hour) if (0.0..=24.0).contains(&hour) => state.time_of_day = hour,
                    _ => warn!("--time-of-day expects an hour between 0 and 24"),
                }
            }
            _ if arg.to_ascii_lowercase().ends_with(".area")=>area_arg=Some(arg),
            _ if root_arg.is_none() && Path::new(&arg).is_dir()=>root_arg=Some(arg),
            _=>{},
        }
    }
    client.initialize(root_arg);
    if let Some(path)=area_arg {
        state.area_path=path.clone();
        state.pending_load=Some(path);
    }
    // Normal editor startup never prompts for ClientData. A saved client
    // root still indexes automatically; optional setup lives under Settings.

}
/// Write the edited tiles of a zone into the game folder.
fn save_zone_tiles(tiles:Vec<(std::path::PathBuf,Vec<u8>,String)>,mut errors:Vec<String>)->Result<String,String>{
    let mut saved=Vec::new();
    let mut parats=Vec::new();
    for (source,bytes,summary) in tiles {
        let target=debug_client::mods_folder(&source).zip(source.file_name())
            .map(|(folder,name)|folder.join(name));
        let written=match target {
            Some(target)=>{
                let own=parat::linked(&source);
                let written=area_save::write(&target,&bytes,debug_client::is_mod(&target) || own.is_some());
                if let (Ok(()),Some(parat))=(&written,own) {
                    parats.push((target,parat,summary));
                    continue;
                }
                written.map(|()|target)
            }
            None=>Err(format!("{}: no game folder for it (Game Folder button)",source.display())),
        };
        match written {
            Ok(target)=>saved.push(format!("{}\n    {summary}",target.display())),
            Err(error)=>errors.push(error),
        }
    }
    let own=!parats.is_empty();
    let pairs:Vec<_>=parats.iter().map(|(area,parat,_)|(area.clone(),parat.clone())).collect();
    for ((_,parat,summary),result) in parats.iter().zip(parat::save_all(&pairs)) {
        match result {
            Ok(())=>saved.push(format!("{}\n    {summary}",parat.display())),
            Err(error)=>errors.push(format!("{}: {error}",parat.display())),
        }
    }
    if saved.is_empty() && errors.is_empty() {
        return Err("No tile is selected yet. Move the mouse over the terrain first.".into());
    }
    let mut text=format!("Saved {} tile(s):\n{}",saved.len(),saved.join("\n"));
    if own && !saved.is_empty() {
        text.push_str("\n\nIn Godot: Project > Tools > Build .ParaT map folder.");
    } else if !saved.is_empty() {
        text.push_str("\n\nThe game loads them after a restart through PlayWildStar.bat.");
    }
    if errors.is_empty() {Ok(text)} else {Err(format!("{}\n\n{text}",errors.join("\n")))}
}

/// Props can be edited in an open AREA and in the zone view.
fn props_editable(streaming: &streaming::WorldStreaming, loaded: &LoadedArea) -> bool {
    if streaming.active_map.is_some() {
        !streaming.loaded_tiles.is_empty()
    } else {
        loaded.preview_model.is_none() && loaded.tile.is_some()
    }
}

fn load_raw_area(
    mut state: ResMut<ParaWorldState>,
    mut edit: ResMut<terrain_edit::TerrainEdit>,
    mut paint: ResMut<terrain_paint::TerrainPaint>,
    mut clutter_paint: ResMut<clutter_paint::ClutterPaint>,
    mut viewer: ResMut<prop_viewer::PropViewer>,
    client: Res<client_data::ClientFiles>,
    mut loaded: ResMut<LoadedArea>,
    mut orbit: ResMut<OrbitCamera>,
    mut streaming: ResMut<streaming::WorldStreaming>,
    mut sky_mgr: ResMut<sky::SkyManager>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut layered_materials: ResMut<Assets<m3_layers::M3LayerMaterial>>,
    mut terrain_materials: ResMut<Assets<terrain_splat::TerrainMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    // Standalone .area terrain is decoded without ClientData; referenced
    // WorldLayers, textures and props are only resolved when an index exists.
    // Both single-tile and streamed previews need the index to resolve materials and props.
    if client.scanning {
        return;
    }
    let Some(path)=state.pending_load.take() else {return;};
    // A .ParaT working copy brings the materials of its map folder.
    if let Some(parat)=parat::linked(Path::new(&path)) {
        if let Err(error)=own_materials::set(own_materials::map_folder(&parat).as_deref()) {
            state.status=format!("Map materials not loaded: {error}");
        }
    } else if own_materials::folder().is_some() {
        // They have no meaning in a map of the client.
        let _=own_materials::set(None);
        paint.reload_library();
    }
    sky_mgr.current_sky_id = None;
    let path_buf = Path::new(&path);
    let tile_coords = ZoneTileCoords::from_path_or_name(&path);

    // If this file belongs to a known Map folder, initiate WorldStreaming focused on this tile
    let is_map_folder = path_buf.parent().and_then(|p| {
        p.file_name().and_then(|n| n.to_str()).map(|name| (p, name.to_string()))
    });

    let mut is_streaming = false;
    if let Some(map) = state.own_map.take().filter(|_| !state.area_standalone) {
        match streaming.open_own(map, &client, &mut orbit, &mut commands) {
            Ok(()) => {
                if let Some(coords) = tile_coords {
                    let center = coords.world_center();
                    orbit.eye = Vec3::new(center[0], 120.0, center[2] + 40.0);
                    orbit.focus = Vec3::new(center[0], 0.0, center[2]);
                }
                is_streaming = true;
            }
            Err(error) => state.status = error,
        }
    } else if !state.area_standalone { if let Some((parent, map_name)) = is_map_folder {
        if client.client_data_dir().is_some() {
            if debug_client::is_mod(path_buf)
                || client.client_data_dir().is_some_and(|dir| parent.starts_with(dir.join("Map"))) {
                if let Ok(()) = streaming.open_map(&map_name, &client, &mut orbit, &mut commands) {
                    if let Some(coords) = tile_coords {
                        let center = coords.world_center();
                        orbit.eye = Vec3::new(center[0], 120.0, center[2] + 40.0);
                        orbit.focus = Vec3::new(center[0], 0.0, center[2]);
                    }
                    is_streaming = true;
                }
            }
        }
    }}

    match area::RawArea::from_path(Path::new(&path)) {
        Ok(tile)=>{
            file_menu::forget_edits(&mut state);
            paint.reset();
            clutter_paint.reset();
            state.weight_research_report=None;
            loaded.preview_model=None;
            viewer.clear_preview();
            if !is_streaming {
                if streaming.active_map.is_some() {
                    loaded.mesh_entity = None;
                }
                streaming.clear_all(&mut commands);
                streaming.active_map = None;
                streaming.camera_tile = None;
            }
            let water_bodies=tile.all_water_bodies();
            loaded.water_count=water_bodies.len();
            let decoded_props=tile.prop_placements();
            loaded.prop_issue=decoded_props.as_ref().err().cloned();
            loaded.props=decoded_props.unwrap_or_default();
            state.selected_cell=streaming::first_active_cell(&tile);
            loaded.tile=Some(tile.clone());

            // Verify tile coordinates against props if available so terrain and props never desync
            let prop_tile = loaded.props.first().map(|pr| {
                ZoneTileCoords::from_world_pos(pr.position_xyz[0], pr.position_xyz[2])
            });
            let effective_coords = match (tile_coords, prop_tile) {
                (Some(tc), Some(pt)) if tc.chebyshev_distance(&pt) <= 2 => Some(tc),
                (_, Some(pt)) => Some(pt),
                (Some(tc), None) => Some(tc),
                (None, None) => None,
            };
            let world_center = effective_coords
                .map(|c| c.world_center())
                .unwrap_or([0.0, 0.0, 0.0]);

            let origin=Vec2::new(world_center[0], world_center[2]);
            edit.reset();
            edit.load(Path::new(&path), &tile, origin);
            clutter_paint.load(Path::new(&path),&tile,origin);
            let preview=if state.terrain_view==5 && loaded.terrain_albedo.is_none(){
                1
            }else{state.terrain_view};

            match terrain::terrain_mesh(&tile,preview,state.texture_index) {
                Ok((mesh,focus))=>{
                    // Frame the full AREA on every load. An old FPS yaw/pitch
                    // can otherwise aim the 3D camera completely away from the
                    // new flat tile even though the file and mesh are valid.
                    orbit.focus = Vec3::new(world_center[0], focus.y, world_center[2]);
                    orbit.is_first_person = false;
                    orbit.yaw = 0.25;
                    orbit.pitch = 0.75;
                    orbit.distance = 890.0;
                    orbit.eye = orbit.focus + Vec3::new(161.0, 607.0, 631.0);
                    state.raw_view = true;

                    // Despawn any standalone entities
                    if let Some(old)=loaded.mesh_entity.take(){
                        if let Ok(mut ent) = commands.get_entity(old) { ent.despawn(); }
                    }
                    if let Some(old_water)=loaded.water_entity.take(){
                        if let Ok(mut ent) = commands.get_entity(old_water) { ent.despawn(); }
                    }
                    for old_prop in loaded.prop_entities.drain(..) {
                        if let Ok(mut ent) = commands.get_entity(old_prop) { ent.despawn(); }
                    }

                    if is_streaming {
                        // WorldStreaming is actively streaming around camera focus!
                        state.status = format!(
                            "Streaming zone around tile {} | {} cells | {} props | {}",
                            effective_coords.map(|c| c.to_hex()).unwrap_or_default(),
                            tile.cell_count(), loaded.props.len(), path
                        );
                        state.show_map = true;
                    } else {
                        // Standalone single-tile mode: spawn terrain at world_center, water and props
                        loaded.terrain_albedo=None;
                        loaded.terrain_splat=false;
                        let mut splat_ext=terrain_splat::fallback_extension(&mut images);
                        loaded.layer_notes.clear();
                        loaded.missing_textures.clear();
                        loaded.layer_status=String::from("WorldLayer material unavailable");
                        let atlas=client.index.as_deref().and_then(|index|{
                            match terrain_material::bake(&tile,index){
                                Ok(atlas)=>Some(atlas),
                                Err(error)=>{
                                    loaded.layer_status=format!("WorldLayer preview unavailable: {error}");
                                    None
                                }
                            }
                        });
                        if let Some(mut atlas)=atlas{
                            if let Some(data)=atlas.splat.take(){
                                if let Err(error)=paint.load(&tile,&data.authoring_weights,
                                        Vec2::new(world_center[0],world_center[2])) {
                                    state.status=format!("Texture paint initialization: {error}");
                                }
                                if paint.ready() {
                                    if let Some(colors)=data.tint.data.as_deref() {
                                        if let Err(error)=paint.load_colors(colors,&tile){
                                            state.status=format!("Terrain color initialization: {error}");
                                        }
                                    }
                                }
                                splat_ext=data.into_extension(&mut images,state.terrain_view==5);
                                state.tint.configure_params(&mut splat_ext.params);
                                loaded.terrain_splat=true;
                            }
                            loaded.layer_status=format!(
                                "WorldLayer: {} IDs, {} decoded textures ({} unresolved)",
                                atlas.layers,atlas.textures,atlas.unresolved.len()
                            );
                            loaded.missing_textures=atlas.unresolved;
                            loaded.layer_notes=atlas.notes;
                            loaded.terrain_albedo=Some(images.add(atlas.albedo_image));
                            loaded.terrain_normal=atlas.normal_image.map(|img| images.add(img));
                        }

                        // No ClientData or WorldLayer textures? Render the
                        // actual terrain mesh with an unlit vertex-colour
                        // StandardMaterial, bypassing custom WESL splatting.
                        // This keeps a new AREA clearly visible while offline.
                        let mesh_handle=meshes.add(mesh);
                        let transform=Transform::from_xyz(world_center[0],0.0,world_center[2]);
                        if !loaded.terrain_splat && loaded.terrain_albedo.is_none() {
                            loaded.mesh_entity=Some(commands.spawn((
                                Mesh3d(mesh_handle),
                                MeshMaterial3d(materials.add(StandardMaterial{
                                    base_color:Color::WHITE,
                                    unlit:true,
                                    cull_mode:None,
                                    ..default()
                                })),
                                transform,
                            )).id());
                            loaded.layer_status="Terrain-only vertex-colour preview (no WorldLayer textures)".into();
                        } else {
                            loaded.mesh_entity=Some(commands.spawn((
                                Mesh3d(mesh_handle),
                                MeshMaterial3d(terrain_materials.add(ExtendedMaterial{
                                    base:StandardMaterial{
                                        base_color:Color::WHITE,
                                        base_color_texture:if state.terrain_view==5 && !loaded.terrain_splat {
                                            loaded.terrain_albedo.clone()
                                        }else{None},
                                        normal_map_texture:if state.terrain_view==5 && !loaded.terrain_splat {
                                            loaded.terrain_normal.clone()
                                        }else{None},
                                        perceptual_roughness:0.85,
                                        reflectance:0.2,
                                        cull_mode:None,
                                        ..default()
                                    },
                                    extension:splat_ext,
                                })),
                                transform,
                            )).id());
                        }

                        if let Some(surfaces)=water::water_surfaces(&water_bodies){
                            loaded.water_entity=Some(water::spawn_water(&mut commands,&mut meshes,surfaces));
                        }

                        loaded.prop_entities=props::spawn_props(&mut commands, &loaded.props, &mut meshes, &mut materials, &mut layered_materials, &mut images,
                            client.index.as_deref(), &client.prop_models);

                        state.status=format!(
                            "AREA | {} cells | {} props | {} water | {} | {}",
                            tile.cell_count(),loaded.props.len(),loaded.water_count,loaded.layer_status,path
                        );
                        // Keep the zone inspector open while comparing AREA files.
                        if state.dock_tab != ui_shell::ZONE && std::env::var_os("PARAWORLD_TOOL").is_none() { state.dock_tab = ui_shell::TERRAIN; }
                    }
                    if loaded.terrain_albedo.is_none(){
                        eprintln!("ParaWorld TEXTURE: {}",loaded.layer_status);
                    }
                    for issue in loaded.missing_textures.iter().take(20){
                        eprintln!("ParaWorld TEXTURE: {issue}");
                    }
                    loaded.last_preview=(state.terrain_view,state.texture_index);
                    loaded.tile=Some(tile);
                    state.clutter_preview_request = state.clutter_preview_request.wrapping_add(1);
                }
                Err(e)=>state.status=format!("AREA mesh: {e}"),
            }
        }
        Err(e)=>state.status=format!("AREA read: {e}"),
    }
}
/// Open a single model in the world viewport independently of an AREA tile.
fn load_model_preview(
    mut state: ResMut<ParaWorldState>,
    mut edit: ResMut<terrain_edit::TerrainEdit>,
    mut paint: ResMut<terrain_paint::TerrainPaint>,
    mut viewer: ResMut<prop_viewer::PropViewer>,
    client: Res<client_data::ClientFiles>,
    mut loaded: ResMut<LoadedArea>,
    mut orbit: ResMut<OrbitCamera>,
    mut streaming: ResMut<streaming::WorldStreaming>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut layered_materials: ResMut<Assets<m3_layers::M3LayerMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    if client.scanning {
        return;
    }
    let Some(requested) = state.pending_model_load.take() else { return; };
    // A click on a model must never throw away the area being worked on.
    let area_loaded = streaming.active_map.is_some() || (loaded.tile.is_some() && loaded.preview_model.is_none());
    if !std::mem::take(&mut state.replace_with_model) && area_loaded && !requested.is_empty() {
        state.status = format!("Model shown in the Props tab: {requested}");
        viewer.picked = Some(requested);
        state.dock_tab = 3;
        return;
    }
    let scene = godot_project::is_scene(&requested);
    let none = wildstar_formats::assets::AssetIndex::default();
    let Some(index) = client.index.as_deref().or(scene.then_some(&none)) else {
        state.status = "Choose and index the WildStar ClientData root before opening models.".into();
        return;
    };
    let path = Path::new(&requested);
    // Convert the Windows file picker path back to the game's relative virtual path.
    let virtual_path = if scene {
        requested.clone()
    } else if index.resolve(&requested).is_some() {
        wildstar_formats::assets::virtual_key(&requested)
    } else {
        let relative = index.roots.as_ref().and_then(|r| {
            path.strip_prefix(&r.client_data).ok()
                .or_else(|| r.client_data_en.as_ref()
                    .and_then(|en| path.strip_prefix(en).ok()))
        });
        let Some(relative) = relative else {
            state.status = "The selected model must be located inside indexed ClientData/ClientDataEN.".into();
            return;
        };
        wildstar_formats::assets::virtual_key(&relative.to_string_lossy())
    };
    if !scene && index.resolve(&virtual_path).is_none() {
        state.status = format!("Model not found in the ClientData asset index: {virtual_path}");
        return;
    }
    match props::spawn_model_preview(&mut commands, &mut meshes, &mut materials,
        &mut layered_materials, &mut images, index, &client.prop_models, &virtual_path) {
        Ok(scene) => {
            let min = scene.min;
            let max = scene.max;
            if streaming.active_map.is_some() {
                loaded.mesh_entity = None;
            }
            streaming.clear_all(&mut commands);
            streaming.active_map = None;
            streaming.camera_tile = None;
            if let Some(old) = loaded.mesh_entity.take() {
                if let Ok(mut e) = commands.get_entity(old) { e.despawn(); }
            }
            if let Some(old) = loaded.water_entity.take() {
                if let Ok(mut e) = commands.get_entity(old) { e.despawn(); }
            }
            for old in loaded.prop_entities.drain(..) {
                if let Ok(mut e) = commands.get_entity(old) { e.despawn(); }
            }
            loaded.prop_entities = scene.entities.clone();
            edit.reset();
            paint.reset();
            file_menu::forget_edits(&mut state);
            viewer.set_preview(virtual_path.clone(), &scene);
            loaded.tile = None;
            loaded.props.clear();
            loaded.preview_model = Some(virtual_path.clone());
            loaded.terrain_albedo = None;
            loaded.terrain_normal = None;
            loaded.terrain_splat = false;
            let center = (Vec3::from_array(min) + Vec3::from_array(max)) * 0.5;
            let diameter = (Vec3::from_array(max) - Vec3::from_array(min)).length().max(1.0);
            orbit.focus = center;
            orbit.distance = (diameter * 2.0).clamp(3.0, 5000.0);
            orbit.is_first_person = false;
            orbit.eye = center + Vec3::new(0.0, orbit.distance * 0.25, orbit.distance);
            state.raw_view = true;
            state.dock_tab = 3; // Props & Prop Viewer tab
            state.status = format!("MODEL PREVIEW | {virtual_path} | bounds {min:?} .. {max:?}");
        }
        Err(error) => state.status = format!("MODEL: {error} | {virtual_path}"),
    }
}
/// Replace only the mesh asset when an AREA debug-view option changes.
/// Rebuild the standalone AREA mesh after in-memory height edits or Undo/Redo.
/// The raw AREA remains intact until Save As. One asset is replaced, not
/// reloaded from disk, so texture splatting and prop entities remain attached.
/// Redraw the water of the tile the Water window changed.
fn refresh_water(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>,
                 mut state: ResMut<ParaWorldState>, mut loaded: ResMut<LoadedArea>,
                 mut streaming: ResMut<streaming::WorldStreaming>) {
    if state.water_tool.refresh.is_none() {
        state.water_tool.refresh = state.water_tool.redraw.pop();
    }
    if state.water_tool.refresh.is_none() {
        return;
    }
    let Some(path) = state.water_tool.refresh.take() else { return };
    if streaming.active_map.is_some() {
        streaming.replace_water(&path, &mut commands, &mut meshes);
        return;
    }
    if let Some(old) = loaded.water_entity.take() {
        commands.entity(old).despawn();
    }
    let bodies = loaded.tile.as_ref().map(|t| t.all_water_bodies()).unwrap_or_default();
    loaded.water_count = bodies.len();
    loaded.water_entity = water::water_surfaces(&bodies)
        .map(|surfaces| water::spawn_water(&mut commands, &mut meshes, surfaces));
}

fn refresh_edited_terrain(
    streaming: Res<streaming::WorldStreaming>,
    state: Res<ParaWorldState>,
    loaded: Res<LoadedArea>,
    mut edit: ResMut<terrain_edit::TerrainEdit>,
    mut meshes: ResMut<Assets<Mesh>>,
    mesh_entities: Query<&Mesh3d>,
) {
    if !edit.is_ready() || edit.revision == edit.mesh_revision { return; }
    let (Some(area),Some(entity))=(loaded.tile.as_ref(), loaded.mesh_entity) else {return;};
    let Ok(mesh_handle)=mesh_entities.get(entity) else {return;};
    let Some(grid)=edit.grid() else {return;};
    let preview=if state.terrain_view==5 && loaded.terrain_albedo.is_none() && !loaded.terrain_splat {
        1
    }else{state.terrain_view};
    if let Ok((mesh,_))=terrain::live_mesh(area,preview,state.texture_index,&grid,streaming.bound_tile,&streaming,&edit) {
        if let Some(mut asset)=meshes.get_mut(&mesh_handle.0){
            *asset = mesh;
            edit.mesh_revision = edit.revision;
        }
    }
}
/// Upload the edited interiors and their leading-edge duplicates to the GPU.
fn refresh_painted_splat(
    state: Res<ParaWorldState>,
    loaded: Res<LoadedArea>,
    mut streaming: ResMut<streaming::WorldStreaming>,
    mut paint: ResMut<terrain_paint::TerrainPaint>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<terrain_splat::TerrainMaterial>>,
    mesh_materials: Query<&MeshMaterial3d<terrain_splat::TerrainMaterial>>,
    mut loader: ResMut<layer_loader::LayerLoader>,
    decal: Res<brush_decal::BrushPreview>,
    mut last_source: Local<Option<u32>>,
    mut last_entity: Local<Option<Entity>>,
    mut last_upload: Local<Option<std::time::Instant>>,
) {
    if !paint.ready() || !loaded.terrain_splat {return;}
    if let Some(component)=loaded.mesh_entity.and_then(|entity| mesh_materials.get(entity).ok()) {
        // The chosen texture is read as soon as the brush is over the ground.
        let next=paint.selected_id.filter(|_| state.dock_tab==1 && state.paint_tool=="Texture Brush"
            && decal.position.is_some());
        if next.is_some() || paint.rebuild_pending { loader.show(component.0.id(), &paint, next); }
    }
    // Each padded RGBA atlas takes about 4 MiB. Cap live-stroke uploads at 30 Hz, but
    // upload immediately after release so the final texels are never delayed.
    let now=std::time::Instant::now();
    if paint.stroking() && last_upload.is_some_and(|last|
        now.duration_since(last)<std::time::Duration::from_millis(33)) {
        return;
    }
    let (Some(source),Some(entity))=(loaded.tile.as_ref(),loaded.mesh_entity) else{return;};
    let source_changed = *last_source != Some(state.tint.color_source);
    let entity_changed = *last_entity != Some(entity);
    if paint.revision==paint.gpu_revision && !paint.rebuild_pending &&
        !source_changed && !entity_changed {
        return;
    }
    let Ok(component)=mesh_materials.get(entity) else{return;};
    let Some(mut material)=materials.get_mut(&component.0) else{return;};
    // Textures new to a cell show at once: the loader adds them to the tile's arrays.
    if std::mem::take(&mut paint.reload_materials) { loader.reload(component.0.id()); }
    paint.rebuild_pending=false;
    if let Some(tile)=streaming.bound_tile.and_then(|coords|
        streaming.loaded_tiles.get_mut(&coords)){
        tile.splat_rebuild_pending=false;
    }
    {
        let need_weights = paint.weights_revision != paint.gpu_weights_revision || entity_changed;
        let need_colors = paint.colors_revision != paint.gpu_colors_revision || source_changed || entity_changed;
        let mut uploaded=true;
        if need_weights {
            material.extension.set_paint_weights(&mut images, paint.streamed_overlay(streaming.bound_tile, &streaming, &paint));
            paint.gpu_weights_revision=paint.weights_revision;
        }
        if need_colors && paint.colors_ready(){
            if let Some(handle)=material.extension.tint.as_ref(){
                if let Some(mut image)=images.get_mut(handle){
                    paint.upload_splat_tint(source, state.tint.color_source,
                        image.data.get_or_insert_with(Vec::new));
                    paint.gpu_colors_revision=paint.colors_revision;
                }else{uploaded=false;}
            }else{uploaded=false;}
        }
        if uploaded{paint.gpu_revision=paint.revision;}
    }
    *last_upload=Some(now);
    *last_source=Some(state.tint.color_source);
    *last_entity=Some(entity);
}
/// Push the macro tint settings to every terrain material (single tile and streamed tiles).
fn apply_tint_settings(
    state:Res<ParaWorldState>,
    mut materials:ResMut<Assets<terrain_splat::TerrainMaterial>>,
    mut last:Local<Option<terrain_splat::TintSettings>>,
    mut known:Local<usize>,
){
    // Also re-apply when new tiles were added, so they pick up the current settings.
    let count=materials.len();
    if *last==Some(state.tint) && *known==count{return;}
    *last=Some(state.tint);
    *known=count;
    state.tint.apply(&mut materials);
}
fn refresh_terrain_view(
    streaming: Res<streaming::WorldStreaming>,
    state:Res<ParaWorldState>,
    edit: Res<terrain_edit::TerrainEdit>,
    mut loaded:ResMut<LoadedArea>,
    mut meshes:ResMut<Assets<Mesh>>,
    mut materials:ResMut<Assets<terrain_splat::TerrainMaterial>>,
    mut mesh_components:Query<&mut Mesh3d>,
    terrain_material_query:Query<&MeshMaterial3d<terrain_splat::TerrainMaterial>>,
){
    let target=(state.terrain_view,state.texture_index);
    if loaded.last_preview==target{return;}
    let Some(tile)=loaded.tile.as_ref() else{return;};
    let Some(entity)=loaded.mesh_entity else{return;};
    let preview=if target.0==5 && loaded.terrain_albedo.is_none() && !loaded.terrain_splat {1}else{target.0};
    let Ok((mesh,_))=(if let Some(grid)=edit.grid() {
        terrain::live_mesh(tile,preview,target.1,&grid,streaming.bound_tile,&streaming,&edit)
    } else {
        terrain::terrain_mesh(tile,preview,target.1)
    }) else{return;};
    if let Ok(mut component)=mesh_components.get_mut(entity) {
        // Both the layered PBR terrain and the offline StandardMaterial
        // fallback have Mesh3d, so debug views must work on either.
        if let Ok(material)=terrain_material_query.get(entity) {
            if let Some(mut terrain)=materials.get_mut(&material.0){
                let textured=target.0==5;
                terrain.extension.params.enabled=(textured && loaded.terrain_splat) as u32;
                terrain.base.base_color_texture=if textured && !loaded.terrain_splat{
                    loaded.terrain_albedo.clone()
                }else{None};
                terrain.base.normal_map_texture=if textured && !loaded.terrain_splat{
                    loaded.terrain_normal.clone()
                }else{None};
            }
        }
        component.0=meshes.add(mesh);
        loaded.last_preview=target;
    }
}

fn update_camera(
    orbit: Res<OrbitCamera>,
    state: Res<ParaWorldState>,
    windows: Query<&Window>,
    mut camera: Query<(&mut Camera, &mut Transform, &bevy::camera::RenderTarget), With<ParaWorldCamera>>,
) {
    let Ok((mut view, mut transform, target)) = camera.single_mut() else { return; };
    view.is_active=state.raw_view;
    if !view.is_active {return;}

    if orbit.is_first_person {
        let forward = orbit.forward_direction();
        let up = if forward.dot(Vec3::Y).abs() > 0.98 { Vec3::Z } else { Vec3::Y };
        *transform = Transform::from_translation(orbit.eye)
            .looking_at(orbit.eye + forward, up);
    } else {
        let p = orbit.pitch.clamp(0.05, 1.50);
        let direction = Vec3::new(orbit.yaw.sin() * p.cos(), p.sin(), orbit.yaw.cos() * p.cos());
        let norm_dir = direction.normalize_or_zero();
        let up = if norm_dir.dot(Vec3::Y).abs() > 0.98 { Vec3::Z } else { Vec3::Y };
        *transform = Transform::from_translation(orbit.focus + direction * orbit.distance)
            .looking_at(orbit.focus, up);
    }
    if !matches!(target, bevy::camera::RenderTarget::Window(_)) {
        return;
    }
    let Ok(window)=windows.single() else{return;};
    if let Some([left,top,right,bottom])=orbit.rect {
        // Egui coordinates are logical points: include its user-selected zoom factor.
        let scale=orbit.ui_pixels_per_point;
        let width=window.resolution.physical_width();
        let height=window.resolution.physical_height();
        let x=((left*scale).max(0.) as u32).min(width.saturating_sub(1));
        let y=((top*scale).max(0.) as u32).min(height.saturating_sub(1));
        let w=(((right-left)*scale).max(1.) as u32).min(width.saturating_sub(x));
        let h=(((bottom-top)*scale).max(1.) as u32).min(height.saturating_sub(y));
        view.viewport=Some(Viewport{physical_position:UVec2::new(x,y),
            physical_size:UVec2::new(w.max(1),h.max(1)),..default()});
    }
}

fn main() {
    if let (Some(out),Some(model))=(std::env::var_os("PARAWORLD_PROP_DEMO"),std::env::var_os("PARAWORLD_PROP_MODEL")){
        splat_demo::run_prop(model.to_string_lossy().into_owned(),out.to_string_lossy().into_owned());
        return;
    }
    if let Some(out)=std::env::var_os("PARAWORLD_SPLAT_DEMO"){
        splat_demo::run(out.to_string_lossy().into_owned());
        return;
    }
    if let Some(order)=std::env::var_os("PARAWORLD_PARTS"){
        match parts::make(&order.to_string_lossy()) { Ok(told)=>println!("{told}"), Err(error)=>{eprintln!("{error}");std::process::exit(1);} }
        return;
    }
    std::panic::set_hook(Box::new(|panic_info| {
        let msg = format!("ParaWorld Crash Panic:\n{panic_info}\n");
        eprintln!("{msg}");
        let _ = std::fs::write("paraworld_crash.log", msg);
    }));
    chunk_file::warm();
    App::new()
        .insert_resource(ParaWorldState::default())
        .insert_resource(LoadedArea::default())
        .insert_resource(clutter::ClutterPreview::default())
        .insert_resource(clutter_paint::ClutterPaint::default())
        .insert_resource(terrain_edit::TerrainEdit::default())
        .insert_resource(brush_decal::BrushPreview::default())
        .insert_resource(brush_decal::BrushRenderer::default())
        .insert_resource(terrain_paint::TerrainPaint::default())
        .insert_resource(OrbitCamera::default())
        .insert_resource(client_data::ClientFiles::default())
        .insert_resource(prop_viewer::PropViewer::default())
        .init_resource::<prop_edit::PropEdit>()
        .init_resource::<npc::NpcLayer>()
        .add_plugins(thumbnails::ThumbnailPlugin)
        .insert_resource(streaming::WorldStreaming::default())
        .init_resource::<sky::SkyManager>()
        .init_resource::<sky::SkyEnvironment>()
        // Explicitly attach PrimaryEguiContext to the full-window 2D camera.
        .insert_resource(EguiGlobalSettings {
            auto_create_primary_context: false,
            ..default()
        })
        .insert_resource(ClearColor(Color::srgb(0.12, 0.09, 0.16)))
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: concat!("ParaWorld Editor ", env!("CARGO_PKG_VERSION"), " Alpha").into(),
                resolution: (1280, 760).into(),
                resizable: true,
                focused: std::env::var_os("PARAWORLD_AREA_CAPTURE").is_none(),
                visible: std::env::var_os("PARAWORLD_AREA_CAPTURE").is_none(),
                ..default()
            }),
            ..default()
        }))
        .add_plugins(EguiPlugin::default())
        .add_plugins(terrain_splat::TerrainSplatPlugin)
        .add_plugins(m3_layers::M3LayerPlugin)
        .add_plugins(water::WaterPlugin)
        .add_plugins(clutter_field::ClutterFieldPlugin)
        .add_plugins(sky_dome::SkyDomePlugin)
        .add_plugins(sky_model::SkyModelPlugin)
        .add_plugins(sky_cloud::SkyCloudPlugin)
        .add_plugins(sky_fog::SkyFogPlugin)
        .add_plugins(world_color::WorldColorPlugin)
        .add_plugins(splat_demo::CaptureAreaPlugin)
        .add_plugins(MaterialPlugin::<clutter_wind::WindMaterial>::default())
        .insert_resource(clutter_wind::WindMaterialCache::default())
        .add_systems(Startup, setup_scene)
        .add_systems(Update, (client_data::poll_system, load_raw_area, load_model_preview,
            prop_viewer::update,
            streaming::update_world_streaming,
            props::resolve_deferred_props,
            streaming::sync_streamed_tile_to_editor,
            update_camera, refresh_edited_terrain, refresh_water, clutter::update_preview, refresh_painted_splat,
            refresh_terrain_view, apply_tint_settings, sky::update_sky_lighting,
            sky_dome::update_sky_dome, sky_cloud::update_sky_clouds,
            sky::update_skybox_position, sky::update_skybox_celestials,
            sky::update_camera_fog).chain())
        .add_systems(Update, world_color::update_world_color.after(sky::update_sky_lighting))
        .add_systems(Update, sky::sync_terrain_sh.after(sky::update_sky_lighting))
        .add_systems(Update, sky::update_sky_environment.after(sky::update_sky_lighting))
        .add_systems(Update, shot::screenshot_tool)
        .add_systems(First, shot::paint_with_mouse.after(bevy::time::TimeSystems))
        .add_systems(First, shot::follow_clicks.after(bevy::time::TimeSystems))
        .add_systems(Update, props::sync_atmospheric_cards)
        .add_systems(Update, npc::update_npcs)
        .add_systems(Update, perf::measure)
        .add_systems(Update, prop_anim::animate_props)
        .add_systems(PostUpdate, prop_tint::apply_prop_tints)
        .add_systems(EguiPrimaryContextPass, (editor_ui,brush_decal::update).chain())
        .init_resource::<layer_loader::LayerLoader>()
        .add_systems(Update, (layer_loader::follow_materials, layer_loader::run).chain()
            .after(refresh_painted_splat).after(cross_tile::show_neighbours))
        .add_systems(Update, cross_tile::show_neighbours)
        .add_systems(Update, cross_tile::show_joins.after(refresh_edited_terrain).after(cross_tile::show_neighbours))
        .add_systems(Update, window_icon::set_window_icon)
        .add_systems(Update, shaping_ui::stamp_preview)
        .add_systems(Update, (area_tool::show, slice_view::draw, slice_view::objects, terrain_extras::preview_ridge, points::show, ground_preview::draw).chain()
            .after(refresh_edited_terrain).after(cross_tile::show_neighbours).after(refresh_terrain_view))
        .init_resource::<view_aids::Overlays>()
        .add_plugins(view_filters::ViewFiltersPlugin)
        .add_systems(Update, (terrain_extras::refresh_data, view_aids::update_overlays,
            view_aids::draw_measures, terrain_extras::draw_regions))
        .run();
    // An NPC placed just before closing still has to reach the server's file.
    bezgelor_npcs::finish();
    // Godot must not go on alone.
    godot_project::stop();
}
/// The World.tbl id of the map folder `map`, as the server finds it (lowest id wins).
fn world_id_of(map:&str,client:&client_data::ClientFiles)->Option<u32>{
    // The table the editor wrote into the game folder wins over the packed one.
    let own=debug_client::folder().map(|g|g.join("DB").join("World.tbl")).filter(|p|p.is_file());
    let path=match own {
        Some(own)=>own,
        None=>client.index.as_deref()?.resolve("DB/World.tbl")?.path.clone(),
    };
    let table=wildstar_formats::tbl::Table::read_file(&path).ok()?;
    table.rows.iter()
        .filter_map(|row|Some((row.first()?.as_id()?,row.get(1)?.as_text()?)))
        .filter(|(_,path)|path.replace('/',"\\").trim_end_matches('\\').rsplit('\\').next()
            .is_some_and(|name|name.eq_ignore_ascii_case(map)))
        .map(|(id,_)|id).min()
}
/// The player's own "!teleport coordinates" line for the ground under the middle of the
/// view. It is an ordinary chat command, so it works on any server.
fn teleport_line_for_view(state:&ParaWorldState,streaming:&streaming::WorldStreaming,
    edit:&terrain_edit::TerrainEdit,orbit:&OrbitCamera,client:&client_data::ClientFiles,
    target:Option<[f32;3]>)->String{
    let map=streaming.active_map.as_ref().map(|m|m.name.clone()).or_else(||{
        std::path::Path::new(&state.area_path).parent()?.file_name()?.to_str().map(str::to_owned)
    });
    let focus=orbit.focus;
    let ground=edit.surface_height_clamped(Vec2::new(focus.x,focus.z)).unwrap_or(focus.y);
    let world=map.as_deref().and_then(|map|world_id_of(map,client));
    play::teleport_line(target.unwrap_or([focus.x,ground+1.5,focus.z]),world)
}
/// Types `line` into the chat of the running game.
fn teleport_into_game(line:&str)->Result<String,String>{
    if !play::game_is_running() {
        return Err("The game is not running. Play starts it.".into());
    }
    play::send_chat(line)
}
fn classic_visuals(ctx: &egui::Context) {
    // Tahoma is loaded from the local Windows installation, not distributed.
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\tahoma.ttf") {
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("ParaWorldTahoma".into(), egui::FontData::from_owned(bytes).into());
        fonts.families.entry(egui::FontFamily::Proportional).or_default()
            .insert(0, "ParaWorldTahoma".into());
        ctx.set_fonts(fonts);
    }
    ctx.set_theme(egui::Theme::Light);
    let mut style = (*ctx.style_of(egui::Theme::Light)).clone();
    style.visuals = egui::Visuals::light();
    style.visuals.window_fill = PANEL;
    style.visuals.panel_fill = PANEL;
    style.visuals.extreme_bg_color = PAPER;
    style.visuals.window_corner_radius = 0.into();
    style.visuals.menu_corner_radius = 0.into();
    style.visuals.widgets.inactive.bg_fill = PANEL;
    style.visuals.widgets.hovered.bg_fill = PAPER;
    style.visuals.widgets.active.bg_fill = egui::Color32::from_rgb(213, 205, 189);
    for widget in [&mut style.visuals.widgets.inactive, &mut style.visuals.widgets.hovered,
                   &mut style.visuals.widgets.active] {
        widget.fg_stroke.color = INK;
    }
    style.spacing.item_spacing = egui::vec2(2.0, 2.0);
    style.spacing.button_padding = egui::vec2(3.0, 1.0);
    style.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(10.0));
    style.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(10.0));
    style.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(9.0));
    style.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(11.0));
    ctx.set_style_of(egui::Theme::Light,style);
}
fn editor_ui(mut contexts: EguiContexts, mut state: ResMut<ParaWorldState>,
             (mut edit,mut brush_preview,mut prop_scene):(
                 ResMut<terrain_edit::TerrainEdit>,
                 ResMut<brush_decal::BrushPreview>,
                 prop_edit::PropScene,
             ),
             mut paint: ResMut<terrain_paint::TerrainPaint>,
             mut clutter_paint: ResMut<clutter_paint::ClutterPaint>,
             camera_query: Query<(&Camera,&GlobalTransform),With<ParaWorldCamera>>,
             mut initialized: Local<bool>,
             mut orbit: ResMut<OrbitCamera>, mut loaded: ResMut<LoadedArea>,
             mut streaming: ResMut<streaming::WorldStreaming>,
             sky_mgr: Res<sky::SkyManager>,
             mut commands: Commands,
             mut client: ResMut<client_data::ClientFiles>,
             (mut viewer,mut thumbs,mut npcs,mut autosave,mut history):(ResMut<prop_viewer::PropViewer>,ResMut<thumbnails::Thumbnails>,
                ResMut<npc::NpcLayer>,Local<autosave::Autosave>,Local<history::History>),
             mut clutter_preview: ResMut<clutter::ClutterPreview>) -> Result {
    let ctx = contexts.ctx_mut()?;
    if !*initialized { classic_visuals(ctx); *initialized = true; }
    // Reserve the dynamically measured window area before arranging nested panels.
    if (ctx.zoom_factor() - state.ui_zoom).abs() > 0.001 {
        ctx.set_zoom_factor(state.ui_zoom);
    }
    orbit.ui_pixels_per_point = ctx.pixels_per_point();
    prop_scene.sync(if streaming.active_map.is_some() {
        Some((None, streaming.generation + 1))
    } else {
        Some((loaded.mesh_entity, 0))
    });
    // egui 0.36 panels operate within Ui. The outer area is remeasured
    // each frame from the current logical window rect; the inner panels
    // consume top/right/bottom space before the terrain viewport.
    egui::Area::new(egui::Id::new("paraworld-main-root"))
        .fixed_pos(ctx.content_rect().min)
        .order(egui::Order::Background)
        .show(ctx, |root| {
            // Clamp the root to the CURRENT frame, including when shrinking a window.
            root.set_width(ctx.content_rect().width());
            root.set_height(ctx.content_rect().height());
            egui::CentralPanel::no_frame().show(root, |ui| {
                ui_shell::top_bar(ui, &mut state, &streaming, &loaded, &client);
                ui_shell::view_bar(ui, &mut state);
                ui_shell::status_line(ui, &state, &loaded, orbit.as_mut(), streaming.as_ref());
                ui_shell::tool_rail(ui, &mut state);
                // Water and zone tools only work while their panel is shown.
                state.water_tool.open = state.dock_visible && state.dock_tab == ui_shell::WATER;
                state.zone_sky.open = state.dock_visible && state.dock_tab == ui_shell::ZONE;
                if state.dock_visible {
                    dock_panels(ui, &mut state, &mut loaded, &client, edit.as_mut(), paint.as_mut(), clutter_paint.as_mut(), viewer.as_mut(), streaming.as_mut(), orbit.as_mut(), clutter_preview.as_mut(), &mut commands, &mut prop_scene.edit, &mut thumbs, &mut npcs);
                }
                viewport(ui, &mut state, orbit.as_mut(), loaded.as_mut(), streaming.as_mut(), &sky_mgr,
                    edit.as_mut(), paint.as_mut(), clutter_paint.as_mut(),
                    brush_preview.as_mut(), &camera_query, &mut prop_scene, &mut npcs, &client, &mut commands);
            });
        });
    ui_shell::keys(ctx, &mut state);
    file_menu::keys(ctx, &mut state);
    state.view_focus = Vec2::new(orbit.focus.x, orbit.focus.z);
    state.cursor_info = brush_preview.position.and_then(|at| {
        let h = |dx: f32, dz: f32| edit.surface_height(Vec2::new(at.x + dx, at.y + dz));
        let height = h(0.0, 0.0)?;
        let slope = match (h(-2.0, 0.0), h(2.0, 0.0), h(0.0, -2.0), h(0.0, 2.0)) {
            (Some(w), Some(e), Some(n), Some(s)) =>
                Some(Vec2::new(e - w, s - n).length().atan2(4.0).to_degrees()),
            _ => None,
        };
        Some(match slope {
            Some(slope) => format!("height {height:.1} m, {slope:.0}\u{b0}"),
            None => format!("height {height:.1} m"),
        })
    });
    terrain_extras::run_requests(&mut state, edit.as_mut(), paint.as_mut(), streaming.as_mut(), loaded.as_mut(),
        &prop_scene);
    let zone_changed=zone_layers::run(&mut state, edit.as_mut(), paint.as_mut(), streaming.as_mut());
    let points_moved=points::run(&mut state, edit.as_mut(), paint.as_mut(), streaming.as_mut());
    landform_ui::run(&mut state, edit.as_ref(), streaming.as_ref(), loaded.as_ref(), &prop_scene);
    let landform=state.landform.filed.take();
    let grouped=area_tool::run(&mut state, edit.as_mut(), paint.as_mut(), streaming.as_mut(), loaded.as_mut(),
        &mut prop_scene);
    let view=orbit.rect.map(|r|r.map(|v|(v*orbit.ui_pixels_per_point).max(0.) as u32));
    let busy=ctx.input(|i|i.pointer.any_down());
    state.change=history.serial;
    let by_ai=mcp_tools::run(mcp_tools::World {state:&mut state,edit:&mut edit,paint:&mut paint,clutter:&mut clutter_paint,
        streaming:&mut streaming,loaded:&mut loaded,orbit:&mut orbit,npcs:&mut npcs,props:&mut prop_scene,
        client:&client,thumbs:&mut thumbs,commands:&mut commands,view},busy);
    // Keyboard undo/redo when no text editor is focused.
    if !ctx.egui_wants_keyboard_input() {
        let (undo,redo)=ctx.input(|i|(
            i.modifiers.command && i.key_pressed(egui::Key::Z) && !i.modifiers.shift,
            (i.modifiers.command && i.key_pressed(egui::Key::Y)) ||
            (i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::Z)),
        ));
        state.terrain_undo_request |= undo;
        state.terrain_redo_request |= redo;
    }
    // The buttons of the object panel use the same history.
    match prop_scene.edit.request {
        Some(prop_edit::Request::Undo) => { prop_scene.edit.request=None; state.terrain_undo_request=true; }
        Some(prop_edit::Request::Redo) => { prop_scene.edit.request=None; state.terrain_redo_request=true; }
        _ => {}
    }
    let zone=streaming.active_map.is_some();
    let (cross_height,cross_paint)=streaming.history_counts();
    state.zone_sky.end_step();
    let counts=[
        if zone {cross_height} else {edit.pushes},
        if zone {cross_paint} else {paint.pushes},
        clutter_paint.pushes, prop_scene.edit.pushes, state.data.pushes, state.zone_content.places.pushes,
        state.water_tool.pushes, state.zone_sky.pushes,
    ];
    {
        let tool=state.sculpt_tool;
        if let Some(label)=grouped.or(landform).or(points_moved).or(zone_changed).or(by_ai) {
            history.observe_group(counts,label);
        }
        history.observe(counts,&|kind| match kind {
            history::Kind::Height => format!("Terrain ({tool})"),
            history::Kind::Paint => "Paint".into(),
            history::Kind::Clutter => "Clutter".into(),
            history::Kind::Objects => "Objects".into(),
            history::Kind::Masks => "Holes / masks".into(),
            history::Kind::Places => "Places".into(),
            history::Kind::Water => "Water".into(),
            history::Kind::Sky => "Sky / zone of cells".into(),
        });
    }
    adjust::run(&mut state, &history, counts[0], ctx.input(|i|i.pointer.any_down()),
        &mut edit, &mut paint, &mut streaming);
    let jump=std::mem::take(&mut state.history_jump);
    let undo=std::mem::take(&mut state.terrain_undo_request) as i32;
    let redo=std::mem::take(&mut state.terrain_redo_request) as i32;
    let steps=if jump!=0 {jump} else {redo-undo};
    for _ in 0..steps.unsigned_abs() {
        let forward=steps>0;
        state.status=history.step(forward,&mut |kind| {
            use history::{Kind,Outcome};
            let done=|ok:bool| if ok {Outcome::Done} else {Outcome::Gone};
            match kind {
                Kind::Height | Kind::Paint if zone => {
                    let painting=kind==Kind::Paint;
                    if streaming.step_back(forward,painting,&mut edit,&mut paint) {Outcome::Done}
                    else if streaming.has_step(forward,painting) {Outcome::Blocked}
                    else {Outcome::Gone}
                }
                Kind::Height => done(if forward {edit.redo()} else {edit.undo()}),
                Kind::Paint => done(if forward {paint.redo()} else {paint.undo()}),
                Kind::Clutter => done(if forward {clutter_paint.redo()} else {clutter_paint.undo()}),
                Kind::Objects => {
                    let props=if zone {&mut streaming.zone_props} else {&mut loaded.props};
                    done(if forward {prop_scene.redo(props)} else {prop_scene.undo(props)})
                }
                Kind::Masks => done(state.data.step(forward)),
                Kind::Places => done(state.zone_content.step(forward)),
                Kind::Water => water_tool::step(forward,&mut state,&edit,&mut streaming,&mut loaded),
                Kind::Sky => zone_sky::step(forward,&mut state,&edit,&mut streaming,&mut loaded),
            }
        });
    }
    if state.show_history {
        let mut open=true;
        egui::Window::new("History").id(egui::Id::new("paraworld-history"))
            .open(&mut open).default_width(220.0).show(ctx,|ui|{
                egui::ScrollArea::vertical().max_height(360.0).stick_to_bottom(true).show(ui,|ui|{
                    let done=history.done();
                    if done.is_empty() && history.undone().is_empty() {
                        ui.small("Nothing done yet.");
                    }
                    for (i,entry) in done.iter().enumerate() {
                        let current=i+1==done.len();
                        if ui.selectable_label(current,format!("{}. {}",i+1,entry.label))
                            .on_hover_text("Go back to this step").clicked() {
                            state.history_jump=-((done.len()-1-i) as i32);
                        }
                    }
                    for (i,entry) in history.undone().iter().rev().enumerate() {
                        let text=egui::RichText::new(format!("{}. {}",done.len()+i+1,entry.label)).weak();
                        if ui.selectable_label(false,text).on_hover_text("Redo up to this step").clicked() {
                            state.history_jump=i as i32+1;
                        }
                    }
                });
            });
        state.show_history=open;
    }
    if std::mem::take(&mut state.splat_heights_requested) && let Some(grid) = edit.grid() {
        let span = grid.max - grid.min;
        state.splat.low_top = grid.min + span * 0.1;
        state.splat.high_bottom = grid.min + span * 0.7;
    }
    if std::mem::take(&mut state.auto_splat_requested) {
        state.status = if paint.auto_splat(&state.splat, &|at| edit.surface_height_clamped(at)) {
            "Tile textured by height and slope (Undo in Paint brings the old painting back)".into()
        } else {
            "Auto texture needs an open tile and a Middle texture".into()
        };
    }
    // The landform brush lays its own textures.
    edit.options.follow_rules = (state.follow_rules && !state.landform.drawing()).then_some(state.splat);
    if let Some(note) = edit.layer_note.take() {
        state.status = note;
    }
    if let Some(request) = edit.options.path_request.take() {
        let samples = terrain_tools::spline(&edit.options.path);
        let mut done = Vec::new();
        match request {
            terrain_tools::PathApply::Bake => {
                if edit.options.path_reshape && edit.apply_path(&samples) {
                    done.push("ground reshaped".to_string());
                }
            }
            terrain_tools::PathApply::NewLayer => {
                edit.add_path_layer();
                done.push("new path layer".to_string());
            }
            terrain_tools::PathApply::UpdateLayer => {
                edit.update_path_layer();
                done.push("path layer updated".to_string());
            }
        }
        if edit.options.path_paint {
            match paint.selected_id {
                Some(id) if paint.ready() => {
                    let (width, falloff) = (edit.options.path_width, edit.options.path_falloff.min(3.0));
                    let widths = terrain_tools::sample_widths(&edit.options.path, &edit.options.path_widths,
                        width, samples.len());
                    let (changed, full) = paint.paint_where(id, &|at| terrain_tools::nearest_width(&samples, &widths, at)
                        .map_or(0.0, |(distance, _, width)| terrain_tools::path_weight(distance, width, falloff)));
                    if changed { done.push(format!("texture #{id} painted")); }
                    if full > 0 { done.push(format!("{full} cell(s) already hold four textures")); }
                }
                _ => done.push("no texture chosen in the Paint tab".into()),
            }
        }
        state.status = if done.is_empty() { "Path: nothing to change on this tile".into() }
            else { format!("Path: {}", done.join(", ")) };
    }
    if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
        state.save_to_game = true;
    }
    if let Some(text)=autosave.show(ctx) {
        state.status=text;
    }
    let busy=edit.stroking() || paint.stroking() || ctx.input(|i|i.pointer.any_down());
    if autosave.due() && !busy && streaming.ready_ahead(&edit,&paint,&clutter_paint,loaded.tile.as_ref()) {
        let tiles=if streaming.active_map.is_some() {
            let (mut tiles,mut errors)=streaming.edited_tiles(&edit,paint.as_mut(),&clutter_paint);
            zone_props::add_to_tiles(&streaming,&mut tiles,&mut errors,
                prop_scene.edit.removed(),&|i|prop_scene.footprint(i));
            state.zone_sky.add_to_tiles(&mut tiles,&mut errors);
            state.water_tool.add_to_tiles(&mut tiles,&mut errors);
            state.data.add_to_tiles(&mut tiles,&mut errors,&|path| streaming.loaded_tiles.values()
                .find(|t| t.path == path).map(|t| t.raw_area.original.clone()));
            tiles
        } else if let (Some(area),Some(source))=(loaded.tile.as_ref(),edit.source.clone()) {
            let ready=streaming.ahead.take(&area_save::Ahead::key(&edit,&paint,&clutter_paint));
            let composed=ready.map(|r|r.map(|(_,bytes,summary)|(bytes,summary)))
                .unwrap_or_else(||area_save::compose(area,&edit.changes(),paint.as_mut(),&clutter_paint))
                .and_then(|(bytes,mut summary)|{
                    let (bytes,with_props)=zone_props::compose_single(area,bytes,&loaded.props,
                        prop_scene.edit.removed(),&source,&|i|prop_scene.footprint(i))?;
                    if with_props { summary=format!("{summary}, props"); }
                    let bytes=state.zone_sky.apply(&source,bytes,&mut summary)?;
                    let bytes=state.water_tool.apply(&source,bytes,&mut summary)?;
                    let bytes=state.data.apply(&source,bytes,&mut summary)?;
                    Ok((bytes,summary))
                });
            match composed {
                // Water, sky or masks alone leave the first words in place.
                Ok((bytes,summary)) if bytes!=area.original => vec![(source,bytes,
                    summary.replace("no changes, content as loaded",""))],
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let target=|source:&Path|debug_client::mods_folder(source).zip(source.file_name())
            .map(|(folder,name)|folder.join(name));
        if let Some(text)=autosave.keep(tiles,&target) {
            state.status=text;
        }
    }
    if std::mem::take(&mut state.parat_save_dialog) {
        if streaming.active_map.is_some() || loaded.tile.is_none() {
            state.save_report=Some((false,"Open a single AREA tile first; zones cannot be saved as .ParaT yet.".into()));
        } else if let Some(file)=rfd::FileDialog::new().set_title("Save as .ParaT")
            .add_filter("ParaT tile", &["parat"]).set_file_name("tile.parat").save_file() {
            state.parat_target=Some(file);
            state.terrain_save_dialog=true;
        }
    }
    if std::mem::take(&mut state.parat_new_map) {
        if let Some(folder)=rfd::FileDialog::new()
            .set_title("New map: create or choose an empty folder, for example World/Maps/MyMap").pick_folder() {
            match parat::new_map(&folder) {
                Ok(area)=>{
                    paint.reload_library();
                    state.terrain_view=0;
                    if file_menu::open_own(&mut state,&mut paint,&client,&folder).is_err() || state.pending_load.is_none() {
                        state.area_standalone=true;
                        state.area_path=area.to_string_lossy().into_owned();
                        state.pending_load=Some(state.area_path.clone());
                    }
                    state.status="New map. Add its textures with File > Own maps > Add texture...".into();
                }
                Err(error)=>state.save_report=Some((false,format!("No map created.\n\n{error}"))),
            }
        }
    }
    if std::mem::take(&mut state.parat_add_material) {
        match own_materials::folder() {
            None=>state.save_report=Some((false,"Open or create a .ParaT map folder first.".into())),
            Some(folder)=>if let Some(albedo)=rfd::FileDialog::new()
                .set_title("Colour texture (PNG, height in the alpha channel)")
                .add_filter("PNG", &["png"]).pick_file() {
                let normal=rfd::FileDialog::new().set_title("Normal map (PNG), or Cancel for none")
                    .add_filter("PNG", &["png"]).pick_file();
                match parat::add_material(&folder,&albedo,normal.as_deref()) {
                    Ok(id)=>{
                        paint.reload_library();
                        state.status=format!("Texture added as material #{id}; pick it in Paint.");
                    }
                    Err(error)=>state.save_report=Some((false,format!("Not added.\n\n{error}"))),
                }
            }
        }
    }
    if let Some(coords)=state.add_tile.take() {
        state.status=own_map::add_tile(&mut streaming,&edit,coords).unwrap_or_else(|error|format!("No tile added: {error}"));
    }
    if let Some(note)=state.plants_window.show(ctx) { state.status=note; }
    if state.materials_window.show(ctx) {
        paint.reload_library();
        paint.rebuild_pending=true;
        paint.reload_materials=true;
    }
    let play=std::mem::take(&mut state.play_requested);
    let mut failed=false;
    // A single AREA is always written, a zone only where something was edited.
    if play && (streaming.active_map.is_some() || loaded.tile.is_some()) {
        state.save_to_game=true;
    }
    if state.terrain_save_dialog || state.save_to_game {
        let quick=std::mem::take(&mut state.save_to_game);
        state.terrain_save_dialog = false;
        edit.end_stroke();
        paint.end();
        clutter_paint.end();
        streaming.finish_stroke(&mut edit, &mut paint);
        let report=if streaming.active_map.is_some() {
            // Zone view: every tile that was edited, not only the one under the mouse.
            let lagging=streaming.settle_zone(&mut edit);
            let (mut tiles,mut errors)=streaming.edited_tiles(&edit,paint.as_mut(),&clutter_paint);
            errors.extend(lagging);
            let with_props=zone_props::add_to_tiles(&streaming,&mut tiles,&mut errors,
                prop_scene.edit.removed(),&|i|prop_scene.footprint(i));
            state.zone_sky.add_to_tiles(&mut tiles,&mut errors);
            state.water_tool.add_to_tiles(&mut tiles,&mut errors);
            state.data.add_to_tiles(&mut tiles,&mut errors,&|path| streaming.loaded_tiles.values()
                .find(|t| t.path == path).map(|t| t.raw_area.original.clone()));
            if play {
                tiles.retain(|t|t.2!="no changes, content as loaded");
            }
            let report=if play && tiles.is_empty() && errors.is_empty() {
                Ok(String::new())
            } else {
                let written=tiles.clone();
                let report=save_zone_tiles(tiles,errors);
                if report.is_ok() {
                    autosave.saved(&written);
                    state.aids.note_saved(&written);
                }
                report
            };
            if report.is_ok() {
                streaming.prop_saved.extend(with_props);
            }
            let report=report.map(|mut text|{
                if let Err(error)=edit.save_layers(&|source|debug_client::mods_folder(source)
                    .zip(source.file_name()).map(|(folder,name)|folder.join(name))) {
                    text.push_str(&format!("\nNote: layers not saved: {error}"));
                } else if let Some(folder)=streaming.own_map().map(|m|m.dir_path.clone()).or_else(||
                    streaming.active_map.as_ref().and_then(|m|m.tiles.values().next()).and_then(|tile|debug_client::mods_folder(tile)))
                    && let Err(error)=streaming.zone.save(&folder) {
                    text.push_str(&format!("\nNote: zone layers not saved: {error}"));
                }
                text
            });
            Some(report)
        } else {match (loaded.tile.as_ref(),edit.source.clone()) {
            (Some(area),Some(source))=>{
                // The same path the client uses, inside the game folder.
                let game_file=debug_client::mods_folder(&source).zip(source.file_name())
                    .map(|(folder,name)|folder.join(name));
                // A .ParaT working copy is saved in place; "Save as .ParaT" makes a new one.
                let target=state.parat_target.take();
                let link=target.clone().or_else(||parat::linked(&source));
                let chosen=match game_file {
                    _ if target.is_some()=>target.as_deref().map(|t|parat::work_area(t,&source)),
                    _ if link.is_some()=>Some(source.clone()),
                    Some(file) if quick=>Some(file),
                    game_file=>{
                        let name=source.file_name().map(|n|n.to_string_lossy().into_owned())
                            .unwrap_or_else(||"terrain.area".into());
                        let mut picker=rfd::FileDialog::new()
                            .set_title("Save WildStar AREA")
                            .add_filter("WildStar AREA", &["area"])
                            .set_file_name(name);
                        if let Some(parent)=game_file.as_deref().and_then(Path::parent).or(source.parent()){
                            picker=picker.set_directory(parent);
                        }
                        picker.save_file()
                    }
                };
                chosen.map(|chosen|{
                    let heights=edit.changes();
                    let scenes=if link.is_some() {Ok(())} else {
                        godot_project::refuse(loaded.props.iter().filter(|p|!prop_scene.edit.is_removed(p.index)).map(|p|p.model_path.as_deref()))
                    };
                    scenes.and_then(|()|area_save::compose(area,&heights,paint.as_mut(),&clutter_paint))
                        .and_then(|(bytes,mut summary)|{
                            let (bytes,with_props)=zone_props::compose_single(area,bytes,&loaded.props,
                                prop_scene.edit.removed(),&source,&|i|prop_scene.footprint(i))?;
                            if with_props {
                                summary.push_str(", props");
                            }
                            let bytes=state.zone_sky.apply(&source,bytes,&mut summary)?;
                            let bytes=state.water_tool.apply(&source,bytes,&mut summary)?;
                            let bytes=state.data.apply(&source,bytes,&mut summary)?;
                            area_save::write(&chosen,&bytes,debug_client::is_mod(&chosen) || link.is_some())?;
                            if let Some(file)=&link {
                                parat::save(&chosen,file)?;
                                summary.push_str(&format!("\n.ParaT: {}",file.display()));
                            }
                            let written=[(source.clone(),bytes.clone(),String::new())];
                            autosave.saved(&written);
                            state.aids.note_saved(&written);
                            if let Err(error)=edit.save_layers(&|_|Some(chosen.clone())) {
                                summary.push_str(&format!("\nNote: layers not saved: {error}"));
                            }
                            let packed=if debug_client::is_mod(&chosen) {
                                "\n\nThe game loads it after a restart through PlayWildStar.bat."
                            } else {""};
                            Ok(format!("Saved:\n{}\n\n{summary}{packed}",chosen.display()))
                        })
                })
            }
            _=>Some(Err("No AREA is open. Use File > Open map or Open file, \
                then paint or sculpt.".to_string())),
        }};
        if let Some(report)=report {
            let (saved,text)=match report {
                Ok(text)=>(true,text),
                Err(error)=>(false,format!("NOT saved.\n\n{error}")),
            };
            failed=!saved;
            if saved {
                state.saved_change=Some(history.serial);
                state.sky_unsaved=false;
                file_menu::note_saved(&mut state);
            }
            state.status=text.replace('\n'," ");
            let own=streaming.own_map().is_some() || edit.source.as_deref().is_some_and(|s|parat::linked(s).is_some());
            if saved && !play && !own {
                play::sync_in_background();
                state.status.push_str(" | handing over to client and server...");
            }
            // "Play" only stops to report a failure, or edits that were left out.
            if !(play && saved) || text.contains("Note: ") {
                state.save_report=Some((saved,text));
            }
        } else {
            failed=true;
        }
    }
    file_menu::run(ctx,&mut state,&mut edit,&mut paint,&mut clutter_paint,&mut streaming,&mut loaded,&mut viewer,
        &prop_scene,&client,&mut commands);
    if play && !failed {
        state.status=if play::game_is_running() {
            let line=teleport_line_for_view(&state,&streaming,&edit,&orbit,&client,None);
            ctx.copy_text(line.clone());
            match teleport_into_game(&line) {
                Ok(reply)=>format!("{reply} | saved files and creatures load after a restart of the game"),
                Err(reply)=>reply,
            }
        } else {
            play::start().unwrap_or_else(|error|error)
        };
    }
    if let Some(text)=play::sync_result() {
        state.status=text;
    }
    if let Some(text)=play::restart_result() {
        state.status=text;
    }
    if let Some(lines)=play::check_result() {
        let problems=lines.iter().filter(|l|l.0=="FAIL").count();
        state.status=if problems>0 {format!("Check: {problems} problem(s) between client and server")}
            else {"Check: client and server agree".to_string()};
        state.check_lines=lines;
        state.check_open=true;
    }
    let place=state.teleport_to.take();
    if std::mem::take(&mut state.teleport_requested) || place.is_some() {
        // Also on the clipboard: if typing into the game fails, paste it into the chat.
        let line=teleport_line_for_view(&state,&streaming,&edit,&orbit,&client,
            place.as_ref().map(|p|p.1));
        ctx.copy_text(line.clone());
        let to=place.map_or(String::new(),|p|format!("{}: ",p.0));
        state.status=match teleport_into_game(&line) {
            Ok(reply)=>format!("{to}{reply} | also copied: Ctrl+V pastes it into the chat"),
            Err(reply)=>format!("{to}{reply} Command copied, paste it into the game chat: {line}"),
        };
    }
    if let Some((saved,text))=state.save_report.clone() {
        egui::Window::new(if saved {"AREA saved"} else {"Saving failed"})
            .id(egui::Id::new("paraworld-save-report"))
            .collapsible(false).resizable(false)
            .anchor(egui::Align2::CENTER_CENTER,egui::Vec2::ZERO)
            .show(ctx,|ui|{
                ui.set_max_width(520.0);
                ui.label(text);
                if ui.button("OK").clicked(){state.save_report=None;}
            });
    }
    if state.terrain_bundle_dialog {
        state.terrain_bundle_dialog=false;
        if let (Some(area),Some(source))=(loaded.tile.as_ref(),edit.source.as_ref()){
            let mut picker=rfd::FileDialog::new()
                .set_title("Choose a parent folder for a NEW seam-safe AREA bundle");
            if let Some(parent)=source.parent(){picker=picker.set_directory(parent);}
            if let Some(parent)=picker.pick_folder(){
                let heights=edit.changes();
                state.status=match terrain_bundle::export_bundle(
                    paint.as_mut(),clutter_paint.as_ref(),area,source,&heights,&parent,
                ){
                    Ok(paths)=>format!("Exported {} AREA tiles into new isolated bundle: {}",
                        paths.len(),paths.first().and_then(|p|p.parent())
                            .map(|p|p.display().to_string()).unwrap_or_default()),
                    Err(err)=>format!("AREA bundle export blocked: {err}"),
                };
            }
        }else{
            state.status="Open an editable standalone AREA first".into();
        }
    }
    area_inspector_panel(ctx, &mut state, &loaded);
    ui_shell::map_window(ctx, &mut state, streaming.as_mut(), orbit.as_mut());
    ui_shell::windows(ctx, &mut state, &loaded, &client, streaming.as_ref(), &sky_mgr);
    if state.change_client_root {
        client.settings_open=true;
        state.change_client_root=false;
    }
    let new_path={
        let state_ref=state.as_mut();
        new_area::show(ctx,&mut state_ref.new_area_dialog,&mut state_ref.new_area_options,
            client.index.as_deref(),&mut state_ref.zone_sky)
    };
    if let Some((path,tiles))=new_path{
        // One tile opens alone, a grid streams like a real map.
        state.terrain_view=0; // visible native height preview without ClientData
        state.file.ask(file_menu::Leave::Load{path:path.clone(),alone:tiles<=1});
        state.status=format!("Created AREA: {}. Loading terrain...",path.display());
        if debug_client::is_mod(&path) {
            // A new folder in the game folder becomes a world and reaches the server.
            play::sync_in_background();
        }
    }
    if std::mem::take(&mut state.open_file_dialog) { file_menu::choose_file(&mut state,&mut client); }
    if state.open_custom_tip_dialog {
        state.open_custom_tip_dialog = false;
        let mut picker = rfd::FileDialog::new()
            .set_title("Load Custom Brush Tip (All Formats: PNG, TGA, BMP, TIFF, DDS, HDR, TEX, RAW, R16, ASC, *.*)")
            .add_filter("All Files (*.*)", &["*"])
            .add_filter(
                "Brush & Height Formats",
                &["png", "tga", "bmp", "tif", "tiff", "dds", "hdr", "ico", "pgm", "ppm", "pnm", "ff", "tex", "raw", "r16", "r8", "asc", "csv", "txt"],
            );
        if let Some(root) = client.client_data_dir() {
            picker = picker.set_directory(root);
        }
        if let Some(file) = picker.pick_file() {
            match brush_profile::load_custom_tip_from_path(&file) {
                Ok(summary) => {
                    state.custom_tip = true;
                    state.status = format!("Loaded custom brush tip: {summary}");
                }
                Err(err) => {
                    state.status = format!("Failed to load custom brush: {err}");
                }
            }
        }
    }
    zone_browser_dialog(ctx, &mut state, streaming.as_mut(), &client);
    if std::mem::take(&mut state.area.show_originals) {
        state.originals.open = true;
        if streaming.available_maps.is_empty() { streaming.refresh_available_maps(&client); }
    }
    match state.originals.window(ctx, &streaming.available_maps, &client) {
        Some(originals::Taken::Piece(piece)) => {
            state.area.hold(*piece);
            state.area.move_source = false;
            ui_shell::show_slice(&mut state);
            state.status = "Piece in hand: click puts it down, double-click places it.".into();
        }
        Some(originals::Taken::Style(style)) => {
            state.status = match style.keep() {
                Ok(()) => format!("Style {} kept. Select ground and apply it in the slice panel.", style.name),
                Err(error) => format!("Style not kept: {error}"),
            };
            state.area.forget_styles();
            state.landform.forget();
            state.area.style = Some(style.name.clone());
        }
        Some(originals::Taken::Landform(profile)) => {
            state.dock_visible = true;
            state.dock_tab = ui_shell::TERRAIN;
            state.mode = landform::MODE;
            state.sculpt_tool = SCULPT_TOOLS[landform::MODE];
            let size = state.brush_size;
            state.brush_size = state.landform.leave(size);
            state.landform.radius = profile.width;
            state.status = format!("Landform {}: click or drag on the ground. Save it in the panel to keep it.", profile.name);
            state.landform.profile = *profile;
        }
        None => {}
    }
    if let Some(style) = state.area.compare.take() {
        match area_tool::style_ground(&mut state, &mut edit, &mut paint, &mut streaming, &mut loaded, &mut prop_scene) {
            Some(own) => {
                paint.ensure_library(&client);
                state.originals.compare(style, own, paint.library.clone(), &client);
            }
            None => state.status = "Select the ground to compare first.".into(),
        }
    }
    state.originals.comparison(ctx);
    {
        // First run: check what is ready, and show the setup once if something is missing.
        static SETUP_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !setup::asked() { setup::refresh(); }
        else if !setup::checking() && !SETUP_SHOWN.swap(true, std::sync::atomic::Ordering::SeqCst) && setup::needs_attention() {
            client.settings_open = true;
        }
    }
    client_data::settings_panel(ctx,&mut client);
    Ok(())
}
fn command(state: &mut ParaWorldState, name: &'static str) {
    state.active = name;
    state.status = format!("{name}");
    match name {
        "New" | "New AREA..." => {
            state.new_area_dialog=true;
            state.new_area_options.error.clear();
        }
        "Clear Selection" => {
            state.restricted = false;
            state.circle = 0;
        }
        "Undo" => {state.terrain_undo_request = true;}
        "Redo" => {state.terrain_redo_request = true;}
        "Save" => {state.save_to_game = true;}
        "Save As" | "Save Package" => {state.terrain_save_dialog = true;}
        "Export AREA Bundle..." => {state.terrain_bundle_dialog = true;}
        "Terrain Sculpt" | "Sculpt" => {
            state.dock_tab = 0;
            state.dock_visible = true;
        }
        "Terrain Paint" | "Paint" => {
            state.dock_tab = 1;
            state.dock_visible = true;
        }
        "Height Brush" | "Smooth" | "Flatten" | "Noise" | "Clone" | "Stamp" | "Terrace" | "Erode" | "Path" | "Rain" | "Masks" => {
            state.sculpt_tool = name;
            state.mode = match name {
                "Smooth" => 1, "Flatten" => 2, "Noise" => 3,
                "Clone" => 4, "Stamp" => 5, "Terrace" => 6, "Erode" => 7, "Path" => 8, "Rain" => 9, "Masks" => 10, _ => 0,
            };
            state.dock_tab = 0;
            state.dock_visible = true;
        }
        "Texture Brush" | "Texture Brush Properties" => {
            state.paint_tool = "Texture Brush";
            state.dock_tab = 1;
            state.dock_visible = true;
        }
        "Color Brush" | "Color Brush Properties" | "Color Palette" => {
            state.paint_tool = "Color Brush";
            state.dock_tab = 1;
            state.dock_visible = true;
        }
        "Texture Size" => {
            state.paint_tool = "Texture Size";
            state.dock_tab = 1;
            state.dock_visible = true;
        }
        "Clutter" | "Clutter Preset" => {
            state.dock_tab = 2;
            state.dock_visible = true;
        }
        "Select" | "Translate" | "Rotate" | "Scale" => {
            state.prop_tool = Some(match name {
                "Select" => prop_edit::Mode::Select,
                "Rotate" => prop_edit::Mode::Rotate,
                "Scale" => prop_edit::Mode::Scale,
                _ => prop_edit::Mode::Move,
            });
            state.dock_tab = 3;
            state.dock_visible = true;
        }
        "Props" | "Prop Models" | "Snap Points Properties" | "Object List" | "Prop Viewer" => {
            state.dock_tab = 3;
            state.dock_visible = true;
        }
        "Water" => { state.dock_tab = ui_shell::WATER; state.dock_visible = true; }
        "Environment" | "Sky" | "Fog" | "Lights" | "World" | "Zones" => {
            state.dock_tab = ui_shell::ZONE;
            state.dock_visible = true;
        }
        "Render" | "Render Options" => state.render_window = true,
        "AREA Inspector" | "Chunk Inspector" | "Inspect" => state.area_inspector = true,
        "UI 80%" => state.ui_zoom = 0.8,
        "UI 100%" => state.ui_zoom = 1.0,
        "UI 125%" => state.ui_zoom = 1.25,
        "UI 150%" => state.ui_zoom = 1.5,
        "Land Chunk Grid" => state.grid = !state.grid,
        "Dynamic Shadows" => state.shadow_preview_enabled = !state.shadow_preview_enabled,
        "Hide Shadows" => state.shadow_preview_enabled = false,
        "3D AREA View" => state.raw_view = true,
        "Open Zone..." => {
            state.open_zone_dialog = true;
        }
        "Open file..." => state.open_file_dialog = true,
        "Save as .ParaT..." => state.parat_save_dialog = true,
        "New .ParaT map..." => state.parat_new_map = true,
        "Add texture to .ParaT map..." => state.parat_add_material = true,
        ".ParaT materials..." => state.materials_window.open = true,
        "Choose Client Root..." | "ClientData Settings..." => state.change_client_root = true,
        _ => {}
    }
}
fn viewport(ui_root:&mut egui::Ui, state:&mut ParaWorldState,
            orbit:&mut OrbitCamera,loaded:&mut LoadedArea,
            streaming:&mut streaming::WorldStreaming,
            sky_mgr:&sky::SkyManager,
            edit:&mut terrain_edit::TerrainEdit,
            paint:&mut terrain_paint::TerrainPaint,
            clutter_paint:&mut clutter_paint::ClutterPaint,
            decal:&mut brush_decal::BrushPreview,
            camera_query:&Query<(&Camera,&GlobalTransform),With<ParaWorldCamera>>,
            prop_scene:&mut prop_edit::PropScene,
            npcs:&mut npc::NpcLayer,
            client:&client_data::ClientFiles,
            commands:&mut Commands) {
    egui::CentralPanel::default()
        .frame(egui::Frame::default().fill(if state.raw_view {
            egui::Color32::TRANSPARENT
        } else { egui::Color32::from_rgb(37,24,49) }))
        .show(ui_root, |ui| {
            // Recomputed on every egui frame; hiding the pointer or switching
            // tools automatically hides the 3D projected brush geometry.
            decal.position=None;
            let rect = ui.available_rect_before_wrap();
            if state.raw_view {
                orbit.rect=Some([rect.left(),rect.top(),rect.right(),rect.bottom()]);
                let response=ui.allocate_rect(rect,egui::Sense::click_and_drag());
                if !ui.input(|i| i.pointer.primary_down()) {
                    // Before the strokes end: all it lays is one step.
                    landform_ui::release(state, edit, paint, streaming, loaded, prop_scene, client);
                    edit.end_stroke();
                    state.stamp_drag_start = None;
                    state.stroke.release();
                    state.path_drag = None;
                    state.area.release(edit);
                    state.points.release();
                    paint.end();
                    clutter_paint.end();
                }
                streaming.finish_stroke(edit, paint);
                state.stamp_preview = None;
                state.stamp_live = None;
                state.area.cursor = None;
                brush_profile::set_angle(edit.options.angle.to_radians());
                if !ui.input(|i| i.pointer.primary_down()) {
                    state.zone_sky.last_point = None;
                    state.data.end_stroke();
                }
                let mut dab_color_mode = None;
                state.pen.read(ui.ctx());
                // The pen presses the brush for this frame only.
                let pen_saved = (state.power, state.brush_size);
                state.power *= state.pen.factor(state.pen.strength, 0.1);
                state.brush_size *= state.pen.factor(state.pen.size, 0.15);
                let pointer_in_viewport = response.hovered()
                    || response.dragged_by(egui::PointerButton::Primary)
                    || response.dragged_by(egui::PointerButton::Secondary);
                if pointer_in_viewport {
                    if let Some(pointer) = ui.input(|i| i.pointer.latest_pos()) {
                        let (primary, shift, ctrl, alt, dt) = ui.input(|i| (
                            i.pointer.primary_down(),
                            i.modifiers.shift,
                            i.modifiers.ctrl || i.modifiers.command,
                            i.modifiers.alt,
                            i.stable_dt,
                        ));
                        let radius = (state.brush_size * 10.0).clamp(1.0, MAX_BRUSH * 10.0);
                        let mode = match state.mode {
                            1 => terrain_edit::BrushMode::Smooth,
                            2 => terrain_edit::BrushMode::Flatten,
                            3 => terrain_edit::BrushMode::Noise,
                            4 => terrain_edit::BrushMode::Clone,
                            5 => terrain_edit::BrushMode::Stamp,
                            6 => terrain_edit::BrushMode::Terrace,
                            7 => terrain_edit::BrushMode::Erode,
                            9 => terrain_edit::BrushMode::Rain,
                            11 => terrain_edit::BrushMode::Sharpen,
                            12 => terrain_edit::BrushMode::Pinch,
                            13 => terrain_edit::BrushMode::Smudge,
                            14 => terrain_edit::BrushMode::Plane,
                            18 => terrain_edit::BrushMode::Strata,
                            _ => terrain_edit::BrushMode::Raise,
                        };
                        // Held keys of the sculpt brushes: Shift smooths, Ctrl lowers.
                        let smoothing = shift && state.dock_tab == 0 && sculpting(state.mode);
                        let mode = if smoothing { terrain_edit::BrushMode::Smooth } else { mode };
                        edit.options.shift_smooth = smoothing;
                        let selected_before = state.selected_cell.min(255);
                        let restricted = if state.restricted { Some(selected_before) } else { None };

                        // 1. Active Stamp drag: keeps stamp anchored even if cursor moves off surface
                        if (state.dock_tab == 3 && !state.water_tool.takes_clicks())
                            || (state.dock_tab == ui_shell::ZONE && state.zone_sky.page == zone_sky::Page::More && state.zone_content.places.active) {
                            // Props and places: clicks select and drag the gizmo, no terrain brush.
                        } else if primary && state.points.dragging() {
                            // Held points follow the pointer, also over the sky.
                            if let Some(text) = state.points.drag_to(pointer.y) { state.status = text; }
                        } else if edit.is_ready()
                            && !state.water_tool.takes_clicks()
                            && state.dock_tab == 0
                            && mode == terrain_edit::BrushMode::Stamp
                            && primary
                            && !alt
                            && edit.stamp_anchor.is_some()
                        {
                            let start = state.stamp_drag_start.unwrap_or(pointer);
                            let drag_y = start.y - pointer.y;
                            let drag_x = pointer.x - start.x;
                            let raw_drag = drag_y + drag_x * 0.35;
                            let sign = if ctrl { -1.0 } else { 1.0 }
                                * if state.power < 0.0 { -1.0 } else { 1.0 };
                            // Dragging up raises the height, 4 px per metre; the slider follows.
                            let height = (state.stamp_drag_base + raw_drag * 0.25).clamp(-100.0, 100.0);
                            edit.options.stamp_height = height;
                            let delta_height = height * sign;
                            state.stamp_live = edit.stamp_anchor.map(|a| (a, state.stamp_ground, delta_height));
                            edit.stamp_drag(
                                radius, delta_height, state.hardness, state.falloff,
                                state.circle, restricted, state.custom_tip,
                            );
                            if let Some(anchor) = edit.stamp_anchor {
                                for at in edit.options.symmetry.points(anchor, edit.origin) {
                                    state.dabs.push(cross_tile::Dab::Stamp { at, radius, rise: delta_height,
                                        hardness: state.hardness, falloff: state.falloff, shape: state.circle,
                                        tip: state.custom_tip });
                                }
                            }
                            state.status = format!(
                                "Stamp ({:?}): {:+.1} m. Drag up or down to change the height, release to keep it.",
                                edit.stamp_shape, delta_height
                            );
                            if let Some(anchor) = edit.stamp_anchor {
                                let y = edit.surface_height_clamped(anchor).unwrap_or(0.0);
                                decal.show_ext(
                                    Vec3::new(anchor.x, y, anchor.y),
                                    radius, state.hardness, state.falloff,
                                    [1.0, 0.74, 0.24], false,
                                    state.circle, state.custom_tip, None,
                                );
                            }
                        } else if let Ok((camera, transform)) = camera_query.single() {
                            if let Ok(ray) = camera.viewport_to_world(
                                transform,
                                brush_decal::cursor_to_camera_target(
                                    pointer,
                                    orbit.ui_pixels_per_point,
                                    camera.target_scaling_factor().unwrap_or(orbit.ui_pixels_per_point),
                                ),
                            ) {
                                // Raycast active tile and all streamed tiles so aiming at any adjacent
                                // tile on screen seamlessly switches to and edits that tile.
                                // Streamed mode raycasts each tile exactly once; the bound
                                // editor tile is already part of `loaded_tiles`.
                                let mut best_hit: Option<(Option<wildstar_formats::zone::ZoneTileCoords>, Vec3)> =
                                    if streaming.active_map.is_some(){None}else{
                                        edit.raycast(ray).map(|h| (streaming.bound_tile, h))
                                    };
                                if streaming.active_map.is_some() {
                                    if let Some((coords, tile_hit)) = streaming.raycast_zone_tile(edit, ray) {
                                        best_hit = Some((Some(coords), tile_hit));
                                    }
                                }
                                if let Some((Some(hit_coords), _)) = best_hit {
                                    // A running stroke keeps its tile; the neighbours get copies.
                                    if streaming.bound_tile != Some(hit_coords) && !edit.stroking() && !paint.stroking() && !state.landform.drawing()
                                        // Not in the frame in which a stroke was written back.
                                        && !streaming.cross.tiles.values().any(|s| s.done)
                                        && (state.dock_tab != ui_shell::ZONE || primary) {
                                        edit.end_stroke();
                                        paint.end();
                                        clutter_paint.end();
                                        streaming.finish_stroke(edit, paint);
                                        streaming.bind_tile(
                                            hit_coords,
                                            state,
                                            loaded,
                                            edit,
                                            paint,
                                            clutter_paint,
                                        );
                                    }
                                }

                                if let Some((_, hit)) = best_hit {
                                    let world = Vec2::new(hit.x, hit.z);

                                    // 2. Alt + Left-Click Pipette (Eyedropper) for Texture, Color, Height & Clutter
                                    if state.dock_tab == ui_shell::ZONE {
                                        // Keep the clicked cell pinned when moving to the panel.
                                        if primary && !response.dragged_by(egui::PointerButton::Secondary)
                                            && let Some(cell) = edit.cell_at(world) {
                                            state.selected_cell = cell;
                                        }
                                        if state.zone_sky.painting() {
                                            let erase = state.zone_sky.erase || shift || ctrl;
                                            let radius = state.zone_sky.brush_radius.clamp(0.5, 64.0);
                                            let tint = if erase { [1.0,0.42,0.2] } else { [0.15,0.95,0.82] };
                                            decal.show_ext(hit, radius, 1.0, 0.0, tint, true, 0, false, None);
                                            if primary && response.is_pointer_button_down_on()
                                                && !response.dragged_by(egui::PointerButton::Secondary) {
                                                if alt {
                                                    if let Some(id) = data_tool::zone_at_point(streaming, loaded, edit, world) {
                                                        state.zone_sky.pick(id);
                                                    }
                                                    state.zone_sky.last_point = None;
                                                } else {
                                                    state.zone_sky.stroke_to(&mut state.data, streaming, loaded, edit, world, erase);
                                                }
                                            }
                                        }
                                    } else if state.water_tool.takes_clicks() {
                                        // The Water window sets the cell under the mouse.
                                        if primary && !response.dragged_by(egui::PointerButton::Secondary)
                                            && let Some(cell) = edit.cell_at(world) {
                                            state.selected_cell = cell;
                                            state.water_tool.stroke = Some(cell);
                                        }
                                    } else if alt && !response.dragged_by(egui::PointerButton::Secondary) {
                                        if state.dock_tab == 0 && state.mode == 14 {
                                            if response.clicked() {
                                                let plane = &mut edit.options.plane;
                                                *plane = match *plane {
                                                    [Some(a), None] => [Some(a), Some(hit)],
                                                    _ => [Some(hit), None],
                                                };
                                                state.status = if edit.options.plane[1].is_some() {
                                                    "Plane set: drag to flatten towards it".into()
                                                } else {
                                                    "Plane: Alt+Click the second point".into()
                                                };
                                            }
                                        } else if primary {
                                            match state.dock_tab {
                                                0 => {
                                                    edit.options.flatten_height = Some(hit.y);
                                                    edit.set_clone_anchor(world);
                                                    if let Some(cell) = edit.cell_at(world) {
                                                        state.selected_cell = cell;
                                                    }
                                                    state.status = format!(
                                                        "Pipette: Picked Height {:.2} m & Clone source at ({:.1}, {:.1})",
                                                        hit.y, world.x, world.y
                                                    );
                                                }
                                                1 => {
                                                    if state.paint_tool == "Color Brush"
                                                        || state.paint_tool == "Color Palette"
                                                    {
                                                        if let Some((cell, rgb)) =
                                                            paint.pick_color_at(world, state.tint.color_source)
                                                        {
                                                            state.selected_cell = cell;
                                                            paint.color = rgb;
                                                            state.status = format!(
                                                                "Pipette: Picked Color RGB({}, {}, {}) at Cell #{}",
                                                                rgb[0], rgb[1], rgb[2], cell
                                                            );
                                                        }
                                                    } else if let Some((cell, slot, id)) = paint.pick_layer_at(world) {
                                                        state.selected_cell = cell;
                                                        state.texture_index = slot;
                                                        state.status = format!(
                                                            "Pipette: Picked WorldLayer #{id} (Slot {}) at Cell #{}",
                                                            slot + 1,
                                                            cell
                                                        );
                                                    }
                                                }
                                                2 => {
                                                    if let Some((cell, slot, id)) = paint.pick_layer_at(world) {
                                                        state.selected_cell = cell;
                                                        state.clutter_layer = slot;
                                                        if let Some((_, preset, suppressed)) =
                                                            clutter_paint.pick_at(world, slot)
                                                        {
                                                            state.clutter_selector = preset;
                                                            state.clutter_brush_action =
                                                                if suppressed { 1 } else { 0 };
                                                            state.status = format!(
                                                                "Pipette: Clutter Slot {} (Layer #{id}), Preset #{preset}{} at Cell #{cell}",
                                                                slot + 1,
                                                                if suppressed { " [Suppressed]" } else { "" }
                                                            );
                                                        }
                                                    }
                                                }
                                                _ => {
                                                    let picked_layer = paint.pick_layer_at(world);
                                                    let picked_color =
                                                        paint.pick_color_at(world, state.tint.color_source);
                                                    if let Some((cell, slot, id)) = picked_layer {
                                                        state.selected_cell = cell;
                                                        state.texture_index = slot;
                                                        if let Some((_, rgb)) = picked_color {
                                                            paint.color = rgb;
                                                            state.status = format!(
                                                                "Pipette: Layer #{id} (Slot {}) & RGB({}, {}, {}) at Cell #{cell}",
                                                                slot + 1,
                                                                rgb[0],
                                                                rgb[1],
                                                                rgb[2]
                                                            );
                                                        } else {
                                                            state.status = format!(
                                                                "Pipette: WorldLayer #{id} (Slot {}) at Cell #{cell}",
                                                                slot + 1
                                                            );
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        decal.show_ext(
                                            hit,
                                            radius,
                                            state.hardness,
                                            state.falloff,
                                            [0.20, 0.88, 1.0],
                                            false,
                                            state.circle,
                                            state.custom_tip,
                                            None,
                                        );
                                    } else if state.aids.measure != view_aids::Measure::Off {
                                        if response.clicked() {
                                            state.aids.click(hit);
                                            if let Some(text) = state.aids.ruler_text() {
                                                state.status = text;
                                            }
                                        }
                                    } else if state.regions.placing && state.dock_tab == 0 {
                                        if response.clicked() {
                                            state.regions.add(hit);
                                        }
                                    } else if state.dock_tab == 0 && state.mode == points::MODE && edit.is_ready() {
                                        if primary && ui.input(|i| i.pointer.primary_pressed()) {
                                            // Screen points a metre up takes there. Seen from above that is
                                            // next to nothing, so a metre sideways limits it.
                                            let on_screen = |p: Vec3| camera.world_to_viewport(transform, p).ok();
                                            let span = |to: Vec3| on_screen(hit).zip(on_screen(hit + to))
                                                .map_or(0.0, |(a, b)| a.distance(b));
                                            let pixels = span(Vec3::Y).max(span(transform.right().as_vec3()) * 0.3)
                                                * camera.target_scaling_factor().unwrap_or(orbit.ui_pixels_per_point)
                                                / orbit.ui_pixels_per_point;
                                            if let Some(reason) = state.points.press(world, pointer.y, pixels, shift, ctrl,
                                                edit, paint, streaming) {
                                                state.status = reason.into();
                                            }
                                        } else if primary && shift {
                                            state.points.collect(world);
                                        }
                                        decal.show_ext(hit, state.points.radius.max(1.0), 0.0, 1.0, [1.0, 0.6, 0.2], false,
                                            0, false, None);
                                    } else if state.dock_tab == 0 && state.mode == landform::MODE && edit.is_ready() {
                                        if primary && ui.input(|i| i.pointer.primary_pressed()) {
                                            landform_ui::press(state, world, radius, ctrl, edit, paint, streaming, client);
                                        }
                                        if primary { landform_ui::draw(state, ray, edit, paint, streaming); }
                                        decal.show_ext(hit, radius, state.landform.profile.level, 0.5, [0.55, 0.85, 0.45], false,
                                            0, false, None);
                                    } else if state.dock_tab == 0 && state.mode == 17 {
                                        state.area.cursor = Some(world);
                                        if state.area.placing {
                                            if response.double_clicked() || (response.clicked() && shift) {
                                                state.area.place_at(world, shift);
                                            } else if response.clicked() {
                                                state.area.put_down(world);
                                            }
                                        } else if primary {
                                            state.area.drag_to(world, radius, shift, ctrl, edit);
                                        }
                                        if state.area.shape == area_tool::Shape::Paint && !state.area.placing {
                                            decal.show_ext(hit, radius, 1.0, 0.0, [0.3, 0.75, 1.0], false,
                                                0, false, None);
                                        }
                                    } else if state.dock_tab == 0 && state.mode == 15 {
                                        if primary {
                                            edit.options.masks.protect(world, radius, shift || ctrl);
                                        }
                                        decal.show_ext(hit, radius, 1.0, 0.0, [0.95, 0.25, 0.25], false,
                                            0, false, None);
                                    } else if state.dock_tab == 0 && state.mode == 10 {
                                        if primary {
                                            state.data.brush(streaming, loaded, edit, world, radius, shift || ctrl);
                                        }
                                        decal.show_ext(hit, radius, 1.0, 0.0, [0.9, 0.3, 0.9], false,
                                            state.circle, false, None);
                                    } else if state.dock_tab == 0 && state.mode == 8 && edit.is_ready() {
                                        // Path tool: press on a point to drag it, on the line to
                                        // insert one, elsewhere to add one at the end.
                                        if primary && ui.input(|i| i.pointer.primary_pressed()) {
                                            state.path_drag = Some(edit.options.grab_point(hit));
                                        }
                                        if primary && let Some(i) = state.path_drag
                                            && let Some(point) = edit.options.path.get_mut(i)
                                            && point.xz().distance(world) > 0.5 {
                                            *point = hit;
                                            state.status = format!("Path point {} at {:.1} m", i + 1, hit.y);
                                        }
                                        decal.show_ext(hit, edit.options.path_width * 0.5, 1.0, 0.0,
                                            [1.0, 0.74, 0.24], false, 0, false, None);
                                    } else if state.dock_tab == 0 && sculpting(state.mode) && edit.is_ready() {
                                        // 3. Sculpt Tab
                                        if primary && let Some(reason) = edit.blocked() {
                                            state.status = reason.to_string();
                                        }
                                        if !primary {
                                            if let Some(cell) = edit.cell_at(world) {
                                                state.selected_cell = cell;
                                            }
                                        }
                                        if primary {
                                            if mode == terrain_edit::BrushMode::Clone && ctrl {
                                                edit.set_clone_anchor(world);
                                                state.status = format!(
                                                    "Clone source set at ({:.1}, {:.1})",
                                                    world.x, world.y
                                                );
                                            } else if mode == terrain_edit::BrushMode::Stamp {
                                                state.stamp_ground = edit.surface_height_clamped(world).unwrap_or(0.0);
                                                edit.begin_stroke(world);
                                                streaming.mask_bound(edit, paint);
                                                state.stamp_drag_start = Some(pointer);
                                                state.stamp_drag_base = edit.options.stamp_height;
                                                edit.stamp_drag(
                                                    radius, 0.0, state.hardness, state.falloff,
                                                    state.circle, restricted, state.custom_tip,
                                                );
                                                state.status = format!(
                                                    "Stamp ({:?}): +0.00 m — hold & drag mouse up/down for strength",
                                                    edit.stamp_shape
                                                );
                                            } else {
                                                if mode == terrain_edit::BrushMode::Clone && edit.clone_anchor.is_none() {
                                                    edit.set_clone_anchor(world);
                                                }
                                                edit.begin_stroke(world);
                                                streaming.mask_bound(edit, paint);
                                                for step in state.stroke.advance(world, radius, dt,
                                                    patch::pace(mode, radius)) {
                                                    brush_profile::set_angle(edit.options.angle.to_radians() + step.turn);
                                                    let signed_power = if ctrl { -state.power } else { state.power };
                                                    edit.options.smudge = step.moved;
                                                    // Clone and smudge follow one path only.
                                                    let points = if matches!(mode, terrain_edit::BrushMode::Clone
                                                        | terrain_edit::BrushMode::Smudge) {
                                                        vec![step.at]
                                                    } else {
                                                        edit.options.symmetry.points(step.at, edit.origin)
                                                    };
                                                    for at in points {
                                                        let dab = cross_tile::Dab::Height { at, radius,
                                                            power: signed_power, hardness: state.hardness,
                                                            falloff: state.falloff, dt: step.dt, mode,
                                                            shape: state.circle, tip: state.custom_tip };
                                                        if restricted.is_none() && !edit.blocked().is_some()
                                                            && streaming.brush_across(dab, edit, paint) {
                                                            continue;
                                                        }
                                                        edit.brush_ext(at, radius, signed_power, state.hardness,
                                                            state.falloff, step.dt, mode, state.circle, restricted,
                                                            state.custom_tip);
                                                        state.dabs.push(dab);
                                                    }
                                                }
                                            }
                                        } else if mode == terrain_edit::BrushMode::Stamp {
                                            state.stamp_preview = Some((world, radius));
                                        }
                                        let clone_marker = if mode == terrain_edit::BrushMode::Clone {
                                            edit.clone_anchor
                                        } else {
                                            None
                                        };
                                        let decal_hit = if mode == terrain_edit::BrushMode::Stamp {
                                            if let Some(anchor) = edit.stamp_anchor {
                                                let y = edit.surface_height_clamped(anchor).unwrap_or(hit.y);
                                                Vec3::new(anchor.x, y, anchor.y)
                                            } else {
                                                hit
                                            }
                                        } else {
                                            hit
                                        };
                                        decal.show_ext(
                                            decal_hit, radius, state.hardness, state.falloff,
                                            if smoothing { [0.45, 0.75, 1.0] }
                                            else if ctrl && matches!(mode, terrain_edit::BrushMode::Raise | terrain_edit::BrushMode::Stamp) {
                                                [1.0, 0.36, 0.28]
                                            } else { [1.0, 0.74, 0.24] },
                                            false,
                                            state.circle, state.custom_tip, clone_marker,
                                        );
                                    } else if state.dock_tab == 1
                                        && (state.paint_tool == "Texture Brush"
                                            || state.paint_tool == "Color Brush"
                                            || state.paint_tool == "Texture Size"
                                            || state.paint_tool == "Color Palette")
                                    {
                                        // 4. Paint Tab (Texture Brush & Color Brush)
                                        if paint.ready() {
                                            if !primary {
                                                if let Some(cell) = paint.cell_at(world) {
                                                    state.selected_cell = cell;
                                                }
                                            }
                                            if primary {
                                                let sizing = state.paint_tool == "Texture Size";
                                                if sizing || state.paint_tool == "Color Brush"
                                                    || state.paint_tool == "Color Palette"
                                                {
                                                    if paint.colors_ready() && (!sizing || texture_size::allowed()) {
                                                        paint.begin();
                                                        mask_paint(paint, edit, streaming);
                                                        let saved_mode = paint.color_mode;
                                                        // Ctrl takes the paint away again, Shift smooths.
                                                        if sizing {
                                                            paint.color_mode = terrain_paint::ColorMode::Size(
                                                                if ctrl || shift { texture_size::Brush::CLEAR } else { state.texture_size });
                                                        } else if ctrl {
                                                            paint.color_mode = terrain_paint::ColorMode::Erase;
                                                        } else if shift {
                                                            paint.color_mode = terrain_paint::ColorMode::Smooth;
                                                        }
                                                        paint.color_brush_ext(
                                                            world, radius, state.power.abs(),
                                                            state.hardness, state.falloff, dt, restricted,
                                                            state.circle, state.custom_tip,
                                                        );
                                                        state.dabs.push(cross_tile::Dab::Color { at: world, radius,
                                                            power: state.power.abs(), hardness: state.hardness,
                                                            falloff: state.falloff, dt, shape: state.circle,
                                                            tip: state.custom_tip });
                                                        // The neighbours use the same inverted mode.
                                                        dab_color_mode = Some(paint.color_mode);
                                                        paint.color_mode = saved_mode;
                                                    }
                                                } else if let Some(id) = paint.selected_id {
                                                    // The first texture on a new tile replaces the grey as its base.
                                                    if paint.is_greybox() && !shift && !state.eraser
                                                        && paint.fill_texture(id, None).is_ok() {
                                                        state.status = format!(
                                                            "Texture #{id} is now the base of this tile; paint the next ones over it.");
                                                    }
                                                    paint.begin();
                                                    mask_paint(paint, edit, streaming);
                                                    let signed_power = if shift || state.eraser {
                                                        -state.power.abs()
                                                    } else {
                                                        state.power
                                                    };
                                                    paint.brush_ext(
                                                        world, id, radius, signed_power,
                                                        state.hardness, state.falloff, dt, restricted,
                                                        state.circle, state.custom_tip,
                                                    );
                                                    state.dabs.push(cross_tile::Dab::Paint { at: world, id, radius,
                                                        power: signed_power, hardness: state.hardness,
                                                        falloff: state.falloff, dt, shape: state.circle,
                                                        tip: state.custom_tip });
                                                }
                                            }
                                        }
                                        decal.show_ext(
                                            hit, radius, state.hardness, state.falloff,
                                            [0.27, 0.95, 0.53], false,
                                            state.circle, state.custom_tip, None,
                                        );
                                        decal.faint = primary;
                                    } else if state.dock_tab == 2 {
                                        // 5. Clutter Tab
                                        if clutter_paint.ready() && state.clutter_brush_enabled && primary {
                                            clutter_paint.begin();
                                            if state.clutter_layer_id != 0 {
                                                let slots = tile_slots(&*paint, &*loaded);
                                                clutter_paint.brush_layer(
                                                    world, radius, state.clutter_layer_id, &slots,
                                                    state.clutter_selector, state.clutter_brush_action,
                                                );
                                            } else {
                                                clutter_paint.brush(
                                                    world, radius,
                                                    state.clutter_layer, state.clutter_selector,
                                                    state.clutter_brush_action,
                                                );
                                            }
                                        }
                                        decal.show(hit, radius, 1.0, 0.0, [0.66, 0.95, 0.34], true);
                                    } else {
                                        // 6. Other tabs: keep brush decal visible on terrain and update hovered cell
                                        if !primary {
                                            if let Some(cell) = edit.cell_at(world) {
                                                state.selected_cell = cell;
                                            }
                                        }
                                        // Not while placing objects or creatures: there it only hides the spot.
                                        if state.dock_tab != 3 && state.dock_tab != 7 {
                                            decal.show_ext(
                                                hit, radius, state.hardness, state.falloff,
                                                [1.0, 0.74, 0.24], false,
                                                state.circle, state.custom_tip, None,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                (state.power, state.brush_size) = pen_saved;
                // The brush reaches over the tile border into the neighbours.
                let dabs = std::mem::take(&mut state.dabs);
                // Spikes are cut after all tiles have their dab.
                let settle: Vec<cross_tile::Dab> = dabs.iter().copied().filter(|d|
                    matches!(d, cross_tile::Dab::Height { .. } | cross_tile::Dab::Stamp { .. })).collect();
                if !dabs.is_empty() && streaming.active_map.is_some() && !state.restricted {
                    let own_mode = paint.color_mode;
                    paint.color_mode = dab_color_mode.unwrap_or(own_mode);
                    for dab in dabs {
                        streaming.spread(dab, edit, paint);
                    }
                    paint.color_mode = own_mode;
                }
                for dab in settle {
                    streaming.settle(dab, edit, paint);
                }
                // Objects ride along when the ground under them was reshaped.
                let own = edit.take_reshaped();
                let others: Vec<_> = streaming.cross.tiles.iter_mut()
                    .filter_map(|(coords, space)| space.edit.take_reshaped().map(|before| (*coords, before)))
                    .collect();
                if (own.is_some() || !others.is_empty()) && prop_scene.edit.follow_terrain {
                    let beside: Vec<(Vec2, f32)> = if streaming.active_map.is_some() {
                        streaming.zone_props.iter().filter_map(|prop| {
                            let at = Vec2::new(prop.position_xyz[0], prop.position_xyz[2]);
                            others.iter().find_map(|(coords, before)|
                                streaming.cross.tiles.get(coords)?.edit.rise_since(before, at))
                                .map(|rise| (at, rise))
                        }).collect()
                    } else { Vec::new() };
                    let rise = |at: Vec2| own.as_ref().and_then(|before| edit.rise_since(before, at))
                        .filter(|&rise| rise != 0.0)
                        .or_else(|| beside.iter().find(|p| p.0 == at).map(|p| p.1));
                    let moved = if streaming.active_map.is_some() {
                        let mut props = std::mem::take(&mut streaming.zone_props);
                        let moved = prop_scene.follow(&mut props, &rise);
                        streaming.zone_props = props;
                        streaming.pin_props(&prop_scene.edit.touched());
                        moved
                    } else {
                        prop_scene.follow(&mut loaded.props, &rise)
                    };
                    if moved > 0 {
                        state.status = format!("{moved} object(s) moved with the terrain");
                    }
                }
                // Prop selection and gizmo.
                if let Some(tool) = state.prop_tool.take() {
                    prop_scene.edit.mode = tool;
                }
                let editable = state.dock_tab == 3 && props_editable(&streaming, &loaded);
                if editable {
                    prop_scene.edit.prepare_kits(&client);
                    let typing = ui.ctx().egui_wants_keyboard_input();
                    if !typing {
                        ui.input(|i| {
                            if i.key_pressed(egui::Key::R) { prop_scene.edit.turn_key(); }
                            if i.key_pressed(egui::Key::G) { prop_scene.edit.snap.on ^= true; }
                            if i.key_pressed(egui::Key::J) { prop_scene.edit.snap.parts ^= true; }
                            if i.key_pressed(egui::Key::L) { prop_scene.edit.request = Some(prop_edit::Request::Line); }
                            if i.key_pressed(egui::Key::Enter) { prop_scene.edit.line.finish = true; }
                            // While a line is drawn these belong to it.
                            if prop_scene.edit.drawing_line() {
                                if i.key_pressed(egui::Key::Backspace) { prop_scene.edit.line.points.pop(); return; }
                                if i.key_pressed(egui::Key::Escape) { prop_scene.edit.line.clear(); return; }
                            }
                            if i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace) {
                                prop_scene.edit.request = Some(prop_edit::Request::Delete);
                            }
                            if i.key_pressed(egui::Key::V) { prop_scene.edit.request = Some(prop_edit::Request::Duplicate); }
                            for (key, mode) in [(egui::Key::F1, prop_edit::Mode::Select),
                                (egui::Key::F2, prop_edit::Mode::Move),
                                (egui::Key::F3, prop_edit::Mode::Rotate),
                                (egui::Key::F4, prop_edit::Mode::Scale)] {
                                if i.key_pressed(key) {
                                    prop_scene.edit.mode = mode;
                                    prop_scene.edit.placement.model = None;
                                }
                            }
                            if i.key_pressed(egui::Key::F) { prop_scene.edit.request = Some(prop_edit::Request::Focus); }
                            if i.key_pressed(egui::Key::Escape) && prop_scene.edit.placement.model.take().is_none() {
                                prop_scene.edit.request = Some(prop_edit::Request::Deselect);
                            }
                        });
                    }
                    if let Ok((camera, camera_transform)) = camera_query.single() {
                        let ui_scale = orbit.ui_pixels_per_point.max(0.1);
                        let view = prop_edit::View {
                            camera, camera_transform,
                            scale: camera.target_scaling_factor().unwrap_or(ui_scale) / ui_scale,
                        };
                        let (position, pressed, down, alt, shift, ctrl) = ui.input(|i| (i.pointer.latest_pos(),
                            i.pointer.button_pressed(egui::PointerButton::Primary), i.pointer.primary_down(),
                            i.modifiers.alt, i.modifiers.shift, i.modifiers.command));
                        // A drag may leave the viewport; a click has to start inside it.
                        let mouse = prop_edit::Mouse {
                            pointer: position,
                            pressed: pressed && response.hovered(),
                            down,
                            over: response.hovered(),
                            alt,
                            shift,
                            ctrl,
                        };
                        let painter = ui.painter().with_clip_rect(rect);
                        let zone = streaming.active_map.is_some();
                        let text = if zone {
                            let mut props = std::mem::take(&mut streaming.zone_props);
                            let mut entities = std::mem::take(&mut streaming.zone_entities);
                            let terrain = |ray: Ray3d| streaming.raycast_zone(&edit, ray);
                            let ground = |p: Vec2| terrain(Ray3d::new(Vec3::new(p.x, 8000.0, p.y), Dir3::NEG_Y))
                                .map(|hit| hit.y);
                            let blocked = |p: Vec2| data_tool::blocked_in(streaming.loaded_tiles.iter().map(|(c, t)| {
                                let centre = c.world_center();
                                (Vec2::new(centre[0], centre[2]), &*t.raw_area)
                            }), p);
                            let text = prop_scene.frame(&mut props, &mut entities, &view, mouse, &painter,
                                &ground, &terrain, &blocked, orbit, typing);
                            streaming.zone_props = props;
                            streaming.zone_entities = entities;
                            streaming.pin_props(&prop_scene.edit.touched());
                            text
                        } else {
                            let loaded = &mut *loaded;
                            let area = loaded.tile.as_ref().map(|a| (edit.origin, a));
                            prop_scene.frame(&mut loaded.props, &mut loaded.prop_entities, &view, mouse, &painter,
                                &|p| edit.surface_height_clamped(p), &|ray| edit.raycast(ray),
                                &|p| data_tool::blocked_in(area.into_iter(), p), orbit, typing)
                        };
                        if let Some(text) = text {
                            state.status = text;
                        }
                    }
                } else {
                    prop_scene.hide_ghost();
                }
                // Handles of a piece of ground that was put down but not placed.
                if state.dock_tab == ui_shell::TERRAIN && state.mode == 17 && let Ok((camera, camera_transform)) = camera_query.single() {
                    let ui_scale = orbit.ui_pixels_per_point.max(0.1);
                    let view = prop_edit::View { camera, camera_transform,
                        scale: camera.target_scaling_factor().unwrap_or(ui_scale) / ui_scale };
                    let mouse = ui.input(|i| prop_edit::Mouse { pointer: i.pointer.latest_pos(),
                        pressed: i.pointer.button_pressed(egui::PointerButton::Primary) && response.hovered(),
                        down: i.pointer.primary_down(), over: response.hovered(), alt: i.modifiers.alt, shift: i.modifiers.shift, ctrl: false });
                    state.area.handles(&view, &mouse, &ui.painter().with_clip_rect(rect));
                }
                // The selected prop's numbers, below the view.
                if editable {
                    let zone = streaming.active_map.is_some();
                    let props = if zone { &streaming.zone_props } else { &loaded.props };
                    let selected = prop_scene.edit.selected.filter(|i| !prop_scene.edit.is_removed(*i))
                        .and_then(|i| props.iter().find(|p| p.index == i)).map(prop_edit::Pose::of);
                    if let Some(mut pose) = selected
                        && prop_edit::manipulator(ui.ctx(), rect, &mut prop_scene.edit, &mut pose, true)
                    {
                        prop_scene.edit.request = Some(prop_edit::Request::Set(pose));
                    }
                }
                if state.dock_tab == 0 && state.mode == 8
                    && let Ok((camera, camera_transform)) = camera_query.single()
                {
                    let ui_scale = orbit.ui_pixels_per_point.max(0.1);
                    let scale = camera.target_scaling_factor().unwrap_or(ui_scale) / ui_scale;
                    let screen = |world: Vec3| camera.world_to_viewport(camera_transform, world).ok()
                        .map(|p| egui::pos2(p.x * scale, p.y * scale));
                    let painter = ui.painter().with_clip_rect(rect);
                    let line = egui::Stroke::new(2.0, egui::Color32::from_rgb(255, 189, 61));
                    let samples = terrain_tools::spline(&edit.options.path);
                    let widths = terrain_tools::sample_widths(&edit.options.path, &edit.options.path_widths,
                        edit.options.path_width, samples.len());
                    let edge = egui::Stroke::new(1.0, line.color);
                    for (i, pair) in samples.windows(2).enumerate() {
                        if let (Some(a), Some(b)) = (screen(pair[0]), screen(pair[1])) {
                            painter.line_segment([a, b], line);
                        }
                        let ahead = pair[1].xz() - pair[0].xz();
                        let side = Vec2::new(-ahead.y, ahead.x).normalize_or_zero();
                        for sign in [-0.5, 0.5] {
                            let beside = |p: Vec3, w: f32| p + Vec3::new(side.x, 0.0, side.y) * w * sign;
                            if let (Some(a), Some(b)) = (screen(beside(pair[0], widths[i])),
                                screen(beside(pair[1], widths[i + 1]))) {
                                painter.line_segment([a, b], edge);
                            }
                        }
                    }
                    for (i, point) in edit.options.path.iter().enumerate() {
                        if let Some(at) = screen(*point) {
                            painter.circle_filled(at, 5.0, line.color);
                            painter.text(at + egui::vec2(8.0, -8.0), egui::Align2::LEFT_BOTTOM,
                                format!("{}: {:.1} m", i + 1, point.y), egui::FontId::proportional(12.0),
                                egui::Color32::WHITE);
                        }
                    }
                }
                if npcs.visible && streaming.active_map.is_some()
                    && let Ok((camera, camera_transform)) = camera_query.single()
                {
                    let ui_scale = orbit.ui_pixels_per_point.max(0.1);
                    let scale = camera.target_scaling_factor().unwrap_or(ui_scale) / ui_scale;
                    let area_at = |at: Vec3| edit.cell_at(Vec2::new(at.x, at.z))
                        .and_then(|cell| loaded.tile.as_ref()?.cells[cell].as_ref())
                        .and_then(|c| c.zone_id_at(32, 32).or_else(|| c.zones().map(|z| z[0])))
                        .filter(|&zone| zone != 0).unwrap_or(1);
                    let painter = ui.painter().with_clip_rect(rect);
                    let mut on_gizmo = false;
                    if state.dock_tab == 7 {
                        let typing = ui.ctx().egui_wants_keyboard_input();
                        if !typing {
                            for (key, mode) in [(egui::Key::F1, prop_edit::Mode::Select),
                                (egui::Key::F2, prop_edit::Mode::Move),
                                (egui::Key::F3, prop_edit::Mode::Rotate)] {
                                if ui.input(|i| i.key_pressed(key)) {
                                    prop_scene.edit.mode = mode;
                                }
                            }
                        }
                        let (position, pressed, down, alt) = ui.input(|i| (i.pointer.latest_pos(),
                            i.pointer.button_pressed(egui::PointerButton::Primary), i.pointer.primary_down(),
                            i.modifiers.alt));
                        let mouse = prop_edit::Mouse { pointer: position,
                            pressed: pressed && response.hovered(), down, over: response.hovered(), alt, shift: false, ctrl: false };
                        let view = prop_edit::View { camera, camera_transform, scale };
                        let ground = |p: Vec2| streaming.raycast_zone(edit,
                            Ray3d::new(Vec3::new(p.x, 8000.0, p.y), Dir3::NEG_Y)).map(|hit| hit.y);
                        on_gizmo = npcs.manipulate(ui.ctx(), rect, &painter, &view, &mouse,
                            &mut prop_scene.edit, typing, &ground, &area_at, commands);
                    }
                    let mut click = (state.dock_tab == 7 && !on_gizmo && response.clicked())
                        .then(|| response.interact_pointer_pos()).flatten();
                    if npcs.wants_ground() && let Some(pointer) = click.take()
                        && let Ok(ray) = camera.viewport_to_world(camera_transform,
                            brush_decal::cursor_to_camera_target(pointer, orbit.ui_pixels_per_point,
                                camera.target_scaling_factor().unwrap_or(orbit.ui_pixels_per_point)))
                        && let Some(hit) = streaming.raycast_zone(edit, ray)
                    {
                        npcs.ground_click(hit, area_at(hit));
                    }
                    npcs.overlay(&painter, camera, camera_transform, scale, click);
                }
                if state.dock_tab == 1 && paint.show_full && paint.ready()
                    && let Ok((camera, camera_transform)) = camera_query.single()
                {
                    let ui_scale = orbit.ui_pixels_per_point.max(0.1);
                    let scale = camera.target_scaling_factor().unwrap_or(ui_scale) / ui_scale;
                    let painter = ui.painter().with_clip_rect(rect);
                    let screen = |at: Vec2| {
                        let y = edit.height_at(at)? + 0.4;
                        let p = camera.world_to_viewport(camera_transform, Vec3::new(at.x, y, at.y)).ok()?;
                        Some(egui::pos2(p.x * scale, p.y * scale))
                    };
                    let fill = egui::Color32::from_rgba_unmultiplied(235, 60, 60, 70);
                    for cell in paint.cells_with_full_slots() {
                        let low = paint.origin - Vec2::splat(256.0)
                            + Vec2::new((cell % 16) as f32, (cell / 16) as f32) * 32.0;
                        // A cell is drawn in 4x4 pieces so it follows the ground.
                        for (i, j) in (0..16).map(|k| (k % 4, k / 4)) {
                            let corner = |a: usize, b: usize| screen(low + Vec2::new(a as f32, b as f32) * 8.0);
                            if let (Some(p0), Some(p1), Some(p2), Some(p3)) =
                                (corner(i, j), corner(i + 1, j), corner(i + 1, j + 1), corner(i, j + 1)) {
                                painter.add(egui::Shape::convex_polygon(vec![p0, p1, p2, p3], fill, egui::Stroke::NONE));
                            }
                        }
                    }
                }
                if state.dock_tab == ui_shell::ZONE && state.zone_sky.page == zone_sky::Page::More
                    && let Ok((camera, camera_transform)) = camera_query.single()
                {
                    let ui_scale = orbit.ui_pixels_per_point.max(0.1);
                    let scale = camera.target_scaling_factor().unwrap_or(ui_scale) / ui_scale;
                    let painter = ui.painter().with_clip_rect(rect);
                    state.zone_content.overlay(&painter, camera, camera_transform, scale);
                    if let Some(index) = client.index.as_deref() {
                        let typing = ui.ctx().egui_wants_keyboard_input();
                        let (position, pressed, down, alt, shift, escape) = ui.input(|i| (i.pointer.latest_pos(),
                            i.pointer.button_pressed(egui::PointerButton::Primary), i.pointer.primary_down(),
                            i.modifiers.alt, i.modifiers.shift, i.key_pressed(egui::Key::Escape)));
                        let view = prop_edit::View { camera, camera_transform, scale };
                        let mouse = prop_edit::Mouse { pointer: position, pressed: pressed && response.hovered(),
                            down, over: response.hovered(), alt, shift, ctrl: false };
                        let hit = |ray: Ray3d| if streaming.active_map.is_some() {
                            streaming.raycast_zone(edit, ray)
                        } else {
                            edit.raycast(ray)
                        };
                        let zone_at = |at: Vec3| edit.cell_at(Vec2::new(at.x, at.z))
                            .and_then(|cell| loaded.tile.as_ref()?.cells[cell].as_ref())
                            .and_then(|c| c.zone_id_at(32, 32).or_else(|| c.zones().map(|z| z[0])))
                            .filter(|&zone| zone != 0);
                        state.zone_content.places_view(&view, &mouse, &painter, &hit, &zone_at, typing, escape,
                            index, &debug_client::folder);
                    }
                }
                if response.dragged_by(egui::PointerButton::Secondary) {
                    let (delta, alt) = ui.input(|i| (i.pointer.delta(), i.modifiers.alt));
                    if alt && state.zone_sky.painting() {
                        state.zone_sky.resize_brush((delta.x * 0.01).exp());
                    } else if alt && state.dock_tab != 3 {
                        // Sideways changes the size, up and down the strength.
                        state.brush_size = (state.brush_size * (delta.x * 0.01).exp()).clamp(0.05, MAX_BRUSH);
                        state.power = (state.power - delta.y * 0.01).clamp(-2.0, 2.0);
                        state.status = format!("Brush {:.1} m, strength {:.2} [Alt + Right-Drag]",
                            state.brush_size * 10.0, state.power);
                    } else {
                        orbit.yaw -= delta.x * 0.003;
                        if orbit.is_first_person {
                            orbit.pitch = (orbit.pitch - delta.y * 0.003).clamp(-1.52, 1.52);
                        } else {
                            orbit.pitch = (orbit.pitch + delta.y * 0.006).clamp(0.05, 1.50);
                        }
                    }
                }
                if response.dragged_by(egui::PointerButton::Middle) {
                    let delta=ui.input(|i|i.pointer.delta());
                    if orbit.is_first_person {
                        let factor = orbit.fly_speed * 0.015;
                        let right = Vec3::new(orbit.yaw.cos(), 0.0, -orbit.yaw.sin());
                        orbit.eye -= right * delta.x * factor;
                        orbit.eye += Vec3::Y * delta.y * factor;
                    } else {
                        let factor=orbit.distance*0.002;
                        let right=Vec3::new(orbit.yaw.cos(),0.,-orbit.yaw.sin());
                        orbit.focus+=right*delta.x*factor
                            +Vec3::new(0.,1.,0.)*delta.y*factor;
                    }
                }
                if response.hovered() || response.dragged_by(egui::PointerButton::Secondary) || response.dragged_by(egui::PointerButton::Middle) {
                    // The piece in hand takes the wheel; Ctrl still moves the view.
                    let piece = state.dock_tab == ui_shell::TERRAIN && state.mode == 17 && state.area.in_hand();
                    let notches: f32 = if piece { ui.input(|i| i.events.iter().map(|e| match e {
                        egui::Event::MouseWheel { unit, delta, .. } => (delta.x + delta.y)
                            / if matches!(unit, egui::MouseWheelUnit::Line) { 1.0 } else { 50.0 },
                        _ => 0.0,
                    }).sum()) } else { 0.0 };
                    if notches != 0.0 {
                        let (shift, alt, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt, i.modifiers.command));
                        if !ctrl {
                            state.status = state.area.wheel(notches, shift, alt);
                        } else if orbit.is_first_person {
                            orbit.fly_speed = (orbit.fly_speed * (notches * 0.1).exp()).clamp(5.0, 2500.0);
                        } else {
                            orbit.distance = (orbit.distance * (-notches * 0.1).exp()).clamp(3.0, 5000.0);
                        }
                    }
                    // With Shift held, egui reports the wheel as sideways scrolling.
                    let (scroll, shift_scroll) = ui.input(|i| (if i.modifiers.shift {
                        i.smooth_scroll_delta.x + i.smooth_scroll_delta.y
                    } else { i.smooth_scroll_delta.y }, i.modifiers.shift));
                    if scroll.abs() > 0.1 && !piece {
                        let objects = state.dock_tab == ui_shell::OBJECTS;
                        if shift_scroll && objects && prop_scene.edit.placement.model.is_some() {
                            let turn = prop_scene.edit.wheel_turn(scroll * 0.375);
                            let place = &mut prop_scene.edit.placement;
                            place.yaw = (place.yaw + turn).rem_euclid(360.0);
                            state.status = format!("Turn {:.0}\u{b0} [Shift + Mouse Wheel]", place.yaw);
                        } else if shift_scroll && objects && prop_scene.edit.selected.is_some() {
                            let turn = prop_scene.edit.wheel_turn(scroll * 0.375);
                            prop_scene.edit.spin += turn.to_radians();
                            state.status = "Turning the selection [Shift + Mouse Wheel]".into();
                        } else if shift_scroll {
                            let step = (scroll * 0.0025).clamp(-0.15, 0.15);
                            state.hardness = (state.hardness + step).clamp(0.0, 1.0);
                            state.status = format!("Brush Hardness: {:.2} [Shift + Mouse Wheel]", state.hardness);
                        } else if orbit.is_first_person {
                            let speed_factor = (scroll * 0.002).exp();
                            orbit.fly_speed = (orbit.fly_speed * speed_factor).clamp(5.0, 2500.0);
                        } else {
                            orbit.distance=(orbit.distance*(-scroll*0.0015).exp()).clamp(3.,5000.);
                        }
                    }
                    if !ui.ctx().egui_wants_keyboard_input() {
                        let dt = ui.input(|i| i.stable_dt).clamp(0.001, 0.1);
                        let piece_tool = state.dock_tab == ui_shell::TERRAIN && state.mode == 17;
                        let (up,down,left,right,space,c_key,q_key,e_key,shift,ctrl)=ui.input(|i|(
                            i.key_down(egui::Key::W),
                            i.key_down(egui::Key::S),
                            i.key_down(egui::Key::A),
                            i.key_down(egui::Key::D),
                            i.key_down(egui::Key::Space),
                            // Ctrl+C copies ground.
                            i.key_down(egui::Key::C) && !(piece_tool && i.modifiers.command),
                            i.key_down(egui::Key::Q),
                            i.key_down(egui::Key::E),
                            i.modifiers.shift,
                            i.modifiers.ctrl,
                        ));

                        let mut speed = orbit.fly_speed;
                        if shift { speed *= 3.5; }
                        if ctrl { speed *= 0.25; }
                        let dist = speed * dt;

                        let forward = orbit.forward_direction();
                        let side = Vec3::new(orbit.yaw.cos(), 0.0, -orbit.yaw.sin());

                        if orbit.is_first_person {
                            if up { orbit.eye += forward * dist; }
                            if down { orbit.eye -= forward * dist; }
                            if left { orbit.eye -= side * dist; }
                            if right { orbit.eye += side * dist; }
                            if space || e_key { orbit.eye += Vec3::Y * dist; }
                            if c_key || q_key { orbit.eye -= Vec3::Y * dist; }
                            orbit.focus = orbit.eye + forward * 100.0;
                        } else {
                            let orbit_speed = orbit.distance * if shift { 0.017 } else { 0.004 };
                            let flat_forward = Vec3::new(-orbit.yaw.sin(), 0.0, -orbit.yaw.cos());
                            if up { orbit.focus += flat_forward * orbit_speed; }
                            if down { orbit.focus -= flat_forward * orbit_speed; }
                            if left { orbit.focus -= side * orbit_speed; }
                            if right { orbit.focus += side * orbit_speed; }
                            if space || e_key { orbit.focus += Vec3::Y * orbit_speed; }
                            if c_key || q_key { orbit.focus -= Vec3::Y * orbit_speed; }
                            orbit.eye = orbit.focus - forward * orbit.distance;
                        }
                    }
                }
                if state.show_debug && !state.perf_text.is_empty() {
                    let galley = ui.painter().layout_no_wrap(state.perf_text.clone(),
                        egui::FontId::proportional(11.), egui::Color32::from_rgb(255, 214, 120));
                    let box_rect = egui::Rect::from_min_size(rect.min + egui::vec2(8., 38.),
                        galley.size() + egui::vec2(18., 8.));
                    ui.painter().rect_filled(box_rect, 3.,
                        egui::Color32::from_rgba_unmultiplied(20, 20, 27, 210));
                    ui.painter().galley(box_rect.min + egui::vec2(9., 4.), galley, egui::Color32::WHITE);
                }
                if let Some(map) = streaming.active_map.as_ref().filter(|_| state.show_debug) {
                    let mode_str = if orbit.is_first_person { "FlyCam" } else { "Orbit" };
                    let zone_str = sky_mgr.current_zone_id.map(|z| format!(" | Zone: #{}", z)).unwrap_or_default();
                    let sky_str = sky_mgr.current_sky_path.as_deref().map(|p| {
                        let name = std::path::Path::new(p).file_stem().and_then(|s| s.to_str()).unwrap_or(p);
                        format!(" | Sky: {}", name)
                    }).unwrap_or_default();
                    let overlay = format!(
                        "STREAMING: {} | {}/{} tiles | Origin: [{:.0}, {:.0}, {:.0}] | {}{}{} | Spd: {:.0}m/s",
                        map.name, streaming.loaded_tiles.len(), map.tiles.len(),
                        orbit.origin().x, orbit.origin().y, orbit.origin().z,
                        mode_str, zone_str, sky_str, orbit.fly_speed
                    );
                    let box_rect = egui::Rect::from_min_size(rect.min + egui::vec2(8., 8.),
                        egui::vec2((rect.width() - 16.).clamp(40., 820.), 26.));
                    ui.painter().rect_filled(box_rect, 3.,
                        egui::Color32::from_rgba_unmultiplied(20, 20, 27, 210));
                    ui.painter().text(box_rect.left_center() + egui::vec2(9., 0.),
                        egui::Align2::LEFT_CENTER, overlay,
                        egui::FontId::proportional(11.), egui::Color32::from_rgb(120, 230, 160));
                } else if let Some(model) = loaded.preview_model.as_deref() {
                    let box_rect = egui::Rect::from_min_size(rect.min + egui::vec2(8., 8.),
                        egui::vec2((rect.width() - 16.).clamp(40., 820.), 26.));
                    ui.painter().rect_filled(box_rect, 3.,
                        egui::Color32::from_rgba_unmultiplied(20, 20, 27, 210));
                    ui.painter().text(box_rect.left_center() + egui::vec2(9., 0.),
                        egui::Align2::LEFT_CENTER, format!("MODEL PREVIEW | {model}"),
                        egui::FontId::proportional(11.), egui::Color32::from_rgb(238, 233, 219));
                } else if loaded.tile.is_none() && streaming.active_map.is_none() {
                    ui.painter().text(rect.center(),egui::Align2::CENTER_CENTER,
                        "File > Open map... or Open file...",
                        egui::FontId::proportional(15.),
                        egui::Color32::from_rgb(243,236,222));
                }
            } else {
                orbit.rect=None;
            }
            if state.grid {
                let mut x=rect.left();
                while x<rect.right(){
                    ui.painter().line_segment(
                        [egui::pos2(x,rect.top()),egui::pos2(x,rect.bottom())],
                        egui::Stroke::new(0.6,egui::Color32::from_rgba_unmultiplied(232,194,113,70)));
                    x+=64.;
                }
                let mut y=rect.top();
                while y<rect.bottom(){
                    ui.painter().line_segment(
                        [egui::pos2(rect.left(),y),egui::pos2(rect.right(),y)],
                        egui::Stroke::new(0.6,egui::Color32::from_rgba_unmultiplied(232,194,113,70)));
                    y+=64.;
                }
            }
        });
}
fn panel_frame() -> egui::Frame {
    egui::Frame::default().fill(PANEL).stroke(egui::Stroke::new(1.0,EDGE))
        .inner_margin(egui::Margin::same(5))
}
/// Read-only inspection of the original binary AREA data.
//// The parser keeps the raw bytes and unknown blocks for future editing support.
fn area_inspector_panel(
    ctx:&egui::Context,
    state:&mut ParaWorldState,
    loaded:&LoadedArea,
){
    if !state.area_inspector{return;}
    let mut opened=true;
    egui::Window::new("AREA Inspector")
        .id(egui::Id::new("paraworld-area-inspector"))
        .default_pos(egui::pos2(24.,155.))
        .default_size(egui::vec2(385.,510.))
        .open(&mut opened)
        .resizable(true)
        .frame(panel_frame())
        .show(ctx,|ui|{
            if let Some(area)=loaded.tile.as_ref(){
                egui::ScrollArea::vertical().show(ui,|ui|{
                    area_ui::show(ui,&mut state.selected_cell,area,
                        &loaded.props,loaded.prop_issue.as_deref());
                });
            } else {
                ui.label("No AREA tile loaded. File > Open file...");
            }
        });
    state.area_inspector=opened;
}

fn dock_panels(
    ui_root: &mut egui::Ui,
    state: &mut ParaWorldState,
    loaded: &mut LoadedArea,
    client: &client_data::ClientFiles,
    edit: &mut terrain_edit::TerrainEdit,
    paint: &mut terrain_paint::TerrainPaint,
    clutter_paint: &mut clutter_paint::ClutterPaint,
    viewer: &mut prop_viewer::PropViewer,
    streaming: &mut streaming::WorldStreaming,
    orbit: &mut OrbitCamera,
    clutter_preview: &mut clutter::ClutterPreview,
    commands: &mut Commands,
    prop_edit_state: &mut prop_edit::PropEdit,
    thumbs: &mut thumbnails::Thumbnails,
    npcs: &mut npc::NpcLayer,
) {
    if ui_root.available_width() < 610.0 {
        // Keep the entire center visible on small windows.
        return;
    }
    egui::Panel::right("paraworld-properties-dock")
        .resizable(true)
        .default_size(260.0)
        .min_size(220.0).max_size(480.0)
        .frame(panel_frame())
        .show(ui_root, |ui| {
            ui.label(egui::RichText::new(ui_shell::tool_name(state.dock_tab)).strong().size(14.0));
            if matches!(state.dock_tab, ui_shell::PAINT | ui_shell::CLUTTER) {
                ui.horizontal(|ui| {
                    let paint_tab = state.dock_tab == ui_shell::PAINT;
                    for (tool, label) in [("Texture Brush", "Textures"), ("Texture Size", "Scale"), ("Color Brush", "Colour")] {
                        let selected = paint_tab && state.paint_tool == tool;
                        if ui.selectable_label(selected, label).clicked() {
                            state.paint_tool = tool;
                            state.dock_tab = ui_shell::PAINT;
                        }
                    }
                    if ui.selectable_label(!paint_tab, "Clutter").clicked() {
                        state.dock_tab = ui_shell::CLUTTER;
                    }
                });
            }
            ui.separator();
            if matches!(state.dock_tab, 0 | ui_shell::PAINT) {
                brush_locks(ui, state, edit);
            }
            if state.dock_tab == 0 {
                let follow = &mut prop_edit_state.follow_terrain;
                let (fill, text) = if *follow {
                    (egui::Color32::from_rgb(208, 232, 196), "Objects move with the terrain")
                } else {
                    (egui::Color32::from_rgb(252, 240, 170), "Objects will NOT move with the terrain")
                };
                egui::Frame::new().fill(fill).inner_margin(4.0).corner_radius(3.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.checkbox(follow, egui::RichText::new(text).color(egui::Color32::BLACK).strong())
                        .on_hover_text("Reshaping the ground raises and lowers the objects on it. NPCs are not moved.");
                });
            }
            if state.dock_tab == ui_shell::ZONE {
                state.zone_sky.navigation(ui);
                ui.separator();
            }
            egui::ScrollArea::vertical()
                .id_salt(("paraworld-tool-scroll", state.dock_tab,
                    (state.dock_tab == ui_shell::ZONE).then_some(state.zone_sky.page)))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if state.dock_tab != ui_shell::TERRAIN || state.mode != landform::MODE {
                        state.brush_size = state.landform.leave(state.brush_size);
                    }
                    match state.dock_tab {
                        ui_shell::PAINT => {
                            shaping_ui::masks(ui, edit, paint.selected_id, &mut state.aids.masks);
                            dock_paint(ui, state, loaded, client, paint)
                        }
                        ui_shell::CLUTTER => dock_clutter(ui, state, loaded, client, paint, clutter_paint, clutter_preview),
                        ui_shell::OBJECTS => {
                            let editable = props_editable(streaming, loaded);
                            let props: &[area::AreaProp] = if streaming.active_map.is_some() {
                                &streaming.zone_props
                            } else {
                                &loaded.props
                            };
                            prop_edit::panel(ui, prop_edit_state, props, editable);
                            if editable { kit_palette::panel(ui, prop_edit_state, props, client, thumbs); }
                            ui.separator();
                            dock_objects(ui, state, props, client, orbit, viewer, commands, prop_edit_state, thumbs, editable,
                                &|| godot_project::fits(edit.source.as_deref()));
                            ui.separator();
                            terrain_extras::foundation_panel(ui, state);
                        }
                        ui_shell::NPCS => {
                            npcs.panel(ui, streaming.active_map.is_some(), commands);
                            if let Some(at) = npcs.take_focus() {
                                orbit.focus = at;
                                orbit.distance = 30.0;
                                orbit.eye = at - orbit.forward_direction() * 30.0;
                            }
                        }
                        ui_shell::WATER => ui_shell::tile_tool(ui, state, loaded, streaming, client, edit),
                        ui_shell::ZONE => {
                            ui_shell::tile_tool(ui, state, loaded, streaming, client, edit);
                            match state.zone_sky.page {
                                zone_sky::Page::Sky => {
                                    ui.separator();
                                    ui.add(egui::Slider::new(&mut state.time_of_day, 0.0..=24.0)
                                        .text("Preview").custom_formatter(|v, _| format!("{v:04.1} h")));
                                }
                                zone_sky::Page::More => {
                                    ui.separator();
                                    zone_contents(ui, state, loaded, streaming, client, edit, orbit);
                                    ui.separator();
                                    ui.collapsing("Regions", |ui| terrain_extras::regions_panel(ui, state));
                                    ui.collapsing("Minimap", |ui| {
                                        if let Some(text) = minimap::button(ui, &state.area_path, client.index.as_deref(),
                                            loaded.tile.as_ref().and_then(|t| t.cells[state.selected_cell.min(255)].as_ref())
                                                .and_then(|c| c.zone_id_at(32, 32).or_else(|| c.zones().map(|z| z[0])))) {
                                            state.status = text;
                                        }
                                    });
                                }
                                _ => {}
                            }
                        }
                        _ => {
                            let model = prop_edit_state.placement.model.clone();
                            let selected = paint.selected_id;
                            dock_sculpt(ui, state, edit, selected, &mut |ui, state|
                                landform_ui::panel(ui, state, paint, streaming, client, model.as_deref()));
                        }
                    }
                });
        });
}

/// The list of everything in the zone: the one chosen in the Zone & Sky list,
/// else the zone under the selected cell.
fn zone_contents(ui: &mut egui::Ui, state: &mut ParaWorldState, loaded: &LoadedArea,
    streaming: &streaming::WorldStreaming, client: &client_data::ClientFiles,
    edit: &terrain_edit::TerrainEdit, orbit: &mut OrbitCamera) {
    let kept = state.zone_content.zone().filter(|_| state.zone_content.places.active);
    let zone = state.zone_sky.chosen_zone().or(kept).or_else(|| loaded.tile.as_ref()
        .and_then(|t| t.cells[state.selected_cell.min(255)].as_ref())
        .and_then(|c| c.zone_id_at(32, 32).or_else(|| c.zones().map(|z| z[0])))
        .filter(|&z| z != 0));
    // The folder of the open tile is the map.
    let path = if streaming.active_map.is_some() {
        Some(std::path::PathBuf::from(&state.area_path))
    } else {
        edit.source.clone()
    };
    let map = path.as_deref().and_then(|p| p.parent()).and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    state.zone_content.panel(ui, zone, &map, client.index.as_deref(), debug_client::folder().as_deref());
    if let Some(at) = state.zone_content.jump.take() {
        orbit.focus = at;
        orbit.distance = 60.0;
        orbit.eye = at - orbit.forward_direction() * 60.0;
    }
}

fn brush_common_controls(ui: &mut egui::Ui, state: &mut ParaWorldState, min_size: f32, allow_signed_power: bool) {
    let strength = if allow_signed_power { -2.0..=2.0 } else { 0.0..=2.0 };
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 130.0).max(100.0);
        egui::Grid::new("paraworld-brush-sliders").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            ui.label("Strength");
            ui.add(egui::Slider::new(&mut state.power, strength).fixed_decimals(2));
            ui.end_row();
            ui.label("Size");
            ui.add(egui::Slider::new(&mut state.brush_size, min_size..=MAX_BRUSH).logarithmic(true)
                .custom_formatter(|v, _| format!("{:.0} m", v * 10.0))
                .custom_parser(|text| text.trim().trim_end_matches('m').trim().parse::<f64>().ok().map(|m| m / 10.0)));
            ui.end_row();
            ui.label("Falloff");
            ui.add(egui::Slider::new(&mut state.falloff, 0.0..=1.0).fixed_decimals(2));
            ui.end_row();
        });
    });
    egui::CollapsingHeader::new("More brush settings").id_salt("paraworld-brush-shape").show(ui, |ui| {
        ui.add(egui::Slider::new(&mut state.hardness, 0.0..=1.0).fixed_decimals(2).text("Hardness"));
        ui.horizontal(|ui| {
            ui.label("Curve");
            for (i, title) in brush_profile::CURVES.iter().enumerate() {
                if ui.selectable_label(brush_profile::curve() == i, *title).clicked() {
                    brush_profile::set_curve(i);
                }
            }
        });
        state.pen.controls(ui);
        ui.horizontal_wrapped(|ui| {
            for (i, title) in ["Circle", "Chunk", "Selection"].iter().enumerate() {
                ui.radio_value(&mut state.circle, i, *title);
            }
        });
        ui.checkbox(&mut state.restricted, "Restrict to selection");
        ui.horizontal(|ui| {
            if ui.button("Clear selection").clicked() {
                command(state, "Clear Selection");
            }
        });
        ui.checkbox(&mut state.custom_tip, "Custom tip");
        if state.custom_tip {
            draw_tip_preview_box(ui, state, None);
        }
    });
}

/// Everything that can keep a brush from doing anything, with a way out. A
/// forgotten setting must never look like a broken tool.
fn brush_locks(ui: &mut egui::Ui, state: &mut ParaWorldState, edit: &mut terrain_edit::TerrainEdit) {
    let painting = state.dock_tab == ui_shell::PAINT;
    let masks = &edit.options.masks;
    let mut locks: Vec<(u8, String)> = Vec::new();
    if masks.selection_limits && !masks.selection.is_empty() {
        locks.push((0, format!("Only inside the selection ({} m\u{b2})", masks.selection.len() * 4)));
    }
    if masks.slope_on { locks.push((1, "Mask: only on certain slopes".into())); }
    if masks.height_on { locks.push((2, "Mask: only at certain heights".into())); }
    if masks.texture_on { locks.push((3, "Mask: only on one texture".into())); }
    if !masks.protected.is_empty() { locks.push((4, "Parts of the ground are protected".into())); }
    if state.restricted { locks.push((5, "Restricted to the selected cell".into())); }
    if !painting && edit.options.shaping.mode.direction() != 0 {
        locks.push((6, if edit.options.shaping.mode.direction() > 0 { "Combine: only raises".into() }
            else { "Combine: only lowers".into() }));
    }
    if painting && state.eraser { locks.push((7, "Eraser is on".into())); }
    if state.power.abs() < 0.01 { locks.push((8, "Strength is 0".into())); }
    let blocked = if painting { None } else { edit.blocked() };
    if locks.is_empty() && blocked.is_none() { return; }
    let mut release = Vec::new();
    egui::Frame::new().fill(egui::Color32::from_rgb(250, 205, 180)).inner_margin(5.0).corner_radius(3.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new("Brushes are limited").color(egui::Color32::BLACK).strong());
            for (kind, text) in &locks {
                ui.horizontal(|ui| {
                    if ui.small_button("Off").clicked() { release.push(*kind); }
                    ui.label(egui::RichText::new(text).color(egui::Color32::BLACK));
                });
            }
            if let Some(blocked) = blocked {
                ui.label(egui::RichText::new(blocked).color(egui::Color32::BLACK));
            }
            if locks.len() > 1 && ui.button("Release all").clicked() {
                release.extend(locks.iter().map(|l| l.0));
            }
        });
    for kind in release {
        let masks = &mut edit.options.masks;
        match kind {
            0 => masks.selection_limits = false,
            1 => masks.slope_on = false,
            2 => masks.height_on = false,
            3 => masks.texture_on = false,
            4 => { masks.protected = Default::default(); masks.serial += 1; }
            5 => state.restricted = false,
            6 => edit.options.shaping.mode = combine::Combine::Add,
            7 => state.eraser = false,
            _ => state.power = 1.0,
        }
    }
}

fn brush_settings(state: &ParaWorldState, edit: &terrain_edit::TerrainEdit) -> brush_presets::Settings {
    brush_presets::Settings { mode: state.mode, size: state.brush_size, power: state.power,
        hardness: state.hardness, falloff: state.falloff, curve: brush_profile::curve(),
        shape: state.circle.min(1), speckle: state.custom_tip,
        stamp: brush_presets::STAMPS.iter().position(|&s| s == edit.stamp_shape).unwrap_or(0),
        shaping: edit.options.shaping }
}

fn take_brush(state: &mut ParaWorldState, settings: brush_presets::Settings) {
    (state.brush_size, state.power, state.hardness, state.falloff) =
        (settings.size, settings.power, settings.hardness, settings.falloff);
    state.circle = settings.shape;
    state.custom_tip = settings.speckle;
    brush_profile::set_curve(settings.curve);
}

fn draw_tip_preview_box(ui: &mut egui::Ui, state: &mut ParaWorldState, fill_rgb: Option<[u8; 3]>) {
    if let Some((rev, w, h, rgba)) = brush_profile::custom_tip_preview() {
        let needs_upload = state.custom_tip_tex.as_ref().is_none_or(|(r, _)| *r != rev);
        if needs_upload {
            let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
            let tex = ui.ctx().load_texture(
                "paraworld-custom-brush-tip",
                img,
                egui::TextureOptions::LINEAR,
            );
            state.custom_tip_tex = Some((rev, tex));
        }
    } else {
        state.custom_tip_tex = None;
    }

    let tip_info = brush_profile::custom_tip_info();
    let hover_text = if let Some((ref name, ref summary, _)) = tip_info {
        format!("Custom Brush: {name} ({summary})\nClick to load another brush tip (any file format)")
    } else {
        "Click to load a Custom Brush Tip (supports PNG, TGA, BMP, TIFF, DDS, HDR, WildStar .tex, RAW/R16, ASCII, or any file)".to_string()
    };

    let (rect, response) = ui.allocate_exact_size(egui::vec2(38.0, 44.0), egui::Sense::click());
    if response.on_hover_text(hover_text).clicked() {
        state.open_custom_tip_dialog = true;
    }

    if let Some((_, ref tex)) = state.custom_tip_tex {
        let tint = if let Some(rgb) = fill_rgb {
            egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2])
        } else {
            egui::Color32::WHITE
        };
        ui.painter().image(
            tex.id(),
            rect,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            tint,
        );
    } else if let Some(rgb) = fill_rgb {
        ui.painter().rect_filled(rect, 0.0, egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
    } else {
        ui.painter().rect_filled(rect, 0.0, egui::Color32::from_rgb(38, 36, 42));
        let center = rect.center();
        if state.custom_tip {
            let r = 13.0;
            let pts = [
                egui::pos2(center.x, center.y - r),
                egui::pos2(center.x + r, center.y),
                egui::pos2(center.x, center.y + r),
                egui::pos2(center.x - r, center.y),
            ];
            ui.painter().add(egui::Shape::convex_polygon(
                pts.to_vec(),
                egui::Color32::from_rgb(235, 195, 95),
                egui::Stroke::new(1.0, egui::Color32::WHITE),
            ));
        } else {
            ui.painter().circle_filled(center, 12.5, egui::Color32::from_rgb(235, 195, 95));
            ui.painter().circle_stroke(center, 15.5, egui::Stroke::new(0.8, egui::Color32::from_gray(180)));
        }
    }
    ui.painter().rect_stroke(rect, 0.0, egui::Stroke::new(0.8, EDGE), egui::StrokeKind::Inside);

    ui.horizontal(|ui| {
        if ui.small_button("Load...").on_hover_text("Load custom brush tip from any file format").clicked() {
            state.open_custom_tip_dialog = true;
        }
        if tip_info.is_some() && ui.small_button("×").on_hover_text("Clear loaded custom brush tip").clicked() {
            brush_profile::clear_custom_tip();
            state.custom_tip_tex = None;
            state.status = "Cleared custom brush tip (using procedural tip)".into();
        }
    });
}

/// Status names of the sculpt modes, in the order of their buttons and F keys.
const SCULPT_TOOLS: [&str; 21] = ["Height Brush", "Smooth", "Flatten", "Noise", "Clone", "Stamp",
    "Terrace", "Erode", "Path", "Rain", "Masks", "Sharpen", "Pinch", "Smudge", "Plane", "Protect", "Slice", "Slice", "Strata", "Points", "Landform"];
/// Largest brush size; the radius is ten times this in metres.
const MAX_BRUSH: f32 = 30.0;

/// The sculpt modes that are brushes on the height grid.
fn sculpting(mode: usize) -> bool {
    mode <= 7 || mode == 9 || (11..=14).contains(&mode) || mode == 18
}

/// Give a starting paint stroke the masks of the brush.
fn mask_paint(paint: &mut terrain_paint::TerrainPaint, edit: &terrain_edit::TerrainEdit,
    streaming: &streaming::WorldStreaming) {
    if paint.mask.is_some() { return; }
    let masks = &edit.options.masks;
    let Some(grid) = edit.grid() else { return };
    let Some(mut mask) = masks.grid(&grid.heights, edit.origin) else { return };
    masks.with_texture(&mut mask, edit.origin, &|id, at| paint.coverage(id, at));
    if masks.curve != shaping::Curve::Any {
        masks.with_curve(&mut mask, edit.origin, &streaming.surroundings(edit, edit));
    }
    paint.mask = Some(std::sync::Arc::new(mask));
}

fn dock_sculpt(ui: &mut egui::Ui, state: &mut ParaWorldState, edit: &mut terrain_edit::TerrainEdit,
    selected_texture: Option<u32>, landform: &mut dyn FnMut(&mut egui::Ui, &mut ParaWorldState)) {
    let group = tools::group_of(state.mode);
    state.tool_memory.remember(state.mode);
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        for (i, (name, help, _)) in tools::GROUPS.iter().enumerate() {
            if ui.selectable_label(group == i, egui::RichText::new(*name).strong())
                .on_hover_text(format!("{help} (F{})", i + 1)).clicked() && group != i {
                picked = Some(state.tool_memory.pick(i, state.mode));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for &(mode, name) in tools::GROUPS[group].2 {
            if ui.selectable_label(state.mode == mode, name).clicked() { picked = Some(mode); }
        }
    });
    if let Some(mode) = picked {
        state.mode = mode;
        state.sculpt_tool = SCULPT_TOOLS[mode];
        state.status = format!("Sculpt Mode: {}", state.sculpt_tool);
    }
    ui.separator();
    state.adjust.show(ui);
    if state.mode == landform::MODE { landform(ui, state) } else { sculpt_options(ui, state, edit, selected_texture) }
    ui.separator();
    terrain_extras::panels(ui, state, edit);
    dock_layers(ui, state, edit);
}

/// Settings of the brush in use, in the same order for all: size, the brush's
/// own choices, how it combines, then where and how strokes apply.
fn sculpt_options(ui: &mut egui::Ui, state: &mut ParaWorldState, edit: &mut terrain_edit::TerrainEdit,
    selected_texture: Option<u32>) {
    if state.mode == 17 {
        area_tool::panel(ui, &mut state.area, edit);
        if state.area.shape == area_tool::Shape::Paint {
            brush_common_controls(ui, state, 0.1, true);
        }
        return;
    }
    if state.mode == points::MODE {
        points::panel(ui, &mut state.points, edit.options.masks.selection.len());
        return;
    }
    if state.mode == 10 {
        terrain_extras::masks_panel(ui, state);
        brush_common_controls(ui, state, 0.1, true);
        return;
    }
    if state.mode == 8 {
        dock_path(ui, edit);
        terrain_extras::river_panel(ui, &mut state.extras, edit.options.path.len());
        terrain_extras::ridge_panel(ui, &mut state.extras, edit.options.path.len());
        return;
    }
    let current = brush_settings(state, edit);
    if let Some(brush) = state.brushes.gallery(ui, brush_presets::Kind::Terrain, current, &mut state.status) {
        take_brush(state, brush);
        state.mode = brush.mode;
        state.sculpt_tool = SCULPT_TOOLS[brush.mode];
        edit.options.shaping = brush.shaping;
        edit.stamp_shape = brush_presets::STAMPS[brush.stamp];
    }
    brush_common_controls(ui, state, 0.1, true);
    let options = &mut edit.options;
    match state.mode {
        1 => {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Filter");
                ui.radio_value(&mut options.smooth_reach, 1, "Fine");
                ui.radio_value(&mut options.smooth_reach, 2, "Medium");
                ui.radio_value(&mut options.smooth_reach, 3, "Wide");
            }).response.on_hover_text("How large the bumps are that Smooth takes away. Grows with the brush size.");
            let mut protect = options.smooth_limit.is_some();
            if ui.checkbox(&mut protect, "Preserve cliffs").changed() {
                options.smooth_limit = protect.then_some(3.0);
            }
            if let Some(limit) = &mut options.smooth_limit {
                ui.add(egui::Slider::new(limit, 0.125..=64.0).logarithmic(true).suffix(" m").text("Height gap"))
                    .on_hover_text("Ignore neighbours at or beyond this height difference. Also applies to Shift smoothing.");
            }
        }
        18 => {
            ui.separator();
            let s = &mut options.strata;
            ui.add(egui::Slider::new(&mut s.thickness, 2.0..=40.0).logarithmic(true).suffix(" m").text("Layer thickness"));
            ui.add(egui::Slider::new(&mut s.relief, 0.1..=1.0).text("Relief"))
                .on_hover_text("How far hard layers stand out.");
            ui.add(egui::Slider::new(&mut s.dip, 0.0..=30.0).suffix("\u{b0}").fixed_decimals(0).text("Tilt"));
            ui.add(egui::Slider::new(&mut s.towards, 0.0..=360.0).suffix("\u{b0}").fixed_decimals(0).text("Tilted towards"));
            ui.add(egui::Slider::new(&mut s.slope, 0.0..=60.0).suffix("\u{b0}").fixed_decimals(0).text("Only steeper than"));
            ui.small("Works rock layers out of steep slopes. The layers run on from stroke to stroke.");
        }
        9 => {
            ui.separator();
            ui.small("Rain drops run downhill and wash gullies into slopes while you drag. Power sets how much rain.");
        }
        2 => {
            ui.separator();
            let mut fixed = options.flatten_height.is_some();
            if ui.checkbox(&mut fixed, "Fixed height").changed() {
                options.flatten_height = fixed.then_some(0.0);
            }
            match &mut options.flatten_height {
                Some(height) => { ui.add(egui::DragValue::new(height).speed(0.25).suffix(" m")); }
                None => { ui.small("Flattens to the height where the stroke starts."); }
            }
            ui.small("Alt+Click on the ground picks the height.");
        }
        3 => {
            ui.separator();
            ui.horizontal(|ui| {
                ui.radio_value(&mut options.noise_kind, terrain_tools::NoiseKind::Fbm, "Bumps (FBM)");
                ui.radio_value(&mut options.noise_kind, terrain_tools::NoiseKind::Ridged, "Ridges");
            });
            ui.add(egui::Slider::new(&mut options.noise_size, 4.0..=128.0).logarithmic(true).suffix(" m").text("Feature size"));
        }
        6 => {
            ui.separator();
            ui.add(egui::Slider::new(&mut options.terrace_step, 0.5..=20.0).suffix(" m").text("Step"));
            ui.horizontal(|ui| {
                ui.label("Base height");
                ui.add(egui::DragValue::new(&mut options.terrace_origin).speed(0.125).suffix(" m"));
                if ui.small_button("Reset").clicked() { options.terrace_origin = 0.0; }
            });
            ui.add(egui::Slider::new(&mut options.terrace_mix, 0.0..=1.0).text("Sharpness"));
        }
        7 => {
            ui.separator();
            ui.add(egui::Slider::new(&mut options.talus, 10.0..=60.0).suffix("°").text("Talus angle"));
            ui.small("Slopes steeper than this slide downhill while you drag.");
        }
        _ => {}
    }
    if state.mode == 4 {
        ui.separator();
        ui.group(|ui| {
            ui.label(egui::RichText::new("Clone Height Source").strong().size(9.0));
            if let Some(anchor) = edit.clone_anchor {
                ui.label(format!("Source: ({:.1}, {:.1})", anchor.x, anchor.y));
                if ui.small_button("Reset Clone Source").clicked() {
                    edit.clear_clone_anchor();
                }
            } else {
                ui.label("Source: not set (first click or Ctrl+Click sets source)");
            }
            ui.small("Ctrl+Click on terrain picks clone source.");
        });
    } else if state.mode == 5 {
        ui.separator();
        shaping_ui::stamp(ui, edit, &mut state.status);
    } else if state.mode == 11 {
        ui.small("Makes crests and edges harder.");
    } else if state.mode == 12 {
        ui.small("Draws the ground towards the middle of the brush; Ctrl pushes it out.");
    } else if state.mode == 13 {
        ui.small("Drags the ground along with the mouse.");
    } else if state.mode == 14 {
        ui.small("Alt+Click two points, then drag: the ground moves to the slope through them.");
        if let [Some(a), Some(b)] = edit.options.plane {
            ui.small(format!("{:.1} m to {:.1} m", a.y, b.y));
        }
    } else if state.mode == 15 {
        ui.small("Drag: protect ground from all brushes; Ctrl or Shift takes it back. Not saved.");
    }
    match state.mode {
        0 | 5 => {
            shaping_ui::combine(ui, edit, state.mode == 0);
        }
        15 => {}
        mode => {
            shaping_ui::combine_direction(ui, edit, matches!(mode, 2 | 3 | 4 | 11 | 12 | 13 | 14));
        }
    }
    if state.mode != 15 {
        shaping_ui::masks(ui, edit, selected_texture, &mut state.aids.masks);
    }
    let focus = state.view_focus;
    let show_turn = state.mode != 5 && state.custom_tip;
    shaping_ui::stroke(ui, &mut state.stroke, edit, focus, show_turn);
    ui.separator();
    ui.small("Left drag: sculpt | Hold Ctrl: lower | Hold Shift: smooth | Radius = Size × 10 m.");
}

/// The height layers of the active tile, the topmost first.
fn dock_layers(ui: &mut egui::Ui, state: &mut ParaWorldState, edit: &mut terrain_edit::TerrainEdit) {
    let count = edit.layers.own_count();
    let foreign = edit.layers.layers.len() - count;
    let title = if count == 0 { "Layers".to_string() } else { format!("Layers ({count})") };
    // A tile that turns out to have layers opens the section by itself.
    let used = count + foreign > 0 || edit.zone_target.is_some();
    egui::CollapsingHeader::new(title).id_salt(("paraworld-layers", used)).default_open(used).show(ui, |ui| {
        if !edit.is_ready() {
            ui.small("Open a tile first.");
            return;
        }
        zone_layers::panel(ui, &mut state.zone_layers, edit);
        if !state.zone_layers.zone && foreign > 0 {
            ui.small(format!("{foreign} zone layer(s) lie above: open the zone to change them."));
        }
        // A zone layer is chosen above.
        let active = if edit.zone_target.is_some() { usize::MAX } else if edit.layers.active > count { 0 }
            else { edit.layers.active };
        for i in (0..count).rev() {
            let layer = &edit.layers.layers[i];
            let (mut name, mut visible, mut opacity) = (layer.name.clone(), layer.visible, layer.opacity);
            let can_merge = edit.layers.can_merge(i);
            ui.horizontal(|ui| {
                if ui.radio(active == i + 1, "").on_hover_text("Brush into this layer").clicked() {
                    edit.select_layer(i + 1);
                    if edit.layers.active_path().is_some() {
                        state.mode = 8;
                    }
                }
                if ui.checkbox(&mut visible, "").changed() {
                    edit.change_layers(true, |stack, _, _| stack.layers[i].visible = visible);
                }
                if ui.add(egui::TextEdit::singleline(&mut name).desired_width(96.0)).changed() {
                    edit.change_layers(false, |stack, _, _| stack.layers[i].name = name.clone());
                }
                if ui.add_enabled(i + 1 < count, egui::Button::new("^").small()).clicked() {
                    edit.change_layers(true, |stack, _, _| stack.shift(i, true));
                }
                if ui.add_enabled(i > 0, egui::Button::new("v").small()).clicked() {
                    edit.change_layers(true, |stack, _, _| stack.shift(i, false));
                }
                if ui.small_button("x").on_hover_text("Delete layer (Undo brings it back)").clicked() {
                    if let terrain_layers::Kind::Generator { shape, .. } = &edit.layers.layers[i].kind {
                        state.area.request = Some(area_tool::Request::RemoveGenerator(shape.id));
                    } else {
                        edit.change_layers(true, |stack, _, _| stack.remove(i));
                    }
                }
            });
            if active == i + 1 && i < edit.layers.own_count() {
                ui.horizontal(|ui| {
                    let slider = ui.add(egui::Slider::new(&mut opacity, 0.0..=1.0).text("Strength"));
                    if slider.changed() {
                        edit.change_layers(!slider.dragged() || slider.drag_started(),
                            |stack, _, _| stack.layers[i].opacity = opacity);
                    }
                    if ui.add_enabled(can_merge, egui::Button::new("Merge down").small()).clicked() {
                        edit.change_layers(true, |stack, _, _| stack.merge_down(i));
                    }
                });
                layer_options(ui, state, edit, i);
            }
        }
        if (count > 0 || edit.zone_target.is_some() || foreign > 0) && ui.radio(active == 0, "Base terrain").clicked() {
            edit.select_layer(0);
        }
        ui.horizontal(|ui| {
            if ui.button("+ Sculpt layer").on_hover_text("A layer of this tile alone.").clicked() {
                edit.zone_target = None;
                edit.change_layers(true, |stack, heights, _| stack.add_sculpt(heights));
            }
            if count > 0 && ui.button("Flatten all").on_hover_text("Keep the ground, drop the layers").clicked() {
                edit.flatten_layers();
            }
        });
        if count > 0 {
            ui.small("These layers belong to the active tile and are saved beside its .area file.");
        }
    });
}

/// Lock, copy, blend, mask and generator settings of the chosen layer.
fn layer_options(ui: &mut egui::Ui, state: &mut ParaWorldState, edit: &mut terrain_edit::TerrainEdit, i: usize) {
    use terrain_layers::{Blend, Kind};
    let Some(layer) = edit.layers.layers.get(i) else { return };
    let (mut locked, mut blend, masked) = (layer.locked, layer.blend, layer.mask.is_some());
    let sculpt = matches!(layer.kind, Kind::Sculpt(_));
    ui.horizontal(|ui| {
        if ui.checkbox(&mut locked, "Locked").changed() {
            edit.change_layers(true, |stack, _, _| stack.layers[i].locked = locked);
        }
        if ui.small_button("Duplicate").clicked() {
            edit.change_layers(true, |stack, _, _| stack.duplicate(i));
        }
    });
    if sculpt {
        ui.horizontal(|ui| {
            ui.label("Blend");
            for (mode, name) in [(Blend::Add, "add"), (Blend::RaiseOnly, "raise only"), (Blend::LowerOnly, "lower only")] {
                if ui.selectable_value(&mut blend, mode, name).changed() {
                    edit.change_layers(true, |stack, _, _| stack.layers[i].blend = blend);
                }
            }
        });
    }
    ui.horizontal(|ui| {
        if ui.small_button("Mask from brush masks")
            .on_hover_text("The layer only shows where the slope, height, selection and protection masks allow.")
            .clicked() {
            let masks = &edit.options.masks;
            let mask = edit.grid().and_then(|g| masks.grid(&g.heights, edit.origin)).map(|mut mask| {
                masks.with_curve(&mut mask, edit.origin, &edit.patch_with(masks.curve_margin()));
                mask
            });
            match mask {
                Some(mask) => edit.change_layers(true, |stack, _, _|
                    stack.layers[i].mask = Some(std::sync::Arc::new(mask))),
                None => state.status = "Set a brush mask or select ground first.".into(),
            }
        }
        if masked && ui.small_button("Remove mask").clicked() {
            edit.change_layers(true, |stack, _, _| stack.layers[i].mask = None);
        }
    });
    let Some(shape) = edit.layers.active_generator() else { return };
    let id = shape.id;
    let mut s = match state.area.generator_edit {
        Some((held, settings)) if held == id => settings,
        _ => shape.settings,
    };
    let mut done = false;
    let mut held = false;
    let mut slider = |ui: &mut egui::Ui, slider: egui::Slider| {
        let response = ui.add(slider);
        held |= response.dragged();
        done |= response.drag_stopped() || response.changed() && !response.dragged();
    };
    slider(ui, egui::Slider::new(&mut s.height, -100.0..=150.0).suffix(" m").text("Height"));
    slider(ui, egui::Slider::new(&mut s.size, 8.0..=300.0).suffix(" m").text("Feature size"));
    slider(ui, egui::Slider::new(&mut s.angle, 0.0..=360.0).suffix("\u{b0}").text("Turn"));
    if ui.small_button("Another variation").clicked() {
        s.seed = s.seed.wrapping_add(1);
        done = true;
    }
    if done {
        state.area.request = Some(area_tool::Request::SetGenerator(id, s));
    }
    state.area.generator_edit = held.then_some((id, s));
}

fn dock_path(ui: &mut egui::Ui, edit: &mut terrain_edit::TerrainEdit) {
    let options = &mut edit.options;
    ui.small("Click points on the ground. Two points make a ramp, more make a road or river.");
    ui.add(egui::Slider::new(&mut options.path_width, 2.0..=40.0).suffix(" m").text("Width"));
    ui.add(egui::Slider::new(&mut options.path_falloff, 0.0..=40.0).suffix(" m").text("Side falloff"));
    ui.add(egui::Slider::new(&mut options.path_offset, -15.0..=15.0).suffix(" m").text("Height offset"))
        .on_hover_text("Below zero digs a river bed.");
    ui.checkbox(&mut options.path_reshape, "Reshape the ground");
    ui.checkbox(&mut options.path_paint, "Paint the texture chosen in Paint");
    ui.separator();
    let on_path_layer = edit.layers.active_path().is_some();
    let mut remove = None;
    options.path_widths.resize(options.path.len(), 0.0);
    for (i, (point, width)) in options.path.iter_mut().zip(&mut options.path_widths).enumerate() {
        ui.horizontal(|ui| {
            ui.label(format!("{}.", i + 1));
            ui.add(egui::DragValue::new(&mut point.y).speed(0.1).suffix(" m"));
            ui.add(egui::DragValue::new(width).speed(0.2).range(0.0..=80.0)
                .custom_formatter(|v, _| if v <= 0.0 { "width".into() } else { format!("{v:.0} m wide") }));
            if ui.small_button("x").on_hover_text("Remove point").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        options.path.remove(i);
        options.path_widths.remove(i);
    }
    let usable = options.path.len() >= 2;
    ui.horizontal_wrapped(|ui| {
        use terrain_tools::PathApply;
        if on_path_layer && ui.add_enabled(usable, egui::Button::new("Update layer"))
            .on_hover_text("Move the chosen path layer to these points.").clicked() {
            options.path_request = Some(PathApply::UpdateLayer);
        }
        if ui.add_enabled(usable, egui::Button::new("Add as layer")).clicked() {
            options.path_request = Some(PathApply::NewLayer);
        }
        if ui.add_enabled(usable, egui::Button::new("Apply once"))
            .on_hover_text("Shape the ground directly; Undo is the only way back.").clicked() {
            options.path_request = Some(PathApply::Bake);
        }
        if ui.add_enabled(!options.path.is_empty(), egui::Button::new("Clear")).clicked() {
            options.path.clear();
            options.path_widths.clear();
        }
    });
    if options.path_paint {
        ui.small("Painted texture is not part of a layer: moving or removing the layer leaves it.");
    }
    ui.small("Works on the active tile; the points stay, so a path across tiles is applied once per tile.");
}

/// One slot of the texture swap: what it holds, a button taking the texture
/// chosen in the palette, and (for the texture to remove) a list of what the
/// open tile uses.
fn swap_slot(ui: &mut egui::Ui, paint: &mut terrain_paint::TerrainPaint, client: &client_data::ClientFiles,
    title: &str, to_side: bool, used: &[(u32, usize)]) {
    let name = |paint: &terrain_paint::TerrainPaint, id: u32| paint.library.iter().find(|l| l.id == id)
        .map(|l| l.color_map.rsplit(['/', '\\']).next().unwrap_or(&l.color_map).to_string())
        .unwrap_or_else(|| "not in the table".into());
    let current = if to_side { paint.replace_to } else { paint.replace_from };
    let chosen = paint.selected_id;
    let mut set = None;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(format!("{title}:")).strong());
        if let Some(id) = current {
            let path = paint.library.iter().find(|l| l.id == id).map(|l| l.color_map.clone());
            if let Some(path) = path && let Some(image) = paint.thumb(ui, client, id, &path) {
                ui.add(egui::Image::new((image.id(), egui::vec2(28.0, 28.0))));
            }
            ui.label(format!("#{id} {}", name(paint, id)));
        } else {
            ui.label("none");
        }
    });
    ui.horizontal(|ui| {
        if ui.add_enabled(chosen.is_some(), egui::Button::new("Take chosen")).clicked() { set = chosen; }
        if !to_side && !used.is_empty() {
            egui::ComboBox::from_id_salt("paraworld-swap-used").selected_text("used in this tile").show_ui(ui, |ui| {
                for &(id, cells) in used {
                    if ui.selectable_label(current == Some(id), format!("#{id} {} ({cells} cells)", name(paint, id))).clicked() {
                        set = Some(id);
                    }
                }
            });
        }
    });
    if let Some(id) = set {
        if to_side { paint.replace_to = Some(id); } else { paint.replace_from = Some(id); }
    }
}

fn dock_paint(ui: &mut egui::Ui, state: &mut ParaWorldState, loaded: &LoadedArea,
    client: &client_data::ClientFiles, paint: &mut terrain_paint::TerrainPaint) {
    paint.size_picker(ui);
    terrain_extras::variation_panel(ui, state, paint.colors_ready());
    if state.paint_tool == "Color Palette" {
        state.paint_tool = "Color Brush";
    }
    if matches!(state.paint_tool, "Texture Brush" | "Color Brush" | "Texture Size") && paint.ready() {
        state.terrain_view = 5;
    }
    match state.paint_tool {
        "Texture Brush" => {
            paint_brushes(ui, state);
            brush_common_controls(ui, state, 0.01, true);
            ui.horizontal(|ui| {
                ui.checkbox(&mut state.custom_tip, "Speckles").on_hover_text("Breaks the dab up with the brush tip.");
                ui.checkbox(&mut state.eraser, "Eraser");
            });
            ui.small("Drag: paint | Shift + drag: erase");
            ui.add_space(4.0);
            ui.group(|ui| {
                ui.label(egui::RichText::new("Layer Palette").strong().size(10.0));
                egui::CollapsingHeader::new("Favourite textures (Alt + 1..9)").id_salt("paraworld-fav-textures")
                    .default_open(true).show(ui, |ui| {
                    state.palettes.set_picker(ui);
                    if let Some(key) = palettes::pressed_key(ui) && let Some(id) = state.palettes.texture_for_key(key) {
                        paint.selected_id = Some(id);
                    }
                    let entries = state.palettes.current_set().textures.clone();
                    let (mut remove, mut rekey) = (None, None);
                    for entry in &entries {
                        let path = paint.library.iter().find(|l| l.id == entry.id).map(|l| l.color_map.clone());
                        ui.horizontal(|ui| {
                            if let Some(path) = &path && let Some(image) = paint.thumb(ui, client, entry.id, path) {
                                ui.add(egui::Image::new((image.id(), egui::vec2(28.0, 28.0))));
                            }
                            let name = path.as_deref().map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p)).unwrap_or("not in the table");
                            if ui.selectable_label(paint.selected_id == Some(entry.id), format!("#{} {name}", entry.id)).clicked() {
                                paint.selected_id = Some(entry.id);
                            }
                            if let Some(k) = palettes::key_chooser(ui, egui::Id::new(("texture-key", entry.id)), entry.key) {
                                rekey = Some((entry.id, k));
                            }
                            if ui.small_button("x").on_hover_text("Remove from the set").clicked() { remove = Some(entry.id); }
                        });
                    }
                    if let Some((id, k)) = rekey { state.palettes.set_texture_key(id, k); }
                    if let Some(id) = remove { state.palettes.remove_texture(id); }
                    if let Some(id) = paint.selected_id
                        && ui.button(format!("Add chosen #{id} to this set")).clicked() {
                        state.palettes.add_texture(id);
                    }
                    if !state.palettes.message.is_empty() { ui.colored_label(egui::Color32::DARK_RED, &state.palettes.message); }
                });
                if paint.is_greybox() {
                    ui.colored_label(egui::Color32::from_rgb(150, 90, 0),
                        "This tile has no ground texture yet. Choose one below and paint: \
                         it replaces the grey as the base of the whole tile.");
                }
                paint.browser(
                    ui,
                    client,
                    loaded.tile.as_ref(),
                    &mut state.selected_cell,
                    &mut state.texture_index,
                );
                ui.separator();
                egui::CollapsingHeader::new("Texture swap").id_salt("paraworld-replace-fill").default_open(true).show(ui, |ui| {
                    let cell = state.selected_cell;
                    let ready = paint.ready();
                    // Textures of the open tile with the number of cells that show them.
                    let mut used: std::collections::BTreeMap<u32, usize> = Default::default();
                    for slots in &paint.slots {
                        for &id in slots.iter().filter(|&&id| id != 0) { *used.entry(id).or_default() += 1; }
                    }
                    let used: Vec<(u32, usize)> = used.into_iter().collect();
                    ui.small("1. Pick the texture to remove, 2. pick the one that takes its place, 3. Swap.");
                    swap_slot(ui, paint, client, "Replace", false, &used);
                    swap_slot(ui, paint, client, "With", true, &used);
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut paint.swap_cell_only, false, "whole tile");
                        ui.radio_value(&mut paint.swap_cell_only, true, format!("only cell #{cell}"));
                    });
                    let (from, to) = (paint.replace_from, paint.replace_to);
                    let can = ready && from.is_some() && to.is_some() && from != to;
                    let mut message = None;
                    ui.horizontal(|ui| {
                        if ui.add_enabled(can, egui::Button::new(egui::RichText::new("Swap").strong()))
                            .on_hover_text("Every place that shows the first texture shows the second one instead. Ctrl+Z undoes it.")
                            .clicked() {
                            let only = paint.swap_cell_only.then_some(cell);
                            message = Some(paint.replace_texture(from.unwrap(), to.unwrap(), only));
                        }
                        if ui.add_enabled(from.is_some() || to.is_some(), egui::Button::new("Flip"))
                            .on_hover_text("Exchange the two slots").clicked() {
                            std::mem::swap(&mut paint.replace_from, &mut paint.replace_to);
                        }
                    });
                    if let Some(result) = message {
                        paint.bulk_message = match result {
                            Ok(n) => format!("{n} cell(s) changed. Undo brings them back."),
                            Err(e) => e,
                        };
                    }
                    if !paint.bulk_message.is_empty() { ui.small(&paint.bulk_message); }
                    ui.small("Only the open tile changes.");
                    ui.separator();
                    ui.label("Cover with the chosen texture");
                    let chosen = paint.selected_id;
                    let mut message = None;
                    ui.horizontal(|ui| {
                        if ui.add_enabled(ready && chosen.is_some(), egui::Button::new("Fill this cell")).clicked() {
                            message = Some(paint.fill_texture(chosen.unwrap(), Some(cell)));
                        }
                        if ui.add_enabled(ready && chosen.is_some(), egui::Button::new("Fill the tile")).clicked() {
                            message = Some(paint.fill_texture(chosen.unwrap(), None));
                        }
                    });
                    if let Some(result) = message {
                        paint.bulk_message = match result {
                            Ok(n) => format!("{n} cell(s) changed. Undo brings them back."),
                            Err(e) => e,
                        };
                    }
                });
                egui::CollapsingHeader::new("Auto texture (height and slope)").id_salt("paraworld-auto-splat").show(ui, |ui| {
                    let rules = &mut state.splat;
                    for (band, title) in ["Low", "Middle", "High", "Cliff"].iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("{title}:"));
                            ui.label(match rules.layers[band] { 0 => "none".to_string(), id => format!("#{id}") });
                            if ui.add_enabled(paint.selected_id.is_some(), egui::Button::new("Use chosen")).clicked() {
                                rules.layers[band] = paint.selected_id.unwrap_or(0);
                            }
                            if ui.small_button("x").clicked() {
                                rules.layers[band] = 0;
                            }
                        });
                    }
                    ui.add(egui::DragValue::new(&mut rules.low_top).speed(0.5).prefix("Low below ").suffix(" m"));
                    ui.add(egui::DragValue::new(&mut rules.high_bottom).speed(0.5).prefix("High above ").suffix(" m"));
                    ui.add(egui::Slider::new(&mut rules.blend, 0.5..=30.0).suffix(" m").text("Blend"));
                    ui.add(egui::Slider::new(&mut rules.cliff_slope, 10.0..=70.0).suffix("°").text("Cliff from"));
                    if ui.button("Heights from this tile").clicked() {
                        state.splat_heights_requested = true;
                    }
                    ui.checkbox(&mut state.follow_rules, "Follow shaping")
                        .on_hover_text("Lays these rules again wherever the ground is reshaped. Its own Undo step in Paint.");
                    if ui.add_enabled(paint.ready() && rules.layers[1] != 0, egui::Button::new("Texture the whole tile"))
                        .on_hover_text("Needs a Middle texture. Replaces the painting of this tile; Undo brings it back.").clicked() {
                        state.auto_splat_requested = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Macro tint");
                    ui.add(egui::Slider::new(&mut state.tint.strength, 0.0..=1.0));
                });
                ui.checkbox(&mut state.tint.gamma_space, "Tint in gamma space");
                ui.label(egui::RichText::new(&loaded.layer_status).small());
                if !loaded.terrain_splat && loaded.terrain_albedo.is_none() {
                    ui.colored_label(egui::Color32::DARK_RED, "No texture atlas: showing RGB565 fallback.");
                }
                if !loaded.missing_textures.is_empty() {
                    ui.collapsing(format!("Missing textures ({})", loaded.missing_textures.len()), |ui| {
                        for issue in loaded.missing_textures.iter().take(20) {
                            ui.monospace(issue);
                        }
                    });
                }
            });
        }
        "Texture Size" => {
            if texture_size::allowed() {
                texture_size::picker(ui, &mut state.texture_size, paint.selected_id);
                paint_brushes(ui, state);
                brush_common_controls(ui, state, 0.01, false);
                ui.checkbox(&mut state.custom_tip, "Speckles").on_hover_text("Breaks the dab up with the brush tip.");
                ui.small("Drag: make the textures there smaller or larger | Shift or Ctrl + drag: back to normal");
            } else {
                ui.label("The game cannot store painted texture sizes. Open a .ParaT map to use this.");
            }
        }
        _ => {
            let modes = [
                (terrain_paint::ColorMode::Color, "Colour"),
                (terrain_paint::ColorMode::Darken, "Burn"),
                (terrain_paint::ColorMode::Lighten, "Dodge"),
                (terrain_paint::ColorMode::Overlay, "Overlay"),
                (terrain_paint::ColorMode::Saturate, "Saturate"),
                (terrain_paint::ColorMode::Desaturate, "Desaturate"),
                (terrain_paint::ColorMode::Smooth, "Smooth"),
            ];
            ui.horizontal(|ui| {
                ui.color_edit_button_srgb(&mut paint.color);
                let current = modes.iter().find(|m| m.0 == paint.color_mode).map_or("", |m| m.1);
                egui::ComboBox::from_id_salt("paraworld-colour-mode").selected_text(current)
                    .show_ui(ui, |ui| {
                        for (mode, label) in modes {
                            ui.radio_value(&mut paint.color_mode, mode, label);
                        }
                    });
            });
            paint_brushes(ui, state);
            brush_common_controls(ui, state, 0.01, false);
            ui.small("Hold Ctrl: take the colour away again | Hold Shift: smooth | Alt + click: pick a colour.");
            ui.checkbox(&mut state.custom_tip, "Speckles").on_hover_text("Breaks the dab up with the brush tip.");
            if !paint.error.is_empty() {
                ui.colored_label(egui::Color32::DARK_RED, &paint.error);
            }
            ui.add_space(4.0);
            ui.group(|ui| {
                dock_palette(ui, state, paint);
            });
        }
    }

    if let Some(area) = loaded.tile.as_ref() {
        ui.add_space(4.0);
        ui.collapsing("Native AREA Format Status", |ui| {
            let cells = area.cells.iter().flatten().count();
            let mut native_weight = 0usize;
            let mut unknown_companion = 0usize;
            let mut color = 0usize;
            let mut bc2 = 0usize;
            for cell in area.cells.iter().flatten() {
                let uncertain = cell.block(19).is_some() || cell.block(20).is_some();
                if uncertain { unknown_companion += 1; }
                if !uncertain && (cell.block(2).is_some() || cell.block(29).is_some() || cell.block(17).is_some()) {
                    native_weight += 1;
                }
                if cell.block(3).is_some() || cell.block(13).is_some() { color += 1; }
                if cell.block(13).is_some() { bc2 += 1; }
            }
            ui.label(format!("Cells: {cells} | Writable weights: {native_weight}"));
            ui.label(format!("Unresolved 19/20 companions: {unknown_companion}"));
            ui.label(format!("Writable macro-color cells: {color} (BC2: {bc2})"));
            if let Some(cell) = area.cells.get(state.selected_cell.min(255)).and_then(Option::as_ref) {
                let blocks = [1usize, 2, 3, 13, 17, 18, 19, 20, 29];
                let present = blocks.iter().filter(|&&bit| cell.block(bit).is_some())
                    .map(|bit| bit.to_string()).collect::<Vec<_>>().join(", ");
                ui.label(format!("Selected cell {}: bits [{}]", cell.index, present));
                if cell.block(19).is_some() || cell.block(20).is_some() {
                    ui.colored_label(egui::Color32::DARK_RED, "Weight export blocked here: bit 19/20 not decoded.");
                }
            }
            if ui.button("Export AREA Bundle (sync neighbour borders)...").clicked() {
                state.terrain_bundle_dialog = true;
            }
        });
    }
}

fn paint_brushes(ui: &mut egui::Ui, state: &mut ParaWorldState) {
    let current = brush_presets::Settings { mode: 0, size: state.brush_size, power: state.power,
        hardness: state.hardness, falloff: state.falloff, curve: brush_profile::curve(),
        shape: state.circle.min(1), speckle: state.custom_tip, stamp: 0, shaping: Default::default() };
    if let Some(brush) = state.brushes.gallery(ui, brush_presets::Kind::Paint, current, &mut state.status) {
        take_brush(state, brush);
    }
}

fn dock_palette(ui:&mut egui::Ui,state:&mut ParaWorldState, paint: &mut terrain_paint::TerrainPaint) {
    ui.label(egui::RichText::new("Color Palette").strong().size(10.0));
    state.palettes.set_picker(ui);
    if let Some(key) = palettes::pressed_key(ui) && let Some(rgb) = state.palettes.color_for_key(key) {
        paint.color = rgb;
        paint.color_mode = terrain_paint::ColorMode::Color;
    }
    let colors = state.palettes.current_set().colors.clone();
    let (mut remove, mut rekey) = (None, None);
    for (i, c) in colors.iter().enumerate() {
        ui.horizontal(|ui| {
            let (rect, response) = ui.allocate_exact_size(egui::vec2(24., 24.), egui::Sense::click());
            ui.painter().rect_filled(rect, 0., egui::Color32::from_rgb(c.rgb[0], c.rgb[1], c.rgb[2]));
            if paint.color == c.rgb {
                ui.painter().rect_stroke(rect, 0., egui::Stroke::new(2., egui::Color32::WHITE), egui::StrokeKind::Inside);
            }
            let mut pick = response.clicked();
            pick |= ui.selectable_label(paint.color == c.rgb, egui::RichText::new(&c.name).size(9.)).clicked();
            if pick {
                paint.color = c.rgb;
                paint.color_mode = terrain_paint::ColorMode::Color;
            }
            if let Some(k) = palettes::key_chooser(ui, egui::Id::new(("colour-key", i)), c.key) { rekey = Some((i, k)); }
            if ui.small_button("x").on_hover_text("Remove from the set").clicked() { remove = Some(i); }
        });
    }
    if let Some((i, k)) = rekey { state.palettes.set_color_key(i, k); }
    if let Some(i) = remove { state.palettes.remove_color(i); }
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut state.palettes.new_color).hint_text("Name").desired_width(90.));
        if ui.button("Add current colour").clicked() {
            let name = std::mem::take(&mut state.palettes.new_color);
            state.palettes.add_color(&name, paint.color);
        }
    });
    if !state.palettes.message.is_empty() { ui.colored_label(egui::Color32::DARK_RED, &state.palettes.message); }
}

/// Layer ids of the four slots of every cell of the open tile (live while painting textures).
fn tile_slots(paint:&terrain_paint::TerrainPaint,loaded:&LoadedArea)->Vec<[u32;4]>{
    if paint.ready() {
        return paint.slots.clone();
    }
    loaded.tile.as_ref().map(|area|area.cells.iter()
        .map(|c|c.as_ref().and_then(|c|c.layers()).unwrap_or([0;4])).collect()).unwrap_or_default()
}
/// Name of a clutter entry, or its number when the table has no name.
fn clutter_title(cat:&clutter_native::Catalog,id:u32)->String{
    if id==0 { return "none".into(); }
    match cat.presets.get(&id) {
        Some(p) if !p.name.is_empty() => p.name.clone(),
        _ => format!("#{id}"),
    }
}
fn short_file(path:&str)->&str{
    path.rsplit(['/','\\']).next().unwrap_or(path)
}

/// Every texture of the tile with its four clutter presets: pick one to paint it, or give the
/// preset any entry of WorldClutter (written to the game folder's WorldLayer.tbl).
fn clutter_palette(ui:&mut egui::Ui,state:&mut ParaWorldState,slots:&[[u32;4]],present:&[bool],
    cat:&clutter_native::Catalog,index:Option<&wildstar_formats::assets::AssetIndex>){
    let mut used:std::collections::BTreeMap<u32,usize>=Default::default();
    for (cell,ids) in slots.iter().enumerate() {
        if !present.get(cell).copied().unwrap_or(false) { continue; }
        for &id in ids { if id!=0 { *used.entry(id).or_default()+=1; } }
    }
    for (&layer,&cells) in &used {
        let Some(meta)=cat.layers.get(&layer) else { continue };
        let own=own_materials::is_own(&meta.color_map);
        let texture=short_file(&meta.color_map).trim_end_matches("_Color.tex").trim_end_matches(".tex").trim_end_matches("_albedo.png");
        egui::CollapsingHeader::new(egui::RichText::new(format!("{texture}  ({cells} chunks)")).strong())
            .id_salt(("clutter-texture",layer)).default_open(true).show(ui,|ui|{
            let ids=meta.clutter_ids;
            if own {
                if ui.button("Choose plants...").on_hover_text("Scenes of your Godot project that grow on this texture").clicked() {
                    state.plants_window.open(layer);
                }
            } else if ids.iter().any(|&c|c!=ids[0]) {
                // The usual case of "the clutter only sits in little patches": entry 0 is empty or another plant.
                let best=ids.iter().copied().filter(|c|cat.presets.get(c).is_some_and(|p|p.density>0.0))
                    .max_by(|a,b|cat.presets[a].density.total_cmp(&cat.presets[b].density));
                ui.colored_label(egui::Color32::from_rgb(150,90,0),
                    "The four entries differ: this texture grows its clutter only where an entry is painted, and the game picks the entries in an order of its own.");
                if let (Some(best),Some(index))=(best,index) {
                    if ui.button(format!("Make all four like  {}",clutter_title(cat,best)))
                        .on_hover_text("The whole texture gets this clutter, wherever it is visible. Writes WorldLayer.tbl in the game folder.")
                        .clicked() {
                        state.status=clutter_native::set_layer_clutter(index,layer,0,best,true).unwrap_or_else(|e|e);
                    }
                }
            }
            for preset in 0..4usize {
                let cid=meta.clutter_ids[preset];
                let label=match cat.presets.get(&cid) {
                    Some(p)=>format!("{}: {}  ({:.0})",preset,clutter_title(cat,cid),p.density),
                    None if cid==0=>format!("{preset}: none"),
                    None=>format!("{preset}: #{cid} (not in table)"),
                };
                let picked=state.clutter_layer_id==layer&&state.clutter_selector==preset as u8;
                ui.horizontal(|ui|{
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                        if !own { clutter_change_menu(ui,state,cat,index,layer,preset); }
                        let mut response=ui.add(egui::Button::selectable(picked,label).truncate());
                        if let Some(p)=cat.presets.get(&cid) {
                            let models:Vec<&str>=p.assets.iter().filter(|a|!a.path.is_empty()&&a.weight>0.0)
                                .map(|a|short_file(&a.path)).collect();
                            response=response.on_hover_text(format!(
                                "Density {:.0}\n{}\nClick to paint this preset.",p.density,models.join("\n")));
                        }
                        if response.clicked() {
                            state.clutter_layer_id=layer;
                            state.clutter_selector=preset as u8;
                            state.clutter_brush_enabled=true;
                            state.clutter_brush_action=0;
                        }
                    });
                });
            }
        });
    }
    if used.is_empty() {
        ui.small("This tile has no textures with clutter yet.");
    }
}

/// "Change": give one preset of a texture another entry of the WorldClutter table.
fn clutter_change_menu(ui:&mut egui::Ui,state:&mut ParaWorldState,cat:&clutter_native::Catalog,
    index:Option<&wildstar_formats::assets::AssetIndex>,layer:u32,preset:usize){
    ui.menu_button("Change",|ui|{
        ui.set_min_width(260.0);
        ui.small("Gives this preset another clutter. Every map that uses the texture changes with it.");
        ui.checkbox(&mut state.clutter_change_all,"Set all four presets of the texture")
            .on_hover_text("The game does not always draw preset 0 of a texture; with four equal entries it draws what you chose.");
        ui.add(egui::TextEdit::singleline(&mut state.clutter_search).hint_text("Search name or number"));
        let query=state.clutter_search.trim().to_lowercase();
        let mut entries:Vec<(String,u32,f32)>=cat.presets.iter()
            .filter(|(_,p)|p.assets.iter().any(|a|!a.path.is_empty()))
            .map(|(&id,p)|(p.name.to_lowercase(),id,p.density))
            .filter(|(name,id,_)|query.is_empty()||name.contains(&query)||id.to_string().contains(&query))
            .collect();
        entries.sort_by(|a,b|a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut chosen=None;
        egui::ScrollArea::vertical().max_height(300.0).show_rows(ui,ui.spacing().interact_size.y,
            entries.len()+usize::from(query.is_empty()),|ui,rows|{
            for row in rows {
                if query.is_empty()&&row==0 {
                    if ui.button("none").clicked(){chosen=Some(0u32);}
                    continue;
                }
                let (_,id,density)=&entries[row-usize::from(query.is_empty())];
                if ui.add(egui::Button::new(format!("{}  ({density:.0})",clutter_title(cat,*id))).truncate()).clicked() {
                    chosen=Some(*id);
                }
            }
        });
        if let Some(id)=chosen {
            state.status=match index {
                Some(index)=>clutter_native::set_layer_clutter(index,layer,preset,id,state.clutter_change_all).unwrap_or_else(|e|e),
                None=>"Choose ClientData first".into(),
            };
            ui.close();
        }
    });
}

fn dock_clutter(
    ui: &mut egui::Ui,
    state: &mut ParaWorldState,
    loaded: &LoadedArea,
    client: &client_data::ClientFiles,
    paint: &terrain_paint::TerrainPaint,
    clutter_paint: &mut clutter_paint::ClutterPaint,
    preview: &mut clutter::ClutterPreview,
) {
    let catalog = preview.ensure_catalog(&client.root_text, client.index.as_deref());
    let tile = loaded.tile.as_ref();
    // 1. What to paint.
    ui.label(egui::RichText::new("What to paint").strong());
    match (catalog.as_ref(), tile) {
        (Some(cat), Some(area)) => {
            ui.small("Click a preset, then paint in the 3D view. Numbers in brackets are the density.");
            let slots = tile_slots(paint, loaded);
            let present: Vec<bool> = area.cells.iter().map(Option::is_some).collect();
            clutter_palette(ui, state, &slots, &present, cat, client.index.as_deref());
        }
        (None, _) => {
            ui.colored_label(egui::Color32::DARK_RED,
                "Settings > ClientData: choose the game data first, so the clutter tables can be read.");
        }
        (_, None) => { ui.small("Open an AREA first."); }
    }
    ui.separator();

    // 2. The brush.
    ui.checkbox(&mut state.clutter_brush_enabled, "Clutter brush on");
    if state.clutter_brush_enabled {
        ui.horizontal(|ui| {
            for (value, label) in [(0u8, "Paint"), (1, "Remove"), (2, "Restore")] {
                ui.selectable_value(&mut state.clutter_brush_action, value, label);
            }
        }).response.on_hover_text("Paint: set the preset. Remove: no clutter there. Restore: take the removal back.");
        let target = match catalog.as_ref() {
            Some(cat) if state.clutter_layer_id != 0 => {
                let clutter = cat.layers.get(&state.clutter_layer_id)
                    .map(|l| l.clutter_ids[state.clutter_selector as usize & 3]).unwrap_or(0);
                let texture = cat.layers.get(&state.clutter_layer_id)
                    .map(|l| short_file(&l.color_map).trim_end_matches("_Color.tex").to_string())
                    .unwrap_or_default();
                format!("Brush: {} on {}", clutter_title(cat, clutter), texture)
            }
            _ => format!("Brush: slot {} preset {}", state.clutter_layer, state.clutter_selector),
        };
        ui.add(egui::Label::new(target).truncate());
        ui.add(egui::Slider::new(&mut state.brush_size, 0.1..=5.0).text("Radius"));
        ui.horizontal(|ui| {
            if ui.button("Undo").clicked() {
                state.status = if clutter_paint.undo() { "Clutter undone".into() } else { "Nothing to undo".into() };
            }
            if ui.button("Redo").clicked() {
                state.status = if clutter_paint.redo() { "Clutter redone".into() } else { "Nothing to redo".into() };
            }
            ui.label(if clutter_paint.dirty() { "unsaved" } else { "saved" });
        });
    }
    ui.separator();

    // 3. Details, closed until needed.
    if let (Some(area), Some(cat)) = (tile, catalog.as_ref()) {
        egui::CollapsingHeader::new("Details of one chunk").id_salt("clutter-cell").show(ui, |ui| {
            clutter_cell_details(ui, state, area, cat, paint);
        });
        egui::CollapsingHeader::new("All clutter in this tile").id_salt("clutter-tile").show(ui, |ui| {
            clutter_tile_list(ui, state, area, cat, paint);
        });
    }
    egui::CollapsingHeader::new("Preview and performance").id_salt("clutter-preview").show(ui, |ui| {
        clutter_preview_settings(ui, state, preview);
    });
}

/// The four textures of one chunk with their presets and how many samples use each.
fn clutter_cell_details(ui: &mut egui::Ui, state: &mut ParaWorldState, area: &area::RawArea,
    cat: &clutter_native::Catalog, paint: &terrain_paint::TerrainPaint) {
    state.selected_cell = state.selected_cell.min(255);
    let cell_idx = state.selected_cell;
    ui.horizontal(|ui| {
        ui.label("Chunk");
        ui.add(egui::DragValue::new(&mut state.selected_cell).range(0..=255));
    });
    let cell = area.cells.get(cell_idx).and_then(Option::as_ref);
    let slots = if paint.ready() {
        paint.slots.get(cell_idx).copied().unwrap_or([0; 4])
    } else {
        cell.and_then(|c| c.layers()).unwrap_or([0; 4])
    };
    let hist = cell.and_then(|c| c.clutter_selector_histogram());
    if let Some(zone) = cell.and_then(|c| c.zone_summary()) {
        ui.small(format!("No-clutter samples: {} of 4096 | road samples: {}",
            zone.suppress_clutter_samples, zone.road_samples));
    }
    for slot in 0..4 {
        let id = slots[slot];
        let Some(meta) = cat.layers.get(&id) else {
            ui.small(format!("Slot {slot}: {}", if id == 0 { "empty" } else { "texture not in the table" }));
            continue;
        };
        let counts = hist.map(|h| h[slot]).unwrap_or([0; 4]);
        ui.label(format!("Slot {slot}: {}", short_file(&meta.color_map).trim_end_matches("_Color.tex")));
        for preset in 0..4 {
            let cid = meta.clutter_ids[preset];
            let picked = state.clutter_layer_id == 0 && state.clutter_layer == slot
                && state.clutter_selector == preset as u8;
            let text = format!("{preset}: {} ({} samples)", clutter_title(cat, cid), counts[preset]);
            if ui.add(egui::Button::selectable(picked, text).truncate()).clicked() {
                state.clutter_layer_id = 0;
                state.clutter_layer = slot;
                state.clutter_selector = preset as u8;
                state.clutter_brush_enabled = true;
            }
        }
    }
}

/// Every clutter entry some texture of this tile points to.
fn clutter_tile_list(ui: &mut egui::Ui, state: &mut ParaWorldState, area: &area::RawArea,
    cat: &clutter_native::Catalog, paint: &terrain_paint::TerrainPaint) {
    let mut found: std::collections::BTreeMap<u32, usize> = Default::default();
    for (index, cell) in area.cells.iter().enumerate() {
        let ids = if paint.ready() { paint.slots.get(index).copied() }
            else { cell.as_ref().and_then(|c| c.layers()) };
        for id in ids.into_iter().flatten() {
            if let Some(meta) = cat.layers.get(&id) {
                for clutter in meta.clutter_ids.into_iter().filter(|&c| c != 0) {
                    *found.entry(clutter).or_default() += 1;
                }
            }
        }
    }
    for (id, cells) in found {
        let Some(p) = cat.presets.get(&id) else { continue };
        let models: Vec<&str> = p.assets.iter().filter(|a| !a.path.is_empty() && a.weight > 0.0)
            .map(|a| short_file(&a.path)).collect();
        let text = format!("{}  (density {:.0}, {} models)", clutter_title(cat, id), p.density, models.len());
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(first) = p.assets.iter().find(|a| !a.path.is_empty() && a.weight > 0.0)
                    && ui.small_button("Preview").clicked() {
                    state.pending_model_load = Some(first.path.clone());
                }
                ui.add(egui::Label::new(text).truncate()).on_hover_text(
                    format!("{} texture slots use it\n{}", cells, models.join("\n")));
            });
        });
    }
}

/// How the preview in the 3D view is made.
fn clutter_preview_settings(ui: &mut egui::Ui, state: &mut ParaWorldState, preview: &clutter::ClutterPreview) {
    ui.checkbox(&mut state.clutter_native_mode, "Placement from the game's tables");
    if !state.clutter_native_mode {
        ui.label("Manual test model");
        ui.add(egui::TextEdit::singleline(&mut state.clutter_model_path).hint_text("Art/..../GroundPlant.m3"));
    }
    ui.checkbox(&mut state.clutter_auto_refresh, "Update the preview after every edit");
    ui.label("Plants tried per chunk");
    ui.add(egui::Slider::new(&mut state.clutter_density, 0..=128));
    ui.label("Layer tint on plants (additive)");
    ui.add(egui::Slider::new(&mut state.clutter_tint_add, 0.0..=8.0));
    ui.label("Most plants");
    ui.add(egui::Slider::new(&mut state.clutter_instance_limit, 0..=8192));
    ui.label("Distance (m)");
    if ui.add(egui::Slider::new(&mut state.clutter_view_distance, 32.0..=1024.0)).changed()
        && state.clutter_preview_enabled {
        state.clutter_preview_request = state.clutter_preview_request.wrapping_add(1);
    }
    ui.label("Small parts vanish after (m)");
    if ui.add(egui::Slider::new(&mut state.clutter_lod_distance, 8.0..=512.0)).changed()
        && state.clutter_preview_enabled {
        state.clutter_preview_request = state.clutter_preview_request.wrapping_add(1);
    }
    if ui.checkbox(&mut state.clutter_wind_enabled, "Wind").changed() && state.clutter_preview_enabled {
        state.clutter_preview_request = state.clutter_preview_request.wrapping_add(1);
    }
    if state.clutter_wind_enabled {
        ui.add(egui::Slider::new(&mut state.clutter_wind_strength, 0.0..=1.2).text("Sway (m)"));
        ui.add(egui::Slider::new(&mut state.clutter_wind_speed, 0.0..=5.0).text("Speed"));
        ui.horizontal(|ui| {
            ui.label("Direction");
            ui.add(egui::DragValue::new(&mut state.clutter_wind_direction.x).speed(0.05).range(-1.0..=1.0));
            ui.add(egui::DragValue::new(&mut state.clutter_wind_direction.y).speed(0.05).range(-1.0..=1.0));
        });
    }
    ui.horizontal(|ui| {
        if ui.button("Rebuild").clicked() {
            state.clutter_preview_enabled = true;
            state.clutter_preview_request = state.clutter_preview_request.wrapping_add(1);
        }
        if ui.button("Clear").clicked() {
            state.clutter_preview_enabled = false;
            state.clutter_preview_request = state.clutter_preview_request.wrapping_add(1);
        }
    });
    ui.small(format!("{} plants, {} parts each", preview.instances, preview.parts_per_instance));
    if !preview.status.is_empty() {
        ui.add(egui::Label::new(egui::RichText::new(&preview.status).small()).truncate());
    }
}

fn dock_objects(
    ui: &mut egui::Ui,
    state: &mut ParaWorldState,
    props: &[area::AreaProp],
    client: &client_data::ClientFiles,
    orbit: &mut OrbitCamera,
    viewer: &mut prop_viewer::PropViewer,
    commands: &mut Commands,
    prop_edit_state: &mut prop_edit::PropEdit,
    thumbs: &mut thumbnails::Thumbnails,
    can_place: bool,
    own_map: &dyn Fn() -> bool,
) {
    ui.label(egui::RichText::new("Props & M3/I3 Model Viewer").strong().size(10.5));
    ui.separator();
    let report = viewer.preview.as_ref().and_then(|preview| {
        if godot_project::is_scene(&preview.path) { return Some(godot_project::report(&preview.path)); }
        client.index.as_deref().map(|index| {
            client.prop_models.report(index, &preview.path)
        })
    }).unwrap_or_default();
    let mut place = None;
    let mut scatter = None;
    let selected = prop_edit_state.selected.filter(|i| !prop_edit_state.is_removed(*i))
        .and_then(|i| props.iter().find(|p| p.index == i)).and_then(|p| p.model_path.as_deref())
        .map(kit_links::key);
    let can_place = can_place && (!viewer.shows_scenes() || own_map());
    viewer.show(ui, client.index.as_deref(), &report, commands, &mut state.pending_model_load,
        thumbs, can_place, prop_edit_state.placement.model.as_deref(), selected.as_deref(), &mut place,
        &mut scatter);
    // A whole collection strewn by the scatter brush.
    if let Some(mix) = scatter && let Some(first) = mix.iter().next().cloned() {
        prop_edit_state.start_placing(first);
        prop_edit_state.scatter.enabled = true;
        prop_edit_state.scatter.erase = false;
        prop_edit_state.scatter.mix = mix;
    }
    if let Some(model) = place {
        prop_edit_state.start_placing(model);
    }
    ui.separator();
    if !props.is_empty() {
        egui::CollapsingHeader::new(
            egui::RichText::new(format!("AREA Prop Placements ({})", props.len())).strong(),
        )
        .default_open(true)
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut state.search)
                    .hint_text("Filter AREA props by path or index...")
                    .desired_width(ui.available_width().max(80.0)),
            );
            let q = state.search.trim().to_ascii_lowercase();
            let filtered: Vec<&area::AreaProp> = props
                .iter()
                .filter(|p| !prop_edit_state.is_removed(p.index))
                .filter(|p| {
                    q.is_empty()
                        || p.index.to_string().contains(&q)
                        || p.model_path
                            .as_deref()
                            .is_some_and(|m| m.to_ascii_lowercase().contains(&q))
                })
                .collect();
            ui.small(format!("Matching: {} / {} props", filtered.len(), props.len()));
            egui::ScrollArea::vertical()
                .id_salt("area-props-list-scroll")
                .max_height(220.0)
                .show(ui, |ui| {
                    for prop in filtered.iter().take(96) {
                        let short_name = prop
                            .model_path
                            .as_deref()
                            .map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p))
                            .unwrap_or("<unresolved name>");
                        ui.collapsing(format!("#{}: {short_name}", prop.index), |ui| {
                            if let Some(full) = prop.model_path.as_deref() {
                                ui.monospace(full);
                            }
                            ui.monospace(format!("XYZ: {:.1}, {:.1}, {:.1}", prop.position_xyz[0], prop.position_xyz[1], prop.position_xyz[2]));
                            ui.monospace(format!("Rotation: {:?}", prop.rotation_xyzw));
                            ui.monospace(format!("Scale: {:.4} | Tint: 0x{:08X}", prop.scale, prop.tint));
                            ui.horizontal(|ui| {
                                if ui.small_button("Select").clicked() {
                                    prop_edit_state.request = Some(prop_edit::Request::Select(prop.index));
                                }
                                if ui.small_button("Focus Camera").on_hover_text("Teleport 3D camera to this prop in the world").clicked() {
                                    let pos = Vec3::from_array(prop.position_xyz);
                                    orbit.focus = pos;
                                    if orbit.is_first_person {
                                        orbit.eye = pos + Vec3::new(0.0, 12.0, 28.0);
                                        orbit.pitch = -0.35;
                                        orbit.yaw = 0.0;
                                    } else {
                                        orbit.distance = 35.0;
                                        orbit.eye = pos + Vec3::new(0.0, 15.0, 35.0);
                                    }
                                }
                                if let Some(path) = prop.model_path.as_deref() {
                                    if ui.small_button("Show picture").clicked() {
                                        state.pending_model_load = Some(path.to_owned());
                                    }
                                }
                            });
                            if let (Some(index), Some(path)) = (client.index.as_deref(), prop.model_path.as_deref()) {
                                for line in client.prop_models.report(index, path) {
                                    ui.monospace(line);
                                }
                            }
                        });
                    }
                    if filtered.len() > 96 {
                        ui.label(format!("Showing first 96 of {} matching placements", filtered.len()));
                    }
                });
        });
        }
}

/// Diagnostic and artistic render controls; does not mutate native AREA blocks.
fn dock_terrain_render(
    ui:&mut egui::Ui,
    state:&mut ParaWorldState,
    loaded:&LoadedArea,
    streaming:&streaming::WorldStreaming,
){
    ui.label(egui::RichText::new("Terrain Render Options").strong().size(10.5));
    if state.terrain_view!=5 && loaded.terrain_splat {
        if ui.button("Activate Textured Terrain").clicked(){state.terrain_view=5;}
    }
    if !loaded.terrain_splat && streaming.active_map.is_none(){
        ui.colored_label(egui::Color32::DARK_RED,
            "Load a standalone AREA with decoded WorldLayer textures first.");
    }
    ui.separator();
    ui.label(egui::RichText::new("Macro Color Source (standalone AREA)").strong());
    let options=["Auto (Bit 3, fallback 13)","Bit 3 RGB565 only","Bit 13 BC2/DXT3 only"];
    ui.horizontal_wrapped(|ui|{
        for (id,label) in options.iter().enumerate(){
            ui.radio_value(&mut state.tint.color_source,id as u32,*label);
        }
    });
    if streaming.active_map.is_some(){
        ui.label("Source selection currently affects standalone AREA tiles only.");
    }
    if let Some(area)=loaded.tile.as_ref(){
        let (mut bit3,mut bit13,mut both)=(0usize,0usize,0usize);
        for cell in area.cells.iter().flatten(){
            let b3=cell.block(3).is_some();
            let b13=cell.block(13).is_some();
            if b3{bit3+=1;}
            if b13{bit13+=1;}
            if b3&&b13{both+=1;}
        }
        ui.label(format!("Bit 3: {bit3} cells | Bit 13: {bit13} cells | Both: {both}"));
        ui.label("Missing color source = neutral color, not an invented blend.");
        ui.collapsing("Bit 19/20 Weight Research (read-only)",|ui|{
            use area::weight_research::CorrectionHypothesis;
            let pairs=area.cells.iter().flatten()
                .filter(|c|c.block(19).is_some() && c.block(20).is_some()).count();
            ui.label(format!("19/20 BC1 pairs: {pairs} cells"));
            ui.label("Full 65x65 scan, 4 hypotheses: direct/half correction, with/without BC1 coverage.");
            ui.label("Includes BC1 three-color/transparent endpoint mode. Never writes native data.");
            if ui.button("Analyze full AREA (read-only)").clicked(){
                state.weight_research_report=Some(
                    area::weight_research::AreaWeightResearch::inspect(area)
                );
                state.status="Bit 19/20 research finished (no AREA data modified)".into();
            }
            if let Some(report)=state.weight_research_report.as_ref(){
                ui.separator();
                ui.label(format!(
                    "19/20: {} cells | With Bit29: {} | Compared: {} samples",
                    report.present_pairs,report.paired_with_bit29,report.compared_samples
                ));
                if let Some(best)=report.best_model{
                    ui.label(format!("Lowest aggregate MAE: {} (HYPOTHESIS only)",best.label()));
                }else if report.compared_samples>0 {
                    ui.label("Models tied within tolerance: no unique best fit.");
                }else{
                    ui.label("No comparable Bit29/19+20 samples in this AREA.");
                }
                egui::Grid::new("paraworld_19_20_research")
                    .striped(true).show(ui,|ui|{
                        ui.strong("Model");
                        ui.strong("MAE");
                        ui.strong("Max");
                        ui.strong("Within 10/255");
                        ui.end_row();
                        for model in CorrectionHypothesis::ALL{
                            let m=report.aggregate[model.index()];
                            ui.label(model.label());
                            ui.label(if m.sample_count>0{format!("{:.5}",m.mean_abs_error)}
                                else{"n/a".into()});
                            ui.label(if m.sample_count>0{format!("{:.5}",m.max_abs_error)}
                                else{"n/a".into()});
                            ui.label(if m.sample_count>0{
                                format!("{:.1}%",m.within_10_of_255 as f64*100.0
                                    /m.sample_count as f64)
                            }else{"n/a".into()});
                            ui.end_row();
                        }
                    });
                if let Some(cell)=report.cells.iter()
                    .find(|c|c.index==state.selected_cell.min(255)){
                    ui.separator();
                    ui.label(format!("Selected cell {}: {} compared samples",
                        cell.index,cell.compared_samples));
                    ui.label(format!(
                        "3-color BC1 blocks base/correction: {}/{} | transparent samples: {}",
                        cell.pair19_base_3color_blocks,
                        cell.pair19_corr_3color_blocks,
                        cell.pair19_base_transparent_samples
                    ));
                    if let Some(best)=cell.best_model{
                        ui.label(format!("Selected cell best-fit: {}",best.label()));
                    }
                }
                if ui.button("Export research CSV...").clicked(){
                    let csv=report.csv();
                    let target=rfd::FileDialog::new()
                        .add_filter("CSV", &["csv"])
                        .set_file_name("ParaWorld_Bit19_20_Research.csv")
                        .save_file();
                    if let Some(path)=target{
                        state.status=if path.extension().and_then(|s|s.to_str())
                            .is_some_and(|s|s.eq_ignore_ascii_case("csv")){
                            match std::fs::OpenOptions::new().write(true)
                                .create_new(true).open(&path){
                                Ok(mut file)=>{
                                    use std::io::Write;
                                    match file.write_all(csv.as_bytes())
                                        .and_then(|_|file.sync_all()){
                                        Ok(())=>format!("Research CSV exported: {}",path.display()),
                                        Err(e)=>{
                                            drop(file);
                                            let _=std::fs::remove_file(&path);
                                            format!("Research CSV write failed: {e}")
                                        }
                                    }
                                },
                                Err(e)=>format!("CSV Save As blocked (no overwrite): {e}"),
                            }
                        }else{"Research CSV requires .csv extension".into()};
                    }
                }
            }
            ui.colored_label(egui::Color32::DARK_RED,
                "No native Bit19/20 writer. Closest fit is not shader proof.");
        });
    }
    ui.separator();
    ui.label(egui::RichText::new("Macro Tint").strong());
    ui.add(egui::Slider::new(&mut state.tint.strength,0.0..=1.0).text("Tint Strength"));
    ui.checkbox(&mut state.tint.gamma_space,"Multiply tint in gamma space");
    ui.separator();
    ui.label(egui::RichText::new("WorldLayer Textures").strong());
    ui.add(egui::Slider::new(&mut state.tint.tiling_scale,0.25..=8.0)
        .logarithmic(true).text("Texture Repeats"));
    ui.checkbox(&mut state.tint.show_normals,"Use normal maps");
    if state.tint.show_normals {
        ui.add(egui::Slider::new(&mut state.tint.normal_strength,0.0..=2.0)
            .text("Normal Strength"));
    }
    ui.separator();
    ui.label(egui::RichText::new("WildStar Post-Processing").strong());
    ui.checkbox(&mut state.sky_hdr_bloom, "HDR & Bloom (BrightPassPS + GaussianBlurPS)");
    ui.checkbox(&mut state.sky_color_grading, "Color Correction & 3D LUT (WorldPS)");
    ui.checkbox(&mut state.sky_light_shafts, "Light Shafts / God Rays (scatterPS)");
    ui.checkbox(&mut state.atmospheric_cards, "Light Ray Cards (Art\\Light\\Atmospherics)");
    ui.checkbox(&mut state.animate_props, "Animate M3 Props (idle clip)");
    ui.checkbox(&mut state.sky_fxaa, "WildStar FXAA (FxaaPS)");
    ui.checkbox(&mut state.native_fog_preview, "Native Depth & Sky Fog (FogPS / fogSkyPS)");
    ui.separator();
    ui.label(egui::RichText::new("Render / Debug View").strong());
    for (id,label) in [
        "Lit WorldLayer + PBR",
        "Unlit WorldLayer albedo",
        "Weightmap RGB (slots 0-2)",
        "Selected layer weight (grayscale)",
        "Macro-color RGB",
        "Bit 13 BC2 alpha (raw)",
        "Surface normals (world space)",
        "Clay (light: Terrain > View aids)",
    ].iter().enumerate(){
        ui.radio_value(&mut state.tint.debug_mode,id as u32,*label);
    }
    if state.tint.debug_mode==3 {
        ui.horizontal_wrapped(|ui|{
            for slot in 0..4{
                ui.radio_value(&mut state.tint.debug_slot,slot,format!("Slot {slot}"));
            }
        });
    }
    if state.tint.debug_mode==5 {
        ui.colored_label(egui::Color32::DARK_RED,
            "BC2 alpha is diagnostic only; its original terrain meaning is unresolved.");
    }
    ui.separator();
    if ui.button("Reset Render Options").clicked(){
        state.tint=terrain_splat::TintSettings::default();
    }
    ui.label("Preview-only settings: AREA files, layer IDs and texture weights are not changed.");
}

fn render_zone_radar(
    ui: &mut egui::Ui,
    map: &MapDiscovery,
    streaming: &streaming::WorldStreaming,
    orbit: &mut OrbitCamera,
) {
    let span_x = (map.max_x as i32 - map.min_x as i32 + 1).max(1) as f32;
    let span_z = (map.max_z as i32 - map.min_z as i32 + 1).max(1) as f32;

    let available_w = (ui.available_width() - 8.0).clamp(100.0, 220.0);
    let tile_size = (available_w / span_x.max(span_z)).clamp(2.0, 18.0);
    let radar_w = span_x * tile_size;
    let radar_h = span_z * tile_size;

    let (rect, response) = ui.allocate_exact_size(egui::vec2(radar_w, radar_h), egui::Sense::click());
    ui.painter().rect_filled(rect, 2.0, egui::Color32::from_rgb(25, 25, 30));

    // Teleport on click
    if response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let rel_x = ((pos.x - rect.left()) / tile_size).floor() as i32;
            let rel_z = ((pos.y - rect.top()) / tile_size).floor() as i32;
            let target_x = (map.min_x as i32 + rel_x).clamp(0, 255) as u8;
            let target_z = (map.min_z as i32 + rel_z).clamp(0, 255) as u8;
            let target_coords = ZoneTileCoords::new(target_z, target_x);
            if map.tiles.contains_key(&target_coords) {
                let center = target_coords.world_center();
                orbit.eye.x = center[0];
                orbit.eye.z = center[2];
                orbit.focus = Vec3::new(center[0], orbit.eye.y, center[2]);
            }
        }
    }

    // Draw tiles
    for (&coords, _) in &map.tiles {
        let tx = (coords.x as i32 - map.min_x as i32) as f32 * tile_size;
        let tz = (coords.z as i32 - map.min_z as i32) as f32 * tile_size;
        let tile_rect = egui::Rect::from_min_size(
            rect.min + egui::vec2(tx, tz),
            egui::vec2((tile_size - 0.5).max(1.0), (tile_size - 0.5).max(1.0)),
        );

        let color = if streaming.loaded_tiles.contains_key(&coords) {
            egui::Color32::from_rgb(50, 200, 120)
        } else if streaming.in_flight.contains(&coords) {
            egui::Color32::from_rgb(230, 160, 40)
        } else {
            egui::Color32::from_rgb(60, 60, 75)
        };

        ui.painter().rect_filled(tile_rect, 0.5, color);
    }

    // Draw camera position and heading
    if let Some(cam) = streaming.camera_tile {
        if cam.x >= map.min_x && cam.x <= map.max_x && cam.z >= map.min_z && cam.z <= map.max_z {
            let cx = (cam.x as i32 - map.min_x as i32) as f32 * tile_size + tile_size * 0.5;
            let cz = (cam.z as i32 - map.min_z as i32) as f32 * tile_size + tile_size * 0.5;
            let center_pt = rect.min + egui::vec2(cx, cz);
            ui.painter().circle_filled(
                center_pt,
                (tile_size * 0.7).clamp(2.5, 6.0),
                egui::Color32::from_rgb(255, 230, 50),
            );

            // Draw look direction heading pointer
            let dir_x = -orbit.yaw.sin();
            let dir_z = -orbit.yaw.cos();
            let pointer_len = (tile_size * 1.3).clamp(5.0, 15.0);
            ui.painter().line_segment(
                [center_pt, center_pt + egui::vec2(dir_x * pointer_len, dir_z * pointer_len)],
                egui::Stroke::new(1.5, egui::Color32::from_rgb(255, 255, 100)),
            );
        }
    }
}

fn zone_browser_dialog(
    ctx: &egui::Context,
    state: &mut ParaWorldState,
    streaming: &mut streaming::WorldStreaming,
    client: &client_data::ClientFiles,
) {
    if !state.open_zone_dialog {
        return;
    }
    if !client.ready() {
        state.open_zone_dialog = false;
        state.status = "Maps need the client files: choose your WildStar folder in File > Settings".to_string();
        return;
    }

    if streaming.available_maps.is_empty() {
        streaming.refresh_available_maps(client);
    }

    let mut open = true;
    egui::Window::new("Open map")
        .collapsible(false)
        .resizable(true)
        .default_size(egui::vec2(440.0, 520.0))
        .open(&mut open)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Search:");
                ui.add(egui::TextEdit::singleline(&mut streaming.map_search).desired_width(220.0));
                if ui.small_button("Clear").clicked() {
                    streaming.map_search.clear();
                }
                if ui.small_button("Refresh").clicked() {
                    streaming.refresh_available_maps(client);
                }
            });
            ui.separator();

            let query = streaming.map_search.trim().to_ascii_lowercase();
            let matches: Vec<String> = streaming
                .available_maps
                .iter()
                .filter(|m| query.is_empty() || m.to_ascii_lowercase().contains(&query))
                .cloned()
                .collect();

            ui.label(egui::RichText::new(format!("Maps: {} (showing {})", streaming.available_maps.len(), matches.len())).size(9.).color(EDGE));
            ui.separator();

            egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                for map_name in matches {
                    ui.horizontal(|ui| {
                        if ui.button(egui::RichText::new(&map_name).strong()).clicked() {
                            state.file.ask(file_menu::Leave::Open(file_menu::Place::Zone(map_name.clone())));
                            state.open_zone_dialog = false;
                        }
                    });
                }
            });

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Close").clicked() {
                    state.open_zone_dialog = false;
                }
            });
        });

    if !open {
        state.open_zone_dialog = false;
    }
}
