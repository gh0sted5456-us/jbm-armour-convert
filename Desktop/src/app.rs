use crate::animation::{
    AnimationClip, BONE_COUNT, BONE_NAMES, BONE_PARENT, SkinWeights, apply_skin_to_mesh,
    compute_auto_skin, load_animation_archive, load_archived_animations_dir, load_glb_animations,
    save_animation_archive,
};
use crate::armor_set::{ArmorSet, BodyAnchor, detect_set_name};
use crate::bvh::RayHit;
use crate::cage::BodyCage;
use crate::cmd_console::{self, StudioCommand};
use crate::conversion::{self, Input};
use crate::io_fbx;
use crate::io_glb;
use crate::jbm_config::{ArmorSlot, COMMON_COLOR_PARAMS};
use crate::jbm_morphs::{self, VanillaArmorEntry};
use crate::math::Vec3;
use crate::mcp_bridge::{self, DEFAULT_MCP_PORT, LiveBridgeRequest, LiveMcpBridge};
use crate::mesh::{ArmorWorkspace, Mesh3D, SculptMode, brush_falloff, parse_jbm3};
use crate::project::{ProjectCaptureState, StudioProject};
use crate::renderer::{
    Camera, LightPreset, RenderMeshInput, StudioGpuState, StudioLighting, ViewportCallback,
    build_render_input, render_offscreen_png_with_device,
};
use crate::runtime;
use crate::scripting::{self, FitScript};
use crate::smart_fit::{self, FitDiagnostics, FitStyle};
use crate::updater::{self, AppUpdateInfo, MorphSyncResult, RsdwSyncResult, StudioConfig};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Sense, Stroke};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Instant;

const AQUA: Color32 = Color32::from_rgb(104, 224, 212);
const PRIMARY_FILL: Color32 = Color32::from_rgb(28, 108, 114);
const GOLD: Color32 = Color32::from_rgb(242, 206, 140);
const INK: Color32 = Color32::from_rgb(11, 21, 33);
const PANEL: Color32 = Color32::from_rgb(17, 32, 48);
const CARD: Color32 = Color32::from_rgb(22, 41, 61);
const MUTED: Color32 = Color32::from_rgb(154, 180, 200);
const ERR_COL: Color32 = Color32::from_rgb(255, 178, 152);

const HIGHLIGHT_PRESETS: &[(&str, [f32; 3])] = &[
    ("Aqua", [0.24, 0.88, 0.82]),
    ("Gold", [0.96, 0.74, 0.26]),
    ("Coral", [0.95, 0.42, 0.44]),
    ("Violet", [0.64, 0.46, 0.96]),
    ("Emerald", [0.36, 0.88, 0.48]),
    ("Sky", [0.36, 0.68, 0.98]),
];

const FEATURED_MORPHS: &[&str] = &[
    "JBM_F_BreastVolume", "JBM_F_BreastProjection", "JBM_F_BreastWidth", "JBM_F_BreastLift", "JBM_F_BreastFullness",
    "JBM_S_FlatChestLeft", "JBM_S_FlatChestRight", "JBM_S_FemaleGroin", "GB_Bulge",
    "JBM_S_MaleBreastsLeft", "JBM_S_MaleBreastsRight", "JBM_S_MaleFlatGroin",
    "JBM_F_HipWidth", "JBM_F_GluteGains", "JBM_F_GluteRoundness", "JBM_F_QuadGains", "JBM_F_CalfGains",
    "JBM_F_ChestDay", "JBM_F_VTaper", "JBM_F_BodyFat", "JBM_F_BodyLean", "JBM_F_MuscleGain",
    "GB_ChestDay", "GB_VTaper", "GB_HipWidth", "GB_GluteGains", "GB_QuadGains", "GB_Biceps", "GB_BodyFat", "GB_MuscleGain",
    "JBBB_WaistWidth", "JBBB_WaistDepth", "JBBB_ShoulderSpan", "JBBB_RibcageWidth", "JBBB_RibcageDepth",
    "JBBB_BellyProjection", "JBBB_UpperBackThickness", "JBBB_ButtFullness", "JBBB_Triceps",
];

#[derive(Copy, Clone, PartialEq, Eq)]
enum WorkspaceTab {
    Studio3D,
    ModConverter,
    SetupUpdates,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum InspectorTab {
    TransformCut,
    Sculpt,
    Morphs,
    ShadersJbm,
    Export,
    ScriptMcp,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum BodyMode {
    VanillaFemale,
    JbmFemale,
    VanillaMale,
}

impl BodyMode {
    fn sex(self) -> char {
        if self == Self::VanillaMale { 'M' } else { 'F' }
    }
    fn is_jbm_f(self) -> bool {
        self == Self::JbmFemale
    }
}

enum BgMsg {
    BodiesLoaded(Result<(Vec<Mesh3D>, Vec<Mesh3D>, Vec<String>, Vec<String>), String>),
    ArmorMeshLoaded(Result<(Mesh3D, String, char, ArmorSlot, String, Vec<(usize, String)>), String>),
    ModInspected(Result<Input, String>),
    ConvertProgress(u8, String),
    ConvertDone(Result<(PathBuf, Value), String>),
    AppUpdateChecked(Result<AppUpdateInfo, String>),
    AppUpdateApplied(Result<String, String>),
    MorphsSynced(Result<MorphSyncResult, String>),
    RsdwSynced(Result<RsdwSyncResult, String>),
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum GizmoAxis {
    None,
    X,
    Y,
    Z,
    Free,
}

struct GrabState {
    verts: Vec<(u32, f32)>,
    mirror_verts: Vec<(u32, f32)>,
    right: Vec3,
    up: Vec3,
    px_scale: f32,
}

pub struct StudioApp {
    root: PathBuf,
    tx: mpsc::Sender<BgMsg>,
    rx: mpsc::Receiver<BgMsg>,

    tab: WorkspaceTab,
    inspector: InspectorTab,
    body_mode: BodyMode,
    camera: Camera,

    // Real cooked Dragonwilds bodies & heads (never bundled in EXE; loaded at runtime)
    bodies_loading: bool,
    female_body: Option<Mesh3D>,
    female_head: Option<Mesh3D>,
    male_body: Option<Mesh3D>,
    male_head: Option<Mesh3D>,
    female_morph_names: Vec<String>,
    male_morph_names: Vec<String>,

    // Active 3D multi-component Armor Set (dropped Meshy GLB/FBX + Mod ZIP pieces)
    armor_set: ArmorSet,
    saved_mod_workspaces: HashMap<String, ArmorWorkspace>,
    armor_loading: bool,
    decimate_target_tris: usize,

    // Display, studio lights & animation playback controls
    lighting: StudioLighting,
    show_light_panel: bool,
    show_display_panel: bool,
    show_highlight_panel: bool,
    show_highlight: bool,
    highlight_strength: f32,
    show_stretch_map: bool,
    show_body: bool,
    show_head: bool,
    show_armor: bool,
    show_outline: bool,
    show_skeleton: bool,
    textured: bool,
    wireframe: bool,
    clip_tint: bool,
    sliders: HashMap<String, f32>,
    slider_search: String,
    camera_preset_label: &'static str,
    // Zero-allocation per-frame GPU render snapshot cache keyed by mesh key
    render_cache: HashMap<String, (u64, bool, bool, bool, bool, [u32; 4], bool, Arc<RenderMeshInput>)>,

    // Animation & Pose preview state
    animations: Vec<AnimationClip>,
    active_anim_idx: usize,
    anim_playing: bool,
    anim_time: f32,
    anim_speed: f32,
    last_frame_instant: Instant,
    skin_cache: HashMap<String, SkinWeights>,

    edit_target: String,
    sculpt_mode: SculptMode,
    brush_radius: f32,
    brush_strength: f32,
    symmetry_x: bool,
    skin_stop_clamp: bool,
    smart_select_normal: bool,
    smart_select_material: bool,
    sel_feather_cm: f32,
    uniform_scale: bool,
    hover_hit: Option<RayHit>,
    grab_state: Option<GrabState>,
    sculpt_stroke_active: bool,
    gizmo_hover: GizmoAxis,
    gizmo_dragging: GizmoAxis,
    gizmo_dragging_orbit: bool,
    move_whole_set: bool,
    magnet_snap: bool,
    hover_armor_idx: Option<usize>,

    // Interactive 3D Body-Zone Control Cage (L) & Live Offscreen wgpu Handles for Visual MCP
    active_cage: Option<BodyCage>,
    cage_active_ring: usize,
    cage_dragging: Option<(usize, usize)>,
    wgpu_device: Option<wgpu::Device>,
    wgpu_queue: Option<wgpu::Queue>,

    // Full Lossless Project Save (.jbmproj) & Interactive Studio Cmd> Command Line
    current_project_path: Option<PathBuf>,
    show_cmd_bar: bool,
    cmd_input: String,
    cmd_history: Vec<String>,
    cmd_hist_idx: Option<usize>,
    cmd_last_output: String,
    cmd_last_err: bool,
    cmd_focus_next: bool,

    // Advanced Form Shape (body-hugging conform) + ARAP Anti-Warp + Fit Scorecard
    fit_style: FitStyle,
    arap_rigidity: f32,
    arap_iters: usize,
    last_diagnostics: Option<FitDiagnostics>,
    form_clearance_cm: f32,
    form_strength: f32,
    form_max_pull_cm: f32,
    form_preserve_details: f32,

    // Embedded Scripting Engine & Live MCP Bridge (127.0.0.1:47832)
    mcp_bridge: Option<LiveMcpBridge>,
    mcp_tx: mpsc::Sender<LiveBridgeRequest>,
    mcp_rx: mpsc::Receiver<LiveBridgeRequest>,
    mcp_port: u16,
    mcp_log: Vec<String>,
    builtin_scripts: Vec<FitScript>,
    selected_script_idx: usize,
    script_editor_text: String,

    // Plane cut tool
    plane_cut_preview: bool,
    plane_cut_axis: usize,
    plane_cut_pos: f32,
    plane_cut_abs_x: bool,

    // Mod ZIP converter state
    mod_input: Option<Input>,
    mod_rows: Vec<Value>,
    chosen_ids: HashSet<String>,
    rigid_keys: HashSet<String>,
    hide_hair_keys: HashSet<String>,
    mod_search: String,
    mod_filter: String,
    source_url: String,
    busy: bool,
    progress_pct: u8,
    progress_label: String,
    output_zip: Option<PathBuf>,
    comparisons: Vec<Value>,
    show_details_id: Option<String>,
    detail_sex: &'static str,
    show_licenses: bool,
    show_trios: bool,
    status_msg: String,
    status_err: bool,
    new_slot_name: String,
    assign_slot_idx: usize,
    export_sidecar_textures: bool,
    slider_sweep_results: Vec<crate::mesh::SliderSweepEntry>,
    active_dye_palette: usize,
    mod_group_view: bool,

    // Installer, AppData & GitHub Update state
    config: StudioConfig,
    update_checking: bool,
    morphs_syncing: bool,
    rsdw_syncing: bool,
    app_update_info: Option<AppUpdateInfo>,
    install_desktop_shortcut: bool,
    vanilla_catalog: Vec<VanillaArmorEntry>,
    vanilla_search: String,
}

impl StudioApp {
    pub fn new(cc: &eframe::CreationContext<'_>, root: PathBuf, queued: Vec<PathBuf>) -> Self {
        apply_dragonwilds_theme(&cc.egui_ctx);
        let mut wgpu_device = None;
        let mut wgpu_queue = None;
        if let Some(wgpu_state) = cc.wgpu_render_state.as_ref() {
            let gpu = StudioGpuState::new(&wgpu_state.device, &wgpu_state.queue, wgpu_state.target_format);
            wgpu_state.renderer.write().callback_resources.insert(gpu);
            wgpu_device = Some(wgpu_state.device.clone());
            wgpu_queue = Some(wgpu_state.queue.clone());
        }
        let config = updater::load_config();
        let vanilla_catalog = jbm_morphs::load_vanilla_armor_catalog(&updater::jbm_data_dir(), &root);
        let initial_tab = if !config.setup_complete && !updater::bodies_cache_dir().join("female.jbm3").is_file() {
            WorkspaceTab::SetupUpdates
        } else {
            WorkspaceTab::ModConverter
        };
        let mut animations = AnimationClip::built_ins();
        animations.extend(load_archived_animations_dir(&updater::animations_dir()));
        let (tx, rx) = mpsc::channel();
        let (mcp_tx, mcp_rx) = mpsc::channel();
        let builtin_scripts = scripting::builtin_scripts();
        let script_editor_text = builtin_scripts
            .first()
            .and_then(|s| serde_json::to_string_pretty(s).ok())
            .unwrap_or_default();
        let mut app = Self {
            root,
            tx,
            rx,
            tab: initial_tab,
            inspector: InspectorTab::TransformCut,
            body_mode: BodyMode::JbmFemale,
            camera: Camera::default(),
            bodies_loading: false,
            female_body: None,
            female_head: None,
            male_body: None,
            male_head: None,
            female_morph_names: Vec::new(),
            male_morph_names: Vec::new(),
            armor_set: ArmorSet::default(),
            saved_mod_workspaces: HashMap::new(),
            armor_loading: false,
            decimate_target_tris: 12_000,
            lighting: StudioLighting::default(),
            show_light_panel: false,
            show_display_panel: false,
            show_highlight_panel: false,
            show_highlight: false,
            highlight_strength: 0.78,
            show_stretch_map: false,
            show_body: true,
            show_head: true,
            show_armor: true,
            show_outline: true,
            show_skeleton: false,
            textured: true,
            wireframe: false,
            clip_tint: false,
            sliders: HashMap::new(),
            slider_search: String::new(),
            camera_preset_label: "Full",
            render_cache: HashMap::new(),
            animations,
            active_anim_idx: 0,
            anim_playing: false,
            anim_time: 0.0,
            anim_speed: 1.0,
            last_frame_instant: Instant::now(),
            skin_cache: HashMap::new(),
            edit_target: "neutral".into(),
            sculpt_mode: SculptMode::Orbit,
            brush_radius: 8.0,
            brush_strength: 0.35,
            symmetry_x: true,
            skin_stop_clamp: true,
            smart_select_normal: true,
            smart_select_material: false,
            sel_feather_cm: 5.0,
            uniform_scale: true,
            hover_hit: None,
            grab_state: None,
            sculpt_stroke_active: false,
            gizmo_hover: GizmoAxis::None,
            gizmo_dragging: GizmoAxis::None,
            gizmo_dragging_orbit: false,
            move_whole_set: false,
            magnet_snap: false,
            hover_armor_idx: None,
            active_cage: None,
            cage_active_ring: 0,
            cage_dragging: None,
            wgpu_device,
            wgpu_queue,
            current_project_path: None,
            show_cmd_bar: true,
            cmd_input: String::new(),
            cmd_history: Vec::new(),
            cmd_hist_idx: None,
            cmd_last_output: String::new(),
            cmd_last_err: false,
            cmd_focus_next: false,
            fit_style: FitStyle::Balanced,
            arap_rigidity: 0.68,
            arap_iters: 4,
            last_diagnostics: None,
            form_clearance_cm: 0.55,
            form_strength: 0.85,
            form_max_pull_cm: 14.0,
            form_preserve_details: 0.88,
            mcp_bridge: None,
            mcp_tx,
            mcp_rx,
            mcp_port: DEFAULT_MCP_PORT,
            mcp_log: Vec::new(),
            builtin_scripts,
            selected_script_idx: 0,
            script_editor_text,
            plane_cut_preview: false,
            plane_cut_axis: 2,
            plane_cut_pos: 100.0,
            plane_cut_abs_x: false,
            mod_input: None,
            mod_rows: Vec::new(),
            chosen_ids: HashSet::new(),
            rigid_keys: HashSet::new(),
            hide_hair_keys: HashSet::new(),
            mod_search: String::new(),
            mod_filter: "All".into(),
            source_url: String::new(),
            busy: false,
            progress_pct: 0,
            progress_label: String::new(),
            output_zip: None,
            comparisons: Vec::new(),
            show_details_id: None,
            detail_sex: "Female",
            show_licenses: false,
            show_trios: false,
            status_msg: "Drop a Pak Trio (.pak/.utoc/.ucas), Mod .ZIP, or 3D Mesh (.glb/.fbx) anywhere onto the window.".into(),
            status_err: false,
            new_slot_name: "MI_Armor_Trim".into(),
            assign_slot_idx: 0,
            export_sidecar_textures: true,
            slider_sweep_results: Vec::new(),
            active_dye_palette: 0,
            mod_group_view: true,
            config,
            update_checking: false,
            morphs_syncing: false,
            rsdw_syncing: false,
            app_update_info: None,
            install_desktop_shortcut: true,
            vanilla_catalog,
            vanilla_search: String::new(),
        };
        app.start_load_bodies(false);
        if app.config.auto_check_updates {
            app.start_check_app_update();
        }
        if app.config.installed_rsdw_version.is_none() && !app.config.rsdw_repo.is_empty() {
            app.start_sync_rsdw_archive();
        }
        for p in queued {
            app.handle_dropped_path(p);
        }
        app
    }

    fn set_status(&mut self, msg: impl Into<String>, err: bool) {
        self.status_msg = msg.into();
        self.status_err = err;
    }

    fn start_load_bodies(&mut self, force_refresh: bool) {
        if self.bodies_loading || (!force_refresh && self.female_body.is_some()) {
            return;
        }
        self.bodies_loading = true;
        self.set_status("Loading Dragonwilds Male, Female & JBM Female bodies into AppData Local…", false);
        let root = self.root.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = (|| -> Result<(Vec<Mesh3D>, Vec<Mesh3D>, Vec<String>, Vec<String>), String> {
                let (bodies_dir, meta) = conversion::preview_bodies(&root, force_refresh)?;
                let f_bytes = fs::read(bodies_dir.join("female.jbm3")).map_err(|e| format!("Read female.jbm3: {e}"))?;
                let m_bytes = fs::read(bodies_dir.join("male.jbm3")).map_err(|e| format!("Read male.jbm3: {e}"))?;
                let mut f_meshes = parse_jbm3(&f_bytes)?;
                let mut m_meshes = parse_jbm3(&m_bytes)?;
                let mut fm: Vec<String> = meta["femaleMorphs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
                let mut mm: Vec<String> = meta["maleMorphs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
                // Overlay any newer GitHub-synced NPZ morphs from AppData/jbm-data/ cleanly!
                let jbm_dir = updater::jbm_data_dir();
                if jbm_dir.join("morphs-manifest.json").is_file() {
                    if let (Some(fb), Ok(fpack)) = (f_meshes.get_mut(0), jbm_morphs::load_npz_pack(&jbm_dir.join("Female.npz"))) {
                        fm = jbm_morphs::apply_npz_to_body_mesh(fb, &fpack);
                    }
                    if let (Some(mb), Ok(mpack)) = (m_meshes.get_mut(0), jbm_morphs::load_npz_pack(&jbm_dir.join("Male.npz"))) {
                        mm = jbm_morphs::apply_npz_to_body_mesh(mb, &mpack);
                    }
                }
                Ok((f_meshes, m_meshes, fm, mm))
            })();
            let _ = tx.send(BgMsg::BodiesLoaded(res));
        });
    }

    fn start_check_app_update(&mut self) {
        if self.update_checking { return; }
        self.update_checking = true;
        let repo = self.config.app_repo.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(BgMsg::AppUpdateChecked(updater::check_app_update(&repo)));
        });
    }

    fn start_pull_jbm_morphs(&mut self) {
        if self.morphs_syncing { return; }
        self.morphs_syncing = true;
        self.set_status("Pulling latest JBM morph pack & vanilla armor index from GitHub…", false);
        let repo = self.config.morphs_repo.clone();
        let tag = self.config.morphs_tag.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(BgMsg::MorphsSynced(updater::pull_latest_jbm_morphs(&repo, &tag)));
        });
    }

    fn start_sync_rsdw_archive(&mut self) {
        if self.rsdw_syncing { return; }
        self.rsdw_syncing = true;
        self.set_status("Syncing versioned RSDWArchive data (.usmap & ItemData) from GitHub…", false);
        let repo = self.config.rsdw_repo.clone();
        let branch = self.config.rsdw_branch.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(BgMsg::RsdwSynced(updater::sync_rsdw_archive(&repo, &branch)));
        });
    }

    fn active_body(&self) -> Option<&Mesh3D> {
        match self.body_mode {
            BodyMode::VanillaMale => self.male_body.as_ref(),
            BodyMode::VanillaFemale | BodyMode::JbmFemale => self.female_body.as_ref(),
        }
    }

    fn active_head(&self) -> Option<&Mesh3D> {
        match self.body_mode {
            BodyMode::VanillaMale => self.male_head.as_ref(),
            BodyMode::VanillaFemale | BodyMode::JbmFemale => self.female_head.as_ref(),
        }
    }

    fn refresh_body_deform(&mut self) {
        let jbm = self.body_mode.is_jbm_f();
        match self.body_mode {
            BodyMode::VanillaMale => {
                if let Some(b) = self.male_body.as_mut() {
                    b.deform_body(false, &self.sliders);
                }
                if let Some(h) = self.male_head.as_mut() {
                    h.working_pos.copy_from_slice(&h.base_pos);
                    h.working_norm.copy_from_slice(&h.base_norm);
                    h.gpu_version += 1;
                }
            }
            BodyMode::VanillaFemale | BodyMode::JbmFemale => {
                if let Some(b) = self.female_body.as_mut() {
                    b.deform_body(jbm, &self.sliders);
                }
                if let Some(h) = self.female_head.as_mut() {
                    h.working_pos.copy_from_slice(&h.base_pos);
                    h.working_norm.copy_from_slice(&h.base_norm);
                    h.gpu_version += 1;
                }
            }
        }
    }

    fn reset_to_rest_pose(&mut self) {
        self.active_anim_idx = 0;
        self.anim_playing = false;
        self.anim_time = 0.0;
        self.refresh_body_deform();
        self.refresh_armor_deform(true);
    }

    fn apply_current_animation(&mut self) {
        let Some(clip) = self.animations.get(self.active_anim_idx).cloned() else { return; };
        if clip.is_rest() {
            return;
        }
        // Always evaluate from clean morphed rest pose before skinning
        self.refresh_body_deform();
        self.refresh_armor_deform(false);
        let mats = clip.evaluate_skin_matrices(self.anim_time);

        let male = self.body_mode == BodyMode::VanillaMale;
        let body_key = if male { "body_m" } else { "body_f" };
        let head_key = if male { "head_m" } else { "head_f" };

        let body_mesh = if male { self.male_body.as_mut() } else { self.female_body.as_mut() };
        if let Some(b) = body_mesh {
            let need = self.skin_cache.get(body_key).is_none_or(|s| s.indices.len() != b.working_pos.len());
            if need {
                self.skin_cache.insert(body_key.to_string(), compute_auto_skin(&b.base_pos));
            }
            if let Some(sk) = self.skin_cache.get(body_key) {
                apply_skin_to_mesh(b, sk, &mats);
            }
        }
        let head_mesh = if male { self.male_head.as_mut() } else { self.female_head.as_mut() };
        if let Some(h) = head_mesh {
            let need = self.skin_cache.get(head_key).is_none_or(|s| s.indices.len() != h.working_pos.len());
            if need {
                self.skin_cache.insert(head_key.to_string(), compute_auto_skin(&h.base_pos));
            }
            if let Some(sk) = self.skin_cache.get(head_key) {
                apply_skin_to_mesh(h, sk, &mats);
            }
        }
        for comp in &mut self.armor_set.components {
            if !comp.visible {
                continue;
            }
            let key = format!("comp_{}", comp.id);
            let need = self.skin_cache.get(&key).is_none_or(|s| s.indices.len() != comp.workspace.mesh.working_pos.len());
            if need {
                self.skin_cache.insert(key.clone(), compute_auto_skin(&comp.workspace.mesh.working_pos));
            }
            if let Some(sk) = self.skin_cache.get(&key) {
                apply_skin_to_mesh(&mut comp.workspace.mesh, sk, &mats);
            }
        }
    }

    fn import_animation_file(&mut self, path: &Path) {
        let lower = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        let loaded = if lower.ends_with(".jbmanim.json") || lower.ends_with(".json") {
            load_animation_archive(path).map(|c| vec![c])
        } else {
            load_glb_animations(path)
        };
        match loaded {
            Ok(clips) => {
                let n = clips.len();
                let first_idx = self.animations.len();
                let first_name = clips[0].name.clone();
                self.animations.extend(clips);
                self.active_anim_idx = first_idx;
                self.anim_time = 0.0;
                self.anim_playing = true;
                self.tab = WorkspaceTab::Studio3D;
                self.apply_current_animation();
                self.set_status(format!("Imported {n} animation(s) — now playing '{first_name}'."), false);
            }
            Err(e) => self.set_status(e, true),
        }
    }

    fn save_active_animation_dialog(&mut self) {
        let Some(clip) = self.animations.get(self.active_anim_idx).cloned() else { return; };
        if clip.is_rest() {
            self.set_status("Select or import an animation clip first before saving.", true);
            return;
        }
        let clean: String = clip.name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
        let fname = format!("{}.jbmanim.json", if clean.is_empty() { "Animation" } else { &clean });
        let anim_dir = updater::animations_dir();
        let _ = fs::create_dir_all(&anim_dir);
        if let Some(save_path) = rfd::FileDialog::new()
            .set_directory(&anim_dir)
            .set_file_name(&fname)
            .add_filter("JBM Animation Archive (.jbmanim.json)", &["json"])
            .save_file()
        {
            match save_animation_archive(&clip, &save_path) {
                Ok(()) => self.set_status(
                    format!("Archived animation '{}' -> {}", clip.name, save_path.file_name().unwrap_or_default().to_string_lossy()),
                    false,
                ),
                Err(e) => self.set_status(e, true),
            }
        }
    }

    fn active_ws(&self) -> Option<&ArmorWorkspace> {
        self.armor_set.active().map(|c| &c.workspace)
    }

    fn active_ws_mut(&mut self) -> Option<&mut ArmorWorkspace> {
        self.armor_set.active_mut().map(|c| &mut c.workspace)
    }

    fn frame_anchor(&mut self, anchor: BodyAnchor) {
        let (preset, label) = match anchor {
            BodyAnchor::Head => ("head", "Head"),
            BodyAnchor::Legs | BodyAnchor::LeftBoot | BodyAnchor::RightBoot => ("legs", "Legs"),
            BodyAnchor::FullBody | BodyAnchor::DressTunic => ("full", "Full"),
            _ => ("torso", "Torso"),
        };
        self.camera.frame(preset);
        self.camera_preset_label = label;
    }

    fn refresh_armor_deform(&mut self, rebuild_bvh: bool) {
        let jbm = self.body_mode.is_jbm_f();
        self.armor_set.evaluate_all(jbm, &self.sliders, rebuild_bvh);
    }

    fn stash_current_mod_workspace(&mut self) {
        for comp in &self.armor_set.components {
            if let Some(mp) = comp.workspace.source_mod_mesh_path.as_ref() {
                self.saved_mod_workspaces.insert(mp.clone(), comp.workspace.clone());
            }
        }
    }

    fn auto_fit_active_component(&mut self) {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let Some(anchor) = self.armor_set.active().map(|c| c.anchor) else { return; };
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let style = self.fit_style;
        let body_opt = self.active_body().cloned();
        let head_opt = self.active_head().cloned();

        if let Some(ref body) = body_opt {
            let res = self.armor_set.active_mut().map(|comp| {
                let rep = smart_fit::smart_fit_in_place(
                    &mut comp.workspace,
                    body,
                    head_opt.as_ref(),
                    anchor,
                    sex,
                    jbm_f,
                    &self.sliders,
                    self.form_clearance_cm,
                    style,
                    true,
                );
                if rep.flipped_upright {
                    comp.flipped_yz = !comp.flipped_yz;
                }
                (comp.name.clone(), rep)
            });
            if let Some((cname, rep)) = res {
                let score = rep.diagnostics.fit_score;
                let clip = rep.diagnostics.clipping_pct;
                let warp = rep.diagnostics.mean_stretch_pct;
                self.last_diagnostics = Some(rep.diagnostics);
                self.skin_cache.clear();
                self.set_status(
                    format!(
                        "Smart-Fitted '{cname}' ({}) · Score {score:.0}/100 · Clip {clip:.1}% · Warp {warp:.1}% · {} morphs.",
                        style.label(),
                        rep.morphs_projected
                    ),
                    false,
                );
            }
            return;
        }
        // Fallback when character body isn't loaded yet
        let male = self.body_mode == BodyMode::VanillaMale;
        let (tmin, tmax, fit_w) = anchor.target_box(male);
        if let Some(comp) = self.armor_set.active_mut() {
            comp.workspace.push_undo();
            comp.workspace.config.slot = anchor.default_slot();
            comp.workspace.config.sex = sex;
            comp.workspace.snap_to_box(tmin, tmax, fit_w);
            comp.workspace.evaluate(jbm_f, &self.sliders, true);
        }
        self.frame_anchor(anchor);
        self.measure_active_diagnostics();
        self.set_status(format!("Snapped to {} (load Dragonwilds body for surface-aware Smart Fit).", anchor.label()), false);
    }

    fn smart_fit_entire_set(&mut self) {
        if self.armor_set.components.is_empty() {
            return;
        }
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let style = self.fit_style;
        let Some(body) = self.active_body().cloned() else {
            self.set_status("Character body model is still loading.", true);
            return;
        };
        let head = self.active_head().cloned();
        let mut fitted = 0usize;
        let mut score_sum = 0.0f32;
        let mut last_diag = None;
        for comp in &mut self.armor_set.components {
            if !comp.visible {
                continue;
            }
            let rep = smart_fit::smart_fit_in_place(
                &mut comp.workspace,
                &body,
                head.as_ref(),
                comp.anchor,
                sex,
                jbm_f,
                &self.sliders,
                self.form_clearance_cm,
                style,
                true,
            );
            if rep.flipped_upright {
                comp.flipped_yz = !comp.flipped_yz;
            }
            score_sum += rep.diagnostics.fit_score;
            last_diag = Some(rep.diagnostics);
            fitted += 1;
        }
        self.last_diagnostics = last_diag;
        self.skin_cache.clear();
        self.camera.frame("full");
        self.camera_preset_label = "Full";
        let avg_score = score_sum / fitted.max(1) as f32;
        self.set_status(
            format!("Smart-Fitted entire set ({fitted} pcs, {}) · Avg Fit Score {avg_score:.0}/100.", style.label()),
            false,
        );
    }

    fn measure_active_diagnostics(&mut self) {
        let Some(comp) = self.armor_set.active() else {
            self.last_diagnostics = None;
            return;
        };
        let ref_m = if comp.anchor == BodyAnchor::Head {
            self.active_head().or_else(|| self.active_body())
        } else {
            self.active_body()
        };
        self.last_diagnostics = ref_m.map(|b| smart_fit::evaluate_fit_diagnostics(&comp.workspace.mesh, b));
    }

    fn run_arap_conform_active(&mut self) {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let Some(anchor) = self.armor_set.active().map(|c| c.anchor) else { return; };
        let ref_body = if anchor == BodyAnchor::Head {
            self.active_head().or_else(|| self.active_body()).cloned()
        } else {
            self.active_body().cloned()
        };
        let Some(body) = ref_body else {
            self.set_status("Character body model is still loading.", true);
            return;
        };
        let morph_body = self.active_body().cloned();
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let target = self.edit_target.clone();
        let (clr, rig, cstr, det, iters) = (
            self.form_clearance_cm,
            self.arap_rigidity,
            self.form_strength,
            self.form_preserve_details,
            self.arap_iters,
        );
        let res = self.armor_set.active_mut().map(|c| {
            c.workspace.push_undo();
            let moved = smart_fit::apply_arap_warp_free_conform(&mut c.workspace, &body, &target, clr, rig, cstr, det, iters);
            if target == "neutral" {
                if let Some(ref mb) = morph_body {
                    c.workspace.project_jbm_morphs_from_body(mb, sex);
                }
            }
            c.workspace.evaluate(jbm_f, &self.sliders, true);
            let diag = smart_fit::evaluate_fit_diagnostics(&c.workspace.mesh, &body);
            (moved, diag)
        });
        if let Some((moved, diag)) = res {
            self.skin_cache.clear();
            self.set_status(
                format!(
                    "ARAP Anti-Warp Conform moved {moved} verts · Score {:.0}/100 · Clip {:.1}% · Warp {:.1}%.",
                    diag.fit_score, diag.clipping_pct, diag.mean_stretch_pct
                ),
                false,
            );
            self.last_diagnostics = Some(diag);
        }
    }

    fn execute_live_mcp_tool(&mut self, name: &str, args: Value) -> Result<Value, String> {
        match name {
            "studio_get_state" => {
                let body = self.active_body();
                let head = self.active_head();
                let comps: Vec<Value> = self
                    .armor_set
                    .components
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let ref_m = if c.anchor == BodyAnchor::Head { head.or(body) } else { body };
                        let diag = ref_m.map(|b| smart_fit::evaluate_fit_diagnostics(&c.workspace.mesh, b));
                        mcp_bridge::component_state_json(i, c, diag)
                    })
                    .collect();
                let mod_sets = mcp_bridge::group_mod_rows_into_sets(&self.mod_rows, &self.chosen_ids);
                Ok(json!({
                    "mode": "live_gui",
                    "tab": match self.tab {
                        WorkspaceTab::ModConverter => "pak_trio",
                        WorkspaceTab::Studio3D => "studio",
                        WorkspaceTab::SetupUpdates => "setup",
                    },
                    "inspector": match self.inspector {
                        InspectorTab::TransformCut => "transform",
                        InspectorTab::Sculpt => "sculpt",
                        InspectorTab::Morphs => "morphs",
                        InspectorTab::ShadersJbm => "jbm_dye",
                        InspectorTab::Export => "export",
                        InspectorTab::ScriptMcp => "script_mcp",
                    },
                    "body_mode": self.body_mode_str(),
                    "edit_target": self.edit_target,
                    "sculpt_mode": format!("{:?}", self.sculpt_mode),
                    "bodies_loaded": self.active_body().is_some(),
                    "female_morphs_count": self.female_morph_names.len(),
                    "male_morphs_count": self.male_morph_names.len(),
                    "sliders": self.sliders,
                    "active_index": self.armor_set.active_idx,
                    "armor_set_name": self.armor_set.name,
                    "components": comps,
                    "slider_sweep": mcp_bridge::sweep_summary_json(&self.slider_sweep_results, true),
                    "view": {
                        "camera_preset": self.camera_preset_label,
                        "yaw": self.camera.yaw,
                        "pitch": self.camera.pitch,
                        "dist": self.camera.dist,
                        "target": self.camera.target.to_array(),
                        "show_body": self.show_body,
                        "show_head": self.show_head,
                        "show_armor": self.show_armor,
                        "textured": self.textured,
                        "wireframe": self.wireframe,
                        "clip_tint": self.clip_tint,
                        "highlight": self.show_highlight,
                        "highlight_strength": self.highlight_strength,
                        "stretch_map": self.show_stretch_map,
                        "outline": self.show_outline,
                        "skeleton": self.show_skeleton,
                        "lighting": mcp_bridge::lighting_to_json(&self.lighting),
                    },
                    "animation": {
                        "active_index": self.active_anim_idx,
                        "active_name": self.animations.get(self.active_anim_idx).map(|a| a.name.as_str()).unwrap_or("Rest Pose"),
                        "playing": self.anim_playing,
                        "time": self.anim_time,
                        "speed": self.anim_speed,
                        "clip_count": self.animations.len(),
                    },
                    "mod_converter": {
                        "loaded": self.mod_input.is_some(),
                        "busy": self.busy,
                        "rows_count": self.mod_rows.len(),
                        "selected_count": self.chosen_ids.len(),
                        "sets": mod_sets,
                        "output_zip": self.output_zip.as_ref().map(|p| p.display().to_string()),
                    },
                }))
            }
            "studio_import_mesh" => {
                let p = PathBuf::from(args["path"].as_str().ok_or("Missing 'path'")?);
                if !p.is_file() {
                    return Err(format!("File not found: {}", p.display()));
                }
                self.handle_dropped_path(p);
                self.measure_active_diagnostics();
                self.execute_live_mcp_tool("studio_get_state", json!({}))
            }
            "studio_select_piece" => {
                if let Some(i) = args["index"].as_u64() {
                    if (i as usize) < self.armor_set.components.len() {
                        self.armor_set.active_idx = Some(i as usize);
                    } else {
                        return Err(format!("Component index {i} out of range"));
                    }
                } else if let Some(n) = args["name"].as_str() {
                    let q = n.to_ascii_lowercase();
                    let found = self.armor_set.components.iter().position(|c| c.name.to_ascii_lowercase().contains(&q));
                    if let Some(i) = found {
                        self.armor_set.active_idx = Some(i);
                    } else {
                        return Err(format!("No component matching '{n}'"));
                    }
                }
                if let Some(a_str) = args["anchor"].as_str() {
                    if let Some(anchor) = mcp_bridge::parse_anchor_name(a_str) {
                        if let Some(c) = self.armor_set.active_mut() {
                            c.anchor = anchor;
                            c.workspace.config.slot = anchor.default_slot();
                        }
                    }
                }
                self.measure_active_diagnostics();
                Ok(json!({ "active_index": self.armor_set.active_idx, "diagnostics": self.last_diagnostics }))
            }
            "studio_split_parts" => {
                if let Some(i) = args["index"].as_u64() {
                    let i = i as usize;
                    if i < self.armor_set.components.len() {
                        self.armor_set.active_idx = Some(i);
                    }
                }
                self.split_active_into_parts();
                self.execute_live_mcp_tool("studio_get_state", json!({}))
            }
            "studio_transform_piece" => {
                let jbm_f = self.body_mode.is_jbm_f();
                let target = args["target"].as_str().unwrap_or(&self.edit_target).to_string();
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece")?;
                mcp_bridge::apply_transform_args(ws, &target, &args);
                ws.evaluate(jbm_f, &self.sliders, true);
                self.measure_active_diagnostics();
                Ok(json!({ "ok": true, "target": target, "diagnostics": self.last_diagnostics }))
            }
            "studio_smart_fit" => {
                if let Some(st) = args["style"].as_str() {
                    self.fit_style = FitStyle::from_str(st);
                }
                if let Some(clr) = args["clearance_cm"].as_f64() {
                    self.form_clearance_cm = (clr as f32).clamp(0.15, 3.0);
                }
                let force_stick = args["stick"].as_bool().unwrap_or(false);
                if force_stick {
                    let _ = self.stick_to_body_pieces(args["fit_all"].as_bool().unwrap_or(false))?;
                } else if args["fit_all"].as_bool().unwrap_or(false) {
                    self.smart_fit_entire_set();
                } else {
                    self.auto_fit_active_component();
                }
                self.execute_live_mcp_tool("studio_get_state", json!({}))
            }
            "studio_conform_arap" => {
                let clr = args["clearance_cm"].as_f64().unwrap_or(self.form_clearance_cm as f64) as f32;
                let rig = args["rigidity"].as_f64().unwrap_or(self.arap_rigidity as f64) as f32;
                let cstr = args["conform_strength"].as_f64().unwrap_or(self.form_strength as f64) as f32;
                let det = args["preserve_details"].as_f64().unwrap_or(self.form_preserve_details as f64) as f32;
                let iters = args["iterations"].as_u64().unwrap_or(self.arap_iters as u64) as usize;
                let fit_all = args["fit_all"].as_bool().unwrap_or(false);
                self.form_clearance_cm = clr.clamp(0.15, 3.0);
                self.arap_rigidity = rig.clamp(0.10, 0.98);
                self.form_strength = cstr.clamp(0.0, 1.0);
                self.form_preserve_details = det.clamp(0.0, 1.0);
                self.arap_iters = iters.clamp(1, 8);
                if fit_all {
                    let Some(body) = self.active_body().cloned() else {
                        return Err("Body model not loaded yet".into());
                    };
                    let head = self.active_head().cloned();
                    let jbm_f = self.body_mode.is_jbm_f();
                    let sex = self.body_mode.sex();
                    for comp in &mut self.armor_set.components {
                        if !comp.visible { continue; }
                        let ref_m = if comp.anchor == BodyAnchor::Head { head.as_ref().unwrap_or(&body) } else { &body };
                        comp.workspace.push_undo();
                        smart_fit::apply_arap_warp_free_conform(&mut comp.workspace, ref_m, "neutral", clr, rig, cstr, det, iters);
                        comp.workspace.project_jbm_morphs_from_body(&body, sex);
                        comp.workspace.evaluate(jbm_f, &self.sliders, true);
                    }
                    self.measure_active_diagnostics();
                } else {
                    self.run_arap_conform_active();
                }
                self.execute_live_mcp_tool("studio_get_state", json!({}))
            }
            "studio_set_morphs" => {
                if let Some(bm) = args["body_mode"].as_str() {
                    self.body_mode = match bm.to_ascii_lowercase().as_str() {
                        "vanilla_male" | "male" => BodyMode::VanillaMale,
                        "vanilla_female" => BodyMode::VanillaFemale,
                        _ => BodyMode::JbmFemale,
                    };
                }
                if args["clear_sliders"].as_bool().unwrap_or(false) {
                    self.sliders.clear();
                }
                if let Some(preset) = args["preset"].as_str() {
                    if preset.trim().eq_ignore_ascii_case("jbm std") {
                        self.body_mode = BodyMode::JbmFemale;
                        self.sliders.clear();
                    } else {
                        mcp_bridge::apply_morph_preset_map(&mut self.sliders, preset);
                    }
                }
                if let Some(obj) = args["sliders"].as_object() {
                    for (k, v) in obj {
                        if let Some(f) = v.as_f64() {
                            self.sliders.insert(k.clone(), f as f32);
                        }
                    }
                }
                if let Some(et) = args["edit_target"].as_str() {
                    self.edit_target = et.to_string();
                }
                self.refresh_body_deform();
                self.refresh_armor_deform(true);
                self.measure_active_diagnostics();
                self.execute_live_mcp_tool("studio_get_state", json!({}))
            }
            "studio_set_view" => {
                if let Some(tab) = args["tab"].as_str() {
                    self.tab = match tab.to_ascii_lowercase().as_str() {
                        "pak_trio" | "mods" | "converter" => WorkspaceTab::ModConverter,
                        "setup" | "updates" => WorkspaceTab::SetupUpdates,
                        _ => WorkspaceTab::Studio3D,
                    };
                }
                if let Some(insp) = args["inspector"].as_str() {
                    self.inspector = match insp.to_ascii_lowercase().as_str() {
                        "sculpt" => InspectorTab::Sculpt,
                        "morphs" => InspectorTab::Morphs,
                        "jbm_dye" | "shaders" | "dye" => InspectorTab::ShadersJbm,
                        "export" => InspectorTab::Export,
                        "script_mcp" | "mcp" | "script" => InspectorTab::ScriptMcp,
                        _ => InspectorTab::TransformCut,
                    };
                }
                if let Some(bm) = args["body_mode"].as_str() {
                    self.body_mode = match bm.to_ascii_lowercase().as_str() {
                        "vanilla_male" | "male" => BodyMode::VanillaMale,
                        "vanilla_female" => BodyMode::VanillaFemale,
                        _ => BodyMode::JbmFemale,
                    };
                    self.refresh_body_deform();
                    self.refresh_armor_deform(true);
                }
                if let Some(cam) = args["camera"].as_str() {
                    self.camera.frame(cam);
                    self.camera_preset_label = match cam {
                        "torso" => "Torso",
                        "head" => "Head",
                        "legs" => "Legs",
                        "front" => "Front",
                        "back" => "Back",
                        "3q_front" => "3/4 Front",
                        "3q_back" => "3/4 Back",
                        "bust" => "Bust",
                        "waist" => "Waist",
                        "hips" => "Hips",
                        "back_waist" => "Back Waist",
                        "side" | "left" | "right" => "Side",
                        _ => "Full",
                    };
                }
                if let Some(v) = args["yaw"].as_f64() { self.camera.yaw = v as f32; }
                if let Some(v) = args["pitch"].as_f64() { self.camera.pitch = (v as f32).clamp(-1.4, 1.4); }
                if let Some(v) = args["dist"].as_f64() { self.camera.dist = (v as f32).clamp(25.0, 700.0); }
                if let Some(arr) = args["target"].as_array().filter(|a| a.len() == 3) {
                    self.camera.target = Vec3::new(
                        arr[0].as_f64().unwrap_or(0.0) as f32,
                        arr[1].as_f64().unwrap_or(0.0) as f32,
                        arr[2].as_f64().unwrap_or(102.0) as f32,
                    );
                }
                if let Some(b) = args["show_body"].as_bool() { self.show_body = b; }
                if let Some(b) = args["show_head"].as_bool() { self.show_head = b; }
                if let Some(b) = args["show_armor"].as_bool() { self.show_armor = b; }
                if let Some(b) = args["textured"].as_bool() { self.textured = b; }
                if let Some(b) = args["wireframe"].as_bool() { self.wireframe = b; }
                if let Some(b) = args["clip_tint"].as_bool() { self.clip_tint = b; }
                if let Some(b) = args["highlight"].as_bool() { self.show_highlight = b; }
                if let Some(v) = args["highlight_strength"].as_f64() { self.highlight_strength = (v as f32).clamp(0.0, 1.0); }
                if let Some(b) = args["stretch_map"].as_bool() { self.show_stretch_map = b; }
                if let Some(b) = args["outline"].as_bool() { self.show_outline = b; }
                if let Some(b) = args["skeleton"].as_bool() { self.show_skeleton = b; }
                mcp_bridge::apply_lighting_args(&mut self.lighting, &args);
                self.execute_live_mcp_tool("studio_get_state", json!({}))
            }
            "studio_run_script" => {
                let script: FitScript = if let Some(p) = args["path"].as_str() {
                    scripting::load_script_file(Path::new(p))?
                } else if let Some(obj) = args.get("script") {
                    serde_json::from_value(obj.clone()).map_err(|e| format!("Invalid script: {e}"))?
                } else {
                    return Err("Provide 'script' or 'path'".into());
                };
                self.run_fit_script(&script)
            }
            "studio_export" => {
                let out_path = PathBuf::from(args["out_path"].as_str().ok_or("Missing 'out_path'")?);
                let sidecar = args["sidecar_textures"].as_bool().unwrap_or(true);
                mcp_bridge::execute_export_tool(
                    &self.armor_set,
                    self.body_mode.sex(),
                    &out_path,
                    sidecar,
                    args["merge_slot"].as_str(),
                    args["export_set"].as_bool().unwrap_or(false),
                )
            }
            "studio_command" => {
                let cmd_str = args["command"].as_str().ok_or("Missing 'command'")?;
                let out = self.execute_console_line(cmd_str)?;
                Ok(json!({ "output": out }))
            }
            "studio_replace_mesh" => {
                let p_str = args["path"].as_str().ok_or("Missing 'path'")?;
                let auto_fit = args["smart_fit"].as_bool().unwrap_or(true);
                let msg = self.replace_active_component_mesh(Path::new(p_str), auto_fit)?;
                let state = self.execute_live_mcp_tool("studio_get_state", json!({}))?;
                Ok(json!({ "message": msg, "state": state }))
            }
            "studio_slice_plane" => {
                let axis = match args["axis"].as_str().unwrap_or("z").to_ascii_lowercase().as_str() {
                    "x" => 0, "y" => 1, _ => 2,
                };
                let pos = args["pos_cm"].as_f64().ok_or("Missing 'pos_cm'")? as f32;
                let mode = args["mode"].as_str().unwrap_or("split");
                let msg = self.slice_active_at_plane(axis, pos, mode)?;
                let state = self.execute_live_mcp_tool("studio_get_state", json!({}))?;
                Ok(json!({ "message": msg, "state": state }))
            }
            "studio_region_edit" => {
                let z_band = match (args["z_min"].as_f64(), args["z_max"].as_f64()) {
                    (Some(a), Some(b)) => Some((a as f32, b as f32)),
                    _ => None,
                };
                let y_band = match (args["y_min"].as_f64(), args["y_max"].as_f64()) {
                    (Some(a), Some(b)) => Some((a as f32, b as f32)),
                    _ => None,
                };
                let raise_z = args["raise_z_cm"].as_f64().unwrap_or(0.0) as f32;
                let shrink_cm = args["shrink_cm"].as_f64().unwrap_or(0.0) as f32;
                let scale_xy = args["scale_xy"].as_f64().unwrap_or(1.0) as f32;
                let feather = args["feather_cm"].as_f64().unwrap_or(self.sel_feather_cm as f64) as f32;
                let skin_stop = args["skin_stop"].as_bool().unwrap_or(self.skin_stop_clamp);
                let msg = self.region_edit_active(z_band, y_band, raise_z, shrink_cm, scale_xy, feather, skin_stop)?;
                let state = self.execute_live_mcp_tool("studio_get_state", json!({}))?;
                Ok(json!({ "message": msg, "state": state }))
            }
            "studio_cage_deform" => {
                if self.active_anim_idx > 0 { self.reset_to_rest_pose(); }
                let body_opt = self.active_body().cloned();
                let jbm_f = self.body_mode.is_jbm_f();
                let skin_stop = args["skin_stop"].as_bool().unwrap_or(self.skin_stop_clamp);
                let clr = args["clearance_cm"].as_f64().unwrap_or(self.form_clearance_cm as f64) as f32;
                let target = self.edit_target.clone();
                let c = self.armor_set.active_mut().ok_or("No active piece")?;
                let mut cage = BodyCage::fit_to_workspace(c.id, &c.workspace, &target);
                if let Some(arr) = args["rings"].as_array() {
                    for item in arr {
                        let q = item["ring"].as_str().unwrap_or("").to_ascii_lowercase();
                        for r in &mut cage.rings {
                            if !q.is_empty() && r.label.to_ascii_lowercase().contains(&q) {
                                if let Some(v) = item["dz"].as_f64() { r.dz = v as f32; }
                                if let Some(v) = item["scale_x"].as_f64() { r.scale_x = (v as f32).clamp(0.4, 2.0); }
                                if let Some(v) = item["scale_y_front"].as_f64() { r.scale_y_front = (v as f32).clamp(0.4, 2.0); }
                                if let Some(v) = item["scale_y_back"].as_f64() { r.scale_y_back = (v as f32).clamp(0.4, 2.0); }
                            }
                        }
                    }
                }
                c.workspace.push_undo();
                cage.apply_to_workspace(&mut c.workspace, body_opt.as_ref(), &target, skin_stop, clr);
                c.workspace.evaluate(jbm_f, &self.sliders, true);
                self.active_cage = None;
                self.measure_active_diagnostics();
                self.execute_live_mcp_tool("studio_get_state", json!({}))
            }
            "studio_screenshot" => {
                let views: Vec<String> = if let Some(arr) = args["views"].as_array() {
                    arr.iter().filter_map(|v| v.as_str().map(String::from)).collect()
                } else {
                    vec![args["view"].as_str().unwrap_or("front").to_string()]
                };
                let w = args["width"].as_u64().unwrap_or(720) as u32;
                let h = args["height"].as_u64().unwrap_or(960) as u32;
                let red_skin = args["red_skin"].as_bool().unwrap_or(false);
                let out_dir = args["out_dir"]
                    .as_str()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| updater::app_data_dir().join("screenshots"));
                let saved = self.render_studio_screenshots(&views, &out_dir, w, h, red_skin)?;
                Ok(json!({ "screenshots": saved }))
            }
            "studio_optimize_budget" => {
                let max_tex = args["max_tex_dim"].as_u64().unwrap_or(1024) as u32;
                let do_dec = args["decimate"].as_bool().unwrap_or(true);
                let all = args["all"].as_bool().unwrap_or(false);
                let msg = self.optimize_to_game_budget(max_tex, do_dec, all)?;
                let state = self.execute_live_mcp_tool("studio_get_state", json!({}))?;
                Ok(json!({ "message": msg, "state": state }))
            }
            "studio_pak_scan" => {
                let p_str = args["path"].as_str().ok_or("Missing 'path'")?;
                let path = PathBuf::from(p_str);
                let inp = conversion::inspect(&self.root, path)?;
                let (rows, chosen) = mcp_bridge::parse_inspected_rows(&inp);
                let sets = mcp_bridge::group_mod_rows_into_sets(&rows, &chosen);
                let eligible = chosen.len();
                let sel = inp.selection();
                self.mod_input = Some(inp);
                self.mod_rows = rows.clone();
                self.chosen_ids = chosen;
                self.rigid_keys.clear();
                self.hide_hair_keys.clear();
                self.saved_mod_workspaces.clear();
                self.output_zip = None;
                self.comparisons.clear();
                self.tab = WorkspaceTab::ModConverter;
                self.set_status(format!("MCP scanned Pak Trio / Mod: {eligible} compatible piece(s) in {} set(s).", sets.len()), false);
                Ok(json!({
                    "name": sel["name"],
                    "file": sel["file"],
                    "compatible_count": eligible,
                    "total_items": rows.len(),
                    "sets": sets,
                    "items": rows,
                }))
            }
            "studio_pak_select" => {
                if args["clear_loaded"].as_bool().unwrap_or(false) {
                    self.mod_input = None;
                    self.mod_rows.clear();
                    self.chosen_ids.clear();
                    self.rigid_keys.clear();
                    self.hide_hair_keys.clear();
                    self.saved_mod_workspaces.clear();
                    self.output_zip = None;
                    self.comparisons.clear();
                    return Ok(json!({ "cleared": true }));
                }
                mcp_bridge::apply_pak_select_args(
                    &self.mod_rows,
                    &mut self.chosen_ids,
                    &mut self.rigid_keys,
                    &mut self.hide_hair_keys,
                    &mut self.source_url,
                    &args,
                );
                Ok(json!({
                    "selected_count": self.chosen_ids.len(),
                    "selected_ids": self.chosen_ids.iter().cloned().collect::<Vec<_>>(),
                    "rigid_keys": self.rigid_keys.iter().cloned().collect::<Vec<_>>(),
                    "hide_hair_keys": self.hide_hair_keys.iter().cloned().collect::<Vec<_>>(),
                    "source_url": self.source_url,
                    "sets": mcp_bridge::group_mod_rows_into_sets(&self.mod_rows, &self.chosen_ids),
                }))
            }
            "studio_pak_open_studio" => {
                let inp = self.mod_input.clone().ok_or("No Pak Trio / Mod scanned yet. Call studio_pak_scan first.")?;
                let rows_to_load = mcp_bridge::select_rows_to_open(&self.mod_rows, &args)?;
                let replace_set = args["replace_set"].as_bool().unwrap_or(args["set_name"].is_string());
                self.stash_current_mod_workspace();
                if replace_set {
                    self.armor_set = ArmorSet::default();
                    if let Some(sn) = args["set_name"].as_str() {
                        self.armor_set.name = sn.to_string();
                    }
                    self.slider_sweep_results.clear();
                }
                let pref_sex = args["sex"].as_str().map(|s| s.to_ascii_uppercase());
                let mut loaded = Vec::new();
                for row in &rows_to_load {
                    let want_m = match pref_sex.as_deref() {
                        Some("M") => true,
                        Some("F") => false,
                        _ => self.body_mode == BodyMode::VanillaMale,
                    };
                    let (mut ws, label, anchor, sex, mp) = mcp_bridge::load_mod_row_workspace_sync(
                        &self.root,
                        &inp,
                        row,
                        want_m,
                        &self.saved_mod_workspaces,
                    )?;
                    if sex == 'M' {
                        self.body_mode = BodyMode::VanillaMale;
                    } else if self.body_mode == BodyMode::VanillaMale {
                        self.body_mode = BodyMode::JbmFemale;
                    }
                    ws.evaluate(self.body_mode.is_jbm_f(), &self.sliders, true);
                    let nm = ws.mesh.morphs.len();
                    let nslots = ws.config.material_slots.len();
                    let idx = if let Some(pos) = self.armor_set.components.iter().position(|c| c.workspace.source_mod_mesh_path.as_deref() == Some(mp.as_str())) {
                        self.armor_set.components[pos].workspace = ws;
                        self.armor_set.active_idx = Some(pos);
                        pos
                    } else {
                        self.armor_set.add_component(label.clone(), anchor, None, ws)
                    };
                    loaded.push(json!({ "index": idx, "name": label, "sex": sex.to_string(), "morphs": nm, "material_slots": nslots }));
                }
                self.tab = WorkspaceTab::Studio3D;
                self.edit_target = "neutral".into();
                if rows_to_load.len() > 1 {
                    self.camera.frame("full");
                    self.camera_preset_label = "Full";
                } else if let Some(c) = self.armor_set.active() {
                    self.frame_anchor(c.anchor);
                }
                self.refresh_body_deform();
                self.refresh_armor_deform(true);
                self.measure_active_diagnostics();
                self.set_status(format!("MCP loaded {} piece(s) into 3D Studio.", loaded.len()), false);
                Ok(json!({ "loaded": loaded, "state": self.execute_live_mcp_tool("studio_get_state", json!({}))? }))
            }
            "studio_pak_convert" => {
                let inp = self.mod_input.clone().ok_or("No Pak Trio / Mod scanned yet. Call studio_pak_scan first.")?;
                let ids = mcp_bridge::resolve_convert_ids(&self.mod_rows, &self.chosen_ids, &args)?;
                let (rigid, hidden) = mcp_bridge::resolve_rigid_and_hair_ids(&self.mod_rows, &ids, &self.rigid_keys, &self.hide_hair_keys);
                let overrides = self.collect_mod_overrides();
                let (zip, pairs) = conversion::convert(
                    &self.root,
                    &inp,
                    "Vanilla",
                    "MeshOnly",
                    &ids,
                    self.source_url.trim(),
                    &rigid,
                    &hidden,
                    Some(&overrides),
                    |_, _| {},
                )?;
                let pak_trio_dir = zip.parent().map(|d| d.join("PakTrio"));
                self.comparisons = pairs.as_array().cloned().unwrap_or_default();
                self.output_zip = Some(zip.clone());
                self.progress_pct = 100;
                self.set_status(format!("MCP baked JBM Pak Trio: {}", zip.file_name().unwrap_or_default().to_string_lossy()), false);
                Ok(json!({
                    "converted_count": ids.len(),
                    "output_zip": zip.display().to_string(),
                    "pak_trio_dir": pak_trio_dir.filter(|d| d.is_dir()).map(|d| d.display().to_string()),
                    "comparisons": pairs,
                }))
            }
            "studio_auto_jbm" => {
                if let Some(clr) = args["clearance_cm"].as_f64() {
                    self.form_clearance_cm = (clr as f32).clamp(0.35, 1.5);
                }
                self.auto_apply_jbm_and_dyes_in_studio();
                if let Some(pal) = args["palette"].as_str().and_then(mcp_bridge::parse_dye_palette) {
                    for comp in &mut self.armor_set.components {
                        if comp.visible {
                            comp.workspace.apply_dye_palette(pal);
                        }
                    }
                }
                self.measure_active_diagnostics();
                Ok(json!({
                    "status": self.status_msg,
                    "body_mode": self.body_mode_str(),
                    "slider_sweep": mcp_bridge::sweep_summary_json(&self.slider_sweep_results, true),
                    "state": self.execute_live_mcp_tool("studio_get_state", json!({}))?,
                }))
            }
            "studio_sweep_sliders" => {
                let all_pieces = args["all_pieces"].as_bool().unwrap_or(false);
                let only_flagged = args["only_flagged"].as_bool().unwrap_or(false);
                if all_pieces {
                    let Some(body_template) = (if self.body_mode == BodyMode::VanillaMale {
                        self.male_body.clone()
                    } else {
                        self.female_body.clone()
                    }) else {
                        return Err("Dragonwilds body not loaded yet.".into());
                    };
                    let jbm_f = self.body_mode.is_jbm_f();
                    let names = if self.body_mode == BodyMode::VanillaMale {
                        self.male_morph_names.clone()
                    } else {
                        self.female_morph_names.clone()
                    };
                    let mut out = Vec::new();
                    for (i, c) in self.armor_set.components.iter().enumerate() {
                        if !c.visible { continue; }
                        let res = c.workspace.sweep_all_sliders(&body_template, jbm_f, &names);
                        if self.armor_set.active_idx == Some(i) {
                            self.slider_sweep_results = res.clone();
                        }
                        out.push(json!({ "index": i, "name": c.name, "sweep": mcp_bridge::sweep_summary_json(&res, only_flagged) }));
                    }
                    Ok(json!({ "body_mode": self.body_mode_str(), "pieces": out }))
                } else {
                    self.run_slider_sweep();
                    Ok(json!({
                        "body_mode": self.body_mode_str(),
                        "sweep": mcp_bridge::sweep_summary_json(&self.slider_sweep_results, only_flagged),
                    }))
                }
            }
            "studio_autofix_sliders" => {
                if let Some(clr) = args["clearance_cm"].as_f64() {
                    self.form_clearance_cm = (clr as f32).clamp(0.40, 1.5);
                }
                let all_pieces = args["all_pieces"].as_bool().unwrap_or(false);
                let explicit: Option<Vec<String>> = args["sliders"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect());
                if !all_pieces && explicit.is_none() {
                    self.auto_fix_all_sliders();
                } else {
                    let Some(body_template) = (if self.body_mode == BodyMode::VanillaMale {
                        self.male_body.clone()
                    } else {
                        self.female_body.clone()
                    }) else {
                        return Err("Dragonwilds body not loaded yet.".into());
                    };
                    let jbm_f = self.body_mode.is_jbm_f();
                    let clr = self.form_clearance_cm.clamp(0.40, 1.5);
                    let names = if self.body_mode == BodyMode::VanillaMale {
                        self.male_morph_names.clone()
                    } else {
                        self.female_morph_names.clone()
                    };
                    let idxs: Vec<usize> = if all_pieces {
                        (0..self.armor_set.components.len()).filter(|&i| self.armor_set.components[i].visible).collect()
                    } else {
                        self.armor_set.active_idx.into_iter().collect()
                    };
                    let sliders_snap = self.sliders.clone();
                    for i in idxs {
                        let ws = &mut self.armor_set.components[i].workspace;
                        let targets: Vec<(String, f32)> = if let Some(ref list) = explicit {
                            list.iter().map(|s| (s.clone(), 1.0)).collect()
                        } else {
                            ws.sweep_all_sliders(&body_template, jbm_f, &names)
                                .into_iter()
                                .filter(|r| r.clipping_verts > 0)
                                .map(|r| (r.slider, r.weight))
                                .collect()
                        };
                        if targets.is_empty() { continue; }
                        ws.push_undo();
                        for (s, w) in targets {
                            let _ = ws.auto_fix_slider_clipping(&body_template, jbm_f, &s, w, clr);
                        }
                        ws.evaluate(jbm_f, &sliders_snap, true);
                    }
                    self.run_slider_sweep();
                }
                self.measure_active_diagnostics();
                Ok(json!({
                    "status": self.status_msg,
                    "vanilla_neutral_untouched": true,
                    "remaining_sweep": mcp_bridge::sweep_summary_json(&self.slider_sweep_results, true),
                }))
            }
            "studio_configure_jbm_dye" => {
                let msg = mcp_bridge::apply_jbm_dye_args(&mut self.armor_set, &args)?;
                self.set_status(format!("MCP JBM/Dye: {msg}"), false);
                let active_cfg = self.armor_set.active().map(|c| json!(&c.workspace.config));
                Ok(json!({ "message": msg, "config": active_cfg }))
            }
            "studio_manage_piece" => {
                let body_opt = self.active_body().cloned();
                let sex = self.body_mode.sex();
                let jbm_f = self.body_mode.is_jbm_f();
                let msg = mcp_bridge::apply_manage_piece_args(&mut self.armor_set, body_opt.as_ref(), sex, jbm_f, &self.sliders, &args)?;
                self.active_cage = None;
                self.measure_active_diagnostics();
                self.set_status(msg.clone(), false);
                Ok(json!({ "message": msg, "state": self.execute_live_mcp_tool("studio_get_state", json!({}))? }))
            }
            "studio_sculpt_and_mask" => {
                if self.active_anim_idx > 0 { self.reset_to_rest_pose(); }
                if let Some(sm) = args["sculpt_mode"].as_str().and_then(mcp_bridge::parse_sculpt_mode) {
                    self.sculpt_mode = sm;
                    if sm == SculptMode::Cage {
                        self.ensure_active_cage();
                    }
                }
                if let Some(v) = args["brush_radius"].as_f64() { self.brush_radius = (v as f32).clamp(0.5, 40.0); }
                if let Some(v) = args["brush_strength"].as_f64() { self.brush_strength = (v as f32).clamp(0.05, 1.0); }
                if let Some(b) = args["symmetry_x"].as_bool() { self.symmetry_x = b; }
                if let Some(b) = args["skin_stop"].as_bool() { self.skin_stop_clamp = b; }
                if let Some(b) = args["move_whole_set"].as_bool() { self.move_whole_set = b; }
                if let Some(b) = args["magnet_snap"].as_bool() { self.magnet_snap = b; }
                let body_opt = self.active_body().cloned();
                let head_opt = self.active_head().cloned();
                let sex = self.body_mode.sex();
                let jbm_f = self.body_mode.is_jbm_f();
                let msg = mcp_bridge::apply_sculpt_and_mask_args(
                    &mut self.armor_set,
                    body_opt.as_ref(),
                    head_opt.as_ref(),
                    sex,
                    jbm_f,
                    &self.sliders,
                    &mut self.edit_target,
                    &args,
                )?;
                self.active_cage = None;
                self.measure_active_diagnostics();
                self.set_status(msg.clone(), false);
                Ok(json!({ "message": msg, "state": self.execute_live_mcp_tool("studio_get_state", json!({}))? }))
            }
            "studio_animation" => {
                let action = args["action"].as_str().ok_or("Missing 'action'")?;
                match action {
                    "play" => {
                        if self.active_anim_idx == 0 && self.animations.len() > 1 {
                            self.active_anim_idx = 1;
                        }
                        self.anim_playing = true;
                        self.apply_current_animation();
                        Ok(json!({ "playing": true, "active_index": self.active_anim_idx, "time": self.anim_time }))
                    }
                    "pause" => {
                        self.anim_playing = false;
                        Ok(json!({ "playing": false, "active_index": self.active_anim_idx, "time": self.anim_time }))
                    }
                    "set_time" => {
                        if let Some(t) = args["time"].as_f64() { self.anim_time = (t as f32).max(0.0); }
                        if let Some(s) = args["speed"].as_f64() { self.anim_speed = (s as f32).clamp(0.1, 4.0); }
                        self.apply_current_animation();
                        Ok(json!({ "active_index": self.active_anim_idx, "time": self.anim_time, "speed": self.anim_speed }))
                    }
                    "reset_pose" => {
                        self.reset_to_rest_pose();
                        Ok(json!({ "active_index": 0, "playing": false }))
                    }
                    "select" => {
                        let res = mcp_bridge::apply_animation_args_basic(&mut self.animations, &mut self.active_anim_idx, &args)?;
                        self.anim_time = 0.0;
                        if self.active_anim_idx == 0 {
                            self.reset_to_rest_pose();
                        } else {
                            self.apply_current_animation();
                        }
                        Ok(res)
                    }
                    _ => mcp_bridge::apply_animation_args_basic(&mut self.animations, &mut self.active_anim_idx, &args),
                }
            }
            "studio_project" => {
                let action = args["action"].as_str().ok_or("Missing 'action'")?;
                let p = PathBuf::from(args["path"].as_str().ok_or("Missing 'path'")?);
                match action {
                    "save" => {
                        let msg = self.save_studio_project_to(&p)?;
                        Ok(json!({ "saved": p.display().to_string(), "message": msg }))
                    }
                    "load" => {
                        let msg = self.load_studio_project_file(&p)?;
                        let state = self.execute_live_mcp_tool("studio_get_state", json!({}))?;
                        Ok(json!({ "loaded": p.display().to_string(), "message": msg, "state": state }))
                    }
                    other => Err(format!("Unknown project action '{other}'")),
                }
            }
            "studio_setup_sync" => {
                let res = mcp_bridge::execute_setup_sync_tool(
                    &self.root,
                    &args,
                    Some((
                        &mut self.female_body,
                        &mut self.female_head,
                        &mut self.male_body,
                        &mut self.male_head,
                        &mut self.female_morph_names,
                        &mut self.male_morph_names,
                    )),
                )?;
                self.config = updater::load_config();
                self.vanilla_catalog = jbm_morphs::load_vanilla_armor_catalog(&updater::jbm_data_dir(), &self.root);
                self.refresh_body_deform();
                self.refresh_armor_deform(true);
                Ok(res)
            }
            "studio_list_controls" => {
                Ok(mcp_bridge::build_controls_catalog(&self.female_morph_names, &self.male_morph_names))
            }
            other => Err(format!("Unknown MCP tool '{other}'")),
        }
    }

    fn render_studio_screenshots(
        &self,
        views: &[String],
        out_dir: &Path,
        width: u32,
        height: u32,
        red_skin: bool,
    ) -> Result<Vec<Value>, String> {
        let (Some(dev), Some(q)) = (&self.wgpu_device, &self.wgpu_queue) else {
            return Err("Live wgpu device not initialized".into());
        };
        let mut render_meshes = Vec::new();
        if self.show_body {
            if let Some(b) = self.active_body() {
                render_meshes.push(Arc::new(build_render_input("body", b, None, true, false, self.textured, red_skin || self.clip_tint, false, [0.0; 4], false)));
            }
        }
        if self.show_head {
            if let Some(h) = self.active_head() {
                render_meshes.push(Arc::new(build_render_input("head", h, None, true, false, self.textured, red_skin || self.clip_tint, false, [0.0; 4], false)));
            }
        }
        if self.show_armor {
            for (ci, comp) in self.armor_set.components.iter().enumerate() {
                if !comp.visible { continue; }
                let hl = if self.show_highlight && comp.highlight_enabled {
                    [comp.highlight_color[0], comp.highlight_color[1], comp.highlight_color[2], self.highlight_strength]
                } else {
                    [0.0; 4]
                };
                render_meshes.push(Arc::new(build_render_input(
                    &format!("comp_{}", comp.id),
                    &comp.workspace.mesh,
                    Some(&comp.workspace.config.material_slots),
                    false,
                    self.armor_set.active_idx == Some(ci),
                    self.textured,
                    false,
                    self.wireframe,
                    hl,
                    self.show_stretch_map,
                )));
            }
        }
        let mut saved = Vec::new();
        for v in views {
            let mut cam = Camera::default();
            cam.frame(v);
            let clean_v: String = v.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
            let p = out_dir.join(format!("studio_{clean_v}.png"));
            render_offscreen_png_with_device(dev, q, width, height, cam, self.lighting, self.show_outline, &render_meshes, &p)?;
            saved.push(json!({ "view": v, "path": p.display().to_string() }));
        }
        Ok(saved)
    }

    fn ensure_active_cage(&mut self) {
        let Some(comp) = self.armor_set.active() else {
            self.active_cage = None;
            return;
        };
        let needs_new = match self.active_cage.as_ref() {
            Some(c) => c.comp_id != comp.id || c.snap_pos.len() != comp.workspace.mesh.working_pos.len(),
            None => true,
        };
        if needs_new {
            let cage = BodyCage::fit_to_workspace(comp.id, &comp.workspace, &self.edit_target);
            self.cage_active_ring = cage.rings.len() / 2;
            self.active_cage = Some(cage);
        }
    }

    fn apply_active_cage_live(&mut self, rebuild_bvh: bool) {
        let Some(cage) = self.active_cage.clone() else { return; };
        let anchor = self.armor_set.active().map(|c| c.anchor).unwrap_or(BodyAnchor::Torso);
        let ref_body = if anchor == BodyAnchor::Head {
            self.active_head().or_else(|| self.active_body()).cloned()
        } else {
            self.active_body().cloned()
        };
        let target = self.edit_target.clone();
        let jbm_f = self.body_mode.is_jbm_f();
        let ss = self.skin_stop_clamp;
        let clr = self.form_clearance_cm;
        if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) {
            cage.apply_to_workspace(ws, ref_body.as_ref(), &target, ss, clr);
            ws.evaluate(jbm_f, &self.sliders, rebuild_bvh);
        }
        if rebuild_bvh {
            self.measure_active_diagnostics();
        }
    }

    fn draw_3d_cage(&self, painter: &egui::Painter, rect: egui::Rect) {
        if self.sculpt_mode != SculptMode::Cage || !self.show_armor || self.active_anim_idx > 0 {
            return;
        }
        let Some(cage) = self.active_cage.as_ref() else { return; };
        let cp = painter.with_clip_rect(rect);
        for (ri, ring) in cage.rings.iter().enumerate() {
            let is_sel = ri == self.cage_active_ring;
            let handles = ring.handle_positions();
            // Label at right side of ring
            if let Some(p_lbl) = self.world_to_screen(rect, handles[0]) {
                cp.text(
                    p_lbl + egui::vec2(10.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    &ring.label,
                    egui::FontId::proportional(if is_sel { 11.5 } else { 10.2 }),
                    if is_sel { GOLD } else { Color32::from_rgba_unmultiplied(165, 220, 232, 200) },
                );
            }
            for (hi, &hp) in handles.iter().enumerate() {
                let Some(sp) = self.world_to_screen(rect, hp) else { continue; };
                let dragging_this = self.cage_dragging == Some((ri, hi));
                let fill = if dragging_this {
                    Color32::WHITE
                } else if hi < 2 {
                    if is_sel { GOLD } else { AQUA }
                } else if hi == 2 {
                    Color32::from_rgb(92, 232, 152) // Front +Y handle (Emerald)
                } else {
                    Color32::from_rgb(245, 134, 108) // Back -Y handle (Coral)
                };
                let r = if dragging_this { 7.5 } else if is_sel { 6.0 } else { 4.8 };
                cp.circle(sp, r, fill, Stroke::new(1.5, Color32::from_rgb(12, 22, 34)));
            }
        }
    }

    fn slice_active_at_plane(&mut self, axis: usize, pos: f32, mode: &str) -> Result<String, String> {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let Some(idx) = self.armor_set.active_idx else {
            return Err("Select an armor piece first to slice along a line.".into());
        };
        let (base_name, src_file, src_group) = {
            let c = &self.armor_set.components[idx];
            (c.name.clone(), c.source_file.clone(), c.set_group.clone())
        };
        let axis_name = match axis { 0 => "X", 1 => "Y", _ => "Z" };
        let (hi_sfx, lo_sfx) = match axis {
            0 => ("Left", "Right"),
            1 => ("Front", "Back"),
            _ => ("Upper", "Lower"),
        };
        let (above_opt, below_opt) = self.armor_set.components[idx].workspace.mesh.slice_at_plane(
            axis,
            pos,
            format!("{base_name}_{hi_sfx}"),
            format!("{base_name}_{lo_sfx}"),
        );
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let body_opt = self.active_body().cloned();

        let msg = match mode {
            "trim_below" => {
                let kept = above_opt.ok_or("Slice line is above the entire mesh — move the line onto the armor first.")?;
                let nt = kept.active_tri_count();
                let c = &mut self.armor_set.components[idx];
                c.workspace.replace_mesh_preserving_config(kept);
                c.workspace.neutral = Default::default();
                if let Some(ref b) = body_opt { c.workspace.project_jbm_morphs_from_body(b, sex); }
                c.workspace.evaluate(jbm_f, &self.sliders, true);
                format!("Cleanly sliced off below {axis_name} = {pos:.1} cm ({nt} tris kept, razor-straight edge).")
            }
            "trim_above" => {
                let kept = below_opt.ok_or("Slice line is below the entire mesh — move the line onto the armor first.")?;
                let nt = kept.active_tri_count();
                let c = &mut self.armor_set.components[idx];
                c.workspace.replace_mesh_preserving_config(kept);
                c.workspace.neutral = Default::default();
                if let Some(ref b) = body_opt { c.workspace.project_jbm_morphs_from_body(b, sex); }
                c.workspace.evaluate(jbm_f, &self.sliders, true);
                format!("Cleanly sliced off above {axis_name} = {pos:.1} cm ({nt} tris kept, razor-straight edge).")
            }
            _ => {
                let (Some(a), Some(b)) = (above_opt, below_opt) else {
                    return Err(format!("Slice line {axis_name} = {pos:.1} cm does not cross the active mesh."));
                };
                let (ta, tb) = (a.active_tri_count(), b.active_tri_count());
                self.armor_set.remove_component(idx);
                for half in [a, b] {
                    let hname = half.name.clone();
                    let an = smart_fit::classify_armor_geometry(&half, &hname);
                    let mut ws = ArmorWorkspace::from_mesh(half, an.default_slot(), sex, None);
                    ws.config.asset_name = hname.clone();
                    if let Some(ref body) = body_opt { ws.project_jbm_morphs_from_body(body, sex); }
                    ws.evaluate(jbm_f, &self.sliders, true);
                    let ni = self.armor_set.add_component(hname, an, src_file.clone(), ws);
                    self.armor_set.components[ni].set_group = src_group.clone();
                }
                format!("Cleanly split '{base_name}' along straight line {axis_name} = {pos:.1} cm -> {hi_sfx} ({ta}t) + {lo_sfx} ({tb}t)!")
            }
        };
        self.skin_cache.clear();
        self.measure_active_diagnostics();
        self.set_status(msg.clone(), false);
        Ok(msg)
    }

    fn region_edit_active(
        &mut self,
        z_band: Option<(f32, f32)>,
        y_band: Option<(f32, f32)>,
        raise_z: f32,
        shrink_cm: f32,
        scale_xy: f32,
        feather_cm: f32,
        skin_stop: bool,
    ) -> Result<String, String> {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let anchor = self.armor_set.active().map(|c| c.anchor).ok_or("No active piece selected.")?;
        let ref_body = if anchor == BodyAnchor::Head {
            self.active_head().or_else(|| self.active_body()).cloned()
        } else {
            self.active_body().cloned()
        };
        let target = self.edit_target.clone();
        let jbm_f = self.body_mode.is_jbm_f();
        let clr = self.form_clearance_cm;
        let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
        if let Some((z1, z2)) = z_band {
            let n = ws.select_region_band(z1, z2, y_band);
            if n == 0 {
                return Err(format!("No triangles found in Z band {z1:.1}..{z2:.1} cm."));
            }
        }
        if ws.mesh.selected_tri_count() == 0 {
            return Err("Paint a region with PaintSel (B) first (or specify a Z band).".into());
        }
        let moved = ws.transform_selected_feathered(
            ref_body.as_ref(),
            &target,
            raise_z,
            shrink_cm,
            scale_xy,
            feather_cm,
            skin_stop,
            clr,
        );
        ws.evaluate(jbm_f, &self.sliders, true);
        self.measure_active_diagnostics();
        let msg = format!(
            "Feathered region edit moved {moved} verts (feather {feather_cm:.1} cm · seam-locked{}).",
            if skin_stop { " · Skin Stop" } else { "" }
        );
        self.set_status(msg.clone(), false);
        Ok(msg)
    }

    fn replace_active_component_mesh(&mut self, path: &Path, auto_fit_if_new_frame: bool) -> Result<String, String> {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        if !path.is_file() {
            return Err(format!("Updated mesh file not found: {}", path.display()));
        }
        let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        let new_mesh = if ext == "zip" && io_fbx::is_3d_asset_zip(path) {
            io_fbx::load_3d_asset_zip(path)?
                .into_iter()
                .next()
                .ok_or_else(|| format!("No 3D mesh found inside '{}'.", path.display()))?
        } else if ext == "fbx" {
            io_fbx::load_fbx(path)?
        } else {
            io_glb::load_glb_or_gltf(path)?
        };
        let nv = new_mesh.base_pos.len();
        let nt = new_mesh.active_tri_count();
        let body_opt = self.active_body().cloned();
        let head_opt = self.active_head().cloned();
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let style = self.fit_style;
        let clr = self.form_clearance_cm;

        let Some(comp) = self.armor_set.active_mut() else {
            return Err("Select an armor piece first before replacing its mesh.".into());
        };
        let cname = comp.name.clone();
        let anchor = comp.anchor;
        let kept_frame = comp.workspace.replace_mesh_preserving_config(new_mesh);
        comp.source_file = Some(path.to_path_buf());

        let action_note = if !kept_frame && auto_fit_if_new_frame {
            if let Some(ref body) = body_opt {
                smart_fit::smart_fit_to_body_styled(
                    &mut comp.workspace,
                    body,
                    head_opt.as_ref(),
                    anchor,
                    sex,
                    jbm_f,
                    &self.sliders,
                    clr,
                    style,
                    true,
                );
                "auto-fitted to body anchor"
            } else {
                comp.workspace.evaluate(jbm_f, &self.sliders, true);
                "loaded (body still loading)"
            }
        } else {
            if let Some(ref body) = body_opt {
                comp.workspace.project_jbm_morphs_from_body(body, sex);
            }
            comp.workspace.evaluate(jbm_f, &self.sliders, true);
            "kept exact placement & JBM dye/shader setup"
        };
        self.skin_cache.clear();
        self.measure_active_diagnostics();
        let fname = path.file_name().unwrap_or_default().to_string_lossy();
        let msg = format!("Updated '{cname}' from '{fname}' ({nv}v, {nt}t) · {action_note}.");
        self.set_status(msg.clone(), false);
        Ok(msg)
    }

    fn replace_active_component_dialog(&mut self) {
        if self.armor_set.active().is_none() {
            self.set_status("Select an armor piece first to replace its 3D mesh.", true);
            return;
        }
        if let Some(p) = rfd::FileDialog::new()
            .add_filter("Updated 3D Armor Mesh (.glb, .gltf, .fbx, Meshy .zip)", &["glb", "gltf", "fbx", "zip"])
            .pick_file()
        {
            if let Err(e) = self.replace_active_component_mesh(&p, true) {
                self.set_status(e, true);
            }
        }
    }

    fn reload_active_component_source(&mut self) -> Result<String, String> {
        let src = self
            .armor_set
            .active()
            .and_then(|c| c.source_file.clone())
            .ok_or("Active piece has no linked source file yet. Use 'Replace Mesh…' to link one.")?;
        self.replace_active_component_mesh(&src, true)
    }

    /// Streamlines oversized Meshy textures (to UE5 power-of-two 512/1024/2048 px via Lanczos3)
    /// and optionally decimates mega-poly meshes down to Dragonwilds game-ready per-slot poly budgets!
    fn optimize_to_game_budget(&mut self, max_tex_dim: u32, do_decimate: bool, all: bool) -> Result<String, String> {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let idxs: Vec<usize> = if all {
            (0..self.armor_set.components.len())
                .filter(|&i| self.armor_set.components[i].visible)
                .collect()
        } else {
            self.armor_set.active_idx.into_iter().collect()
        };
        if idxs.is_empty() {
            return Err("No armor piece loaded to optimize.".into());
        }
        let body_opt = self.active_body().cloned();
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let (mut tex_resized, mut kb_before, mut kb_after, mut tris_before, mut tris_after) = (0usize, 0usize, 0usize, 0usize, 0usize);
        for &i in &idxs {
            let c = &mut self.armor_set.components[i];
            let (rn, kb0, kb1) = c.workspace.mesh.streamline_textures(max_tex_dim);
            tex_resized += rn;
            kb_before += kb0;
            kb_after += kb1;
            let tb = c.workspace.mesh.active_tri_count();
            tris_before += tb;
            let budget = c.anchor.game_tri_budget(max_tex_dim);
            if do_decimate && tb > budget {
                c.workspace.bake_neutral_into_base();
                let ta = c.workspace.mesh.decimate(budget);
                c.workspace.neutral = Default::default();
                c.workspace.morph_edits.clear();
                c.workspace.undo.clear();
                c.workspace.redo.clear();
                if let Some(ref b) = body_opt {
                    c.workspace.project_jbm_morphs_from_body(b, sex);
                }
                c.workspace.evaluate(jbm_f, &self.sliders, true);
                tris_after += ta;
            } else {
                tris_after += tb;
            }
        }
        self.active_cage = None;
        self.skin_cache.clear();
        self.measure_active_diagnostics();
        let saved_mb = kb_before.saturating_sub(kb_after) as f32 / 1024.0;
        let msg = format!(
            "Streamlined {} piece(s) to {max_tex_dim}px Game Budget: {tris_before} -> {tris_after} tris · {tex_resized} tex resized (saved {saved_mb:.1} MB VRAM).",
            idxs.len()
        );
        self.set_status(msg.clone(), false);
        Ok(msg)
    }

    /// Forces full 3D anchor/limb stick-to-body alignment (including angled A-pose arms/hands for
    /// gloves/gauntlets and floor-grounded left/right feet for boots), conforms cleanly, and projects JBM morphs.
    fn stick_to_body_pieces(&mut self, all: bool) -> Result<String, String> {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let Some(body) = self.active_body().cloned() else {
            return Err("Character body model is still loading.".into());
        };
        let head = self.active_head().cloned();
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let style = self.fit_style;
        let clr = self.form_clearance_cm;
        let idxs: Vec<usize> = if all {
            (0..self.armor_set.components.len())
                .filter(|&i| self.armor_set.components[i].visible)
                .collect()
        } else {
            self.armor_set.active_idx.into_iter().collect()
        };
        if idxs.is_empty() {
            return Err("No armor piece loaded to stick to body.".into());
        }
        for &i in &idxs {
            let c = &mut self.armor_set.components[i];
            let rep = smart_fit::smart_fit_to_body_styled(
                &mut c.workspace,
                &body,
                head.as_ref(),
                c.anchor,
                sex,
                jbm_f,
                &self.sliders,
                clr,
                style,
                true,
            );
            if rep.flipped_upright {
                c.flipped_yz = !c.flipped_yz;
            }
        }
        self.active_cage = None;
        self.skin_cache.clear();
        self.measure_active_diagnostics();
        let msg = format!("Stuck {} piece(s) directly to body & limbs (A-pose aligned + JBM morphs projected).", idxs.len());
        self.set_status(msg.clone(), false);
        Ok(msg)
    }

    /// 1-Click Zero-Clip Polish: strips cut/degenerate/stray debris, runs ARAP edge-preserving
    /// anti-warp conform, hard-clamps any remaining skin pokes with Skin Stop, and re-projects M429/M438 morphs!
    fn polish_pieces(&mut self, all: bool) -> Result<String, String> {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let Some(body) = self.active_body().cloned() else {
            return Err("Character body model is still loading.".into());
        };
        let head = self.active_head().cloned();
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let clr = self.form_clearance_cm;
        let rig = self.arap_rigidity;
        let cstr = self.form_strength;
        let det = self.form_preserve_details;
        let iters = self.arap_iters;
        let idxs: Vec<usize> = if all {
            (0..self.armor_set.components.len())
                .filter(|&i| self.armor_set.components[i].visible)
                .collect()
        } else {
            self.armor_set.active_idx.into_iter().collect()
        };
        if idxs.is_empty() {
            return Err("No armor piece loaded to polish.".into());
        }
        let (mut cleaned_tris, mut clamped_verts) = (0usize, 0usize);
        for &i in &idxs {
            let c = &mut self.armor_set.components[i];
            let ref_m = if c.anchor == BodyAnchor::Head { head.as_ref().unwrap_or(&body) } else { &body };
            let (rt, _, _) = c.workspace.cleanup_geometry(true);
            cleaned_tris += rt;
            c.workspace.evaluate(jbm_f, &self.sliders, true);
            smart_fit::apply_arap_warp_free_conform(&mut c.workspace, ref_m, "neutral", clr, rig, cstr, det, iters);
            c.workspace.evaluate(jbm_f, &self.sliders, false);
            clamped_verts += c.workspace.clamp_layer_to_skin(ref_m, "neutral", clr, None);
            c.workspace.project_jbm_morphs_from_body(&body, sex);
            c.workspace.evaluate(jbm_f, &self.sliders, true);
        }
        self.skin_cache.clear();
        self.measure_active_diagnostics();
        let score_note = self
            .last_diagnostics
            .as_ref()
            .map(|d| format!(" · Score {:.0}/100 · Clip {:.1}% · Warp {:.1}%", d.fit_score, d.clipping_pct, d.mean_stretch_pct))
            .unwrap_or_default();
        let msg = format!(
            "Fixed & Polished {} piece(s) (cleaned {cleaned_tris} debris tris, lifted {clamped_verts} clip verts){score_note}.",
            idxs.len()
        );
        self.set_status(msg.clone(), false);
        Ok(msg)
    }

    fn body_mode_str(&self) -> &'static str {
        match self.body_mode {
            BodyMode::VanillaFemale => "vanilla_female",
            BodyMode::JbmFemale => "jbm_female",
            BodyMode::VanillaMale => "vanilla_male",
        }
    }

    fn save_studio_project_to(&mut self, path: &Path) -> Result<String, String> {
        let proj = StudioProject::capture(ProjectCaptureState {
            armor_set: &self.armor_set,
            body_mode: self.body_mode_str(),
            sliders: &self.sliders,
            fit_style: self.fit_style,
            form_clearance_cm: self.form_clearance_cm,
            arap_rigidity: self.arap_rigidity,
            form_strength: self.form_strength,
            form_preserve_details: self.form_preserve_details,
            skin_stop_clamp: self.skin_stop_clamp,
            lighting: self.lighting,
            show_highlight: self.show_highlight,
            highlight_strength: self.highlight_strength,
            show_stretch_map: self.show_stretch_map,
            show_outline: self.show_outline,
            show_skeleton: self.show_skeleton,
        });
        let bytes = proj.save_to_path(path)?;
        self.current_project_path = Some(path.to_path_buf());
        let fname = path.file_name().unwrap_or_default().to_string_lossy();
        let kb = bytes as f32 / 1024.0;
        let msg = format!(
            "Saved project '{}' ({} pcs · {kb:.0} KB — full geometry, sculpts, cuts, colors & settings).",
            fname,
            self.armor_set.components.len()
        );
        self.set_status(msg.clone(), false);
        Ok(msg)
    }

    fn save_studio_project_quick(&mut self) {
        if let Some(p) = self.current_project_path.clone() {
            if let Err(e) = self.save_studio_project_to(&p) {
                self.set_status(e, true);
            }
        } else {
            self.save_studio_project_as_dialog();
        }
    }

    fn save_studio_project_as_dialog(&mut self) {
        let default_name = format!("{}.jbmproj", self.armor_set.name.trim());
        if let Some(p) = rfd::FileDialog::new()
            .set_file_name(default_name)
            .add_filter("JBM Studio Project (.jbmproj)", &["jbmproj"])
            .add_filter("JBM Studio Project JSON (.jbmproj.json)", &["json"])
            .save_file()
        {
            if let Err(e) = self.save_studio_project_to(&p) {
                self.set_status(e, true);
            }
        }
    }

    fn open_studio_project_dialog(&mut self) {
        if let Some(p) = rfd::FileDialog::new()
            .add_filter("JBM Studio Projects (.jbmproj, .jbmproj.json, .jbmset.json)", &["jbmproj", "json"])
            .pick_file()
        {
            let lower = p.to_string_lossy().to_ascii_lowercase();
            if lower.ends_with(".jbmset.json") {
                self.load_armor_set_project(&p);
            } else if let Err(e) = self.load_studio_project_file(&p) {
                self.set_status(e, true);
            }
        }
    }

    fn load_studio_project_file(&mut self, path: &Path) -> Result<String, String> {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let proj = StudioProject::load_from_path(path)?;
        self.body_mode = match proj.body_mode.to_ascii_lowercase().as_str() {
            "vanilla_male" | "male" => BodyMode::VanillaMale,
            "vanilla_female" => BodyMode::VanillaFemale,
            _ => BodyMode::JbmFemale,
        };
        self.sliders = proj.sliders.clone();
        self.fit_style = FitStyle::from_str(&proj.fit_style);
        self.form_clearance_cm = proj.form_clearance_cm.clamp(0.15, 3.0);
        self.arap_rigidity = proj.arap_rigidity.clamp(0.10, 0.98);
        self.form_strength = proj.form_strength.clamp(0.05, 1.0);
        self.form_preserve_details = proj.form_preserve_details.clamp(0.0, 1.0);
        self.skin_stop_clamp = proj.skin_stop_clamp;
        self.lighting = proj.lighting;
        self.show_highlight = proj.show_highlight;
        self.highlight_strength = proj.highlight_strength.clamp(0.15, 1.0);
        self.show_stretch_map = proj.show_stretch_map;
        self.show_outline = proj.show_outline;
        self.show_skeleton = proj.show_skeleton;
        self.refresh_body_deform();

        let body_opt = self.active_body().cloned();
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        self.armor_set = proj.into_armor_set(body_opt.as_ref(), sex, jbm_f);
        self.current_project_path = Some(path.to_path_buf());
        self.skin_cache.clear();
        self.render_cache.clear();
        self.tab = WorkspaceTab::Studio3D;
        if self.sculpt_mode == SculptMode::Orbit && !self.armor_set.components.is_empty() {
            self.sculpt_mode = SculptMode::MoveGizmo;
        }
        self.camera.frame("full");
        self.camera_preset_label = "Full";
        self.measure_active_diagnostics();
        let fname = path.file_name().unwrap_or_default().to_string_lossy();
        let msg = format!(
            "Opened project '{}' ({} pcs, {} tris).",
            fname,
            self.armor_set.components.len(),
            self.armor_set.total_visible_tris()
        );
        self.set_status(msg.clone(), false);
        Ok(msg)
    }

    fn detach_selected_piece(&mut self, custom_name: Option<String>) -> Result<String, String> {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let Some(idx) = self.armor_set.active_idx else {
            return Err("No active piece selected.".into());
        };
        let (src_name, src_file, src_group) = {
            let c = &self.armor_set.components[idx];
            (c.name.clone(), c.source_file.clone(), c.set_group.clone())
        };
        let new_name = custom_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("{src_name}_Part"));
        let detached = self.armor_set.components[idx]
            .workspace
            .detach_selected_as_mesh(new_name.clone())
            .ok_or("No faces painted/selected to detach. Use Smart Paint Select (B) first!")?;

        let nt = detached.active_tri_count();
        let anchor = smart_fit::classify_armor_geometry(&detached, &new_name);
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let body_opt = self.active_body().cloned();
        let mut ws = ArmorWorkspace::from_mesh(detached, anchor.default_slot(), sex, None);
        ws.config.asset_name = new_name.clone();
        if let Some(ref body) = body_opt {
            ws.project_jbm_morphs_from_body(body, sex);
        }
        ws.evaluate(jbm_f, &self.sliders, true);
        let new_idx = self.armor_set.add_component(new_name.clone(), anchor, src_file, ws);
        self.armor_set.components[new_idx].set_group = src_group;
        self.skin_cache.clear();
        let msg = format!("Detached {nt} tris as new selectable piece '{new_name}' ({}).", anchor.label());
        self.set_status(msg.clone(), false);
        Ok(msg)
    }

    fn clean_geometry_pieces(&mut self, remove_tiny_islands: bool, all: bool) -> Result<String, String> {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let idxs: Vec<usize> = if all {
            (0..self.armor_set.components.len()).collect()
        } else {
            self.armor_set.active_idx.into_iter().collect()
        };
        if idxs.is_empty() {
            return Err("No armor piece loaded to clean.".into());
        }
        let body_opt = self.active_body().cloned();
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let (mut rt, mut ri, mut rv) = (0usize, 0usize, 0usize);
        for i in &idxs {
            let c = &mut self.armor_set.components[*i];
            let (t, isl, v) = c.workspace.cleanup_geometry(remove_tiny_islands);
            if let Some(ref body) = body_opt {
                c.workspace.project_jbm_morphs_from_body(body, sex);
            }
            c.workspace.evaluate(jbm_f, &self.sliders, true);
            rt += t;
            ri += isl;
            rv += v;
        }
        self.skin_cache.clear();
        self.measure_active_diagnostics();
        let msg = format!(
            "Cleaned {} piece(s): removed {rt} cut/degenerate/duplicate tris, {ri} tiny debris island(s), compacted {rv} unused verts.",
            idxs.len()
        );
        self.set_status(msg.clone(), false);
        Ok(msg)
    }

    fn clean_clipping_pieces(&mut self, all: bool, clearance_override: Option<f32>) -> Result<String, String> {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let Some(body) = self.active_body().cloned() else {
            return Err("Character body model is still loading.".into());
        };
        let head = self.active_head().cloned();
        let clr = clearance_override.unwrap_or(self.form_clearance_cm).clamp(0.15, 3.0);
        let jbm_f = self.body_mode.is_jbm_f();
        let target = self.edit_target.clone();
        let idxs: Vec<usize> = if all {
            (0..self.armor_set.components.len())
                .filter(|&i| self.armor_set.components[i].visible)
                .collect()
        } else {
            self.armor_set.active_idx.into_iter().collect()
        };
        if idxs.is_empty() {
            return Err("No armor piece loaded.".into());
        }
        let mut total = 0usize;
        for i in &idxs {
            let c = &mut self.armor_set.components[*i];
            let ref_m = if c.anchor == BodyAnchor::Head { head.as_ref().unwrap_or(&body) } else { &body };
            c.workspace.push_undo();
            total += c.workspace.clamp_layer_to_skin(ref_m, &target, clr, None);
            c.workspace.evaluate(jbm_f, &self.sliders, true);
        }
        self.measure_active_diagnostics();
        let msg = format!("Skin-Stop cleaned {total} clipping vertices across {} piece(s) to {clr:.2} cm clearance.", idxs.len());
        self.set_status(msg.clone(), false);
        Ok(msg)
    }

    fn execute_console_line(&mut self, raw: &str) -> Result<String, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(String::new());
        }
        if self.cmd_history.last().map(|s| s.as_str()) != Some(trimmed) {
            self.cmd_history.push(trimmed.to_string());
            if self.cmd_history.len() > 60 {
                self.cmd_history.remove(0);
            }
        }
        self.cmd_hist_idx = None;
        let cmd = match cmd_console::parse_command(trimmed) {
            Ok(c) => c,
            Err(e) => {
                self.cmd_last_output = e.clone();
                self.cmd_last_err = true;
                self.set_status(e.clone(), true);
                return Err(e);
            }
        };
        let res = self.run_studio_command(cmd);
        match &res {
            Ok(msg) => {
                self.cmd_last_output = msg.clone();
                self.cmd_last_err = false;
            }
            Err(e) => {
                self.cmd_last_output = e.clone();
                self.cmd_last_err = true;
                self.set_status(e.clone(), true);
            }
        }
        res
    }

    fn run_studio_command(&mut self, cmd: StudioCommand) -> Result<String, String> {
        let jbm_f = self.body_mode.is_jbm_f();
        match cmd {
            StudioCommand::Help => Ok(cmd_console::CMD_HELP_TEXT.to_string()),
            StudioCommand::List => {
                if self.armor_set.components.is_empty() {
                    return Ok("Scene has 0 armor components. Drop a .glb/.fbx or run 'open <file.jbmproj>'.".into());
                }
                let lines: Vec<String> = self
                    .armor_set
                    .components
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let star = if self.armor_set.active_idx == Some(i) { "*" } else { " " };
                        format!("{star}[{i}] {} ({}, {} tris)", c.name, c.anchor.label(), c.workspace.mesh.active_tri_count())
                    })
                    .collect();
                Ok(lines.join("  |  "))
            }
            StudioCommand::Select(q) => {
                if let Ok(i) = q.parse::<usize>() {
                    if i < self.armor_set.components.len() {
                        self.armor_set.active_idx = Some(i);
                        self.measure_active_diagnostics();
                        let n = self.armor_set.components[i].name.clone();
                        return Ok(format!("Selected [{i}] '{n}'."));
                    }
                    return Err(format!("Index {i} out of range (0..{}).", self.armor_set.components.len()));
                }
                let ql = q.to_ascii_lowercase();
                if let Some(i) = self.armor_set.components.iter().position(|c| c.name.to_ascii_lowercase().contains(&ql)) {
                    self.armor_set.active_idx = Some(i);
                    self.measure_active_diagnostics();
                    let n = self.armor_set.components[i].name.clone();
                    Ok(format!("Selected [{i}] '{n}'."))
                } else {
                    Err(format!("No piece matching '{q}'."))
                }
            }
            StudioCommand::Clean { remove_tiny_islands, all } => self.clean_geometry_pieces(remove_tiny_islands, all),
            StudioCommand::CleanClip { all, clearance_cm } => self.clean_clipping_pieces(all, clearance_cm),
            StudioCommand::StripInnerWall => {
                let Some(body) = self.active_body().cloned() else {
                    return Err("Body model still loading.".into());
                };
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                let n = ws.strip_inner_hollow_wall(&body);
                ws.evaluate(jbm_f, &self.sliders, true);
                self.measure_active_diagnostics();
                let msg = format!("Stripped {n} hidden inward-facing hollow inner-wall triangles (undoable with Ctrl+Z).");
                self.set_status(msg.clone(), false);
                Ok(msg)
            }
            StudioCommand::Polish { all } => self.polish_pieces(all),
            StudioCommand::ReplaceMesh(p) => self.replace_active_component_mesh(Path::new(&p), true),
            StudioCommand::ReloadMesh => self.reload_active_component_source(),
            StudioCommand::DeleteSelected => {
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                let n = ws.delete_selected_faces();
                ws.evaluate(jbm_f, &self.sliders, true);
                let msg = format!("Deleted {n} selected triangles.");
                self.set_status(msg.clone(), false);
                Ok(msg)
            }
            StudioCommand::KeepSelected => {
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                let n = ws.keep_only_selected_faces();
                ws.evaluate(jbm_f, &self.sliders, true);
                let msg = format!("Kept selected faces, cut {n} outer triangles.");
                self.set_status(msg.clone(), false);
                Ok(msg)
            }
            StudioCommand::DetachSelected { name } => self.detach_selected_piece(name),
            StudioCommand::RestoreCut => {
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                ws.restore_cut_faces();
                ws.evaluate(jbm_f, &self.sliders, true);
                let msg = "Restored all cut/deleted triangles.".to_string();
                self.set_status(msg.clone(), false);
                Ok(msg)
            }
            StudioCommand::GrowSelection => {
                let ws = self.active_ws_mut().ok_or("No active piece.")?;
                let n = ws.grow_face_selection();
                Ok(format!("Grew selection by +{n} triangles ({} total).", ws.mesh.selected_tri_count()))
            }
            StudioCommand::InvertSelection => {
                let ws = self.active_ws_mut().ok_or("No active piece.")?;
                let n = ws.invert_face_selection();
                Ok(format!("Inverted selection ({n} triangles selected)."))
            }
            StudioCommand::ClearSelection => {
                let ws = self.active_ws_mut().ok_or("No active piece.")?;
                ws.clear_face_selection();
                Ok("Cleared painted face selection.".into())
            }
            StudioCommand::PinRigid => {
                let ws = self.active_ws_mut().ok_or("No active piece.")?;
                let n = ws.pin_selected_as_rigid_prop();
                if n == 0 {
                    return Err("Paint or Shift+Click a pouch/buckle with PaintSel (B) first before pinning rigid!".into());
                }
                let msg = format!("Pinned {n} vertices as Rigid Prop (moves solidly with 0% squishing!).");
                self.set_status(msg.clone(), false);
                Ok(msg)
            }
            StudioCommand::ClearRigid => {
                let ws = self.active_ws_mut().ok_or("No active piece.")?;
                ws.clear_rigid_props();
                Ok("Cleared all Rigid Prop pins.".into())
            }
            StudioCommand::ClearMask => {
                let ws = self.active_ws_mut().ok_or("No active piece.")?;
                ws.clear_mask();
                Ok("Cleared Freeze Mask.".into())
            }
            StudioCommand::InvertMask => {
                let ws = self.active_ws_mut().ok_or("No active piece.")?;
                ws.invert_mask();
                Ok("Inverted Freeze Mask.".into())
            }
            StudioCommand::BlurMask => {
                let ws = self.active_ws_mut().ok_or("No active piece.")?;
                ws.blur_mask();
                Ok("Blurred/feathered Freeze Mask boundary.".into())
            }
            StudioCommand::Screenshot { view, path } => {
                let dir = path
                    .as_ref()
                    .and_then(|p| Path::new(p).parent().map(Path::to_path_buf))
                    .unwrap_or_else(|| updater::app_data_dir().join("screenshots"));
                let saved = self.render_studio_screenshots(&[view.clone()], &dir, 720, 960, false)?;
                let out_p = saved.first().and_then(|v| v["path"].as_str()).unwrap_or("").to_string();
                let msg = format!("Saved {view} screenshot -> {out_p}");
                self.set_status(msg.clone(), false);
                Ok(msg)
            }
            StudioCommand::SelectBand { z_min, z_max } => {
                let ws = self.active_ws_mut().ok_or("No active piece.")?;
                let n = ws.select_z_band(z_min, z_max);
                Ok(format!("Selected {n} triangles in Z band {z_min:.1}..{z_max:.1} cm."))
            }
            StudioCommand::RegionEdit { raise_z, shrink_cm, scale_xy, feather_cm } => {
                self.region_edit_active(None, None, raise_z, shrink_cm, scale_xy, feather_cm, self.skin_stop_clamp)
            }
            StudioCommand::SlicePlane { axis, pos, mode } => self.slice_active_at_plane(axis, pos, &mode),
            StudioCommand::SmartFit { style, all } => {
                if let Some(st) = style {
                    self.fit_style = st;
                }
                if all {
                    self.smart_fit_entire_set();
                } else {
                    self.auto_fit_active_component();
                }
                Ok(self.status_msg.clone())
            }
            StudioCommand::Arap { rigidity, clearance_cm, all } => {
                if let Some(r) = rigidity { self.arap_rigidity = r; }
                if let Some(c) = clearance_cm { self.form_clearance_cm = c; }
                if all {
                    self.execute_live_mcp_tool("studio_conform_arap", json!({ "fit_all": true }))?;
                    Ok("Ran ARAP Anti-Warp Conform on all visible pieces.".into())
                } else {
                    self.run_arap_conform_active();
                    Ok(self.status_msg.clone())
                }
            }
            StudioCommand::FormShape => {
                self.run_form_shape_active();
                Ok(self.status_msg.clone())
            }
            StudioCommand::RestoreDetails => {
                self.run_restore_details_active();
                Ok(self.status_msg.clone())
            }
            StudioCommand::Snap(anchor) => {
                if self.active_anim_idx > 0 { self.reset_to_rest_pose(); }
                let sex = self.body_mode.sex();
                let male = self.body_mode == BodyMode::VanillaMale;
                let style = self.fit_style;
                let body_opt = self.active_body().cloned();
                let head_opt = self.active_head().cloned();
                let comp = self.armor_set.active_mut().ok_or("No active piece.")?;
                comp.anchor = anchor;
                if let Some(ref body) = body_opt {
                    let rep = smart_fit::smart_fit_to_body_styled(
                        &mut comp.workspace, body, head_opt.as_ref(), anchor, sex, jbm_f, &self.sliders, self.form_clearance_cm, style, true,
                    );
                    self.last_diagnostics = Some(rep.diagnostics);
                } else {
                    let (tmin, tmax, fit_w) = anchor.target_box(male);
                    comp.workspace.push_undo();
                    comp.workspace.snap_to_box(tmin, tmax, fit_w);
                    comp.workspace.evaluate(jbm_f, &self.sliders, true);
                }
                self.frame_anchor(anchor);
                let msg = format!("Snapped & fitted active piece to {}.", anchor.label());
                self.set_status(msg.clone(), false);
                Ok(msg)
            }
            StudioCommand::Decimate(tris) => {
                if self.active_anim_idx > 0 { self.reset_to_rest_pose(); }
                let sex = self.body_mode.sex();
                let body_opt = self.active_body().cloned();
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                let before = ws.mesh.active_tri_count();
                ws.bake_neutral_into_base();
                let after = ws.mesh.decimate(tris);
                ws.neutral = Default::default();
                ws.morph_edits.clear();
                ws.undo.clear();
                ws.redo.clear();
                if let Some(ref b) = body_opt {
                    ws.project_jbm_morphs_from_body(b, sex);
                }
                ws.evaluate(jbm_f, &self.sliders, true);
                self.skin_cache.clear();
                let msg = format!("Decimated {before} -> {after} tris & re-projected JBM morphs.");
                self.set_status(msg.clone(), false);
                Ok(msg)
            }
            StudioCommand::OptimizeBudget { max_tex_dim, decimate, all } => {
                self.optimize_to_game_budget(max_tex_dim, decimate, all)
            }
            StudioCommand::StickToBody { all } => {
                self.stick_to_body_pieces(all)
            }
            StudioCommand::SplitParts => {
                self.split_active_into_parts();
                Ok(self.status_msg.clone())
            }
            StudioCommand::Bake => {
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                ws.push_undo();
                ws.bake_neutral_into_base();
                ws.evaluate(jbm_f, &self.sliders, true);
                Ok("Baked neutral transforms & sculpt deltas into base geometry.".into())
            }
            StudioCommand::Mirror => {
                let idx = self.armor_set.active_idx.ok_or("No active piece.")?;
                let ni = self.armor_set.mirror_component_lr(idx).ok_or("Could not mirror component.")?;
                self.refresh_armor_deform(true);
                let n = self.armor_set.components[ni].name.clone();
                Ok(format!("Created mirrored L/R twin '{n}'."))
            }
            StudioCommand::CenterX => {
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                ws.push_undo();
                ws.neutral.translate[0] = -ws.mesh.center.x;
                ws.evaluate(jbm_f, &self.sliders, true);
                Ok("Centered active piece on X = 0.".into())
            }
            StudioCommand::Upright => {
                let comp = self.armor_set.active_mut().ok_or("No active piece.")?;
                comp.flipped_yz = !comp.flipped_yz;
                comp.workspace.mesh.flip_yz_upright();
                comp.workspace.evaluate(jbm_f, &self.sliders, true);
                Ok("Flipped Y <-> Z upright.".into())
            }
            StudioCommand::Move(v) => {
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                ws.push_undo();
                ws.neutral.translate[0] += v[0];
                ws.neutral.translate[1] += v[1];
                ws.neutral.translate[2] += v[2];
                ws.evaluate(jbm_f, &self.sliders, true);
                Ok(format!("Moved by ({:.1}, {:.1}, {:.1}) cm.", v[0], v[1], v[2]))
            }
            StudioCommand::Rotate(r) => {
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                ws.push_undo();
                for k in 0..3 { ws.neutral.rotate_deg[k] = (ws.neutral.rotate_deg[k] + r[k]) % 360.0; }
                ws.evaluate(jbm_f, &self.sliders, true);
                Ok(format!("Rotated by ({:.0}°, {:.0}°, {:.0}°).", r[0], r[1], r[2]))
            }
            StudioCommand::Scale(s) => {
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                ws.push_undo();
                for k in 0..3 { ws.neutral.scale[k] = (ws.neutral.scale[k] * s[k]).clamp(0.05, 4.0); }
                ws.evaluate(jbm_f, &self.sliders, true);
                Ok(format!("Scaled by ({:.2}, {:.2}, {:.2}).", s[0], s[1], s[2]))
            }
            StudioCommand::Inflate(cm) => {
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                ws.push_undo();
                ws.neutral.inflate = (ws.neutral.inflate + cm).clamp(-4.0, 6.0);
                let cur = ws.neutral.inflate;
                ws.evaluate(jbm_f, &self.sliders, true);
                Ok(format!("Inflate now {:.2} cm.", cur))
            }
            StudioCommand::BodyMode(bm) => {
                self.body_mode = match bm.as_str() {
                    "vanilla_male" => BodyMode::VanillaMale,
                    "vanilla_female" => BodyMode::VanillaFemale,
                    _ => BodyMode::JbmFemale,
                };
                self.refresh_body_deform();
                self.refresh_armor_deform(true);
                Ok(format!("Switched character body to {bm}."))
            }
            StudioCommand::MorphPreset(p) => {
                mcp_bridge::apply_morph_preset_map(&mut self.sliders, &p);
                self.refresh_body_deform();
                self.refresh_armor_deform(true);
                Ok(format!("Applied morph preset '{p}'."))
            }
            StudioCommand::SetToggle { key, val } => {
                let next = match key.as_str() {
                    "highlight" => { self.show_highlight = val.unwrap_or(!self.show_highlight); self.show_highlight }
                    "stretch" => { self.show_stretch_map = val.unwrap_or(!self.show_stretch_map); self.show_stretch_map }
                    "outline" => { self.show_outline = val.unwrap_or(!self.show_outline); self.show_outline }
                    "skeleton" => { self.show_skeleton = val.unwrap_or(!self.show_skeleton); self.show_skeleton }
                    "skin_stop" => { self.skin_stop_clamp = val.unwrap_or(!self.skin_stop_clamp); self.skin_stop_clamp }
                    _ => return Err(format!("Unknown toggle '{key}'")),
                };
                Ok(format!("{key} = {}", if next { "ON" } else { "OFF" }))
            }
            StudioCommand::Camera(cam) => {
                self.camera.frame(&cam);
                Ok(format!("Camera framed to '{cam}'."))
            }
            StudioCommand::Measure => {
                self.measure_active_diagnostics();
                if let Some(ref d) = self.last_diagnostics {
                    Ok(format!(
                        "Fit Score {:.0}/100 · Clip {:.1}% · Mean Warp {:.1}% · Max Warp {:.1}% · Gap {:.2} cm",
                        d.fit_score, d.clipping_pct, d.mean_stretch_pct, d.max_stretch_pct, d.mean_clearance_cm
                    ))
                } else {
                    Err("Load an armor piece and wait for body to measure.".into())
                }
            }
            StudioCommand::Save { path } => {
                if let Some(p) = path {
                    self.save_studio_project_to(Path::new(&p))
                } else if let Some(p) = self.current_project_path.clone() {
                    self.save_studio_project_to(&p)
                } else {
                    self.save_studio_project_as_dialog();
                    Ok("Opened Save Project dialog.".into())
                }
            }
            StudioCommand::Load(path) => self.load_studio_project_file(Path::new(&path)),
            StudioCommand::Export(p) => {
                let out_path = PathBuf::from(&p);
                let ws = self.active_ws().ok_or("No active piece to export.")?;
                let (nv, nt, nm) = io_glb::export_glb_and_config(ws, &out_path)?;
                let msg = format!("Exported {} ({nv}v, {nt}t, {nm} morphs).", out_path.display());
                self.set_status(msg.clone(), false);
                Ok(msg)
            }
            StudioCommand::Undo => {
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                if ws.do_undo() {
                    ws.evaluate(jbm_f, &self.sliders, true);
                    Ok("Undid last edit.".into())
                } else {
                    Ok("Nothing to undo.".into())
                }
            }
            StudioCommand::Redo => {
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece.")?;
                if ws.do_redo() {
                    ws.evaluate(jbm_f, &self.sliders, true);
                    Ok("Redid edit.".into())
                } else {
                    Ok("Nothing to redo.".into())
                }
            }
            StudioCommand::ClearAll => {
                self.stash_current_mod_workspace();
                self.armor_set.components.clear();
                self.armor_set.active_idx = None;
                self.current_project_path = None;
                self.skin_cache.clear();
                self.last_diagnostics = None;
                let msg = "Cleared all armor pieces from scene.".to_string();
                self.set_status(msg.clone(), false);
                Ok(msg)
            }
        }
    }

    fn run_fit_script(&mut self, script: &FitScript) -> Result<Value, String> {
        let mut logs = Vec::new();
        for (idx, step) in script.steps.iter().enumerate() {
            let (tname, targs) = mcp_bridge::script_step_to_tool(step);
            self.execute_live_mcp_tool(tname, targs)
                .map_err(|e| format!("Step {} ({tname}) failed: {e}", idx + 1))?;
            let line = format!("[{}/{}] {} -> ok", idx + 1, script.steps.len(), tname);
            logs.push(line.clone());
            self.mcp_log.push(line);
        }
        if self.mcp_log.len() > 40 {
            let drain = self.mcp_log.len() - 40;
            self.mcp_log.drain(..drain);
        }
        self.measure_active_diagnostics();
        let state = self.execute_live_mcp_tool("studio_get_state", json!({}))?;
        self.set_status(format!("Ran script '{}' ({} steps completed).", script.name, script.steps.len()), false);
        Ok(json!({ "script": script.name, "steps_ok": logs.len(), "logs": logs, "state": state }))
    }

    fn split_active_into_parts(&mut self) {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let Some(idx) = self.armor_set.active_idx else { return; };
        let Some(comp) = self.armor_set.components.get(idx) else { return; };
        let base_name = comp.name.clone();
        let src_file = comp.source_file.clone();
        let parts = smart_fit::split_armor_into_parts(&comp.workspace.mesh, &base_name);
        if parts.len() < 2 {
            self.set_status("Mesh could not be split into multiple distinct armor parts.", true);
            return;
        }
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let body_opt = self.active_body().cloned();
        let count = parts.len();
        self.armor_set.remove_component(idx);
        for (pname, anchor, mesh) in parts {
            let mut ws = ArmorWorkspace::from_mesh(mesh, anchor.default_slot(), sex, None);
            ws.config.asset_name = pname.clone();
            if let Some(ref body) = body_opt {
                ws.project_jbm_morphs_from_body(body, sex);
            }
            ws.evaluate(jbm_f, &self.sliders, true);
            self.armor_set.add_component(pname, anchor, src_file.clone(), ws);
        }
        self.skin_cache.clear();
        self.sculpt_mode = SculptMode::MoveGizmo;
        self.camera.frame("full");
        self.camera_preset_label = "Full";
        self.set_status(
            format!("Split '{base_name}' into {count} selectable parts! Click & drag any piece in the viewport or click Smart Fit Set."),
            false,
        );
    }

    fn run_form_shape_active(&mut self) {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let Some(anchor) = self.armor_set.active().map(|c| c.anchor) else { return; };
        let ref_body = if anchor == BodyAnchor::Head {
            self.active_head().or_else(|| self.active_body()).cloned()
        } else {
            self.active_body().cloned()
        };
        let Some(body) = ref_body else {
            self.set_status("Character body model is still loading.", true);
            return;
        };
        let morph_body = self.active_body().cloned();
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let target = self.edit_target.clone();
        let (clr, strg, reach, det) = (
            self.form_clearance_cm,
            self.form_strength,
            self.form_max_pull_cm,
            self.form_preserve_details,
        );
        if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) {
            let moved = ws.form_shape_to_body(&body, &target, clr, strg, reach, det);
            if target == "neutral" {
                if let Some(ref mb) = morph_body {
                    ws.project_jbm_morphs_from_body(mb, sex);
                }
            }
            ws.evaluate(jbm_f, &self.sliders, true);
            self.skin_cache.clear();
            self.set_status(
                format!(
                    "Form Shape seated {moved} vertices onto body ({clr:.2} cm clearance, {:.0}% details preserved).",
                    det * 100.0
                ),
                false,
            );
        }
    }

    fn run_restore_details_active(&mut self) {
        if self.active_anim_idx > 0 {
            self.reset_to_rest_pose();
        }
        let target = self.edit_target.clone();
        let jbm_f = self.body_mode.is_jbm_f();
        if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) {
            let restored = ws.restore_all_details(&target, 0.85);
            ws.evaluate(jbm_f, &self.sliders, true);
            self.set_status(format!("Restored crisp original surface details on {restored} vertices."), false);
        }
    }

    fn handle_dropped_path(&mut self, path: PathBuf) {
        if self.busy {
            self.set_status("Please wait for the current conversion to finish.", true);
            return;
        }
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        let fname = path.file_name().unwrap_or_default().to_string_lossy().to_string();

        if fname.to_ascii_lowercase().ends_with(".jbmanim.json") {
            self.import_animation_file(&path);
            return;
        }
        if fname.to_ascii_lowercase().ends_with(".jbmscript.json") {
            match scripting::load_script_file(&path) {
                Ok(sc) => {
                    self.script_editor_text = serde_json::to_string_pretty(&sc).unwrap_or_default();
                    self.inspector = InspectorTab::ScriptMcp;
                    if let Err(e) = self.run_fit_script(&sc) {
                        self.set_status(e, true);
                    }
                }
                Err(e) => self.set_status(e, true),
            }
            return;
        }
        let lower_fname = fname.to_ascii_lowercase();
        if lower_fname.ends_with(".jbmproj") || lower_fname.ends_with(".jbmproj.json") {
            if let Err(e) = self.load_studio_project_file(&path) {
                self.set_status(e, true);
            }
            return;
        }
        if lower_fname.ends_with(".jbmset.json") {
            self.load_armor_set_project(&path);
            return;
        }
        if fname.ends_with(".jbm-source.json") {
            match conversion::import(&self.root, &path) {
                Ok(()) => self.set_status("RBBB source profile enabled.", false),
                Err(e) => self.set_status(e, true),
            }
            return;
        }
        if ext == "txt" {
            if let Some(ref mut inp) = self.mod_input {
                match inp.set_license(&self.root, Some(path)) {
                    Ok(()) => self.set_status("Custom modder license attached.", false),
                    Err(e) => self.set_status(e, true),
                }
            } else {
                self.set_status("Drop a mod ZIP before attaching a license .txt.", true);
            }
            return;
        }
        if matches!(ext.as_str(), "glb" | "gltf") {
            // Single-pass load: automatically keeps multi-node armor sets as separate grabbable parts!
            match io_glb::load_glb_or_gltf_parts(&path) {
                Ok(parts) => {
                    let multi = parts.len() > 1;
                    let n_parts = parts.len();
                    for mesh in parts {
                        self.ingest_raw_3d_mesh(&path, mesh);
                    }
                    if multi {
                        self.camera.frame("full");
                        self.camera_preset_label = "Full";
                        self.set_status(
                            format!("Imported {n_parts} armor parts from '{}'. Click & drag any piece or click Smart Fit Set!", fname),
                            false,
                        );
                    }
                    if let Ok(clips) = load_glb_animations(&path) {
                        let n = clips.len();
                        self.animations.extend(clips);
                        self.set_status(format!("{} (+ {n} animation clip(s))", self.status_msg), false);
                    }
                }
                Err(mesh_err) => {
                    if load_glb_animations(&path).is_ok() {
                        self.import_animation_file(&path);
                    } else {
                        self.set_status(format!("Failed to load 3D file: {mesh_err}"), true);
                    }
                }
            }
            return;
        }
        if ext == "fbx" {
            match io_fbx::load_fbx(&path) {
                Ok(mesh) => self.ingest_raw_3d_mesh(&path, mesh),
                Err(e) => self.set_status(format!("Failed to load FBX file: {e}"), true),
            }
            return;
        }
        if ext == "zip" && io_fbx::is_3d_asset_zip(&path) {
            match io_fbx::load_3d_asset_zip(&path) {
                Ok(parts) => {
                    let n_parts = parts.len();
                    let tex_bound: usize = parts
                        .iter()
                        .map(|m| m.materials.iter().filter(|mat| mat.texture.is_some()).count())
                        .sum();
                    for mesh in parts {
                        self.ingest_raw_3d_mesh(&path, mesh);
                    }
                    if n_parts > 1 {
                        self.camera.frame("full");
                        self.camera_preset_label = "Full";
                    }
                    self.set_status(
                        format!(
                            "Imported Meshy/3D ZIP '{}' ({n_parts} piece(s), {tex_bound} texture(s) bound) · Drag armor or click Smart Fit!",
                            fname
                        ),
                        false,
                    );
                }
                Err(e) => self.set_status(format!("Failed to load 3D ZIP '{}': {e}", fname), true),
            }
            return;
        }
        // Otherwise treat as Dragonwilds mod ZIP / folder / trio
        self.inspect_mod_archive(path);
    }

    fn ingest_raw_3d_mesh(&mut self, path: &Path, mesh: Mesh3D) {
        self.stash_current_mod_workspace();
        let comp_name = if !mesh.name.trim().is_empty() && mesh.name != "CustomArmor" {
            mesh.name.clone()
        } else {
            path.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "CustomArmor".into())
        };
        let anchor = smart_fit::classify_armor_geometry(&mesh, &comp_name);
        let slot = anchor.default_slot();
        let sex = self.body_mode.sex();
        let male = self.body_mode == BodyMode::VanillaMale;
        let jbm_f = self.body_mode.is_jbm_f();
        let nv = mesh.base_pos.len();
        let nt = mesh.active_tri_count();
        let mut ws = ArmorWorkspace::from_mesh(mesh, slot, sex, None);
        ws.config.asset_name = comp_name.clone();

        // Check if mesh is already accurately placed in Dragonwilds cm world space vs external (Meshy/Blender/etc.)
        let (tmin, tmax, fit_w) = anchor.target_box(male);
        let t_center = (tmin + tmax) * 0.5;
        let t_h = (tmax.z - tmin.z).max(1.0);
        let cur_h = ws.mesh.bounds.extent().z.max(1e-3);
        let h_ratio = cur_h / t_h;
        let needs_smart_align = (ws.mesh.center - t_center).len() > 28.0 || h_ratio < 0.55 || h_ratio > 1.85;
        let body_opt = self.active_body().cloned();
        let head_opt = self.active_head().cloned();

        if needs_smart_align {
            if let Some(ref body) = body_opt {
                smart_fit::smart_fit_to_body(
                    &mut ws,
                    body,
                    head_opt.as_ref(),
                    anchor,
                    sex,
                    jbm_f,
                    &self.sliders,
                    self.form_clearance_cm,
                    false,
                );
                ws.bake_neutral_into_base();
            } else {
                ws.snap_to_box(tmin, tmax, fit_w);
                ws.bake_neutral_into_base();
            }
        } else if let Some(ref body) = body_opt {
            ws.project_jbm_morphs_from_body(body, sex);
        }
        ws.evaluate(jbm_f, &self.sliders, true);
        let nm = ws.mesh.morphs.len();
        let idx = self.armor_set.add_component(comp_name.clone(), anchor, Some(path.to_path_buf()), ws);
        let det_set = self.armor_set.components[idx].set_group.clone();
        self.decimate_target_tris = (nt / 3).clamp(2_000, 20_000);
        self.tab = WorkspaceTab::Studio3D;
        self.edit_target = "neutral".into();
        // Switch straight into Move (W) mode so users can immediately click & drag any armor piece onto the body!
        if self.sculpt_mode == SculptMode::Orbit {
            self.sculpt_mode = SculptMode::MoveGizmo;
        }
        self.frame_anchor(anchor);
        self.measure_active_diagnostics();
        self.set_status(
            format!(
                "Imported '{comp_name}' -> Set '{det_set}' ({nv}v, {nt}t, {nm} morphs) · {} · Drag armor directly or click Smart Fit!",
                anchor.label()
            ),
            false,
        );
    }

    fn load_armor_set_project(&mut self, path: &Path) {
        let saved = match ArmorSet::load_project_meta(path) {
            Ok(s) => s,
            Err(e) => {
                self.set_status(e, true);
                return;
            }
        };
        let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let body_opt = self.active_body().cloned();

        let mut new_set = ArmorSet::default();
        new_set.name = saved.name;
        let mut loaded_n = 0usize;
        let mut missing_n = 0usize;

        for sc in saved.components {
            let Some(src_str) = sc.source_file else {
                missing_n += 1;
                continue;
            };
            let p_raw = PathBuf::from(&src_str);
            let p = if p_raw.is_file() {
                p_raw
            } else {
                base_dir.join(p_raw.file_name().unwrap_or_default())
            };
            if !p.is_file() {
                missing_n += 1;
                continue;
            }
            let ext = p.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            let res = if ext == "zip" && io_fbx::is_3d_asset_zip(&p) {
                io_fbx::load_3d_asset_zip(&p).and_then(|mut v| v.pop().ok_or_else(|| "Empty 3D ZIP".into()))
            } else if ext == "fbx" {
                io_fbx::load_fbx(&p)
            } else {
                io_glb::load_glb_or_gltf(&p)
            };
            let Ok(mut mesh) = res else {
                missing_n += 1;
                continue;
            };
            if sc.flipped_yz {
                mesh.flip_yz_upright();
            }
            if sc.mirrored_x {
                mesh = mesh.mirror_x_copy(sc.name.clone());
            }
            let mut ws = ArmorWorkspace::from_mesh(mesh, sc.slot, sex, None);
            ws.config.asset_name = sc.name.clone();
            ws.config.jiggle_enabled = sc.jiggle_enabled;
            ws.config.hide_hair = sc.hide_hair;
            if !sc.material_slots.is_empty() {
                ws.config.material_slots = sc.material_slots;
            }
            ws.neutral.translate = sc.translate;
            ws.neutral.rotate_deg = sc.rotate_deg;
            ws.neutral.scale = sc.scale;
            ws.neutral.inflate = sc.inflate;
            if let Some(ref body) = body_opt {
                ws.project_jbm_morphs_from_body(body, sex);
            }
            ws.evaluate(jbm_f, &self.sliders, true);
            let idx = new_set.add_component(sc.name, sc.anchor, Some(p), ws);
            new_set.components[idx].visible = sc.visible;
            new_set.components[idx].highlight_color = sc.highlight_color;
            new_set.components[idx].mirrored_x = sc.mirrored_x;
            new_set.components[idx].flipped_yz = sc.flipped_yz;
            loaded_n += 1;
        }
        self.armor_set = new_set;
        self.tab = WorkspaceTab::Studio3D;
        self.camera.frame("full");
        self.set_status(
            if missing_n > 0 {
                format!("Loaded Armor Set ({loaded_n} components, {missing_n} missing source files).")
            } else {
                format!("Loaded Armor Set '{}' ({loaded_n} components).", self.armor_set.name)
            },
            missing_n > 0 && loaded_n == 0,
        );
    }

    fn inspect_mod_archive(&mut self, path: PathBuf) {
        self.busy = true;
        self.mod_input = None;
        self.mod_rows.clear();
        self.chosen_ids.clear();
        self.rigid_keys.clear();
        self.hide_hair_keys.clear();
        self.saved_mod_workspaces.clear();
        self.output_zip = None;
        self.comparisons.clear();
        self.tab = WorkspaceTab::ModConverter;
        self.set_status("Scanning mod archive and checking rigs…", false);
        let root = self.root.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = std::panic::catch_unwind(|| conversion::inspect(&root, path))
                .unwrap_or_else(|_| Err("Scanner crashed.".into()));
            let _ = tx.send(BgMsg::ModInspected(res));
        });
    }

    fn open_mod_piece_in_3d(&mut self, row: &Value) {
        let Some(inp_clone) = self.mod_input.clone() else { return; };
        let sel = inp_clone.selection();
        let slot = ArmorSlot::from_str(row["slot"].as_str().unwrap_or("Torso"));
        let details = &sel["batch"]["details"];
        let find_mesh = |sex_key: &str| -> Option<String> {
            let link = row[sex_key].as_str().unwrap_or("");
            if !link.is_empty() {
                if let Some(m) = details.get(link).and_then(|d| d["mesh"].as_str()) {
                    return Some(m.to_string());
                }
            }
            sel["details"]
                .get(if sex_key == "male" { "Male" } else { "Female" })
                .and_then(|d| d["mesh"].as_str())
                .map(String::from)
        };
        let want_m = self.body_mode == BodyMode::VanillaMale;
        let (mesh_path, sex) = if want_m {
            if let Some(m) = find_mesh("male") { (m, 'M') }
            else if let Some(f) = find_mesh("female") { (f, 'F') }
            else { self.set_status("No readable cooked mesh for this item.", true); return; }
        } else {
            if let Some(f) = find_mesh("female") { (f, 'F') }
            else if let Some(m) = find_mesh("male") { (m, 'M') }
            else { self.set_status("No readable cooked mesh for this item.", true); return; }
        };
        if sex == 'M' {
            self.body_mode = BodyMode::VanillaMale;
        } else if self.body_mode == BodyMode::VanillaMale {
            self.body_mode = BodyMode::JbmFemale;
        }
        self.refresh_body_deform();
        self.stash_current_mod_workspace();
        self.tab = WorkspaceTab::Studio3D;
        self.camera.frame(match slot {
            ArmorSlot::Head => "head",
            ArmorSlot::Legs => "legs",
            ArmorSlot::Torso => "torso",
        });
        if let Some(cached) = self.saved_mod_workspaces.get(&mesh_path).cloned() {
            if let Some(pos) = self.armor_set.components.iter().position(|c| c.workspace.source_mod_mesh_path.as_deref() == Some(mesh_path.as_str())) {
                self.armor_set.active_idx = Some(pos);
            } else {
                let anchor = match slot { ArmorSlot::Head => BodyAnchor::Head, ArmorSlot::Legs => BodyAnchor::Legs, ArmorSlot::Torso => BodyAnchor::Torso };
                let label = row["name"].as_str().unwrap_or(&cached.mesh.name).to_string();
                self.armor_set.add_component(label, anchor, None, cached);
            }
            self.refresh_armor_deform(true);
            self.set_status(format!("Editing {} in 3D Fit Studio.", row["name"].as_str().unwrap_or("armour")), false);
            return;
        }
        let label = row["name"].as_str().unwrap_or("Armour").to_string();
        self.armor_loading = true;
        self.set_status(format!("Loading cooked mesh {label}…"), false);
        let root = self.root.clone();
        let tx = self.tx.clone();
        let slot_str = slot.as_str().to_string();
        let sex_str = sex.to_string();
        thread::spawn(move || {
            let res = (|| -> Result<(Mesh3D, String, char, ArmorSlot, String, Vec<(usize, String)>), String> {
                let (out_file, meta) = conversion::preview_armor(&root, &inp_clone, &mesh_path, &sex_str, &slot_str)?;
                let bytes = fs::read(&out_file).map_err(|e| format!("Read armor jbm3: {e}"))?;
                let mut meshes = parse_jbm3(&bytes)?;
                let mesh = meshes.pop().ok_or("Empty armor preview")?;
                let mat_params: Vec<(usize, String)> = meta["materialParams"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| {
                        let s = m["slot"].as_u64()? as usize;
                        let p = m["colorParam"].as_str()?.to_string();
                        if p.is_empty() { None } else { Some((s, p)) }
                    })
                    .collect();
                Ok((mesh, mesh_path, sex, slot, label, mat_params))
            })();
            let _ = tx.send(BgMsg::ArmorMeshLoaded(res));
        });
    }

    /// Loads ALL pieces of a detected Armor Set (Head + Torso + Legs) straight from the dropped
    /// Pak Trio / Mod ZIP into the live 3D Studio together on the JBM body!
    fn open_mod_set_in_3d(&mut self, set_name: &str, rows: &[Value]) {
        if rows.is_empty() {
            return;
        }
        self.stash_current_mod_workspace();
        self.armor_set = ArmorSet::default();
        self.armor_set.name = set_name.to_string();
        self.slider_sweep_results.clear();
        self.tab = WorkspaceTab::Studio3D;
        self.camera.frame("full");
        self.camera_preset_label = "Full";
        for row in rows {
            self.open_mod_piece_in_3d(row);
        }
        self.set_status(
            format!("Loading full set '{set_name}' ({} piece(s)) into 3D Studio…", rows.len()),
            false,
        );
    }

    /// 1-click "Auto Apply JBM Body & Dye Channels" inside 3D Studio:
    /// 1. Ensures JBM Female body preview (unless all loaded meshes are male-only),
    /// 2. Projects JBM_F_StandardShape + all M429/M438 morph sliders onto every visible piece,
    /// 3. Auto-cleans JBM Standard clipping into `morph_edits["JBM_F_StandardShape"]` (neutral stays 100% vanilla!),
    /// 4. Auto-assigns JBM Dye Channels (1..4) + UE5 color parameter names on all material slots,
    /// 5. Runs a live All-Slider Clipping Sweep so players immediately see how every slider behaves!
    fn auto_apply_jbm_and_dyes_in_studio(&mut self) {
        if self.armor_set.components.is_empty() {
            self.set_status("Drop a Pak Trio, Mod ZIP, or 3D mesh first to apply JBM + Dye.", true);
            return;
        }
        let all_male = self
            .armor_set
            .components
            .iter()
            .filter(|c| c.visible)
            .all(|c| c.workspace.config.sex == 'M');
        if all_male {
            self.body_mode = BodyMode::VanillaMale;
        } else {
            self.body_mode = BodyMode::JbmFemale;
        }
        self.refresh_body_deform();
        let Some(body_template) = (if self.body_mode == BodyMode::VanillaMale {
            self.male_body.clone()
        } else {
            self.female_body.clone()
        }) else {
            self.set_status("Dragonwilds body models are still loading…", true);
            return;
        };
        let sex = self.body_mode.sex();
        let jbm_f = self.body_mode.is_jbm_f();
        let clr = self.form_clearance_cm.clamp(0.35, 1.5);
        let mut pieces_done = 0usize;
        let mut total_morphs = 0usize;
        let mut total_slots = 0usize;
        let mut std_fixed = 0usize;

        for comp in &mut self.armor_set.components {
            if !comp.visible { continue; }
            comp.workspace.push_undo();
            comp.workspace.project_jbm_morphs_from_body(&body_template, sex);
            if jbm_f {
                std_fixed += comp.workspace.auto_fix_slider_clipping(
                    &body_template,
                    true,
                    "JBM_F_StandardShape",
                    1.0,
                    clr,
                );
            }
            total_slots += comp.workspace.auto_assign_jbm_dyes(&[]);
            comp.workspace.evaluate(jbm_f, &self.sliders, true);
            total_morphs = total_morphs.max(comp.workspace.mesh.morphs.len());
            pieces_done += 1;
        }
        self.refresh_armor_deform(true);
        self.run_slider_sweep();
        let flagged = self.slider_sweep_results.iter().filter(|r| r.clipping_verts > 0).count();
        self.set_status(
            format!(
                "⚡ Auto JBM + Dye applied to {pieces_done} piece(s): {total_morphs} morphs · {total_slots} dye slots · {std_fixed} JBM-fit verts cleaned · {flagged} slider(s) flagged."
            ),
            false,
        );
    }

    /// Sweeps ALL JBM body sliders (+100%) on the active armor piece against the live body BVH.
    fn run_slider_sweep(&mut self) {
        let Some(body_template) = (if self.body_mode == BodyMode::VanillaMale {
            self.male_body.clone()
        } else {
            self.female_body.clone()
        }) else {
            return;
        };
        let jbm_f = self.body_mode.is_jbm_f();
        let names = if self.body_mode == BodyMode::VanillaMale {
            self.male_morph_names.clone()
        } else {
            self.female_morph_names.clone()
        };
        if let Some(ws) = self.active_ws() {
            self.slider_sweep_results = ws.sweep_all_sliders(&body_template, jbm_f, &names);
        } else {
            self.slider_sweep_results.clear();
        }
    }

    /// Automatically fixes clipping on EVERY flagged JBM slider in `morph_edits` (leaving Neutral/Vanilla untouched!).
    fn auto_fix_all_sliders(&mut self) {
        if self.slider_sweep_results.is_empty() {
            self.run_slider_sweep();
        }
        let Some(body_template) = (if self.body_mode == BodyMode::VanillaMale {
            self.male_body.clone()
        } else {
            self.female_body.clone()
        }) else {
            return;
        };
        let jbm_f = self.body_mode.is_jbm_f();
        let clr = self.form_clearance_cm.clamp(0.40, 1.5);
        let flagged: Vec<(String, f32)> = self
            .slider_sweep_results
            .iter()
            .filter(|r| r.clipping_verts > 0)
            .map(|r| (r.slider.clone(), r.weight))
            .collect();
        if flagged.is_empty() {
            self.set_status("All JBM sliders are already 100% clip-free!", false);
            return;
        }
        let mut sliders_fixed = 0usize;
        let mut verts_fixed = 0usize;
        let sliders_snap = self.sliders.clone();
        if let Some(ws) = self.active_ws_mut() {
            ws.push_undo();
            for (s, w) in &flagged {
                let n = ws.auto_fix_slider_clipping(&body_template, jbm_f, s, *w, clr);
                if n > 0 {
                    sliders_fixed += 1;
                    verts_fixed += n;
                }
            }
            ws.evaluate(jbm_f, &sliders_snap, true);
        }
        self.run_slider_sweep();
        let remaining = self.slider_sweep_results.iter().filter(|r| r.clipping_verts > 0).count();
        self.set_status(
            format!(
                "⚡ Auto-Fixed {sliders_fixed} JBM slider(s) ({verts_fixed} verts adjusted in morph layers; Vanilla neutral untouched · {remaining} remaining)."
            ),
            false,
        );
    }

    fn collect_mod_overrides(&mut self) -> Value {
        self.stash_current_mod_workspace();
        let mut map = serde_json::Map::new();
        for ws in self.saved_mod_workspaces.values() {
            if let Some((k, v)) = ws.export_override_entry() {
                map.insert(k, v);
            }
        }
        Value::Object(map)
    }

    fn start_mod_convert(&mut self) {
        let Some(inp) = self.mod_input.clone() else { return; };
        let ids: Vec<String> = self
            .mod_rows
            .iter()
            .filter(|r| r["convert"] == true && r["id"].as_str().is_some_and(|id| self.chosen_ids.contains(id)))
            .filter_map(|r| r["id"].as_str().map(String::from))
            .collect();
        let rigid: Vec<String> = self
            .mod_rows
            .iter()
            .filter(|r| {
                r["convert"] == true
                    && matches!(r["slot"].as_str(), Some("Torso" | "Legs"))
                    && r["id"].as_str().is_some_and(|id| self.chosen_ids.contains(id))
                    && self.rigid_keys.contains(motion_key(r))
            })
            .filter_map(|r| r["id"].as_str().map(String::from))
            .collect();
        let hidden: Vec<String> = self
            .mod_rows
            .iter()
            .filter(|r| {
                r["convert"] == true
                    && r["slot"].as_str() == Some("Head")
                    && r["id"].as_str().is_some_and(|id| self.chosen_ids.contains(id))
                    && self.hide_hair_keys.contains(motion_key(r))
            })
            .filter_map(|r| r["id"].as_str().map(String::from))
            .collect();
        let overrides = self.collect_mod_overrides();
        let url = self.source_url.trim().to_string();
        let root = self.root.clone();
        let tx = self.tx.clone();
        self.busy = true;
        self.output_zip = None;
        self.progress_pct = 1;
        self.progress_label = "Starting conversion…".into();
        self.set_status("Converting & verifying replacement ZIP…", false);
        thread::spawn(move || {
            let txp = tx.clone();
            let res = std::panic::catch_unwind(|| {
                conversion::convert(
                    &root,
                    &inp,
                    "Vanilla",
                    "MeshOnly",
                    &ids,
                    &url,
                    &rigid,
                    &hidden,
                    Some(&overrides),
                    |pct, label| {
                        let _ = txp.send(BgMsg::ConvertProgress(pct, label.to_owned()));
                    },
                )
            })
            .unwrap_or_else(|_| Err("Worker stopped unexpectedly.".into()));
            let _ = tx.send(BgMsg::ConvertDone(res));
        });
    }

    fn poll_bg(&mut self, ctx: &egui::Context) {
        let mut any = false;
        while let Ok(msg) = self.rx.try_recv() {
            any = true;
            match msg {
                BgMsg::BodiesLoaded(res) => {
                    self.bodies_loading = false;
                    match res {
                        Ok((mut f, mut m, fm, mm)) => {
                            if f.len() >= 2 {
                                self.female_head = Some(f.remove(1));
                                self.female_body = Some(f.remove(0));
                            }
                            if m.len() >= 2 {
                                self.male_head = Some(m.remove(1));
                                self.male_body = Some(m.remove(0));
                            }
                            self.female_morph_names = fm;
                            self.male_morph_names = mm;
                            self.refresh_body_deform();
                            if !self.config.setup_complete {
                                self.config.setup_complete = true;
                                let _ = updater::save_config(&self.config);
                            }
                            // If GLB/FBX components were dropped while bodies were still loading, project morphs now!
                            let sex = self.body_mode.sex();
                            let jbm_f = self.body_mode.is_jbm_f();
                            if let Some(body) = self.active_body().cloned() {
                                for comp in &mut self.armor_set.components {
                                    if comp.workspace.source_mod_mesh_path.is_none() && comp.workspace.mesh.morphs.is_empty() {
                                        comp.workspace.project_jbm_morphs_from_body(&body, sex);
                                        comp.workspace.evaluate(jbm_f, &self.sliders, true);
                                    }
                                }
                            }
                            self.set_status("Dragonwilds Male, Female & JBM Female bodies cached in AppData Local.", false);
                        }
                        Err(e) => self.set_status(format!("Body setup needed: {e}"), true),
                    }
                }
                BgMsg::AppUpdateChecked(res) => {
                    self.update_checking = false;
                    match res {
                        Ok(info) => {
                            let newer = info.is_newer;
                            let tag = info.latest_tag.clone();
                            self.app_update_info = Some(info);
                            if newer {
                                self.set_status(format!("GitHub update available: {tag} (open Setup & Updates to install)."), false);
                            }
                        }
                        Err(_) => {
                            // Keep startup silent if offline; manual check shows error via tab
                        }
                    }
                }
                BgMsg::AppUpdateApplied(res) => {
                    match res {
                        Ok(msg) => self.set_status(msg, false),
                        Err(e) => self.set_status(e, true),
                    }
                }
                BgMsg::MorphsSynced(res) => {
                    self.morphs_syncing = false;
                    match res {
                        Ok(sync) => {
                            self.config = updater::load_config();
                            self.vanilla_catalog = jbm_morphs::load_vanilla_armor_catalog(&updater::jbm_data_dir(), &self.root);
                            // Apply newly pulled NPZ morphs straight onto our live 3D bodies!
                            let jbm_dir = updater::jbm_data_dir();
                            if let (Some(fb), Ok(fp)) = (self.female_body.as_mut(), jbm_morphs::load_npz_pack(&jbm_dir.join("Female.npz"))) {
                                self.female_morph_names = jbm_morphs::apply_npz_to_body_mesh(fb, &fp);
                            }
                            if let (Some(mb), Ok(mp)) = (self.male_body.as_mut(), jbm_morphs::load_npz_pack(&jbm_dir.join("Male.npz"))) {
                                self.male_morph_names = jbm_morphs::apply_npz_to_body_mesh(mb, &mp);
                            }
                            self.refresh_body_deform();
                            let extra = if sync.notes.is_empty() { String::new() } else { format!(" · {}", sync.notes) };
                            self.set_status(
                                format!("Synced JBM morphs {} ({} updated, {} already current){extra}", sync.version, sync.downloaded, sync.up_to_date),
                                false,
                            );
                        }
                        Err(e) => self.set_status(e, true),
                    }
                }
                BgMsg::RsdwSynced(res) => {
                    self.rsdw_syncing = false;
                    match res {
                        Ok(sync) => {
                            self.config = updater::load_config();
                            runtime::configure_game();
                            let usmap = sync.usmap_name.as_deref().unwrap_or("existing .usmap");
                            self.set_status(
                                format!(
                                    "Synced RSDWArchive v{} ({usmap} · {} updated, {} already current).",
                                    sync.dataset_version, sync.downloaded, sync.up_to_date
                                ),
                                false,
                            );
                        }
                        Err(e) => {
                            // Don't loudly error on offline startup if already working locally
                            if self.tab == WorkspaceTab::SetupUpdates {
                                self.set_status(e, true);
                            }
                        }
                    }
                }
                BgMsg::ArmorMeshLoaded(res) => {
                    self.armor_loading = false;
                    match res {
                        Ok((mesh, mp, sex, slot, label, mat_params)) => {
                            let name = if label.is_empty() { mesh.name.clone() } else { label };
                            let nm = mesh.morphs.len();
                            let anchor = match slot { ArmorSlot::Head => BodyAnchor::Head, ArmorSlot::Legs => BodyAnchor::Legs, ArmorSlot::Torso => BodyAnchor::Torso };
                            let mut ws = ArmorWorkspace::from_mesh(mesh, slot, sex, Some(mp.clone()));
                            ws.auto_assign_jbm_dyes(&mat_params);
                            ws.evaluate(self.body_mode.is_jbm_f(), &self.sliders, true);
                            if let Some(pos) = self.armor_set.components.iter().position(|c| c.workspace.source_mod_mesh_path.as_deref() == Some(mp.as_str())) {
                                self.armor_set.components[pos].workspace = ws;
                                self.armor_set.active_idx = Some(pos);
                            } else {
                                self.armor_set.add_component(name.clone(), anchor, None, ws);
                            }
                            self.edit_target = "neutral".into();
                            self.measure_active_diagnostics();
                            self.set_status(
                                format!("Loaded {name} ({nm} M429/M438 morphs · {} dye slot(s) auto-assigned).", self.active_ws().map(|w| w.config.material_slots.len()).unwrap_or(0)),
                                false,
                            );
                        }
                        Err(e) => self.set_status(format!("Could not load armor mesh: {e}"), true),
                    }
                }
                BgMsg::ModInspected(res) => {
                    self.busy = false;
                    match res {
                        Ok(inp) => {
                            let sel = inp.selection();
                            let mut rows: Vec<Value> = if let Some(arr) = sel["batch"]["items"].as_array() {
                                arr.clone()
                            } else {
                                vec![json!({"id": "single", "name": sel["name"], "module": "Single", "slot": "Torso", "convert": inp.full})]
                            };
                            rows.sort_by(|a, b| {
                                b["convert"].as_bool().cmp(&a["convert"].as_bool())
                                    .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
                            });
                            self.chosen_ids = rows
                                .iter()
                                .filter(|r| r["convert"] == true)
                                .filter_map(|r| r["id"].as_str().map(String::from))
                                .collect();
                            let eligible = self.chosen_ids.len();
                            self.mod_rows = rows;
                            self.mod_input = Some(inp);
                            self.set_status(
                                format!("Scanned mod: {eligible} compatible pieces. Click '3D Fit' on any row to sculpt/inspect, or click Convert."),
                                false,
                            );
                        }
                        Err(e) => self.set_status(e, true),
                    }
                }
                BgMsg::ConvertProgress(pct, label) => {
                    self.progress_pct = pct;
                    self.progress_label = label;
                }
                BgMsg::ConvertDone(res) => {
                    self.busy = false;
                    match res {
                        Ok((zip, pairs)) => {
                            self.progress_pct = 100;
                            self.comparisons = pairs.as_array().cloned().unwrap_or_default();
                            let fname = zip.file_name().unwrap_or_default().to_string_lossy().to_string();
                            self.output_zip = Some(zip);
                            self.set_status(format!("Verified replacement ZIP ready: {fname}"), false);
                        }
                        Err(e) => self.set_status(e, true),
                    }
                }
            }
        }
        // Process any incoming live MCP Bridge requests (from Antigravity / Claude / Cursor / Python!)
        while let Ok(req) = self.mcp_rx.try_recv() {
            any = true;
            let tname = req.tool_name.clone();
            let res = self.execute_live_mcp_tool(&req.tool_name, req.args);
            let summary = match &res {
                Ok(_) => format!("MCP {tname} -> OK"),
                Err(e) => format!("MCP {tname} -> ERR: {e}"),
            };
            self.mcp_log.push(summary);
            if self.mcp_log.len() > 40 {
                let drain = self.mcp_log.len() - 40;
                self.mcp_log.drain(..drain);
            }
            let _ = req.reply_tx.send(res);
        }
        if any || self.busy || self.bodies_loading || self.armor_loading || self.update_checking || self.morphs_syncing || self.rsdw_syncing {
            ctx.request_repaint();
        }
    }

    fn build_overlay_lines(&self) -> (Vec<[f32; 3]>, [f32; 4]) {
        let mut lines = Vec::new();
        let mut color = [0.55, 0.96, 0.86, 0.95];
        if self.plane_cut_preview {
            color = [1.0, 0.42, 0.34, 0.90];
            let s = 55.0;
            let p = self.plane_cut_pos;
            let draw_plane = |lines: &mut Vec<[f32; 3]>, axis: usize, v: f32| {
                let pts = match axis {
                    0 => [[v, -s, 0.0], [v, s, 0.0], [v, s, 195.0], [v, -s, 195.0]],
                    1 => [[-s, v, 0.0], [s, v, 0.0], [s, v, 195.0], [-s, v, 195.0]],
                    _ => [[-s, -s, v], [s, -s, v], [s, s, v], [-s, s, v]],
                };
                for k in 0..4 {
                    lines.push(pts[k]);
                    lines.push(pts[(k + 1) % 4]);
                }
            };
            draw_plane(&mut lines, self.plane_cut_axis, p);
            if self.plane_cut_axis == 0 && self.plane_cut_abs_x && p.abs() > 0.1 {
                draw_plane(&mut lines, 0, -p);
            }
            return (lines, color);
        }
        if self.sculpt_mode == SculptMode::Cage && self.show_armor {
            if let Some(ref cage) = self.active_cage {
                return (cage.build_ring_lines(), [0.40, 0.94, 0.88, 0.88]);
            }
        }
        if !matches!(
            self.sculpt_mode,
            SculptMode::Orbit | SculptMode::MoveGizmo | SculptMode::RotateGizmo | SculptMode::ScaleGizmo | SculptMode::Cage
        ) && self.show_armor {
            if let Some(hit) = self.hover_hit {
                let n = hit.normal;
                let ref_axis = if n.z.abs() < 0.9 { Vec3::new(0.0, 0.0, 1.0) } else { Vec3::new(1.0, 0.0, 0.0) };
                let u = ref_axis.cross(n).normalize_or_zero();
                let v = n.cross(u).normalize_or_zero();
                let segs = 36usize;
                for i in 0..segs {
                    let a0 = (i as f32 / segs as f32) * std::f32::consts::TAU;
                    let a1 = ((i + 1) as f32 / segs as f32) * std::f32::consts::TAU;
                    let p0 = hit.pos + n * 0.35 + u * (a0.cos() * self.brush_radius) + v * (a0.sin() * self.brush_radius);
                    let p1 = hit.pos + n * 0.35 + u * (a1.cos() * self.brush_radius) + v * (a1.sin() * self.brush_radius);
                    lines.push(p0.to_array());
                    lines.push(p1.to_array());
                }
                color = match self.sculpt_mode {
                    SculptMode::SelectFaces => [1.0, 0.80, 0.28, 0.95],
                    SculptMode::Mask => [0.48, 0.56, 1.0, 0.95],
                    SculptMode::SkinClean => [0.35, 0.98, 0.72, 0.95],
                    SculptMode::SkinPush => [0.32, 0.84, 1.0, 0.95],
                    SculptMode::Shrink => [1.0, 0.58, 0.24, 0.95],
                    SculptMode::FormShape => [0.32, 0.96, 0.56, 0.95],
                    SculptMode::RestoreDetails => [0.96, 0.62, 1.0, 0.95],
                    _ => [0.55, 0.96, 0.86, 0.95],
                };
            }
        }
        (lines, color)
    }

    fn ui_top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top_bar")
            .frame(egui::Frame::new().fill(Color32::from_rgb(13, 25, 38)).inner_margin(Margin::symmetric(14, 8)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(RichText::new("RUNESCAPE DRAGONWILDS").size(9.0).color(GOLD).strong());
                        ui.label(RichText::new("JBM Armour Studio").size(17.5).color(Color32::from_rgb(248, 245, 236)).strong());
                    });
                    ui.add_space(18.0);
                    let mod_tab_lbl = if !self.mod_rows.is_empty() {
                        format!("  Pak Trio / Mods ({})  ", self.mod_rows.len())
                    } else {
                        "  Pak Trio / Mods  ".to_string()
                    };
                    for (t, label, highlight) in [
                        (WorkspaceTab::ModConverter, mod_tab_lbl.as_str(), !self.mod_rows.is_empty()),
                        (WorkspaceTab::Studio3D, "  3D Studio  ", false),
                        (
                            WorkspaceTab::SetupUpdates,
                            if self.app_update_info.as_ref().is_some_and(|u| u.is_newer) { "  Setup & Updates ★  " } else { "  Setup & Updates  " },
                            self.app_update_info.as_ref().is_some_and(|u| u.is_newer),
                        ),
                    ] {
                        let active = self.tab == t;
                        let col = if active { Color32::WHITE } else if highlight { GOLD } else { MUTED };
                        if ui.selectable_label(active, RichText::new(label).size(13.0).strong().color(col)).clicked() {
                            self.tab = t;
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.tab == WorkspaceTab::Studio3D && !self.armor_set.components.is_empty() {
                            if self.mod_input.is_some()
                                && !self.chosen_ids.is_empty()
                                && ui
                                    .add_enabled(
                                        !self.busy,
                                        egui::Button::new(RichText::new("📦 Bake JBM Pak").strong().color(Color32::WHITE))
                                            .fill(Color32::from_rgb(38, 128, 86)),
                                    )
                                    .on_hover_text("Bake your JBM body fit, slider edits & dye channels back into the converted Pak Trio / ZIP")
                                    .clicked()
                            {
                                self.start_mod_convert();
                                self.tab = WorkspaceTab::ModConverter;
                            }
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("⚡ Auto JBM + Dye").strong().color(Color32::WHITE))
                                        .fill(Color32::from_rgb(98, 56, 156)),
                                )
                                .on_hover_text("1-Click: Apply JBM body shape, project all M429/M438 morph sliders, clean JBM fit, auto-assign Dye Channels (1–4) & scan all sliders")
                                .clicked()
                            {
                                self.auto_apply_jbm_and_dyes_in_studio();
                            }
                        }
                        if ui.button("Open Pak Trio / ZIP").clicked() {
                            if let Some(p) = rfd::FileDialog::new()
                                .add_filter("Dragonwilds Pak Trio / Mod ZIP", &["utoc", "pak", "ucas", "zip"])
                                .pick_file()
                            {
                                self.handle_dropped_path(p);
                            }
                        }
                        if ui
                            .add(egui::Button::new(RichText::new("+ Add 3D Mesh").strong().color(Color32::WHITE)).fill(PRIMARY_FILL))
                            .clicked()
                        {
                            if let Some(paths) = rfd::FileDialog::new()
                                .add_filter("3D Armor Meshes / Meshy ZIP / Projects", &["glb", "gltf", "fbx", "zip", "jbmproj", "json"])
                                .pick_files()
                            {
                                for p in paths {
                                    self.handle_dropped_path(p);
                                }
                            }
                        }
                        if ui
                            .button("Open")
                            .on_hover_text("Open a saved .jbmproj studio project (Ctrl+O)")
                            .clicked()
                        {
                            self.open_studio_project_dialog();
                        }
                        if ui
                            .button("Save As")
                            .on_hover_text("Save full studio project as .jbmproj (Ctrl+Shift+S)")
                            .clicked()
                        {
                            self.save_studio_project_as_dialog();
                        }
                        let save_lbl = if self.current_project_path.is_some() { "💾 Save" } else { "💾 Save Project" };
                        if ui
                            .button(RichText::new(save_lbl).color(AQUA).strong())
                            .on_hover_text("Save full studio project (geometry, sculpts, cuts, colors, sliders & lighting) — Ctrl+S")
                            .clicked()
                        {
                            self.save_studio_project_quick();
                        }
                        if self.mod_input.is_some() && ui.button("Licenses").clicked() {
                            self.show_licenses = true;
                        }
                    });
                });
            });
    }

    fn ui_status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status_bar")
            .frame(egui::Frame::new().fill(Color32::from_rgb(10, 20, 30)).inner_margin(Margin::symmetric(14, 5)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let col = if self.status_err { ERR_COL } else { AQUA };
                    ui.label(RichText::new(&self.status_msg).size(11.5).color(col));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(
                                "Light: {} · Anim: {} · Vanilla-safe + M429/M438",
                                self.lighting.preset.label(),
                                self.animations.get(self.active_anim_idx).map(|a| a.name.as_str()).unwrap_or("A-Pose")
                            ))
                            .size(11.0)
                            .color(MUTED),
                        );
                    });
                });
            });
    }

    fn ui_armor_set_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("armor_set_panel")
            .resizable(true)
            .default_size(228.0)
            .min_size(195.0)
            .max_size(300.0)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::same(10)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("ARMOR SET").color(GOLD).size(11.5).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let ktris = self.armor_set.total_visible_tris() as f32 / 1000.0;
                        ui.label(
                            RichText::new(format!("{} pcs · {ktris:.1}k tris", self.armor_set.components.len()))
                                .size(10.5)
                                .color(AQUA),
                        );
                    });
                });
                ui.add_space(3.0);
                ui.add(egui::TextEdit::singleline(&mut self.armor_set.name).hint_text("Armor Set Name").desired_width(ui.available_width()));
                ui.add_space(4.0);

                if ui
                    .add_sized(
                        [ui.available_width(), 28.0],
                        egui::Button::new(RichText::new("+ Add GLB / FBX Piece").strong().color(Color32::WHITE)).fill(PRIMARY_FILL),
                    )
                    .clicked()
                {
                    if let Some(paths) = rfd::FileDialog::new()
                        .add_filter("3D Armor Meshes", &["glb", "gltf", "fbx"])
                        .pick_files()
                    {
                        for p in paths {
                            self.handle_dropped_path(p);
                        }
                    }
                }
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    if ui.small_button("Save Proj").on_hover_text("Save lossless .jbmproj project (Ctrl+S)").clicked() {
                        self.save_studio_project_quick();
                    }
                    if ui.small_button("Open Proj").on_hover_text("Open saved .jbmproj or .jbmset.json project (Ctrl+O)").clicked() {
                        self.open_studio_project_dialog();
                    }
                    if !self.armor_set.components.is_empty() && ui.small_button("Clear").clicked() {
                        self.stash_current_mod_workspace();
                        self.armor_set.components.clear();
                        self.armor_set.active_idx = None;
                        self.current_project_path = None;
                        self.skin_cache.clear();
                        self.set_status("Cleared Armor Set components.", false);
                    }
                });

                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);

                let mut select_idx: Option<usize> = None;
                let mut mirror_idx: Option<usize> = None;
                let mut dup_idx: Option<usize> = None;
                let mut del_idx: Option<usize> = None;
                let mut replace_active = false;
                let mut reload_active = false;
                let mut toggle_set_vis: Option<(Vec<usize>, bool)> = None;
                let mut vis_changed = false;
                let detected = self.armor_set.detected_sets();

                egui::ScrollArea::vertical().show(ui, |ui| {
                    if self.armor_set.components.is_empty() {
                        egui::Frame::new()
                            .fill(CARD)
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.label(RichText::new("Start Building Your Set").color(Color32::WHITE).strong());
                                ui.add_space(3.0);
                                ui.label(
                                    RichText::new("Drop Meshy .glb or .fbx files anywhere on the viewport to auto-detect sets and add helmets, chests, pauldrons, belts, greaves, or boots.")
                                        .size(11.5)
                                        .color(MUTED),
                                );
                            });
                    }
                    let active_i = self.armor_set.active_idx;
                    for set_grp in &detected {
                        let all_vis = set_grp
                            .component_indices
                            .iter()
                            .all(|&ci| self.armor_set.components.get(ci).is_some_and(|c| c.visible));
                        let mut slots_vec = Vec::new();
                        if set_grp.has_head { slots_vec.push("H"); }
                        if set_grp.has_torso { slots_vec.push("T"); }
                        if set_grp.has_legs { slots_vec.push("L"); }
                        let slots_txt = format!("{}/3 {}", slots_vec.len(), slots_vec.join("·"));
                        egui::Frame::new()
                            .fill(Color32::from_rgb(18, 38, 56))
                            .corner_radius(CornerRadius::same(5))
                            .inner_margin(Margin::symmetric(7, 4))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let mut sv = all_vis;
                                    if ui.checkbox(&mut sv, "").on_hover_text("Show / hide entire detected set").changed() {
                                        toggle_set_vis = Some((set_grp.component_indices.clone(), sv));
                                    }
                                    ui.label(RichText::new(format!("Set: {}", set_grp.name)).size(11.2).strong().color(GOLD));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(RichText::new(slots_txt).size(10.0).color(AQUA));
                                    });
                                });
                            });
                        ui.add_space(3.0);
                        for &i in &set_grp.component_indices {
                            let Some(comp) = self.armor_set.components.get_mut(i) else { continue; };
                            let is_active = active_i == Some(i);
                            egui::Frame::new()
                                .fill(if is_active { Color32::from_rgb(24, 58, 74) } else { CARD })
                                .stroke(if is_active { Stroke::new(1.0, AQUA) } else { Stroke::new(1.0, Color32::from_rgb(30, 52, 74)) })
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        if ui.checkbox(&mut comp.visible, "").on_hover_text("Toggle visibility").changed() {
                                            vis_changed = true;
                                        }
                                        ui.color_edit_button_rgb(&mut comp.highlight_color)
                                            .on_hover_text("Assign mesh highlight color (toggle Highlight in toolbar to view)");
                                        let title = RichText::new(&comp.name)
                                            .strong()
                                            .size(11.6)
                                            .color(if is_active { Color32::WHITE } else { Color32::from_rgb(218, 230, 240) });
                                        if ui.selectable_label(is_active, title).clicked() {
                                            select_idx = Some(i);
                                        }
                                    });
                                    let kt = comp.workspace.mesh.active_tri_count() as f32 / 1000.0;
                                    ui.label(
                                        RichText::new(format!("{} · {kt:.1}k tris", comp.anchor.label()))
                                            .size(10.5)
                                            .color(MUTED),
                                    );
                                    if is_active {
                                        ui.add_space(2.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing.x = 3.5;
                                            if ui.small_button("Replace…").on_hover_text("Hot-swap updated .glb/.fbx mesh while keeping anchor, placement & JBM shader/dye setup").clicked() {
                                                replace_active = true;
                                            }
                                            if comp.source_file.is_some()
                                                && ui.small_button("↻").on_hover_text("Reload updated mesh from its linked source file on disk").clicked()
                                            {
                                                reload_active = true;
                                            }
                                            if ui.small_button("Mirror").on_hover_text("Create mirrored Left/Right twin").clicked() {
                                                mirror_idx = Some(i);
                                            }
                                            if ui.small_button("Dup").on_hover_text("Duplicate piece").clicked() {
                                                dup_idx = Some(i);
                                            }
                                            if ui
                                                .selectable_label(comp.highlight_enabled, RichText::new("HL").size(10.5).strong())
                                                .on_hover_text("Include this mesh in Highlight color tinting")
                                                .clicked()
                                            {
                                                comp.highlight_enabled = !comp.highlight_enabled;
                                            }
                                            if ui.small_button("×").on_hover_text("Remove piece").clicked() {
                                                del_idx = Some(i);
                                            }
                                        });
                                    }
                                });
                            ui.add_space(4.0);
                        }
                        ui.add_space(3.0);
                    }
                });

                if let Some((idxs, vis)) = toggle_set_vis {
                    for ci in idxs {
                        if let Some(c) = self.armor_set.components.get_mut(ci) {
                            c.visible = vis;
                        }
                    }
                    vis_changed = true;
                }

                if let Some(i) = select_idx {
                    self.armor_set.active_idx = Some(i);
                    self.edit_target = "neutral".into();
                    if let Some(c) = self.armor_set.components.get(i) {
                        let a = c.anchor;
                        let nt = c.workspace.mesh.active_tri_count();
                        self.decimate_target_tris = (nt / 3).clamp(1_000, 25_000);
                        if self.active_anim_idx == 0 {
                            self.frame_anchor(a);
                        }
                    }
                    self.measure_active_diagnostics();
                }
                if replace_active {
                    self.replace_active_component_dialog();
                }
                if reload_active {
                    if let Err(e) = self.reload_active_component_source() {
                        self.set_status(e, true);
                    }
                }
                if let Some(i) = mirror_idx {
                    if let Some(ni) = self.armor_set.mirror_component_lr(i) {
                        self.refresh_armor_deform(true);
                        if self.active_anim_idx > 0 { self.apply_current_animation(); }
                        let n = self.armor_set.components[ni].name.clone();
                        self.set_status(format!("Created mirrored twin '{n}'."), false);
                    }
                }
                if let Some(i) = dup_idx {
                    if let Some(ni) = self.armor_set.duplicate_component(i) {
                        self.refresh_armor_deform(true);
                        if self.active_anim_idx > 0 { self.apply_current_animation(); }
                        let n = self.armor_set.components[ni].name.clone();
                        self.set_status(format!("Duplicated component '{n}'."), false);
                    }
                }
                if let Some(i) = del_idx {
                    self.stash_current_mod_workspace();
                    self.armor_set.remove_component(i);
                }
                if vis_changed {
                    if self.active_anim_idx > 0 { self.apply_current_animation(); }
                    else { self.refresh_armor_deform(false); }
                }
            });
    }

    fn ui_studio_3d(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();

        // Advance active animation smoothly at monitor refresh rate
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame_instant).as_secs_f32().clamp(0.0, 0.1);
        self.last_frame_instant = now;
        if self.anim_playing && self.active_anim_idx > 0 {
            if let Some(dur) = self.animations.get(self.active_anim_idx).map(|c| c.duration.max(0.05)) {
                self.anim_time = (self.anim_time + dt * self.anim_speed) % dur;
                self.apply_current_animation();
                ctx.request_repaint();
            }
        }

        // Left Multi-Component Armor Set Panel
        self.ui_armor_set_panel(ui);

        // Right Guided 5-Step Inspector Dock (all 5 tabs fit cleanly on ONE row!)
        egui::Panel::right("studio_inspector")
            .resizable(true)
            .default_size(348.0)
            .min_size(315.0)
            .max_size(450.0)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::same(11)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (t, label) in [
                        (InspectorTab::TransformCut, "Fit"),
                        (InspectorTab::Sculpt, "Sculpt"),
                        (InspectorTab::Morphs, "Morphs"),
                        (InspectorTab::ShadersJbm, "Colors"),
                        (InspectorTab::Export, "Export"),
                        (InspectorTab::ScriptMcp, "Script/MCP"),
                    ] {
                        let active = self.inspector == t;
                        if ui
                            .selectable_label(active, RichText::new(label).size(11.4).strong().color(if active { Color32::WHITE } else { MUTED }))
                            .clicked()
                        {
                            self.inspector = t;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);
                egui::ScrollArea::vertical().show(ui, |ui| match self.inspector {
                    InspectorTab::TransformCut => self.ui_tab_transform_cut(ui),
                    InspectorTab::Sculpt => self.ui_tab_sculpt(ui),
                    InspectorTab::Morphs => self.ui_tab_morphs(ui),
                    InspectorTab::ShadersJbm => self.ui_tab_shaders_jbm(ui),
                    InspectorTab::Export => self.ui_tab_export(ui),
                    InspectorTab::ScriptMcp => self.ui_tab_script_mcp(ui),
                });
            });

        // Central 3D wgpu Viewport
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(INK).inner_margin(Margin::same(8)))
            .show(ui, |ui| {
                // Clean Single-Line Viewport Toolbar
                egui::Frame::new()
                    .fill(Color32::from_rgb(15, 29, 44))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (bm, label, tip) in [
                                (BodyMode::VanillaFemale, "Van ♀", "Vanilla Female Body"),
                                (BodyMode::JbmFemale, "JBM ♀", "JBM Female Body"),
                                (BodyMode::VanillaMale, "Van ♂", "Vanilla Male Body"),
                            ] {
                                if ui.selectable_label(self.body_mode == bm, RichText::new(label).size(11.6).strong()).on_hover_text(tip).clicked() {
                                    self.body_mode = bm;
                                    self.refresh_body_deform();
                                    self.refresh_armor_deform(true);
                                    if self.active_anim_idx > 0 { self.apply_current_animation(); }
                                }
                            }
                            ui.separator();
                            egui::ComboBox::from_id_salt("cam_view_cb")
                                .width(64.0)
                                .selected_text(self.camera_preset_label)
                                .show_ui(ui, |ui| {
                                    for (preset, label) in [
                                        ("full", "Full"), ("torso", "Torso"), ("head", "Head"), ("legs", "Legs"),
                                        ("front", "Front"), ("back", "Back"), ("side", "Side"),
                                    ] {
                                        if ui.selectable_label(self.camera_preset_label == label, label).clicked() {
                                            self.camera.frame(preset);
                                            self.camera_preset_label = label;
                                        }
                                    }
                                });
                            if ui.small_button("Reset").on_hover_text("Reset camera to Full 3/4 view").clicked() {
                                self.camera.frame("full");
                                self.camera_preset_label = "Full";
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.selectable_label(self.show_display_panel, RichText::new("Display").size(11.5)).clicked() {
                                    self.show_display_panel = !self.show_display_panel;
                                    if self.show_display_panel {
                                        self.show_light_panel = false;
                                        self.show_highlight_panel = false;
                                    }
                                }
                                let light_short = match self.lighting.preset {
                                    LightPreset::StudioBright => "☀ Bright",
                                    LightPreset::NeutralDaylight => "☀ Day",
                                    LightPreset::DramaticHero => "☀ Rim",
                                    LightPreset::DungeonTorch => "☀ Torch",
                                };
                                if ui.selectable_label(self.show_light_panel, RichText::new(light_short).size(11.5).color(GOLD)).on_hover_text("Studio Lighting controls").clicked() {
                                    self.show_light_panel = !self.show_light_panel;
                                    if self.show_light_panel {
                                        self.show_display_panel = false;
                                        self.show_highlight_panel = false;
                                    }
                                }
                                let hl_active = self.show_highlight || self.show_stretch_map || self.show_highlight_panel;
                                if ui
                                    .selectable_label(
                                        hl_active,
                                        RichText::new("Highlight").size(11.5).color(if hl_active { AQUA } else { Color32::from_rgb(218, 232, 242) }),
                                    )
                                    .on_hover_text("Assign per-mesh highlight colors & inspect live Stretch / Compression heatmap on body")
                                    .clicked()
                                {
                                    self.show_highlight_panel = !self.show_highlight_panel;
                                    if self.show_highlight_panel {
                                        self.show_light_panel = false;
                                        self.show_display_panel = false;
                                        if !self.show_highlight && !self.show_stretch_map {
                                            self.show_highlight = true;
                                        }
                                    }
                                }
                                if ui.selectable_label(self.show_skeleton, RichText::new("Bones").size(11.5)).on_hover_text("Show 3D X-ray Dragonwilds humanoid skeleton").clicked() {
                                    self.show_skeleton = !self.show_skeleton;
                                }
                                if ui.selectable_label(self.show_outline, RichText::new("Outline").size(11.5)).on_hover_text("Show crisp 3D mesh selection & silhouette outlines").clicked() {
                                    self.show_outline = !self.show_outline;
                                }
                            });
                        });
                    });

                // Optional inline collapsible Studio Lighting Strip (2 tidy rows, zero clipping!)
                if self.show_light_panel {
                    ui.add_space(4.0);
                    egui::Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, Color32::from_rgb(44, 72, 98)))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("STUDIO LIGHTS:").color(GOLD).size(11.0).strong());
                                for &p in LightPreset::ALL {
                                    if ui.selectable_label(self.lighting.preset == p, p.label()).clicked() {
                                        self.lighting.preset = p;
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().slider_width = 96.0;
                                ui.add(egui::Slider::new(&mut self.lighting.exposure, 0.45..=2.2).text("Exposure").fixed_decimals(2));
                                ui.add(egui::Slider::new(&mut self.lighting.yaw_deg, -180.0..=180.0).text("Angle°").fixed_decimals(0));
                                ui.add(egui::Slider::new(&mut self.lighting.rim_boost, 0.0..=2.2).text("Rim").fixed_decimals(2));
                            });
                        });
                }

                // Optional inline Display Options Strip
                if self.show_display_panel {
                    ui.add_space(4.0);
                    egui::Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, Color32::from_rgb(44, 72, 98)))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("DISPLAY:").color(AQUA).size(11.0).strong());
                                ui.checkbox(&mut self.show_body, "Body");
                                ui.checkbox(&mut self.show_head, "Head");
                                ui.checkbox(&mut self.show_armor, "Armour");
                                ui.checkbox(&mut self.textured, "Textures");
                                ui.checkbox(&mut self.show_outline, "Mesh Outlines");
                                ui.checkbox(&mut self.show_skeleton, "Skeleton");
                                ui.checkbox(&mut self.show_highlight, "Highlight Colors");
                                ui.checkbox(&mut self.show_stretch_map, "Stretch Map");
                                ui.checkbox(&mut self.wireframe, "Wireframe");
                                ui.checkbox(&mut self.clip_tint, "Highlight Clipping (Red Skin)");
                            });
                        });
                }

                // Optional inline Mesh Highlight & Stretch Map Strip
                if self.show_highlight_panel {
                    ui.add_space(4.0);
                    egui::Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, Color32::from_rgb(46, 86, 108)))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("HIGHLIGHT:").color(AQUA).size(11.0).strong());
                                ui.checkbox(&mut self.show_highlight, "Mesh Colors");
                                ui.spacing_mut().slider_width = 76.0;
                                ui.add_enabled(
                                    self.show_highlight,
                                    egui::Slider::new(&mut self.highlight_strength, 0.15..=1.0)
                                        .text("Opacity")
                                        .fixed_decimals(2),
                                );
                                ui.separator();
                                ui.checkbox(&mut self.show_stretch_map, "Stretch Map")
                                    .on_hover_text("Visualize live triangle stretch (Yellow -> Red) and compression (Blue) vs rest mesh");
                                if self.show_stretch_map {
                                    ui.label(RichText::new("Blue: Compress").size(10.5).color(Color32::from_rgb(90, 178, 255)));
                                    ui.label(RichText::new("·").size(10.5).color(MUTED));
                                    ui.label(RichText::new("Yellow/Red: Stretch").size(10.5).color(Color32::from_rgb(255, 165, 68)));
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if (self.show_highlight || self.show_stretch_map)
                                        && ui.small_button("Off").on_hover_text("Disable highlight colors and stretch heatmap").clicked()
                                    {
                                        self.show_highlight = false;
                                        self.show_stretch_map = false;
                                    }
                                });
                            });
                            if let Some(comp) = self.armor_set.active_mut() {
                                ui.add_space(3.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("Active Piece ({}):", comp.name))
                                            .size(10.8)
                                            .color(GOLD),
                                    );
                                    ui.color_edit_button_rgb(&mut comp.highlight_color)
                                        .on_hover_text("Custom RGB highlight color for active mesh");
                                    for &(cname, rgb) in HIGHLIGHT_PRESETS {
                                        let c32 = Color32::from_rgb(
                                            (rgb[0] * 255.0) as u8,
                                            (rgb[1] * 255.0) as u8,
                                            (rgb[2] * 255.0) as u8,
                                        );
                                        let btn = egui::Button::new(RichText::new(" ").size(10.0))
                                            .fill(c32)
                                            .min_size(egui::vec2(18.0, 16.0));
                                        if ui.add(btn).on_hover_text(format!("Assign {cname} highlight")).clicked() {
                                            comp.highlight_color = rgb;
                                            comp.highlight_enabled = true;
                                            self.show_highlight = true;
                                        }
                                    }
                                    ui.checkbox(&mut comp.highlight_enabled, "Tint This Piece");
                                });
                            }
                        });
                }

                ui.add_space(4.0);

                // Quick 3D Viewport Tool Ribbon: Orbit / Move / Rotate / Scale / Brushes + Smart Fit / Move Set / Magnet
                egui::Frame::new()
                    .fill(Color32::from_rgb(13, 25, 39))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.5;
                            for (mode, label, tip) in [
                                (SculptMode::Orbit, "Orbit", "Orbit camera (Q) — click any piece to select; Right-drag orbits anytime"),
                                (SculptMode::MoveGizmo, "Move", "Move (W) — Click & drag ANY armor piece directly onto the body, or drag X/Y/Z arrows · Drag background to orbit"),
                                (SculptMode::RotateGizmo, "Rotate", "Rotate (E) — Drag X/Y/Z rings or drag armor directly"),
                                (SculptMode::ScaleGizmo, "Scale", "Scale (R) — Drag X/Y/Z cubes or center diamond"),
                                (SculptMode::Cage, "3D Cage", "Interactive 3D Body-Zone Cage (L) — Drag Shoulders / Bust / Waist / Hips rings smoothly without breaking triangles or squishing pinned pouches!"),
                            ] {
                                if ui.selectable_label(self.sculpt_mode == mode, RichText::new(label).size(11.0).strong()).on_hover_text(tip).clicked() {
                                    self.sculpt_mode = mode;
                                    if mode == SculptMode::Cage {
                                        self.ensure_active_cage();
                                    }
                                }
                            }
                            ui.separator();
                            for (mode, label, tip) in [
                                (SculptMode::Shrink, "Shrink", "Shrink / Cinch Brush (K) — smoothly pulls loose waist/sleeves inward (seam-locked & Skin-Stop protected · Alt: Expand)"),
                                (SculptMode::SkinClean, "SkinClean", "Skin-Safe Clean Brush (C) — smooths bumps & lifts clipping, NEVER rips seams or crosses skin!"),
                                (SculptMode::SkinPush, "SkinPush", "Skin-Stop Push Brush (P) — pushes armor outward, or Alt-drag inward STOPPING DEAD at body skin!"),
                                (SculptMode::SelectFaces, "PaintSel", "Smart Paint-Select Brush (B) — paint ANY region to smoothly Raise, Shrink, Pin Rigid, Delete, or Detach! · Shift+Click: Island · Alt: Erase"),
                                (SculptMode::Mask, "Mask", "Freeze Mask Brush (M) — paint dark mask over finished areas (breasts, shoulders, pouches) to lock them from edits · Shift+Click: Mask Island · Alt: Unmask"),
                                (SculptMode::Grab, "Grab", "Local sculpt Grab brush (G) — pull soft regions (seam-locked & protected by Skin Stop)"),
                                (SculptMode::FormShape, "Form", "Form Shape brush (F) — paint to seat armor snugly onto body (Alt: loosen)"),
                                (SculptMode::RestoreDetails, "Restore", "Restore Details brush (D) — restore crisp armor relief (Alt: erase sculpt)"),
                            ] {
                                if ui.selectable_label(self.sculpt_mode == mode, RichText::new(label).size(11.0).strong()).on_hover_text(tip).clicked() {
                                    self.sculpt_mode = mode;
                                }
                            }
                            ui.separator();
                            ui.checkbox(&mut self.move_whole_set, RichText::new("Set").size(10.8))
                                .on_hover_text("Move / rotate / scale all pieces in the active armor set together");
                            ui.checkbox(&mut self.magnet_snap, RichText::new("Magnet").size(10.8))
                                .on_hover_text("Magnetic Body-Snap while dragging (or hold Ctrl while dragging any piece onto the body)");
                            if ui
                                .selectable_label(
                                    self.show_cmd_bar,
                                    RichText::new("Cmd>").size(10.8).strong().color(if self.show_cmd_bar { GOLD } else { MUTED }),
                                )
                                .on_hover_text("Toggle Studio Command Line bar (Hotkey: /)")
                                .clicked()
                            {
                                self.show_cmd_bar = !self.show_cmd_bar;
                                if self.show_cmd_bar {
                                    self.cmd_focus_next = true;
                                }
                            }
                            if !self.armor_set.components.is_empty()
                                && ui
                                    .add(egui::Button::new(RichText::new("Smart Fit").size(10.8).strong().color(Color32::WHITE)).fill(PRIMARY_FILL))
                                    .on_hover_text("Geometry-aware Smart Auto-Fit: auto-orients, scales, aligns to body surface, clears clipping & projects JBM morphs")
                                    .clicked()
                            {
                                if self.move_whole_set {
                                    self.smart_fit_entire_set();
                                } else {
                                    self.auto_fit_active_component();
                                }
                            }
                        });
                    });

                // Contextual 1-line Bar for 3D Cage OR Paint / Mask / Skin-Safe / Sculpt brushes!
                if self.sculpt_mode == SculptMode::Cage {
                    self.ensure_active_cage();
                }
                let is_brush_mode = !matches!(
                    self.sculpt_mode,
                    SculptMode::Orbit | SculptMode::MoveGizmo | SculptMode::RotateGizmo | SculptMode::ScaleGizmo
                );
                if is_brush_mode {
                    ui.add_space(4.0);
                    egui::Frame::new()
                        .fill(Color32::from_rgb(18, 36, 54))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(44, 86, 108)))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(9, 4))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().slider_width = 64.0;
                                if self.sculpt_mode == SculptMode::Cage {
                                    let mut cage_changed = false;
                                    let mut do_reset = false;
                                    let mut do_commit = false;
                                    if let Some(ref mut cage) = self.active_cage {
                                        ui.label(RichText::new("3D CAGE:").size(10.8).strong().color(AQUA));
                                        for (ri, r) in cage.rings.iter().enumerate() {
                                            let lbl = if r.is_modified() { format!("{}*", r.label) } else { r.label.clone() };
                                            if ui.selectable_label(self.cage_active_ring == ri, RichText::new(lbl).size(10.4)).clicked() {
                                                self.cage_active_ring = ri;
                                            }
                                        }
                                        if let Some(r) = cage.rings.get_mut(self.cage_active_ring) {
                                            ui.separator();
                                            cage_changed |= ui.add(egui::Slider::new(&mut r.dz, -25.0..=25.0).text("Raise Z").fixed_decimals(1)).changed();
                                            cage_changed |= ui.add(egui::Slider::new(&mut r.scale_x, 0.55..=1.60).text("Width").fixed_decimals(2)).changed();
                                            cage_changed |= ui.add(egui::Slider::new(&mut r.scale_y_front, 0.55..=1.60).text("Front").fixed_decimals(2)).changed();
                                            cage_changed |= ui.add(egui::Slider::new(&mut r.scale_y_back, 0.55..=1.60).text("Back").fixed_decimals(2)).changed();
                                        }
                                        let stop_col = if self.skin_stop_clamp { Color32::from_rgb(92, 232, 148) } else { MUTED };
                                        if ui.checkbox(&mut self.skin_stop_clamp, RichText::new("Skin Stop").size(10.6).strong().color(stop_col)).changed() {
                                            cage_changed = true;
                                        }
                                        if cage.has_edits() && ui.add(egui::Button::new(RichText::new("Apply").size(10.6).strong().color(Color32::WHITE)).fill(PRIMARY_FILL)).clicked() {
                                            do_commit = true;
                                        }
                                        if cage.has_edits() && ui.small_button("Reset").clicked() {
                                            do_reset = true;
                                        }
                                    }
                                    if do_reset {
                                        if let Some(ref mut cage) = self.active_cage { cage.reset_all(); }
                                        self.apply_active_cage_live(true);
                                    } else if do_commit {
                                        if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) { ws.push_undo(); }
                                        self.apply_active_cage_live(true);
                                        self.active_cage = None;
                                        self.ensure_active_cage();
                                        self.set_status("Applied 3D Cage deformation cleanly (undoable with Ctrl+Z).", false);
                                    } else if cage_changed {
                                        self.apply_active_cage_live(false);
                                    }
                                } else if self.sculpt_mode == SculptMode::Mask {
                                    let m_n = self.active_ws().map(|w| w.mesh.masked_vert_count()).unwrap_or(0);
                                    ui.label(RichText::new(format!("FREEZE MASK ({m_n} verts):")).size(10.8).strong().color(Color32::from_rgb(138, 162, 255)));
                                    ui.add(egui::Slider::new(&mut self.brush_radius, 1.5..=25.0).text("Size").fixed_decimals(1));
                                    ui.add(egui::Slider::new(&mut self.brush_strength, 0.10..=1.0).text("Str").fixed_decimals(2));
                                    ui.checkbox(&mut self.symmetry_x, RichText::new("Sym X").size(10.6));
                                    ui.separator();
                                    if ui.add_enabled(m_n > 0, egui::Button::new(RichText::new("Blur Edge").size(10.6))).clicked() {
                                        let _ = self.run_studio_command(StudioCommand::BlurMask);
                                    }
                                    if ui.small_button("Invert").clicked() {
                                        let _ = self.run_studio_command(StudioCommand::InvertMask);
                                    }
                                    if ui.add_enabled(m_n > 0, egui::Button::new(RichText::new("Clear Mask").size(10.6))).clicked() {
                                        let _ = self.run_studio_command(StudioCommand::ClearMask);
                                    }
                                } else if self.sculpt_mode == SculptMode::SelectFaces {
                                    let sel_n = self.active_ws().map(|w| w.mesh.selected_tri_count()).unwrap_or(0);
                                    let rigid_n = self.active_ws().map(|w| w.mesh.rigid_props.len()).unwrap_or(0);
                                    ui.label(RichText::new(format!("PAINT SELECT ({sel_n} tris):")).size(10.8).strong().color(GOLD));
                                    ui.add(egui::Slider::new(&mut self.brush_radius, 1.5..=25.0).text("Size").fixed_decimals(1));
                                    ui.checkbox(&mut self.smart_select_normal, RichText::new("Smart Normal").size(10.6))
                                        .on_hover_text("Only paint faces facing the same direction (never bleeds through back walls or sharp creases)");
                                    ui.checkbox(&mut self.smart_select_material, RichText::new("Same Mat").size(10.6))
                                        .on_hover_text("Restrict brush painting to triangles with the same material/dye slot");
                                    ui.checkbox(&mut self.symmetry_x, RichText::new("Sym X").size(10.6));
                                    ui.separator();
                                    if ui.add_enabled(sel_n > 0, egui::Button::new(RichText::new("Pin Rigid").size(10.6).strong().color(Color32::WHITE)).fill(Color32::from_rgb(24, 128, 92)))
                                        .on_hover_text("Lock painted hip pouches, belt buckles, or ornaments as a Rigid 3D Prop so they NEVER squish or warp during fitting!")
                                        .clicked()
                                    {
                                        let _ = self.run_studio_command(StudioCommand::PinRigid);
                                    }
                                    if rigid_n > 0 && ui.small_button(format!("Unpin ({rigid_n})")).clicked() {
                                        let _ = self.run_studio_command(StudioCommand::ClearRigid);
                                    }
                                    if ui.add_enabled(sel_n > 0, egui::Button::new(RichText::new("Detach Piece").size(10.6).strong().color(Color32::WHITE)).fill(PRIMARY_FILL))
                                        .on_hover_text("Extract painted faces into a brand-new standalone selectable armor piece!")
                                        .clicked()
                                    {
                                        if let Err(e) = self.detach_selected_piece(None) {
                                            self.set_status(e, true);
                                        }
                                    }
                                    if ui.add_enabled(sel_n > 0, egui::Button::new(RichText::new("Delete Sel").size(10.6))).clicked() {
                                        let _ = self.run_studio_command(StudioCommand::DeleteSelected);
                                    }
                                    if ui.add_enabled(sel_n > 0, egui::Button::new(RichText::new("Keep Only").size(10.6))).clicked() {
                                        let _ = self.run_studio_command(StudioCommand::KeepSelected);
                                    }
                                    if ui.add_enabled(sel_n > 0, egui::Button::new(RichText::new("Grow").size(10.6))).clicked() {
                                        let _ = self.run_studio_command(StudioCommand::GrowSelection);
                                    }
                                    if ui.add_enabled(sel_n > 0, egui::Button::new(RichText::new("Clear").size(10.6))).clicked() {
                                        let _ = self.run_studio_command(StudioCommand::ClearSelection);
                                    }
                                    if sel_n > 0 {
                                        ui.separator();
                                        ui.add(egui::Slider::new(&mut self.sel_feather_cm, 1.0..=18.0).text("Feather").fixed_decimals(0));
                                        let f = self.sel_feather_cm;
                                        let ss = self.skin_stop_clamp;
                                        if ui.small_button("↑ +2cm").on_hover_text("Smoothly raise painted region +2 cm (feathered, seam-locked)").clicked() {
                                            let _ = self.region_edit_active(None, None, 2.0, 0.0, 1.0, f, ss);
                                        }
                                        if ui.small_button("↓ -2cm").on_hover_text("Smoothly lower painted region -2 cm").clicked() {
                                            let _ = self.region_edit_active(None, None, -2.0, 0.0, 1.0, f, ss);
                                        }
                                        if ui.small_button("Shrink").on_hover_text("Smoothly shrink/cinch painted region inward toward body (Skin Stop protected)").clicked() {
                                            let _ = self.region_edit_active(None, None, 0.0, 1.0, 0.94, f, ss);
                                        }
                                        if ui.small_button("Expand").on_hover_text("Smoothly flare/expand painted region outward").clicked() {
                                            let _ = self.region_edit_active(None, None, 0.0, -1.0, 1.06, f, ss);
                                        }
                                    }
                                } else {
                                    let bname = match self.sculpt_mode {
                                        SculptMode::Shrink => "SHRINK / CINCH:",
                                        SculptMode::SkinClean => "SKIN-SAFE CLEAN:",
                                        SculptMode::SkinPush => "SKIN-STOP PUSH:",
                                        SculptMode::Grab => "GRAB:",
                                        SculptMode::FormShape => "FORM SHAPE:",
                                        SculptMode::RestoreDetails => "RESTORE DETAILS:",
                                        SculptMode::Smooth => "SMOOTH:",
                                        SculptMode::Stretch => "STRETCH:",
                                        _ => "PUSH:",
                                    };
                                    ui.label(RichText::new(bname).size(10.8).strong().color(AQUA));
                                    ui.add(egui::Slider::new(&mut self.brush_radius, 1.5..=25.0).text("Size").fixed_decimals(1));
                                    ui.add(egui::Slider::new(&mut self.brush_strength, 0.05..=1.0).text("Str").fixed_decimals(2));
                                    ui.add(egui::Slider::new(&mut self.form_clearance_cm, 0.15..=2.5).text("Skin Gap").fixed_decimals(2));
                                    let stop_col = if self.skin_stop_clamp { Color32::from_rgb(92, 232, 148) } else { MUTED };
                                    ui.checkbox(&mut self.skin_stop_clamp, RichText::new("Skin Stop").size(10.8).strong().color(stop_col))
                                        .on_hover_text("Hard barrier: prevents ANY brush from pushing armor closer than Skin Gap to the body skin!");
                                    ui.checkbox(&mut self.symmetry_x, RichText::new("Sym X").size(10.6));
                                    if ui.small_button("Clean Clip").on_hover_text("Instantly lift all clipping vertices on active piece outside the skin").clicked() {
                                        let _ = self.clean_clipping_pieces(false, None);
                                    }
                                }
                            });
                        });
                }

                ui.add_space(4.0);

                // Reserve space at bottom of CentralPanel for optional Cmd> Command Bar + Animation Bar
                let anim_bar_h = 40.0;
                let cmd_bar_h = if self.show_cmd_bar {
                    if self.cmd_last_output.contains('\n') { 108.0 } else { 38.0 }
                } else {
                    0.0
                };
                let mut avail = ui.available_size();
                avail.y = (avail.y - anim_bar_h - cmd_bar_h - 10.0).max(160.0);
                let (rect, resp) = ui.allocate_exact_size(avail, Sense::click_and_drag());
                self.handle_viewport_input(&ctx, rect, &resp);

                // Assemble cached render inputs (ZERO per-frame vertex/texture copies while orbiting!)
                let mut render_meshes = Vec::new();
                let fetch_cached = |key: &str,
                                        mesh: &Mesh3D,
                                        slot_cfgs: Option<&[crate::jbm_config::MaterialSlotConfig]>,
                                        is_body: bool,
                                        is_active: bool,
                                        textured: bool,
                                        clip_tint: bool,
                                        wireframe: bool,
                                        highlight_col_str: [f32; 4],
                                        show_stretch: bool,
                                        cache: &mut HashMap<String, (u64, bool, bool, bool, bool, [u32; 4], bool, Arc<RenderMeshInput>)>|
                 -> Arc<RenderMeshInput> {
                    let hl_bits = [
                        highlight_col_str[0].to_bits(),
                        highlight_col_str[1].to_bits(),
                        highlight_col_str[2].to_bits(),
                        highlight_col_str[3].to_bits(),
                    ];
                    if let Some((ver, act, tex, clip, wire, hlb, st, arc)) = cache.get(key) {
                        if *ver == mesh.gpu_version
                            && *act == is_active
                            && *tex == textured
                            && *clip == clip_tint
                            && *wire == wireframe
                            && *hlb == hl_bits
                            && *st == show_stretch
                        {
                            return arc.clone();
                        }
                    }
                    let built = Arc::new(build_render_input(
                        key,
                        mesh,
                        slot_cfgs,
                        is_body,
                        is_active,
                        textured,
                        clip_tint,
                        wireframe,
                        highlight_col_str,
                        show_stretch,
                    ));
                    cache.insert(
                        key.to_string(),
                        (mesh.gpu_version, is_active, textured, clip_tint, wireframe, hl_bits, show_stretch, built.clone()),
                    );
                    built
                };

                if self.show_body {
                    let body_ref = match self.body_mode {
                        BodyMode::VanillaMale => self.male_body.as_ref(),
                        BodyMode::VanillaFemale | BodyMode::JbmFemale => self.female_body.as_ref(),
                    };
                    if let Some(b) = body_ref {
                        let k = if self.body_mode == BodyMode::VanillaMale { "body_m" } else { "body_f" };
                        render_meshes.push(fetch_cached(k, b, None, true, false, self.textured, self.clip_tint, false, [0.0; 4], false, &mut self.render_cache));
                    }
                }
                if self.show_head {
                    let head_ref = match self.body_mode {
                        BodyMode::VanillaMale => self.male_head.as_ref(),
                        BodyMode::VanillaFemale | BodyMode::JbmFemale => self.female_head.as_ref(),
                    };
                    if let Some(h) = head_ref {
                        let k = if self.body_mode == BodyMode::VanillaMale { "head_m" } else { "head_f" };
                        render_meshes.push(fetch_cached(k, h, None, true, false, self.textured, self.clip_tint, false, [0.0; 4], false, &mut self.render_cache));
                    }
                }
                if self.show_armor {
                    let active_i = self.armor_set.active_idx;
                    for (ci, comp) in self.armor_set.components.iter().enumerate() {
                        if !comp.visible {
                            continue;
                        }
                        let k = format!("comp_{}", comp.id);
                        let hl = if self.show_highlight && comp.highlight_enabled {
                            [comp.highlight_color[0], comp.highlight_color[1], comp.highlight_color[2], self.highlight_strength]
                        } else {
                            [0.0; 4]
                        };
                        render_meshes.push(fetch_cached(
                            &k,
                            &comp.workspace.mesh,
                            Some(&comp.workspace.config.material_slots),
                            false,
                            active_i == Some(ci),
                            self.textured,
                            false,
                            self.wireframe,
                            hl,
                            self.show_stretch_map,
                            &mut self.render_cache,
                        ));
                    }
                }

                let ppp = ctx.pixels_per_point();
                let (overlay_lines, overlay_color) = self.build_overlay_lines();
                let cb = egui_wgpu::Callback::new_paint_callback(
                    rect,
                    ViewportCallback {
                        width_px: (rect.width() * ppp).max(1.0) as u32,
                        height_px: (rect.height() * ppp).max(1.0) as u32,
                        camera: self.camera,
                        lighting: self.lighting,
                        show_outline: self.show_outline,
                        meshes: render_meshes,
                        overlay_lines,
                        overlay_color,
                    },
                );
                ui.painter().add(cb);

                // Draw crisp 3D X-Ray Humanoid Skeleton Overlay when enabled
                if self.show_skeleton {
                    self.draw_skeleton_overlay(&ctx, ui.painter(), rect);
                }

                // Draw crisp anti-aliased 3D Move / Rotate / Scale Transform Gizmo + 3D Control Cage Handles!
                self.draw_3d_gizmo(ui.painter(), rect);
                self.draw_3d_cage(ui.painter(), rect);

                // Floating Viewport HUD Pills (Top-Left: Active Tool & Piece · Top-Right: Live Fit & Clipping Badge)
                if let Some(comp) = self.armor_set.active() {
                    let vp_painter = ui.painter().with_clip_rect(rect);
                    let tool_lbl = match self.sculpt_mode {
                        SculptMode::Orbit => "Orbit (Q)",
                        SculptMode::MoveGizmo => if self.magnet_snap { "Move (W) · Magnet ON" } else { "Move (W)" },
                        SculptMode::RotateGizmo => "Rotate (E)",
                        SculptMode::ScaleGizmo => "Scale (R)",
                        SculptMode::SkinClean => "SkinClean (C) · Seam-Locked",
                        SculptMode::SkinPush => "SkinPush (P) · Alt: To Skin",
                        SculptMode::Shrink => "Shrink / Cinch (K) · Alt: Expand",
                        SculptMode::SelectFaces => "Smart PaintSel (B)",
                        SculptMode::Mask => "Freeze Mask (M) · Alt: Unmask",
                        SculptMode::Cage => "3D Body Cage (L) · Drag Handles",
                        SculptMode::Grab => if self.skin_stop_clamp { "Grab (G) · Skin Stop" } else { "Grab (G)" },
                        SculptMode::FormShape => "Form Shape (F)",
                        SculptMode::RestoreDetails => "Restore Details (D)",
                        SculptMode::Smooth => "Smooth",
                        SculptMode::Stretch => "Stretch",
                        SculptMode::Push => "Push",
                    };
                    let left_txt = format!("{tool_lbl}  ·  {} ({})", comp.name, comp.anchor.label());
                    let left_galley = vp_painter.layout_no_wrap(left_txt, egui::FontId::proportional(11.2), Color32::from_rgb(232, 244, 252));
                    let left_pad = egui::vec2(9.0, 4.0);
                    let left_bg = egui::Rect::from_min_size(
                        rect.left_top() + egui::vec2(8.0, 8.0),
                        left_galley.size() + left_pad * 2.0,
                    );
                    vp_painter.rect(
                        left_bg,
                        CornerRadius::same(6),
                        Color32::from_rgba_unmultiplied(12, 24, 38, 205),
                        Stroke::new(1.0, Color32::from_rgba_unmultiplied(64, 128, 152, 160)),
                        egui::StrokeKind::Inside,
                    );
                    vp_painter.galley(left_bg.min + left_pad, left_galley, Color32::WHITE);

                    if let Some(ref d) = self.last_diagnostics {
                        let (badge_txt, badge_col, border_col) = if d.clipping_pct <= 0.6 && d.fit_score >= 82.0 {
                            (
                                format!("✓ Clean Fit · {:.0}/100 · {:.1}% Clip · {:.1}% Warp", d.fit_score, d.clipping_pct, d.mean_stretch_pct),
                                Color32::from_rgb(106, 238, 160),
                                Color32::from_rgba_unmultiplied(80, 205, 138, 175),
                            )
                        } else if d.clipping_pct <= 2.5 {
                            (
                                format!("● {:.0}/100 · {:.1}% Clip · {:.1}% Warp", d.fit_score, d.clipping_pct, d.mean_stretch_pct),
                                GOLD,
                                Color32::from_rgba_unmultiplied(230, 190, 110, 175),
                            )
                        } else {
                            (
                                format!("⚠ {:.1}% Clipping · {:.0}/100 · {:.1}% Warp", d.clipping_pct, d.fit_score, d.mean_stretch_pct),
                                ERR_COL,
                                Color32::from_rgba_unmultiplied(245, 130, 110, 190),
                            )
                        };
                        let right_galley = vp_painter.layout_no_wrap(badge_txt, egui::FontId::proportional(11.2), badge_col);
                        let rpad = egui::vec2(9.0, 4.0);
                        let rsz = right_galley.size() + rpad * 2.0;
                        let right_bg = egui::Rect::from_min_size(
                            egui::pos2(rect.right() - rsz.x - 8.0, rect.top() + 8.0),
                            rsz,
                        );
                        if right_bg.left() > left_bg.right() + 10.0 {
                            vp_painter.rect(
                                right_bg,
                                CornerRadius::same(6),
                                Color32::from_rgba_unmultiplied(12, 24, 38, 212),
                                Stroke::new(1.0, border_col),
                                egui::StrokeKind::Inside,
                            );
                            vp_painter.galley(right_bg.min + rpad, right_galley, badge_col);
                        }
                    }
                }

                let hint = if self.armor_set.components.is_empty() {
                    "Drop Meshy .glb / .fbx / FBX+.png .zip files here · Right-drag: Orbit · Shift-drag: Pan · Wheel: Zoom"
                } else {
                    match self.sculpt_mode {
                        SculptMode::MoveGizmo => "Drag ANY armor piece directly onto the body · Hold Ctrl (or Magnet): Snap to Body · Drag background / Right-drag: Orbit",
                        SculptMode::RotateGizmo => "Rotate (E): Drag armor or Red X / Green Y / Blue Z rings · Drag background / Right-drag: Orbit · Ctrl+Z: Undo",
                        SculptMode::ScaleGizmo => "Scale (R): Drag X/Y/Z cubes or Center diamond · Drag background / Right-drag: Orbit · Ctrl+Z: Undo",
                        SculptMode::SkinClean => "Skin-Safe Clean (C): Paint to smooth bumps & lift clipping · Seam-locked, NEVER rips or crosses skin · [ / ]: Size",
                        SculptMode::SkinPush => "Skin-Stop Push (P): Paint to push outward · Alt+Paint: Push inward STOPPING DEAD at body skin! · [ / ]: Size",
                        SculptMode::Shrink => "Shrink / Cinch Brush (K): Paint waist/sleeves to smoothly shrink inward (stops at skin, zero cracks) · Alt: Expand · [ / ]: Size",
                        SculptMode::SelectFaces => "Smart Paint-Select (B): Drag to paint faces · Shift+Click: Whole Island · Pin Rigid locks hip pouches/buckles!",
                        SculptMode::Mask => "Freeze Mask (M): Paint dark mask to lock finished breasts/shoulders/pouches · Shift+Click: Mask Island · Alt: Unmask",
                        SculptMode::Cage => "3D Body Cage (L): Drag Gold/Aqua side dots Up/Down (Raise) & Left/Right (Width) · Green = Front · Coral = Back · Drag bg: Orbit",
                        SculptMode::FormShape => "Form Shape Brush (F): Paint to conform armor onto body · Alt: Loosen · [ / ]: Brush Size",
                        SculptMode::RestoreDetails => "Restore Details Brush (D): Paint to restore crisp armor relief · Alt: Erase Sculpt · [ / ]: Brush Size",
                        _ => "Click any piece to select · W/E/R: Move/Rotate/Scale · C/P/B: SkinClean/SkinPush/PaintSel · /: Cmd> · Ctrl+S: Save",
                    }
                };
                ui.painter().text(
                    rect.left_bottom() + egui::vec2(10.0, -7.0),
                    egui::Align2::LEFT_BOTTOM,
                    hint,
                    egui::FontId::proportional(11.0),
                    Color32::from_rgba_unmultiplied(205, 226, 240, 175),
                );

                // Interactive Studio Cmd> Command Line Bar (for instant cleanup, batch ops, detach, save/open)
                if self.show_cmd_bar {
                    ui.add_space(4.0);
                    egui::Frame::new()
                        .fill(Color32::from_rgb(12, 23, 35))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(38, 66, 90)))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(10, 4))
                        .show(ui, |ui| {
                            let mut run_cmd: Option<String> = None;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Cmd>").size(11.5).strong().color(GOLD));
                                let te = ui.add(
                                    egui::TextEdit::singleline(&mut self.cmd_input)
                                        .hint_text("clean · clean-clip all · detach · smart-fit rigid · decimate 12000 · save · help")
                                        .desired_width((ui.available_width() - 235.0).max(150.0)),
                                );
                                if self.cmd_focus_next {
                                    te.request_focus();
                                    self.cmd_focus_next = false;
                                }
                                if te.has_focus() {
                                    if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                        run_cmd = Some(std::mem::take(&mut self.cmd_input));
                                    } else if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) && !self.cmd_history.is_empty() {
                                        let next = match self.cmd_hist_idx {
                                            None => self.cmd_history.len() - 1,
                                            Some(idx) => idx.saturating_sub(1),
                                        };
                                        self.cmd_hist_idx = Some(next);
                                        self.cmd_input = self.cmd_history[next].clone();
                                    } else if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                                        if let Some(idx) = self.cmd_hist_idx {
                                            if idx + 1 < self.cmd_history.len() {
                                                self.cmd_hist_idx = Some(idx + 1);
                                                self.cmd_input = self.cmd_history[idx + 1].clone();
                                            } else {
                                                self.cmd_hist_idx = None;
                                                self.cmd_input.clear();
                                            }
                                        }
                                    }
                                }
                                if ui.small_button("Run").clicked() && !self.cmd_input.trim().is_empty() {
                                    run_cmd = Some(std::mem::take(&mut self.cmd_input));
                                }
                                if ui.small_button("clean").on_hover_text("Strip cut/degenerate/duplicate tris & stray floating debris islands").clicked() {
                                    run_cmd = Some("clean".into());
                                }
                                if ui.small_button("clean-clip").on_hover_text("Lift all clipping vertices outside the body skin").clicked() {
                                    run_cmd = Some("clean-clip".into());
                                }
                                if ui.small_button("help").on_hover_text("Show all Cmd> commands").clicked() {
                                    run_cmd = Some("help".into());
                                }
                            });
                            if !self.cmd_last_output.is_empty() && self.cmd_last_output.contains('\n') {
                                ui.add_space(2.0);
                                ui.horizontal(|ui| {
                                    let col = if self.cmd_last_err { ERR_COL } else { Color32::from_rgb(190, 224, 236) };
                                    ui.label(RichText::new(&self.cmd_last_output).size(10.0).monospace().color(col));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                                        if ui.small_button("×").clicked() {
                                            self.cmd_last_output.clear();
                                        }
                                    });
                                });
                            }
                            if let Some(c) = run_cmd {
                                let _ = self.execute_console_line(&c);
                            }
                        });
                }

                ui.add_space(5.0);
                // Bottom Animation & Pose Preview Bar
                egui::Frame::new()
                    .fill(Color32::from_rgb(15, 29, 44))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let play_txt = if self.anim_playing { "⏸ Pause" } else { "▶ Play" };
                            if ui.button(RichText::new(play_txt).size(12.0).strong()).clicked() {
                                if self.active_anim_idx == 0 && self.animations.len() > 2 {
                                    // Clicking Play while on A-Pose jumps straight into Walk Cycle!
                                    self.active_anim_idx = 2;
                                    self.anim_time = 0.0;
                                    self.anim_playing = true;
                                    self.apply_current_animation();
                                } else {
                                    self.anim_playing = !self.anim_playing;
                                }
                            }

                            let cur_anim_name = self
                                .animations
                                .get(self.active_anim_idx)
                                .map(|c| c.name.clone())
                                .unwrap_or_else(|| "A-Pose (Rest)".into());
                            let mut picked_anim: Option<usize> = None;
                            egui::ComboBox::from_id_salt("anim_clip_cb")
                                .width(124.0)
                                .selected_text(cur_anim_name)
                                .show_ui(ui, |ui| {
                                    for (idx, clip) in self.animations.iter().enumerate() {
                                        if ui.selectable_label(self.active_anim_idx == idx, &clip.name).clicked() {
                                            picked_anim = Some(idx);
                                        }
                                    }
                                });
                            if let Some(idx) = picked_anim {
                                self.active_anim_idx = idx;
                                self.anim_time = 0.0;
                                if idx == 0 {
                                    self.reset_to_rest_pose();
                                } else {
                                    self.anim_playing = true;
                                    self.apply_current_animation();
                                }
                            }

                            let dur = self.animations.get(self.active_anim_idx).map(|c| c.duration.max(0.1)).unwrap_or(1.0);
                            ui.spacing_mut().slider_width = 105.0;
                            if ui.add_enabled(self.active_anim_idx > 0, egui::Slider::new(&mut self.anim_time, 0.0..=dur).show_value(false)).changed() {
                                self.anim_playing = false;
                                self.apply_current_animation();
                            }

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("Save Anim").on_hover_text("Save & archive this animation separately as a portable .jbmanim.json file").clicked() {
                                    self.save_active_animation_dialog();
                                }
                                if ui.small_button("+ Import").on_hover_text("Import animation from .glb / .gltf (Mixamo, Blender, UE5) or saved .jbmanim.json").clicked() {
                                    if let Some(p) = rfd::FileDialog::new()
                                        .add_filter("Animations (.glb, .gltf, .jbmanim.json)", &["glb", "gltf", "json"])
                                        .pick_file()
                                    {
                                        self.import_animation_file(&p);
                                    }
                                }
                                if self.active_anim_idx > 0 && ui.small_button("A-Pose").on_hover_text("Return to rest pose for sculpting").clicked() {
                                    self.reset_to_rest_pose();
                                }
                                egui::ComboBox::from_id_salt("anim_speed_cb")
                                    .width(42.0)
                                    .selected_text(format!("{}×", self.anim_speed))
                                    .show_ui(ui, |ui| {
                                        for s in [0.25f32, 0.5, 1.0, 1.5, 2.0] {
                                            ui.selectable_value(&mut self.anim_speed, s, format!("{s}×"));
                                        }
                                    });
                            });
                        });
                    });
            });
    }

    fn world_to_screen(&self, rect: egui::Rect, p: Vec3) -> Option<egui::Pos2> {
        let aspect = rect.width().max(1.0) / rect.height().max(1.0);
        let (nx, ny, _) = self.camera.project_ndc(p, aspect)?;
        Some(egui::pos2(
            rect.left() + (nx * 0.5 + 0.5) * rect.width(),
            rect.top() + (0.5 - ny * 0.5) * rect.height(),
        ))
    }

    fn gizmo_origin_and_len(&self) -> Option<(Vec3, f32)> {
        if !self.show_armor || self.active_anim_idx > 0 {
            return None;
        }
        if !matches!(self.sculpt_mode, SculptMode::MoveGizmo | SculptMode::RotateGizmo | SculptMode::ScaleGizmo) {
            return None;
        }
        let ws = self.active_ws()?;
        let c = ws.live_center();
        let dist = (self.camera.eye() - c).len().max(20.0);
        let len = (dist * 0.145).clamp(10.0, 42.0);
        Some((c, len))
    }

    fn hit_test_gizmo(&self, rect: egui::Rect, pointer: egui::Pos2) -> GizmoAxis {
        let Some((c, len)) = self.gizmo_origin_and_len() else { return GizmoAxis::None; };
        let Some(c2) = self.world_to_screen(rect, c) else { return GizmoAxis::None; };

        if pointer.distance(c2) <= 14.0 {
            return GizmoAxis::Free;
        }
        let axes = [
            (GizmoAxis::X, Vec3::new(1.0, 0.0, 0.0)),
            (GizmoAxis::Y, Vec3::new(0.0, 1.0, 0.0)),
            (GizmoAxis::Z, Vec3::new(0.0, 0.0, 1.0)),
        ];
        match self.sculpt_mode {
            SculptMode::MoveGizmo | SculptMode::ScaleGizmo => {
                let mut best = (14.0f32, GizmoAxis::None);
                for (ax, dir) in axes {
                    if let Some(tip) = self.world_to_screen(rect, c + dir * len) {
                        let d = dist_pt_seg_2d(pointer, c2, tip);
                        if d < best.0 {
                            best = (d, ax);
                        }
                    }
                }
                best.1
            }
            SculptMode::RotateGizmo => {
                let mut best = (12.0f32, GizmoAxis::None);
                let segs = 36usize;
                for (ax, n) in axes {
                    let u = if n.x.abs() > 0.5 { Vec3::new(0.0, 1.0, 0.0) } else { Vec3::new(1.0, 0.0, 0.0) };
                    let v = n.cross(u).normalize_or_zero();
                    let mut prev: Option<egui::Pos2> = None;
                    for i in 0..=segs {
                        let a = (i as f32 / segs as f32) * std::f32::consts::TAU;
                        let wp = c + (u * a.cos() + v * a.sin()) * (len * 0.92);
                        let sp = self.world_to_screen(rect, wp);
                        if let (Some(p0), Some(p1)) = (prev, sp) {
                            let d = dist_pt_seg_2d(pointer, p0, p1);
                            if d < best.0 {
                                best = (d, ax);
                            }
                        }
                        prev = sp;
                    }
                }
                best.1
            }
            _ => GizmoAxis::None,
        }
    }

    fn draw_skeleton_overlay(&self, ctx: &egui::Context, painter: &egui::Painter, rect: egui::Rect) {
        let Some(clip) = self.animations.get(self.active_anim_idx) else { return; };
        let joints_3d = clip.evaluate_joint_world_positions(self.anim_time);
        let mut pts: [Option<egui::Pos2>; BONE_COUNT] = [None; BONE_COUNT];
        for i in 0..BONE_COUNT {
            pts[i] = self.world_to_screen(rect, joints_3d[i]);
        }
        let cp = painter.with_clip_rect(rect);
        let hover_pos = ctx.input(|i| i.pointer.hover_pos());

        // Draw tapered X-ray bone links (Left = Aqua, Center = Gold, Right = Coral)
        for i in 0..BONE_COUNT {
            let Some(p_idx) = BONE_PARENT[i] else { continue; };
            let (Some(a), Some(b)) = (pts[p_idx], pts[i]) else { continue; };
            let col = if matches!(i, 6 | 7 | 8 | 12 | 13 | 14) {
                Color32::from_rgba_unmultiplied(88, 232, 220, 225)
            } else if matches!(i, 9 | 10 | 11 | 15 | 16 | 17) {
                Color32::from_rgba_unmultiplied(246, 140, 114, 225)
            } else {
                Color32::from_rgba_unmultiplied(245, 206, 112, 235)
            };
            let v = b - a;
            let len = v.length();
            if len > 4.0 {
                let dn = v / len;
                let perp = egui::vec2(-dn.y, dn.x);
                let mid = a + v * 0.22;
                let w = (len * 0.085).clamp(2.5, 7.0);
                let poly = vec![a, mid + perp * w, b, mid - perp * w];
                let fill = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 65);
                cp.add(egui::Shape::convex_polygon(poly, fill, Stroke::new(1.8, col)));
            } else {
                cp.line_segment([a, b], Stroke::new(2.0, col));
            }
        }

        // Draw crisp joint dots + bone name label on hover
        let mut hovered_bone: Option<(usize, egui::Pos2)> = None;
        for i in 0..BONE_COUNT {
            let Some(p) = pts[i] else { continue; };
            let is_hov = hover_pos.is_some_and(|hp| hp.distance(p) <= 10.0);
            if is_hov {
                hovered_bone = Some((i, p));
            }
            let r = if is_hov { 6.0 } else { 4.0 };
            let fill = if is_hov { Color32::WHITE } else { Color32::from_rgb(20, 35, 50) };
            let stroke_col = if matches!(i, 6 | 7 | 8 | 12 | 13 | 14) {
                AQUA
            } else if matches!(i, 9 | 10 | 11 | 15 | 16 | 17) {
                Color32::from_rgb(246, 140, 114)
            } else {
                GOLD
            };
            cp.circle(p, r, fill, Stroke::new(1.8, stroke_col));
        }
        if let Some((bi, p)) = hovered_bone {
            cp.text(
                p + egui::vec2(10.0, -8.0),
                egui::Align2::LEFT_BOTTOM,
                BONE_NAMES[bi],
                egui::FontId::proportional(11.5),
                Color32::WHITE,
            );
        }
    }

    fn draw_3d_gizmo(&self, painter: &egui::Painter, rect: egui::Rect) {
        let Some((c, len)) = self.gizmo_origin_and_len() else { return; };
        let Some(c2) = self.world_to_screen(rect, c) else { return; };
        let clip_painter = painter.with_clip_rect(rect);
        let active = if self.gizmo_dragging != GizmoAxis::None {
            self.gizmo_dragging
        } else {
            self.gizmo_hover
        };
        let axis_defs = [
            (GizmoAxis::X, Vec3::new(1.0, 0.0, 0.0), Color32::from_rgb(245, 92, 92), "X"),
            (GizmoAxis::Y, Vec3::new(0.0, 1.0, 0.0), Color32::from_rgb(86, 224, 134), "Y"),
            (GizmoAxis::Z, Vec3::new(0.0, 0.0, 1.0), Color32::from_rgb(92, 178, 250), "Z"),
        ];
        let hi_col = Color32::from_rgb(255, 232, 110);

        match self.sculpt_mode {
            SculptMode::MoveGizmo | SculptMode::ScaleGizmo => {
                for (ax, dir, base_col, label) in axis_defs {
                    let Some(tip) = self.world_to_screen(rect, c + dir * len) else { continue; };
                    let is_hi = active == ax;
                    let col = if is_hi { hi_col } else { base_col };
                    let thick = if is_hi { 4.0 } else { 2.6 };
                    clip_painter.line_segment([c2, tip], Stroke::new(thick, col));

                    let v2 = tip - c2;
                    let vlen = v2.length().max(1.0);
                    let dn = v2 / vlen;
                    let perp = egui::vec2(-dn.y, dn.x);
                    if self.sculpt_mode == SculptMode::MoveGizmo {
                        // Crisp arrowhead
                        let p1 = tip + dn * 6.0;
                        let p2 = tip - dn * 8.0 + perp * 5.5;
                        let p3 = tip - dn * 8.0 - perp * 5.5;
                        clip_painter.add(egui::Shape::convex_polygon(vec![p1, p2, p3], col, Stroke::NONE));
                    } else {
                        // Crisp scale cube handle
                        let r = egui::Rect::from_center_size(tip, egui::vec2(10.0, 10.0));
                        clip_painter.rect_filled(r, CornerRadius::same(2), col);
                    }
                    clip_painter.text(
                        tip + dn * 14.0,
                        egui::Align2::CENTER_CENTER,
                        label,
                        egui::FontId::proportional(11.5),
                        col,
                    );
                }
                let center_col = if active == GizmoAxis::Free { hi_col } else { Color32::from_rgb(245, 248, 255) };
                if self.sculpt_mode == SculptMode::ScaleGizmo {
                    let d = 8.0;
                    clip_painter.add(egui::Shape::convex_polygon(
                        vec![
                            c2 + egui::vec2(0.0, -d),
                            c2 + egui::vec2(d, 0.0),
                            c2 + egui::vec2(0.0, d),
                            c2 + egui::vec2(-d, 0.0),
                        ],
                        Color32::from_rgba_unmultiplied(center_col.r(), center_col.g(), center_col.b(), 140),
                        Stroke::new(2.0, center_col),
                    ));
                } else {
                    clip_painter.circle(
                        c2,
                        8.5,
                        Color32::from_rgba_unmultiplied(center_col.r(), center_col.g(), center_col.b(), 95),
                        Stroke::new(2.0, center_col),
                    );
                }
            }
            SculptMode::RotateGizmo => {
                let segs = 40usize;
                for (ax, n, base_col, label) in axis_defs {
                    let is_hi = active == ax;
                    let col = if is_hi { hi_col } else { base_col };
                    let thick = if is_hi { 3.6 } else { 2.2 };
                    let u = if n.x.abs() > 0.5 { Vec3::new(0.0, 1.0, 0.0) } else { Vec3::new(1.0, 0.0, 0.0) };
                    let v = n.cross(u).normalize_or_zero();
                    let mut pts = Vec::with_capacity(segs + 1);
                    for i in 0..=segs {
                        let a = (i as f32 / segs as f32) * std::f32::consts::TAU;
                        let wp = c + (u * a.cos() + v * a.sin()) * (len * 0.92);
                        if let Some(sp) = self.world_to_screen(rect, wp) {
                            pts.push(sp);
                        }
                    }
                    if pts.len() >= 2 {
                        clip_painter.add(egui::Shape::line(pts.clone(), Stroke::new(thick, col)));
                        clip_painter.text(
                            pts[pts.len() / 4],
                            egui::Align2::CENTER_CENTER,
                            label,
                            egui::FontId::proportional(11.5),
                            col,
                        );
                    }
                }
                let center_col = if active == GizmoAxis::Free { hi_col } else { Color32::from_rgb(235, 245, 255) };
                clip_painter.circle_stroke(c2, 10.0, Stroke::new(2.0, center_col));
            }
            _ => {}
        }
    }

    fn screen_ray_at(&self, rect: egui::Rect, p: egui::Pos2) -> crate::math::Ray {
        let aspect = rect.width().max(1.0) / rect.height().max(1.0);
        let nx = ((p.x - rect.left()) / rect.width().max(1.0)) * 2.0 - 1.0;
        let ny = 1.0 - ((p.y - rect.top()) / rect.height().max(1.0)) * 2.0;
        self.camera.screen_ray(nx, ny, aspect)
    }

    /// Raycasts ALL visible armor pieces and returns the closest hit `(component_idx, RayHit)`.
    fn pick_armor_under_cursor(&self, rect: egui::Rect, p: egui::Pos2) -> Option<(usize, RayHit)> {
        if !self.show_armor {
            return None;
        }
        let ray = self.screen_ray_at(rect, p);
        let mut best: Option<(usize, RayHit)> = None;
        for (i, comp) in self.armor_set.components.iter().enumerate() {
            if !comp.visible {
                continue;
            }
            let m = &comp.workspace.mesh;
            if let Some(hit) = m.bvh.as_ref().and_then(|b| b.raycast(&m.working_pos, &m.working_norm, &m.indices, ray)) {
                if best.is_none_or(|(_, bh)| hit.t < bh.t) {
                    best = Some((i, hit));
                }
            }
        }
        best
    }

    /// Raycasts the active Dragonwilds character body and head for live magnetic body-snapping!
    fn pick_body_under_cursor(&self, rect: egui::Rect, p: egui::Pos2) -> Option<RayHit> {
        let ray = self.screen_ray_at(rect, p);
        let mut best: Option<RayHit> = None;
        for mesh in [self.active_body(), self.active_head()].into_iter().flatten() {
            if let Some(hit) = mesh.bvh.as_ref().and_then(|b| b.raycast(&mesh.working_pos, &mesh.working_norm, &mesh.indices, ray)) {
                if best.is_none_or(|bh| hit.t < bh.t) {
                    best = Some(hit);
                }
            }
        }
        best
    }

    /// Returns the indices of components to transform together (active piece, or entire active detected set when `Move Set` is enabled).
    fn transform_target_indices(&self) -> Vec<usize> {
        let Some(ai) = self.armor_set.active_idx else { return Vec::new(); };
        if !self.move_whole_set {
            return vec![ai];
        }
        let Some(active_grp) = self.armor_set.components.get(ai).map(|c| c.set_group.to_ascii_lowercase()) else {
            return vec![ai];
        };
        self.armor_set
            .components
            .iter()
            .enumerate()
            .filter(|(_, c)| c.visible && c.set_group.to_ascii_lowercase() == active_grp)
            .map(|(i, _)| i)
            .collect()
    }

    fn handle_viewport_input(&mut self, ctx: &egui::Context, rect: egui::Rect, resp: &egui::Response) {
        // Keyboard Undo/Redo + Quick Tool Hotkeys (Q/W/E/R/G/F/D/[ / ])
        let typing = ctx.egui_wants_keyboard_input();
        ctx.input(|i| {
            if i.modifiers.ctrl && i.key_pressed(egui::Key::Z) {
                let jbm_f = self.body_mode.is_jbm_f();
                if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) {
                    if ws.do_undo() {
                        ws.evaluate(jbm_f, &self.sliders, true);
                    }
                }
            }
            if i.modifiers.ctrl && i.key_pressed(egui::Key::Y) {
                let jbm_f = self.body_mode.is_jbm_f();
                if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) {
                    if ws.do_redo() {
                        ws.evaluate(jbm_f, &self.sliders, true);
                    }
                }
            }
            if !typing && !i.modifiers.ctrl && !i.modifiers.alt {
                if i.key_pressed(egui::Key::Q) { self.sculpt_mode = SculptMode::Orbit; }
                if i.key_pressed(egui::Key::W) { self.sculpt_mode = SculptMode::MoveGizmo; }
                if i.key_pressed(egui::Key::E) { self.sculpt_mode = SculptMode::RotateGizmo; }
                if i.key_pressed(egui::Key::R) { self.sculpt_mode = SculptMode::ScaleGizmo; }
                if i.key_pressed(egui::Key::C) { self.sculpt_mode = SculptMode::SkinClean; }
                if i.key_pressed(egui::Key::P) { self.sculpt_mode = SculptMode::SkinPush; }
                if i.key_pressed(egui::Key::K) { self.sculpt_mode = SculptMode::Shrink; }
                if i.key_pressed(egui::Key::B) { self.sculpt_mode = SculptMode::SelectFaces; }
                if i.key_pressed(egui::Key::M) { self.sculpt_mode = SculptMode::Mask; }
                if i.key_pressed(egui::Key::L) { self.sculpt_mode = SculptMode::Cage; }
                if i.key_pressed(egui::Key::G) { self.sculpt_mode = SculptMode::Grab; }
                if i.key_pressed(egui::Key::F) { self.sculpt_mode = SculptMode::FormShape; }
                if i.key_pressed(egui::Key::D) { self.sculpt_mode = SculptMode::RestoreDetails; }
                if i.key_pressed(egui::Key::Slash) {
                    self.show_cmd_bar = true;
                    self.cmd_focus_next = true;
                }
                if i.key_pressed(egui::Key::OpenBracket) { self.brush_radius = (self.brush_radius - 1.5).max(1.5); }
                if i.key_pressed(egui::Key::CloseBracket) { self.brush_radius = (self.brush_radius + 1.5).min(25.0); }
            }
        });

        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        let delta = resp.drag_delta();
        let shift = ctx.input(|i| i.modifiers.shift);
        let ctrl = ctx.input(|i| i.modifiers.ctrl);
        let alt = ctx.input(|i| i.modifiers.alt);
        let scroll = ctx.input(|i| if resp.hovered() { i.smooth_scroll_delta.y } else { 0.0 });
        if scroll.abs() > 0.01 {
            self.camera.dist = (self.camera.dist * (1.0 - scroll * 0.0018)).clamp(24.0, 520.0);
        }

        // Orbit (Right-drag always, or Left-drag in Orbit mode) & Pan (Middle-drag or Shift+Drag)
        let pan_drag = resp.dragged_by(egui::PointerButton::Middle)
            || (shift && resp.dragged_by(egui::PointerButton::Primary));
        let orbit_drag = resp.dragged_by(egui::PointerButton::Secondary)
            || (!shift && self.sculpt_mode == SculptMode::Orbit && resp.dragged_by(egui::PointerButton::Primary));

        if pan_drag && delta.length_sq() > 0.0 {
            let (_, _, right, up) = self.camera.basis();
            let s = self.camera.dist * 0.0014;
            self.camera.target -= right * (delta.x * s) - up * (delta.y * s);
            return;
        }
        if orbit_drag && delta.length_sq() > 0.0 {
            self.camera.yaw -= delta.x * 0.008;
            self.camera.pitch = (self.camera.pitch + delta.y * 0.008).clamp(-1.45, 1.45);
            return;
        }
        // In Orbit mode, clicking any armor piece directly in the viewport selects it!
        if self.sculpt_mode == SculptMode::Orbit && resp.clicked_by(egui::PointerButton::Primary) {
            if let Some(p) = pointer_pos.filter(|p| rect.contains(*p)) {
                if let Some((ci, _)) = self.pick_armor_under_cursor(rect, p) {
                    self.armor_set.active_idx = Some(ci);
                    self.edit_target = "neutral".into();
                }
            }
        }

        // Interactive Direct Armor Grab + 3D Transform Gizmo (Move / Rotate / Scale)
        let is_gizmo = matches!(
            self.sculpt_mode,
            SculptMode::MoveGizmo | SculptMode::RotateGizmo | SculptMode::ScaleGizmo
        );
        if is_gizmo {
            self.hover_hit = None;
            let hovered_ptr = pointer_pos.filter(|p| rect.contains(*p));
            if self.gizmo_dragging == GizmoAxis::None && !self.gizmo_dragging_orbit {
                if let Some(p) = hovered_ptr {
                    self.gizmo_hover = self.hit_test_gizmo(rect, p);
                    self.hover_armor_idx = if self.gizmo_hover == GizmoAxis::None {
                        self.pick_armor_under_cursor(rect, p).map(|(i, _)| i)
                    } else {
                        self.armor_set.active_idx
                    };
                } else {
                    self.gizmo_hover = GizmoAxis::None;
                    self.hover_armor_idx = None;
                }
            }
            if self.gizmo_dragging != GizmoAxis::None {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if self.gizmo_hover != GizmoAxis::None {
                ctx.set_cursor_icon(egui::CursorIcon::Move);
            } else if self.hover_armor_idx.is_some() {
                ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }

            let primary_down = resp.dragged_by(egui::PointerButton::Primary)
                || (resp.is_pointer_button_down_on() && ctx.input(|i| i.pointer.primary_down()));
            if primary_down && !shift {
                if self.gizmo_dragging == GizmoAxis::None && !self.gizmo_dragging_orbit {
                    if self.active_anim_idx == 0 && self.gizmo_hover != GizmoAxis::None {
                        // Grabbed a 3D Gizmo X/Y/Z handle or center ring
                        self.gizmo_dragging = self.gizmo_hover;
                        for ci in self.transform_target_indices() {
                            if let Some(c) = self.armor_set.components.get_mut(ci) {
                                c.workspace.push_undo();
                            }
                        }
                    } else if self.active_anim_idx == 0 && self.hover_armor_idx.is_some() {
                        // Directly grabbed an armor piece right in the 3D viewport -> select it and drag freely!
                        let picked = self.hover_armor_idx.unwrap();
                        self.armor_set.active_idx = Some(picked);
                        self.edit_target = "neutral".into();
                        self.gizmo_dragging = GizmoAxis::Free;
                        for ci in self.transform_target_indices() {
                            if let Some(c) = self.armor_set.components.get_mut(ci) {
                                c.workspace.push_undo();
                            }
                        }
                    } else {
                        // Dragging empty background smoothly orbits the camera without switching modes!
                        self.gizmo_dragging_orbit = true;
                    }
                }
                if self.gizmo_dragging_orbit {
                    if delta.length_sq() > 0.0 {
                        self.camera.yaw -= delta.x * 0.008;
                        self.camera.pitch = (self.camera.pitch + delta.y * 0.008).clamp(-1.45, 1.45);
                    }
                    return;
                }
                if delta.length_sq() > 0.0 && self.active_anim_idx == 0 {
                    // Magnetic Body-Snap: when dragging an armor piece with Magnet ON or holding Ctrl,
                    // snap it directly onto the character body/head surface under the mouse cursor!
                    if self.sculpt_mode == SculptMode::MoveGizmo
                        && self.gizmo_dragging == GizmoAxis::Free
                        && (self.magnet_snap || ctrl)
                    {
                        if let Some(p) = hovered_ptr {
                            if let Some(body_hit) = self.pick_body_under_cursor(rect, p) {
                                let target_idxs = self.transform_target_indices();
                                let jbm_f = self.body_mode.is_jbm_f();
                                let target = self.edit_target.clone();
                                if let Some(cur_center) = self.active_ws().map(|w| w.live_center()) {
                                    // Seat gently outside body surface along surface normal
                                    let goal = body_hit.pos + body_hit.normal * (self.form_clearance_cm + 2.5);
                                    let shift_vec = goal - cur_center;
                                    for ci in target_idxs {
                                        if let Some(c) = self.armor_set.components.get_mut(ci) {
                                            let l = c.workspace.layer_mut(&target);
                                            l.translate[0] += shift_vec.x;
                                            l.translate[1] += shift_vec.y;
                                            l.translate[2] += shift_vec.z;
                                            c.workspace.evaluate(jbm_f, &self.sliders, false);
                                        }
                                    }
                                    return;
                                }
                            }
                        }
                    }

                    if let Some((c, len)) = self.gizmo_origin_and_len() {
                        let (_, _, right, up) = self.camera.basis();
                        let dist = (self.camera.eye() - c).len().max(20.0);
                        let px_cm = (2.0 * dist * (38.0f32.to_radians() * 0.5).tan()) / rect.height().max(1.0);
                        let cam = self.camera;
                        let aspect = rect.width().max(1.0) / rect.height().max(1.0);
                        let proj2 = |wp: Vec3| -> Option<egui::Pos2> {
                            let (nx, ny, _) = cam.project_ndc(wp, aspect)?;
                            Some(egui::pos2(
                                rect.left() + (nx * 0.5 + 0.5) * rect.width(),
                                rect.top() + (0.5 - ny * 0.5) * rect.height(),
                            ))
                        };
                        let axis_proj = |dir: Vec3| -> f32 {
                            if let (Some(p0), Some(p1)) = (proj2(c), proj2(c + dir * len)) {
                                let v = p1 - p0;
                                let vl = v.length().max(1.0);
                                let d2 = v / vl;
                                (delta.x * d2.x + delta.y * d2.y) * px_cm
                            } else {
                                0.0
                            }
                        };
                        let target = self.edit_target.clone();
                        let jbm_f = self.body_mode.is_jbm_f();
                        let target_idxs = self.transform_target_indices();
                        for ci in target_idxs {
                            if let Some(ws) = self.armor_set.components.get_mut(ci).map(|comp| &mut comp.workspace) {
                                match self.sculpt_mode {
                                    SculptMode::MoveGizmo => {
                                        let l = ws.layer_mut(&target);
                                        match self.gizmo_dragging {
                                            GizmoAxis::X => l.translate[0] += axis_proj(Vec3::new(1.0, 0.0, 0.0)),
                                            GizmoAxis::Y => l.translate[1] += axis_proj(Vec3::new(0.0, 1.0, 0.0)),
                                            GizmoAxis::Z => l.translate[2] += axis_proj(Vec3::new(0.0, 0.0, 1.0)),
                                            GizmoAxis::Free | GizmoAxis::None => {
                                                let mv = right * (delta.x * px_cm) - up * (delta.y * px_cm);
                                                l.translate[0] += mv.x;
                                                l.translate[1] += mv.y;
                                                l.translate[2] += mv.z;
                                            }
                                        }
                                    }
                                    SculptMode::RotateGizmo => {
                                        let l = ws.layer_mut("neutral");
                                        let deg = (delta.x - delta.y) * 0.55;
                                        match self.gizmo_dragging {
                                            GizmoAxis::X => l.rotate_deg[0] = (l.rotate_deg[0] + deg).clamp(-180.0, 180.0),
                                            GizmoAxis::Y => l.rotate_deg[1] = (l.rotate_deg[1] + deg).clamp(-180.0, 180.0),
                                            GizmoAxis::Z => l.rotate_deg[2] = (l.rotate_deg[2] - delta.x * 0.65).clamp(-180.0, 180.0),
                                            GizmoAxis::Free | GizmoAxis::None => {
                                                l.rotate_deg[2] = (l.rotate_deg[2] - delta.x * 0.55).clamp(-180.0, 180.0);
                                                l.rotate_deg[0] = (l.rotate_deg[0] + delta.y * 0.55).clamp(-180.0, 180.0);
                                            }
                                        }
                                    }
                                    SculptMode::ScaleGizmo => {
                                        let l = ws.layer_mut(&target);
                                        match self.gizmo_dragging {
                                            GizmoAxis::X => {
                                                let d = axis_proj(Vec3::new(1.0, 0.0, 0.0)) * 0.025;
                                                l.scale[0] = (l.scale[0] + d).clamp(0.05, 4.0);
                                            }
                                            GizmoAxis::Y => {
                                                let d = axis_proj(Vec3::new(0.0, 1.0, 0.0)) * 0.025;
                                                l.scale[1] = (l.scale[1] + d).clamp(0.05, 4.0);
                                            }
                                            GizmoAxis::Z => {
                                                let d = axis_proj(Vec3::new(0.0, 0.0, 1.0)) * 0.025;
                                                l.scale[2] = (l.scale[2] + d).clamp(0.05, 4.0);
                                            }
                                            GizmoAxis::Free | GizmoAxis::None => {
                                                let f = (1.0 + (delta.x - delta.y) * 0.0045).clamp(0.85, 1.15);
                                                for k in 0..3 {
                                                    l.scale[k] = (l.scale[k] * f).clamp(0.05, 4.0);
                                                }
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                                ws.evaluate(jbm_f, &self.sliders, false);
                            }
                        }
                    }
                }
            } else {
                if self.gizmo_dragging != GizmoAxis::None {
                    self.gizmo_dragging = GizmoAxis::None;
                    self.refresh_armor_deform(true);
                    self.measure_active_diagnostics();
                }
                self.gizmo_dragging_orbit = false;
            }
            return;
        }
        self.gizmo_hover = GizmoAxis::None;
        self.gizmo_dragging = GizmoAxis::None;
        self.gizmo_dragging_orbit = false;
        self.hover_armor_idx = None;

        // Compute BVH raycast hit on armor mesh for live brush ring & sculpting
        let aspect = rect.width().max(1.0) / rect.height().max(1.0);
        let ray = pointer_pos.filter(|p| rect.contains(*p)).map(|p| {
            let nx = ((p.x - rect.left()) / rect.width().max(1.0)) * 2.0 - 1.0;
            let ny = 1.0 - ((p.y - rect.top()) / rect.height().max(1.0)) * 2.0;
            self.camera.screen_ray(nx, ny, aspect)
        });
        if self.sculpt_mode != SculptMode::Orbit && self.show_armor {
            if let (Some(r), Some(ws)) = (ray, self.active_ws()) {
                self.hover_hit = ws.mesh.bvh.as_ref().and_then(|b| {
                    b.raycast(&ws.mesh.working_pos, &ws.mesh.working_norm, &ws.mesh.indices, r)
                });
            } else {
                self.hover_hit = None;
            }
        } else {
            self.hover_hit = None;
        }

        // Interactive 3D Body-Zone Control Cage handle dragging (L)
        if self.sculpt_mode == SculptMode::Cage && self.show_armor && self.active_anim_idx == 0 {
            self.hover_hit = None;
            let hovered_ptr = pointer_pos.filter(|p| rect.contains(*p));
            let primary_down = resp.dragged_by(egui::PointerButton::Primary)
                || (resp.is_pointer_button_down_on() && ctx.input(|i| i.pointer.primary_down()));
            if primary_down && !shift {
                if self.cage_dragging.is_none() && !self.gizmo_dragging_orbit {
                    let mut hit_handle: Option<(usize, usize)> = None;
                    if let (Some(p), Some(cage)) = (hovered_ptr, self.active_cage.as_ref()) {
                        let mut best_d = 15.0f32;
                        for (ri, r) in cage.rings.iter().enumerate() {
                            for (hi, &hp) in r.handle_positions().iter().enumerate() {
                                if let Some(sp) = self.world_to_screen(rect, hp) {
                                    let d = sp.distance(p);
                                    if d < best_d {
                                        best_d = d;
                                        hit_handle = Some((ri, hi));
                                    }
                                }
                            }
                        }
                    }
                    if let Some((ri, hi)) = hit_handle {
                        self.cage_active_ring = ri;
                        self.cage_dragging = Some((ri, hi));
                        if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) {
                            ws.push_undo();
                        }
                    } else {
                        self.gizmo_dragging_orbit = true;
                    }
                }
                if self.gizmo_dragging_orbit {
                    if delta.length_sq() > 0.0 {
                        self.camera.yaw -= delta.x * 0.008;
                        self.camera.pitch = (self.camera.pitch + delta.y * 0.008).clamp(-1.45, 1.45);
                    }
                    return;
                }
                if let Some((ri, hi)) = self.cage_dragging {
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                    if delta.length_sq() > 0.0 {
                        let px_cm = (self.camera.dist * 0.0011).clamp(0.08, 0.45);
                        if let Some(cage) = self.active_cage.as_mut() {
                            if let Some(r) = cage.rings.get_mut(ri) {
                                r.dz = (r.dz - delta.y * px_cm).clamp(-25.0, 25.0);
                                let sx_sign = if hi == 1 { -1.0 } else { 1.0 };
                                match hi {
                                    0 | 1 => r.scale_x = (r.scale_x + delta.x * sx_sign * 0.0045).clamp(0.55, 1.60),
                                    2 => r.scale_y_front = (r.scale_y_front + delta.x * 0.0045).clamp(0.55, 1.60),
                                    _ => r.scale_y_back = (r.scale_y_back - delta.x * 0.0045).clamp(0.55, 1.60),
                                }
                            }
                        }
                        self.apply_active_cage_live(false);
                    }
                }
            } else {
                if self.cage_dragging.is_some() {
                    self.cage_dragging = None;
                    self.apply_active_cage_live(true);
                }
                self.gizmo_dragging_orbit = false;
            }
            return;
        }

        // Smart Paint-Select / Freeze Mask: Shift+Click flood-selects or flood-masks an entire connected island!
        if matches!(self.sculpt_mode, SculptMode::SelectFaces | SculptMode::Mask)
            && shift
            && resp.clicked_by(egui::PointerButton::Primary)
            && self.show_armor
            && self.active_anim_idx == 0
        {
            if let Some(hit) = self.hover_hit {
                if self.sculpt_mode == SculptMode::Mask {
                    let res = self.armor_set.active_mut().map(|c| {
                        let n = c.workspace.mask_connected_island(hit.tri_idx, !alt);
                        (n, c.workspace.mesh.masked_vert_count())
                    });
                    if let Some((n, total)) = res {
                        self.set_status(format!("{} island ({n} verts · {total} masked).", if alt { "Unmasked" } else { "Masked" }), false);
                    }
                } else {
                    let res = self.armor_set.active_mut().map(|c| {
                        let n = c.workspace.select_connected_island(hit.tri_idx, !alt);
                        (n, c.workspace.mesh.selected_tri_count())
                    });
                    if let Some((n, total)) = res {
                        self.set_status(
                            format!(
                                "{} connected island ({n} tris · {total} total selected).",
                                if alt { "Deselected" } else { "Selected" }
                            ),
                            false,
                        );
                    }
                }
            }
            return;
        }

        // Handle active sculpt / grab / skin-safe / form-shape / restore-details / smart-paint-select strokes on Left-drag
        if self.sculpt_mode != SculptMode::Orbit && !shift && self.show_armor && self.active_anim_idx == 0 {
            let primary_down = resp.dragged_by(egui::PointerButton::Primary)
                || (resp.is_pointer_button_down_on() && ctx.input(|i| i.pointer.primary_down()));
            if primary_down {
                if !self.sculpt_stroke_active {
                    if let Some(hit) = self.hover_hit {
                        self.sculpt_stroke_active = true;
                        if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) {
                            if !matches!(self.sculpt_mode, SculptMode::SelectFaces | SculptMode::Mask) {
                                ws.push_undo();
                            }
                            if self.sculpt_mode == SculptMode::Grab {
                                let r2 = self.brush_radius * self.brush_radius;
                                let mut verts = Vec::new();
                                let mut mirror = Vec::new();
                                let mir = Vec3::new(-hit.pos.x, hit.pos.y, hit.pos.z);
                                for (i, &p) in ws.mesh.working_pos.iter().enumerate() {
                                    let free_w = 1.0 - ws.mesh.masked_verts.get(i).copied().unwrap_or(0.0);
                                    if free_w <= 1e-3 { continue; }
                                    let d2 = (p - hit.pos).len_sq();
                                    if d2 < r2 { verts.push((i as u32, brush_falloff(d2.sqrt(), self.brush_radius) * free_w)); }
                                    if self.symmetry_x {
                                        let md2 = (p - mir).len_sq();
                                        if md2 < r2 { mirror.push((i as u32, brush_falloff(md2.sqrt(), self.brush_radius) * free_w)); }
                                    }
                                }
                                let (_, _, right, up) = self.camera.basis();
                                let px_scale = (2.0 * hit.t * (38.0f32.to_radians() * 0.5).tan()) / rect.height().max(1.0);
                                self.grab_state = Some(GrabState { verts, mirror_verts: mirror, right, up, px_scale });
                            }
                        }
                    }
                }
                let target_scale = if self.edit_target == "neutral" || self.edit_target == "JBM_F_StandardShape" {
                    1.0
                } else {
                    let w = self.sliders.get(&self.edit_target).copied().unwrap_or(0.0);
                    if w.abs() > 0.05 { 1.0 / w } else { 1.0 }
                };
                let jbm_f = self.body_mode.is_jbm_f();
                let anchor = self.armor_set.active().map(|c| c.anchor).unwrap_or(BodyAnchor::Torso);
                let ref_body_for_brush = if self.sculpt_mode == SculptMode::SelectFaces {
                    None
                } else if anchor == BodyAnchor::Head {
                    self.active_head().or_else(|| self.active_body()).cloned()
                } else {
                    self.active_body().cloned()
                };
                if self.sculpt_mode == SculptMode::Grab {
                    if let (Some(gs), Some(ws)) = (self.grab_state.as_ref(), self.armor_set.active_mut().map(|c| &mut c.workspace)) {
                        if delta.length_sq() > 0.0 {
                            let mv = (gs.right * (delta.x * gs.px_scale) - gs.up * (delta.y * gs.px_scale)) * target_scale;
                            let layer = ws.layer_mut(&self.edit_target);
                            let mut touched: Vec<u32> = Vec::with_capacity(gs.verts.len() + gs.mirror_verts.len());
                            for &(vi, w) in &gs.verts {
                                let e = layer.sculpt.entry(vi).or_insert([0.0; 3]);
                                e[0] += mv.x * w; e[1] += mv.y * w; e[2] += mv.z * w;
                                touched.push(vi);
                            }
                            if self.symmetry_x {
                                for &(vi, w) in &gs.mirror_verts {
                                    let e = layer.sculpt.entry(vi).or_insert([0.0; 3]);
                                    e[0] -= mv.x * w; e[1] += mv.y * w; e[2] += mv.z * w;
                                    touched.push(vi);
                                }
                            }
                            ws.evaluate(jbm_f, &self.sliders, false);
                            if self.skin_stop_clamp {
                                if let Some(ref body) = ref_body_for_brush {
                                    if ws.clamp_layer_to_skin(body, &self.edit_target, self.form_clearance_cm, Some(&touched)) > 0 {
                                        ws.evaluate(jbm_f, &self.sliders, false);
                                    }
                                }
                            } else {
                                ws.sync_seam_sculpt(&self.edit_target);
                            }
                        }
                    }
                } else if matches!(self.sculpt_mode, SculptMode::SkinClean | SculptMode::SkinPush | SculptMode::Shrink) {
                    if let (Some(hit), Some(body), Some(ws)) = (self.hover_hit, ref_body_for_brush, self.armor_set.active_mut().map(|c| &mut c.workspace)) {
                        ws.apply_skin_safe_brush(
                            &body,
                            &self.edit_target,
                            target_scale,
                            self.sculpt_mode,
                            hit.pos,
                            self.brush_radius,
                            self.brush_strength,
                            self.form_clearance_cm,
                            alt,
                            self.symmetry_x,
                        );
                        ws.evaluate(jbm_f, &self.sliders, false);
                    }
                } else if self.sculpt_mode == SculptMode::FormShape {
                    if let (Some(hit), Some(body), Some(ws)) = (self.hover_hit, ref_body_for_brush, self.armor_set.active_mut().map(|c| &mut c.workspace)) {
                        ws.apply_form_shape_brush(
                            &body,
                            &self.edit_target,
                            target_scale,
                            hit.pos,
                            self.brush_radius,
                            self.brush_strength,
                            self.form_clearance_cm,
                            self.form_max_pull_cm,
                            alt,
                            self.symmetry_x,
                        );
                        ws.evaluate(jbm_f, &self.sliders, false);
                        if self.skin_stop_clamp {
                            let r2 = (self.brush_radius + 1.5).powi(2);
                            let mir = Vec3::new(-hit.pos.x, hit.pos.y, hit.pos.z);
                            let touched: Vec<u32> = ws.mesh.working_pos.iter().enumerate()
                                .filter(|(_, p)| (**p - hit.pos).len_sq() < r2 || (self.symmetry_x && (**p - mir).len_sq() < r2))
                                .map(|(i, _)| i as u32)
                                .collect();
                            if ws.clamp_layer_to_skin(&body, &self.edit_target, self.form_clearance_cm, Some(&touched)) > 0 {
                                ws.evaluate(jbm_f, &self.sliders, false);
                            }
                        }
                    }
                } else if self.sculpt_mode == SculptMode::Mask {
                    if let (Some(hit), Some(ws)) = (self.hover_hit, self.armor_set.active_mut().map(|c| &mut c.workspace)) {
                        ws.paint_mask_verts(hit.pos, self.brush_radius, !alt, self.brush_strength, self.symmetry_x);
                    }
                } else if self.sculpt_mode == SculptMode::SelectFaces {
                    if let (Some(hit), Some(ws)) = (self.hover_hit, self.armor_set.active_mut().map(|c| &mut c.workspace)) {
                        ws.smart_paint_select_faces(
                            hit.pos,
                            hit.normal,
                            Some(hit.tri_idx),
                            self.brush_radius,
                            !alt,
                            self.symmetry_x,
                            self.smart_select_normal,
                            self.smart_select_material,
                        );
                    }
                } else if let (Some(hit), Some(ws)) = (self.hover_hit, self.armor_set.active_mut().map(|c| &mut c.workspace)) {
                    ws.apply_sculpt_brush(
                        &self.edit_target,
                        target_scale,
                        self.sculpt_mode,
                        hit.pos,
                        self.brush_radius,
                        self.brush_strength,
                        alt,
                        self.symmetry_x,
                    );
                    ws.evaluate(jbm_f, &self.sliders, false);
                    if self.skin_stop_clamp {
                        if let Some(ref body) = ref_body_for_brush {
                            let r2 = (self.brush_radius + 1.5).powi(2);
                            let mir = Vec3::new(-hit.pos.x, hit.pos.y, hit.pos.z);
                            let touched: Vec<u32> = ws.mesh.working_pos.iter().enumerate()
                                .filter(|(_, p)| (**p - hit.pos).len_sq() < r2 || (self.symmetry_x && (**p - mir).len_sq() < r2))
                                .map(|(i, _)| i as u32)
                                .collect();
                            if ws.clamp_layer_to_skin(body, &self.edit_target, self.form_clearance_cm, Some(&touched)) > 0 {
                                ws.evaluate(jbm_f, &self.sliders, false);
                            }
                        }
                    }
                }
            } else if self.sculpt_stroke_active {
                self.sculpt_stroke_active = false;
                self.grab_state = None;
                self.refresh_armor_deform(true);
                self.measure_active_diagnostics();
            }
        }
    }

    fn ui_edit_target_combo(&mut self, ui: &mut egui::Ui) {
        let mut options = vec![("neutral".to_string(), "Base Armor (Neutral — 100% Vanilla Safe)".to_string())];
        if self.body_mode != BodyMode::VanillaMale {
            options.push(("JBM_F_StandardShape".into(), "JBM Female Shape (JBM_F_StandardShape)".into()));
        }
        for (m, &w) in &self.sliders {
            if w.abs() > 0.05 {
                options.push((m.clone(), format!("Active Morph: {}", m.trim_start_matches("JBBB_"))));
            }
        }
        if !options.iter().any(|(k, _)| k == &self.edit_target) {
            self.edit_target = "neutral".into();
        }
        let cur_label = options
            .iter()
            .find(|(k, _)| k == &self.edit_target)
            .map(|(_, l)| l.clone())
            .unwrap_or_default();
        egui::ComboBox::from_id_salt("edit_target_cb")
            .selected_text(cur_label)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (k, label) in options {
                    ui.selectable_value(&mut self.edit_target, k, label);
                }
            });
    }

    fn ui_tab_transform_cut(&mut self, ui: &mut egui::Ui) {
        if self.armor_set.active().is_none() {
            egui::Frame::new().fill(CARD).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(12)).show(ui, |ui| {
                ui.label(RichText::new("No Armor Piece Selected").color(GOLD).strong());
                ui.add_space(4.0);
                ui.label(RichText::new("Drop Meshy .glb or .fbx files anywhere on the 3D viewport to start building your Armor Set, or open a mod .zip under Mod ZIPs.").size(12.0).color(MUTED));
            });
            return;
        }

        // 1. STEP 1: PLACE, FIT & UPDATE 3D MESH (Always open)
        egui::Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, Color32::from_rgb(38, 68, 92)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                let has_src = self.armor_set.active().and_then(|c| c.source_file.as_ref()).is_some();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("1. FIT & UPDATE 3D MESH").color(AQUA).size(11.5).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if has_src && ui.small_button("↻ Reload").on_hover_text("Reload updated .glb/.fbx from disk while keeping JBM setup").clicked() {
                            if let Err(e) = self.reload_active_component_source() {
                                self.set_status(e, true);
                            }
                        }
                        if ui.small_button("Replace Mesh…").on_hover_text("Swap in an updated 3D file (.glb/.fbx) while keeping anchor, dye slots & JBM values").clicked() {
                            self.replace_active_component_dialog();
                        }
                    });
                });
                ui.add_space(4.0);
                if let Some(comp) = self.armor_set.active_mut() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Piece:").color(MUTED));
                        if ui.add(egui::TextEdit::singleline(&mut comp.name).desired_width(ui.available_width())).changed() {
                            comp.workspace.config.asset_name = comp.name.clone();
                        }
                    });
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Style:").size(11.0).color(MUTED));
                    for &st in FitStyle::ALL {
                        let short = match st {
                            FitStyle::Balanced => "Balanced",
                            FitStyle::RigidPlate => "Rigid Plate",
                            FitStyle::TightCloth => "Tight Cloth",
                        };
                        if ui.selectable_label(self.fit_style == st, RichText::new(short).size(11.0).strong()).on_hover_text(st.label()).clicked() {
                            self.fit_style = st;
                        }
                    }
                });
                ui.add_space(4.0);
                if ui
                    .add_sized(
                        [ui.available_width(), 32.0],
                        egui::Button::new(RichText::new("Smart Auto-Fit to Body").strong().color(Color32::WHITE)).fill(PRIMARY_FILL),
                    )
                    .on_hover_text("Preserves your manual drag placement (or snaps on Anchor click), aligns 16 Z-slices to body silhouette, runs ARAP anti-warp conform, clears clipping & projects M429/M438 morphs")
                    .clicked()
                {
                    self.auto_fit_active_component();
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .button("Smart Fit Entire Set")
                        .on_hover_text("Run geometry-aware Smart Auto-Fit across every visible piece in your Armor Set")
                        .clicked()
                    {
                        self.smart_fit_entire_set();
                    }
                    if ui
                        .button("Split Into Parts")
                        .on_hover_text("Automatically split a combined armor set mesh into individually grabbable Helmet / Torso / Pauldrons / Legs pieces")
                        .clicked()
                    {
                        self.split_active_into_parts();
                    }
                });
                ui.add_space(6.0);

                let cur_anchor = self.armor_set.active().map(|c| c.anchor).unwrap_or(BodyAnchor::Torso);
                let mut picked_anchor: Option<BodyAnchor> = None;
                ui.horizontal_wrapped(|ui| {
                    for &anchor in BodyAnchor::ALL {
                        if ui.selectable_label(cur_anchor == anchor, RichText::new(anchor.label()).size(11.0)).clicked() {
                            picked_anchor = Some(anchor);
                        }
                    }
                });
                if let Some(anchor) = picked_anchor {
                    if self.active_anim_idx > 0 { self.reset_to_rest_pose(); }
                    let sex = self.body_mode.sex();
                    let male = self.body_mode == BodyMode::VanillaMale;
                    let jbm_f = self.body_mode.is_jbm_f();
                    let style = self.fit_style;
                    let body_opt = self.active_body().cloned();
                    let head_opt = self.active_head().cloned();
                    if let Some(comp) = self.armor_set.active_mut() {
                        comp.anchor = anchor;
                        if let Some(ref body) = body_opt {
                            let rep = smart_fit::smart_fit_to_body_styled(
                                &mut comp.workspace,
                                body,
                                head_opt.as_ref(),
                                anchor,
                                sex,
                                jbm_f,
                                &self.sliders,
                                self.form_clearance_cm,
                                style,
                                true,
                            );
                            self.last_diagnostics = Some(rep.diagnostics);
                        } else {
                            let (tmin, tmax, fit_w) = anchor.target_box(male);
                            comp.workspace.push_undo();
                            comp.workspace.config.slot = anchor.default_slot();
                            comp.workspace.snap_to_box(tmin, tmax, fit_w);
                            comp.workspace.evaluate(jbm_f, &self.sliders, true);
                        }
                    }
                    self.frame_anchor(anchor);
                    self.set_status(format!("Snapped & Smart-Fitted piece to {} ({}).", anchor.label(), anchor.default_slot().as_str()), false);
                }

                ui.add_space(5.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("Upright Y↔Z").on_hover_text("Fix Meshy/Blender assets imported lying flat").clicked() {
                        if self.active_anim_idx > 0 { self.reset_to_rest_pose(); }
                        let male = self.body_mode == BodyMode::VanillaMale;
                        let jbm_f = self.body_mode.is_jbm_f();
                        if let Some(comp) = self.armor_set.active_mut() {
                            comp.flipped_yz = !comp.flipped_yz;
                            comp.workspace.mesh.flip_yz_upright();
                            let (tmin, tmax, fit_w) = comp.anchor.target_box(male);
                            comp.workspace.snap_to_box(tmin, tmax, fit_w);
                            comp.workspace.evaluate(jbm_f, &self.sliders, true);
                        }
                    }
                    if ui.small_button("Turn 90°").clicked() {
                        if let Some(ws) = self.active_ws_mut() {
                            ws.push_undo();
                            ws.neutral.rotate_deg[2] = (ws.neutral.rotate_deg[2] + 90.0) % 360.0;
                        }
                        self.refresh_armor_deform(true);
                        if self.active_anim_idx > 0 { self.apply_current_animation(); }
                    }
                    if ui.small_button("Turn 180°").clicked() {
                        if let Some(ws) = self.active_ws_mut() {
                            ws.push_undo();
                            ws.neutral.rotate_deg[2] = (ws.neutral.rotate_deg[2] + 180.0) % 360.0;
                        }
                        self.refresh_armor_deform(true);
                        if self.active_anim_idx > 0 { self.apply_current_animation(); }
                    }
                    if ui.small_button("Center X=0").clicked() {
                        if let Some(ws) = self.active_ws_mut() {
                            ws.push_undo();
                            ws.neutral.translate[0] = -ws.mesh.center.x;
                        }
                        self.refresh_armor_deform(true);
                        if self.active_anim_idx > 0 { self.apply_current_animation(); }
                    }
                    if ui.small_button("Mirror L↔R").clicked() {
                        if let Some(idx) = self.armor_set.active_idx {
                            if let Some(ni) = self.armor_set.mirror_component_lr(idx) {
                                self.refresh_armor_deform(true);
                                if self.active_anim_idx > 0 { self.apply_current_animation(); }
                                let n = self.armor_set.components[ni].name.clone();
                                self.set_status(format!("Created mirrored twin '{n}'."), false);
                            }
                        }
                    }
                });
            });

        ui.add_space(6.0);

        // 2. STEP 2: ZERO-CLIP POLISH & ANTI-WARP CONFORM
        egui::Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, Color32::from_rgb(38, 76, 86)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("2. ZERO-CLIP POLISH & ANTI-WARP").color(AQUA).size(11.2).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.checkbox(&mut self.clip_tint, RichText::new("Red Skin").size(10.5))
                            .on_hover_text("Tint body skin bright red so any armor clipping stands out instantly");
                    });
                });
                if let Some(ref d) = self.last_diagnostics {
                    ui.add_space(3.0);
                    let score_col = if d.fit_score >= 85.0 {
                        Color32::from_rgb(92, 232, 148)
                    } else if d.fit_score >= 65.0 {
                        GOLD
                    } else {
                        ERR_COL
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Score: {:.0}/100", d.fit_score)).size(12.2).strong().color(score_col));
                        ui.label(RichText::new(format!("· Clip: {:.1}% · Warp: {:.1}% · Gap: {:.1}cm", d.clipping_pct, d.mean_stretch_pct, d.mean_clearance_cm)).size(10.8).color(MUTED));
                    });
                }
                ui.add_space(4.0);
                if ui
                    .add_sized(
                        [ui.available_width(), 29.0],
                        egui::Button::new(RichText::new("Fix Clip & Polish (Clean + ARAP + Skin Stop)").strong().color(Color32::WHITE)).fill(Color32::from_rgb(30, 118, 92)),
                    )
                    .on_hover_text("1-click polish: removes stray debris, runs ARAP edge-preserving anti-warp conform, hard-clamps every clipping vert outside skin & re-projects M429/M438 morphs")
                    .clicked()
                {
                    let _ = self.polish_pieces(false);
                }
                ui.add_space(4.0);
                ui.add(egui::Slider::new(&mut self.form_clearance_cm, 0.15..=3.0).text("Skin Gap (cm)"));
                ui.add(egui::Slider::new(&mut self.arap_rigidity, 0.15..=0.95).text("Plate Rigidity"));
                ui.add(egui::Slider::new(&mut self.form_strength, 0.05..=1.0).text("Conform Pull"));
                ui.add(egui::Slider::new(&mut self.form_preserve_details, 0.0..=1.0).text("Preserve Details"));
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("ARAP Conform").on_hover_text("Run ARAP anti-warp conform without removing debris").clicked() {
                        self.run_arap_conform_active();
                    }
                    if ui.small_button("Form Shape").on_hover_text("Strong direct body-hugging Form Shape conform").clicked() {
                        self.run_form_shape_active();
                    }
                    if ui.small_button("Restore Details").on_hover_text("Pop original crisp buckles, ridges, and bevels back onto the conformed shape").clicked() {
                        self.run_restore_details_active();
                    }
                    if ui.small_button("Strip Inner Wall").on_hover_text("For Meshy _hollow_ meshes: removes hidden inward-facing interior lining tris so inner walls never poke through belts/plates (undoable!)").clicked() {
                        let _ = self.run_studio_command(StudioCommand::StripInnerWall);
                    }
                    if ui.small_button("Stick to Body").on_hover_text("Snap & 3D-align active piece directly onto its real limb/body anchor (rotates gloves onto A-pose arms, grounds boots on feet)").clicked() {
                        let _ = self.stick_to_body_pieces(false);
                    }
                    if ui.small_button("Export →").on_hover_text("Jump to Step 3: Export standalone GLB or replacement Mod ZIP").clicked() {
                        self.inspector = InspectorTab::Export;
                    }
                });
            });

        ui.add_space(6.0);

        // 2. FINE POSITION, ROTATE & SCALE (Collapsible, closed by default since 3D Gizmo handles Move/Rotate/Scale!)
        egui::CollapsingHeader::new(RichText::new("Fine Position, Rotate & Scale Sliders").color(GOLD).strong())
            .default_open(false)
            .show(ui, |ui| {
                self.ui_edit_target_combo(ui);
                ui.add_space(4.0);
                let mut changed = false;
                let target = self.edit_target.clone();
                if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) {
                    let l = ws.layer_mut(&target);
                    changed |= ui.add(egui::Slider::new(&mut l.inflate, -4.0..=6.0).text("Inflate (cm)")).changed();
                    changed |= ui.add(egui::Slider::new(&mut l.translate[0], -120.0..=120.0).text("Move X (L/R)")).changed();
                    changed |= ui.add(egui::Slider::new(&mut l.translate[1], -120.0..=120.0).text("Move Y (B/F)")).changed();
                    changed |= ui.add(egui::Slider::new(&mut l.translate[2], -160.0..=180.0).text("Move Z (D/U)")).changed();
                    if target == "neutral" {
                        changed |= ui.add(egui::Slider::new(&mut l.rotate_deg[0], -180.0..=180.0).text("Rotate X°")).changed();
                        changed |= ui.add(egui::Slider::new(&mut l.rotate_deg[1], -180.0..=180.0).text("Rotate Y°")).changed();
                        changed |= ui.add(egui::Slider::new(&mut l.rotate_deg[2], -180.0..=180.0).text("Rotate Z°")).changed();
                    }
                    ui.checkbox(&mut self.uniform_scale, "Uniform Scale");
                    if self.uniform_scale {
                        let mut u = l.scale[0];
                        if ui.add(egui::Slider::new(&mut u, 0.05..=4.0).text("Scale")).changed() {
                            l.scale = [u, u, u];
                            changed = true;
                        }
                    } else {
                        changed |= ui.add(egui::Slider::new(&mut l.scale[0], 0.05..=4.0).text("Stretch X")).changed();
                        changed |= ui.add(egui::Slider::new(&mut l.scale[1], 0.05..=4.0).text("Stretch Y")).changed();
                        changed |= ui.add(egui::Slider::new(&mut l.scale[2], 0.05..=4.0).text("Stretch Z")).changed();
                    }
                }
                if changed {
                    self.refresh_armor_deform(true);
                    if self.active_anim_idx > 0 { self.apply_current_animation(); }
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("Push Out Clipping").clicked() {
                        if self.active_anim_idx > 0 { self.reset_to_rest_pose(); }
                        let anchor = self.armor_set.active().map(|c| c.anchor).unwrap_or(BodyAnchor::Torso);
                        let ref_mesh = if anchor == BodyAnchor::Head {
                            self.active_head().or_else(|| self.active_body()).cloned()
                        } else {
                            self.active_body().cloned()
                        };
                        if let Some(body) = ref_mesh {
                            let target = self.edit_target.clone();
                            let margin = self.active_ws().map(|w| w.config.clearance_cm).unwrap_or(0.35);
                            let jbm_f = self.body_mode.is_jbm_f();
                            if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) {
                                let moved = ws.auto_push_out_clipping(&body, &target, margin);
                                ws.evaluate(jbm_f, &self.sliders, true);
                                self.set_status(format!("Pushed {moved} clipping vertices out to {margin:.2} cm clearance."), false);
                            }
                        }
                    }
                    if ui.small_button("Bake Base").on_hover_text("Bake current transform into neutral geometry").clicked() {
                        let jbm_f = self.body_mode.is_jbm_f();
                        if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) {
                            ws.push_undo();
                            ws.bake_neutral_into_base();
                            ws.evaluate(jbm_f, &self.sliders, true);
                        }
                    }
                    if ui.small_button("Auto-Fit Slot").clicked() {
                        if let Some(ws) = self.active_ws_mut() {
                            ws.push_undo();
                            let slot = ws.config.slot;
                            ws.auto_align_to_slot(slot);
                        }
                        self.refresh_armor_deform(true);
                    }
                });
            });

        ui.add_space(4.0);

        // 3. GAME BUDGET STREAMLINER (TEXTURES + POLYCOUNT)
        let cur_tris = self.active_ws().map(|w| w.mesh.active_tri_count()).unwrap_or(0);
        let cur_tex_dim = self.active_ws().map(|w| w.mesh.max_texture_dim()).unwrap_or(0);
        let cur_vram_mb = self.active_ws().map(|w| w.mesh.texture_memory_kb()).unwrap_or(0) as f32 / 1024.0;
        let tex_lbl = if cur_tex_dim > 0 { format!(" · {cur_tex_dim}px · {cur_vram_mb:.1} MB") } else { String::new() };
        egui::CollapsingHeader::new(RichText::new(format!("Game Budget & Decimate ({cur_tris}t{tex_lbl})")).color(GOLD).strong())
            .default_open(cur_tris > 30_000 || cur_tex_dim > 1024)
            .show(ui, |ui| {
                ui.label(RichText::new("Streamline heavy Meshy textures (2K–4K) & polycounts (500k+) to UE5 / Dragonwilds budgets while preserving UVs & dye slots.").size(11.5).color(MUTED));
                ui.horizontal_wrapped(|ui| {
                    if ui.add(egui::Button::new(RichText::new("⚡ Streamline 1K (Game Std)").strong().color(Color32::WHITE)).fill(PRIMARY_FILL))
                        .on_hover_text("Downscale textures to 1024px POT (Lanczos3) & decimate active piece to Dragonwilds slot budget")
                        .clicked()
                    {
                        let _ = self.optimize_to_game_budget(1024, true, false);
                    }
                    if ui.small_button("512px Lean").on_hover_text("Lean 512px textures + low poly budget").clicked() {
                        let _ = self.optimize_to_game_budget(512, true, false);
                    }
                    if ui.small_button("2K HD").on_hover_text("High-detail 2048px textures + HD poly budget").clicked() {
                        let _ = self.optimize_to_game_budget(2048, true, false);
                    }
                    if ui.small_button("Tex Only 1K").on_hover_text("Downscale textures to 1024px without changing mesh geometry").clicked() {
                        let _ = self.optimize_to_game_budget(1024, false, false);
                    }
                    if self.armor_set.components.len() > 1 && ui.small_button("All Pieces (1K)").on_hover_text("Streamline textures & poly budgets across the ENTIRE armor set!").clicked() {
                        let _ = self.optimize_to_game_budget(1024, true, true);
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Manual Poly Target:");
                    ui.add(egui::DragValue::new(&mut self.decimate_target_tris).speed(250).range(500..=80_000).suffix(" tris"));
                    if ui.add_enabled(cur_tris > self.decimate_target_tris, egui::Button::new("Decimate Mesh")).clicked() {
                        if self.active_anim_idx > 0 { self.reset_to_rest_pose(); }
                        let target = self.decimate_target_tris;
                        let sex = self.body_mode.sex();
                        let jbm_f = self.body_mode.is_jbm_f();
                        let body_opt = self.active_body().cloned();
                        if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) {
                            ws.bake_neutral_into_base();
                            let after = ws.mesh.decimate(target);
                            ws.neutral = Default::default();
                            ws.morph_edits.clear();
                            ws.undo.clear();
                            ws.redo.clear();
                            if let Some(ref b) = body_opt {
                                ws.project_jbm_morphs_from_body(b, sex);
                            }
                            ws.evaluate(jbm_f, &self.sliders, true);
                            self.skin_cache.clear();
                            self.set_status(format!("Optimized mesh from {cur_tris} -> {after} tris & re-projected JBM morphs."), false);
                        }
                    }
                });
            });

        ui.add_space(4.0);

        // 4. STRAIGHT-LINE SLICE, SPLIT & TRIM GEOMETRY (Razor-sharp plane slicing — zero jagged triangles!)
        egui::CollapsingHeader::new(RichText::new("Slice at Straight Line & Trim").color(GOLD).strong())
            .default_open(true)
            .show(ui, |ui| {
                ui.checkbox(&mut self.plane_cut_preview, "Show 3D Slice Line on Character");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.plane_cut_axis, 2, "Z Height");
                    ui.selectable_value(&mut self.plane_cut_axis, 0, "X Side");
                    ui.selectable_value(&mut self.plane_cut_axis, 1, "Y Front");
                });
                let range = if self.plane_cut_axis == 2 { 0.0..=195.0 } else { -75.0..=75.0 };
                if ui.add(egui::Slider::new(&mut self.plane_cut_pos, range).text("Line (cm)")).changed() {
                    self.plane_cut_preview = true;
                }
                if self.plane_cut_axis == 2 {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Jump:").size(10.5).color(MUTED));
                        for (lbl, z) in [("Underbust", 122.0), ("Waist", 103.0), ("Hips", 92.0), ("Mid-Thigh", 72.0), ("Knees", 52.0)] {
                            if ui.small_button(lbl).clicked() {
                                self.plane_cut_pos = z;
                                self.plane_cut_preview = true;
                            }
                        }
                    });
                }
                ui.add_space(4.0);
                if ui
                    .add_sized(
                        [ui.available_width(), 27.0],
                        egui::Button::new(RichText::new("✂ Slice & Split into 2 Clean Pieces at Line").strong().color(Color32::WHITE)).fill(PRIMARY_FILL),
                    )
                    .on_hover_text("Exact triangle-plane slicing: clips every triangle crossing the line with interpolated UVs into 2 razor-straight pieces!")
                    .clicked()
                {
                    let _ = self.slice_active_at_plane(self.plane_cut_axis, self.plane_cut_pos, "split");
                }
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    if ui.button("Slice Off Below Line").on_hover_text("Clean razor-straight crop removing everything below the line (great for raising hems/waists!)").clicked() {
                        let _ = self.slice_active_at_plane(self.plane_cut_axis, self.plane_cut_pos, "trim_below");
                    }
                    if ui.button("Slice Off Above Line").on_hover_text("Clean razor-straight crop removing everything above the line").clicked() {
                        let _ = self.slice_active_at_plane(self.plane_cut_axis, self.plane_cut_pos, "trim_above");
                    }
                });
                ui.add_space(4.0);
                let sel_count = self.active_ws().map(|w| w.mesh.selected_tri_count()).unwrap_or(0);
                ui.label(RichText::new(format!("Painted Region: {sel_count} tris")).size(11.2).color(MUTED));
                ui.horizontal_wrapped(|ui| {
                    let paint_on = self.sculpt_mode == SculptMode::SelectFaces;
                    if ui.selectable_label(paint_on, "Paint Select (B)").clicked() {
                        self.sculpt_mode = if paint_on { SculptMode::Orbit } else { SculptMode::SelectFaces };
                    }
                    if ui.add_enabled(sel_count > 0, egui::Button::new("Detach Piece")).clicked() {
                        let _ = self.detach_selected_piece(None);
                    }
                    if ui.add_enabled(sel_count > 0, egui::Button::new("Delete Sel")).clicked() {
                        let _ = self.run_studio_command(StudioCommand::DeleteSelected);
                    }
                    if ui.button("Restore Cut").clicked() {
                        let _ = self.run_studio_command(StudioCommand::RestoreCut);
                    }
                });
            });
    }

    fn ui_tab_sculpt(&mut self, ui: &mut egui::Ui) {
        if self.active_ws().is_none() {
            ui.label("Drop or select an armor component to sculpt directly on the 3D mesh.");
            return;
        }
        if self.active_anim_idx > 0 {
            egui::Frame::new()
                .fill(Color32::from_rgb(56, 42, 22))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Animation active — pause & return to A-Pose to sculpt.").color(GOLD).size(11.5));
                        if ui.small_button("A-Pose").clicked() {
                            self.reset_to_rest_pose();
                        }
                    });
                });
            ui.add_space(6.0);
        }
        ui.label(RichText::new("SCULPT TARGET").color(GOLD).size(11.5).strong());
        self.ui_edit_target_combo(ui);
        ui.add_space(6.0);

        ui.label(RichText::new("3D TRANSFORM GIZMO").color(GOLD).size(11.5).strong());
        ui.horizontal_wrapped(|ui| {
            for (m, label) in [
                (SculptMode::Orbit, "Orbit (Q)"),
                (SculptMode::MoveGizmo, "Move (W)"),
                (SculptMode::RotateGizmo, "Rotate (E)"),
                (SculptMode::ScaleGizmo, "Scale (R)"),
            ] {
                if ui.selectable_label(self.sculpt_mode == m, label).clicked() {
                    self.sculpt_mode = m;
                }
            }
        });
        ui.add_space(4.0);

        ui.label(RichText::new("SKIN-SAFE, CAGE & SMART PAINT BRUSHES").color(GOLD).size(11.5).strong());
        ui.horizontal_wrapped(|ui| {
            for (m, label) in [
                (SculptMode::Cage, "3D Body Cage (L)"),
                (SculptMode::Mask, "Freeze Mask (M)"),
                (SculptMode::Shrink, "Shrink / Cinch (K)"),
                (SculptMode::SkinClean, "Skin Clean (C)"),
                (SculptMode::SkinPush, "Skin Push (P)"),
                (SculptMode::SelectFaces, "Smart Paint Select (B)"),
                (SculptMode::Grab, "Grab (G)"),
                (SculptMode::Push, "Push / Pull"),
                (SculptMode::Stretch, "Stretch"),
                (SculptMode::FormShape, "Form Shape (F)"),
                (SculptMode::Smooth, "Smooth"),
                (SculptMode::RestoreDetails, "Restore Details (D)"),
            ] {
                if ui.selectable_label(self.sculpt_mode == m, label).clicked() {
                    self.sculpt_mode = m;
                    if m == SculptMode::Cage {
                        self.ensure_active_cage();
                    }
                }
            }
        });
        ui.add(egui::Slider::new(&mut self.brush_radius, 1.5..=25.0).text("Radius (cm)"));
        ui.add(egui::Slider::new(&mut self.brush_strength, 0.05..=1.0).text("Strength"));
        ui.add(egui::Slider::new(&mut self.form_clearance_cm, 0.15..=2.5).text("Skin Clearance (cm)"));
        ui.checkbox(&mut self.skin_stop_clamp, RichText::new("Skin Stop Barrier (Never Push Inside Skin)").color(Color32::from_rgb(92, 232, 148)));
        ui.checkbox(&mut self.symmetry_x, "Mirror Left / Right (X Symmetry)");
        ui.label(RichText::new("Skin Push + Alt pushes inward stopping dead at body skin · Paint Select + Shift+Click selects whole island · [ / ] adjusts radius.").size(11.0).color(MUTED));

        if self.sculpt_mode == SculptMode::SelectFaces {
            let sel_n = self.active_ws().map(|w| w.mesh.selected_tri_count()).unwrap_or(0);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.smart_select_normal, "Smart Normal");
                ui.checkbox(&mut self.smart_select_material, "Same Material");
            });
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(sel_n > 0, egui::Button::new("Detach as New Piece")).clicked() {
                    if let Err(e) = self.detach_selected_piece(None) { self.set_status(e, true); }
                }
                if ui.add_enabled(sel_n > 0, egui::Button::new("Delete Sel")).clicked() {
                    let _ = self.run_studio_command(StudioCommand::DeleteSelected);
                }
                if ui.add_enabled(sel_n > 0, egui::Button::new("Grow")).clicked() {
                    let _ = self.run_studio_command(StudioCommand::GrowSelection);
                }
                if ui.add_enabled(sel_n > 0, egui::Button::new("Invert")).clicked() {
                    let _ = self.run_studio_command(StudioCommand::InvertSelection);
                }
                if ui.add_enabled(sel_n > 0, egui::Button::new("Clear")).clicked() {
                    let _ = self.run_studio_command(StudioCommand::ClearSelection);
                }
            });
        }

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(egui::Button::new(RichText::new("Clean Mesh Geometry").strong().color(Color32::WHITE)).fill(PRIMARY_FILL))
                .on_hover_text("Strip cut/degenerate/duplicate triangles, remove tiny floating debris islands & compact vertices")
                .clicked()
            {
                let _ = self.clean_geometry_pieces(true, false);
            }
            if ui.button("Clean Clipping").on_hover_text("Lift all clipping vertices cleanly outside body skin").clicked() {
                let _ = self.clean_clipping_pieces(false, None);
            }
            if ui.button("Form Shape").clicked() {
                self.run_form_shape_active();
            }
            if ui.button("Restore Details").clicked() {
                self.run_restore_details_active();
            }
        });

        ui.separator();
        ui.horizontal(|ui| {
            let can_undo = self.active_ws().is_some_and(|w| !w.undo.is_empty());
            let can_redo = self.active_ws().is_some_and(|w| !w.redo.is_empty());
            if ui.add_enabled(can_undo, egui::Button::new("Undo (Ctrl+Z)")).clicked() {
                if let Some(ws) = self.active_ws_mut() { ws.do_undo(); }
                self.active_cage = None;
                self.refresh_armor_deform(true);
            }
            if ui.add_enabled(can_redo, egui::Button::new("Redo (Ctrl+Y)")).clicked() {
                if let Some(ws) = self.active_ws_mut() { ws.do_redo(); }
                self.active_cage = None;
                self.refresh_armor_deform(true);
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Reset Current Target").clicked() {
                let target = self.edit_target.clone();
                if let Some(ws) = self.active_ws_mut() {
                    ws.push_undo();
                    if target == "neutral" { ws.neutral = Default::default(); }
                    else { ws.morph_edits.remove(&target); }
                }
                self.active_cage = None;
                self.refresh_armor_deform(true);
            }
            if ui.button("Reset All Edits").clicked() {
                if let Some(ws) = self.active_ws_mut() {
                    ws.push_undo();
                    ws.neutral = Default::default();
                    ws.morph_edits.clear();
                    ws.mesh.deleted_tris.fill(false);
                }
                self.active_cage = None;
                self.refresh_armor_deform(true);
            }
        });
    }

    fn ui_tab_morphs(&mut self, ui: &mut egui::Ui) {
        // 1. Live Body Compare Strip (Vanilla Female vs JBM Female vs Vanilla Male)
        egui::Frame::new()
            .fill(CARD)
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.label(RichText::new("BODY COMPARE (VANILLA vs JBM)").color(AQUA).size(11.0).strong());
                ui.horizontal_wrapped(|ui| {
                    let prev_bm = self.body_mode;
                    for (bm, lbl) in [
                        (BodyMode::VanillaFemale, "Vanilla Female"),
                        (BodyMode::JbmFemale, "JBM Female"),
                        (BodyMode::VanillaMale, "Vanilla Male"),
                    ] {
                        if ui.selectable_label(self.body_mode == bm, lbl).clicked() {
                            self.body_mode = bm;
                        }
                    }
                    if self.body_mode != prev_bm {
                        self.refresh_body_deform();
                        self.refresh_armor_deform(true);
                        self.slider_sweep_results.clear();
                    }
                });
            });
        ui.add_space(5.0);

        if !self.armor_set.components.is_empty() {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("⚡ Auto JBM + Dye").strong().color(Color32::WHITE))
                            .fill(Color32::from_rgb(98, 56, 156)),
                    )
                    .clicked()
                {
                    self.auto_apply_jbm_and_dyes_in_studio();
                }
                if ui.button("🔍 Scan All Sliders").on_hover_text("Test EVERY JBM slider at +100% and flag any skin poke-through").clicked() {
                    self.run_slider_sweep();
                    let flagged = self.slider_sweep_results.iter().filter(|r| r.clipping_verts > 0).count();
                    let total = self.slider_sweep_results.len();
                    self.set_status(format!("Scanned {total} JBM sliders: {flagged} with clipping, {} clean.", total.saturating_sub(flagged)), false);
                }
                if ui
                    .add(egui::Button::new(RichText::new("⚡ Auto-Fix All Sliders").strong().color(Color32::WHITE)).fill(PRIMARY_FILL))
                    .on_hover_text("Lift clipping vertices per-slider inside morph_edits while leaving Vanilla Neutral 100% untouched")
                    .clicked()
                {
                    self.auto_fix_all_sliders();
                }
            });
            ui.add_space(4.0);

            // Interactive All-Slider Clipping Report (click any slider to jump straight to that pose & edit it!)
            if !self.slider_sweep_results.is_empty() {
                let flagged_n = self.slider_sweep_results.iter().filter(|r| r.clipping_verts > 0).count();
                let clean_n = self.slider_sweep_results.len().saturating_sub(flagged_n);
                egui::Frame::new()
                    .fill(Color32::from_rgb(14, 28, 42))
                    .stroke(Stroke::new(1.0, if flagged_n > 0 { Color32::from_rgb(218, 154, 56) } else { Color32::from_rgb(56, 178, 118) }))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("SLIDER CHECK: {clean_n} clean · {flagged_n} need touch-up"))
                                    .size(11.2)
                                    .strong()
                                    .color(if flagged_n > 0 { GOLD } else { Color32::from_rgb(92, 232, 148) }),
                            );
                        });
                        ui.label(RichText::new("Click any slider below to jump to its +100% pose & switch Edit Target to sculpt it:").size(10.5).color(MUTED));
                        let mut jump_to: Option<(String, f32)> = None;
                        egui::ScrollArea::vertical().id_salt("slider_sweep_scroll").max_height(135.0).show(ui, |ui| {
                            for entry in self.slider_sweep_results.iter().take(24) {
                                let nice = entry
                                    .slider
                                    .trim_start_matches("JBM_F_")
                                    .trim_start_matches("JBM_S_")
                                    .trim_start_matches("JBBB_")
                                    .trim_start_matches("GB_");
                                let (badge, col) = if entry.clipping_verts == 0 {
                                    ("✓ Clean".to_string(), Color32::from_rgb(92, 232, 148))
                                } else {
                                    (
                                        format!("⚠ {}v ({:.1}% · {:.1}cm)", entry.clipping_verts, entry.clipping_pct, entry.max_penetration_cm),
                                        Color32::from_rgb(248, 168, 72),
                                    )
                                };
                                ui.horizontal(|ui| {
                                    let active_t = self.edit_target == entry.slider;
                                    if ui.selectable_label(active_t, RichText::new(nice).size(11.2).strong()).clicked() {
                                        jump_to = Some((entry.slider.clone(), entry.weight));
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(RichText::new(badge).size(10.8).color(col));
                                    });
                                });
                            }
                        });
                        if let Some((s, w)) = jump_to {
                            self.sliders.clear();
                            if s != "JBM_F_StandardShape" {
                                self.sliders.insert(s.clone(), w);
                            }
                            self.edit_target = s.clone();
                            self.refresh_body_deform();
                            self.refresh_armor_deform(true);
                            self.set_status(
                                format!("Testing '{s}' at +100% (Edit Target set to '{s}' — sculpt/adjust without affecting Vanilla Neutral!)."),
                                false,
                            );
                        }
                    });
                ui.add_space(4.0);
            }

            ui.horizontal_wrapped(|ui| {
                if ui.small_button("Re-Project Active Morphs").clicked() {
                    if let Some(body) = self.active_body().cloned() {
                        let sex = self.body_mode.sex();
                        let jbm_f = self.body_mode.is_jbm_f();
                        if let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) {
                            ws.project_jbm_morphs_from_body(&body, sex);
                            ws.evaluate(jbm_f, &self.sliders, true);
                            let nm = ws.mesh.morphs.len();
                            self.set_status(format!("Projected {nm} M429/M438 morph targets onto active piece."), false);
                        }
                    }
                }
                if self.armor_set.components.len() > 1 && ui.small_button("Re-Project Entire Set").clicked() {
                    if let Some(body) = self.active_body().cloned() {
                        let sex = self.body_mode.sex();
                        let jbm_f = self.body_mode.is_jbm_f();
                        let mut count = 0usize;
                        for comp in &mut self.armor_set.components {
                            if comp.visible {
                                comp.workspace.project_jbm_morphs_from_body(&body, sex);
                                comp.workspace.evaluate(jbm_f, &self.sliders, true);
                                count += 1;
                            }
                        }
                        self.set_status(format!("Re-projected M429/M438 morphs onto all {count} visible pieces."), false);
                    }
                }
            });
            ui.add_space(4.0);
        }

        ui.label(RichText::new("BODY TEST PRESETS").color(GOLD).size(11.5).strong());
        ui.horizontal_wrapped(|ui| {
            let male = self.body_mode == BodyMode::VanillaMale;
            let apply_preset = |sliders: &mut HashMap<String, f32>, pairs: &[(&str, f32)]| {
                sliders.clear();
                for &(k, v) in pairs { sliders.insert(k.to_string(), v); }
            };
            let mut preset_clicked = false;
            if ui.button("Neutral").clicked() { self.sliders.clear(); self.edit_target = "neutral".into(); preset_clicked = true; }
            if !male && ui.button("JBM Std").clicked() {
                self.body_mode = BodyMode::JbmFemale;
                self.sliders.clear();
                self.edit_target = "JBM_F_StandardShape".into();
                preset_clicked = true;
            }
            if !male && ui.button("Busty").clicked() {
                self.body_mode = BodyMode::JbmFemale;
                apply_preset(&mut self.sliders, &[("JBM_F_BreastVolume", 1.0), ("JBM_F_BreastProjection", 0.85), ("JBM_F_BreastFullness", 0.75), ("JBBB_WaistWidth", -0.35)]);
                preset_clicked = true;
            }
            if ui.button("Curvy").clicked() {
                if male {
                    apply_preset(&mut self.sliders, &[("GB_HipWidth", 0.65), ("GB_GluteGains", 0.70), ("GB_QuadGains", 0.55), ("JBBB_WaistWidth", -0.35)]);
                } else {
                    apply_preset(&mut self.sliders, &[("JBM_F_BreastVolume", 0.85), ("JBM_F_BreastProjection", 0.55), ("JBM_F_HipWidth", 0.80), ("JBM_F_GluteGains", 0.85), ("JBM_F_QuadGains", 0.55), ("JBBB_WaistWidth", -0.50)]);
                }
                preset_clicked = true;
            }
            if ui.button("Athletic").clicked() {
                if male {
                    apply_preset(&mut self.sliders, &[("GB_ChestDay", 0.80), ("GB_VTaper", 0.65), ("GB_DeltGains", 0.75), ("GB_Biceps", 0.75), ("JBBB_ShoulderSpan", 0.55), ("JBBB_Triceps", 0.60)]);
                } else {
                    apply_preset(&mut self.sliders, &[("JBM_F_ChestDay", 0.65), ("JBM_F_VTaper", 0.55), ("JBM_F_DeltGains", 0.65), ("JBM_F_Biceps", 0.65), ("JBM_F_MuscleGain", 0.70), ("JBBB_ShoulderSpan", 0.45), ("JBBB_WaistWidth", -0.25)]);
                }
                preset_clicked = true;
            }
            if ui.button("Heavy").clicked() {
                if male {
                    apply_preset(&mut self.sliders, &[("GB_BodyFat", 0.85), ("GB_HipWidth", 0.55), ("JBBB_BellyProjection", 0.75), ("JBBB_RibcageWidth", 0.55), ("JBBB_WaistWidth", 0.60)]);
                } else {
                    apply_preset(&mut self.sliders, &[("JBM_F_BodyFat", 0.85), ("JBM_F_HipWidth", 0.65), ("JBM_F_BreastVolume", 0.55), ("JBBB_BellyProjection", 0.70), ("JBBB_RibcageWidth", 0.50), ("JBBB_WaistWidth", 0.55)]);
                }
                preset_clicked = true;
            }
            if preset_clicked {
                self.refresh_body_deform();
                self.refresh_armor_deform(true);
                if self.active_anim_idx > 0 { self.apply_current_animation(); }
            }
        });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Filter:");
            ui.text_edit_singleline(&mut self.slider_search);
        });
        ui.separator();

        let all_names = if self.body_mode == BodyMode::VanillaMale {
            &self.male_morph_names
        } else {
            &self.female_morph_names
        };
        let q = self.slider_search.trim().to_ascii_lowercase();
        let mut names: Vec<String> = all_names
            .iter()
            .filter(|n| n.as_str() != "JBM_F_StandardShape" && (q.is_empty() || n.to_ascii_lowercase().contains(&q)))
            .cloned()
            .collect();
        names.sort_by(|a, b| {
            let fa = FEATURED_MORPHS.iter().position(|x| x == a).unwrap_or(999);
            let fb = FEATURED_MORPHS.iter().position(|x| x == b).unwrap_or(999);
            fa.cmp(&fb).then_with(|| a.cmp(b))
        });

        let mut changed = false;
        let mut edit_click: Option<String> = None;
        for name in names {
            let mut val = self.sliders.get(&name).copied().unwrap_or(0.0);
            let nice = name
                .trim_start_matches("JBM_F_")
                .trim_start_matches("JBM_S_")
                .trim_start_matches("JBBB_")
                .trim_start_matches("GB_");
            ui.horizontal(|ui| {
                let is_ed = self.edit_target == name;
                if ui
                    .small_button(if is_ed { "✎" } else { "·" })
                    .on_hover_text("Sculpt/adjust this specific slider morph (keeps Vanilla Neutral untouched)")
                    .clicked()
                {
                    edit_click = Some(name.clone());
                }
                if ui.add(egui::Slider::new(&mut val, -1.0..=1.0).text(nice)).changed() {
                    if val.abs() < 0.01 { self.sliders.remove(&name); }
                    else { self.sliders.insert(name.clone(), val); }
                    changed = true;
                }
            });
        }
        if let Some(target_s) = edit_click {
            self.edit_target = target_s.clone();
            if self.sliders.get(&target_s).copied().unwrap_or(0.0).abs() < 0.05 {
                self.sliders.insert(target_s.clone(), 1.0);
                changed = true;
            }
            self.set_status(format!("Editing morph slider '{target_s}' — Neutral & Vanilla stay 100% untouched."), false);
        }
        if changed {
            self.refresh_body_deform();
            self.refresh_armor_deform(false);
            if self.active_anim_idx > 0 { self.apply_current_animation(); }
        }
    }

    fn ui_tab_shaders_jbm(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new()
            .fill(Color32::from_rgb(20, 56, 62))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.label(RichText::new("Vanilla-First JBM Compatibility").color(AQUA).strong());
                ui.label(RichText::new("Neutral geometry renders 100% normally on Vanilla characters. JBM morphs, jiggle bones, Hide Hair, and Armor Studio dye channels activate automatically only when JBM is installed.").size(11.5));
                ui.add_space(6.0);
                if ui
                    .add_sized(
                        [ui.available_width(), 32.0],
                        egui::Button::new(RichText::new("⚡ Auto Apply JBM Body & Dye Channels").strong().color(Color32::WHITE))
                            .fill(Color32::from_rgb(98, 56, 156)),
                    )
                    .clicked()
                {
                    self.auto_apply_jbm_and_dyes_in_studio();
                }
            });
        ui.add_space(6.0);

        if self.armor_set.active().is_none() {
            ui.label("Select or drop an armor piece / pak trio to configure its JBM values and dye channels.");
            return;
        }

        // 1-Click Live JBM Dye Palette Tester across all visible pieces in the set!
        egui::Frame::new()
            .fill(CARD)
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.label(RichText::new("LIVE JBM 4-CHANNEL DYE TESTER").color(GOLD).size(11.0).strong());
                ui.horizontal_wrapped(|ui| {
                    for (pi, pal) in crate::jbm_config::JBM_DYE_PALETTES.iter().enumerate() {
                        if ui.selectable_label(self.active_dye_palette == pi, pal.name).clicked() {
                            self.active_dye_palette = pi;
                            for comp in &mut self.armor_set.components {
                                if comp.visible {
                                    comp.workspace.apply_dye_palette(pal);
                                }
                            }
                            self.set_status(format!("Live JBM Dye Preview: {}", pal.name), false);
                        }
                    }
                });
            });
        ui.add_space(6.0);

        let Some(ws) = self.armor_set.active_mut().map(|c| &mut c.workspace) else {
            return;
        };

        ui.label(RichText::new("JBM ARMOR VALUES").color(GOLD).size(11.5).strong());
        ui.horizontal(|ui| { ui.label("Asset Name:"); ui.text_edit_singleline(&mut ws.config.asset_name); });
        ui.horizontal(|ui| { ui.label("UE Path:"); ui.text_edit_singleline(&mut ws.config.target_mesh_path); });
        ui.horizontal(|ui| {
            ui.label("Slot:");
            ui.selectable_value(&mut ws.config.slot, ArmorSlot::Torso, "Torso");
            ui.selectable_value(&mut ws.config.slot, ArmorSlot::Legs, "Legs");
            ui.selectable_value(&mut ws.config.slot, ArmorSlot::Head, "Head");
        });
        ui.checkbox(&mut ws.config.jbm_standard_shape, "Enable JBM Female Shape (JBM_F_StandardShape)");
        ui.checkbox(&mut ws.config.m429_morph_rules, "Apply M429/M438 Bleed Isolation & Boosts");
        if ws.config.slot != ArmorSlot::Head {
            ui.checkbox(&mut ws.config.jiggle_enabled, "Enable JBM Jiggle Weights");
        } else {
            ui.checkbox(&mut ws.config.hide_hair, "Hide Hair While Worn (.jbmfit)");
        }
        ui.add(egui::Slider::new(&mut ws.config.clearance_cm, 0.1..=1.5).text("Clearance (cm)"));

        ui.separator();
        ui.label(RichText::new("MATERIAL SLOTS & SHADER COLOR NAMES").color(GOLD).size(11.5).strong());
        ui.label(RichText::new("Configure shader parameter names & JBM dye channels (1=Primary, 2=Secondary, 3=Trim, 4=Accent) so JBM Armor Studio can recolor each zone.").size(11.5).color(MUTED));

        // Add new material/dye slot + assign painted faces
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.new_slot_name);
            if ui.button("+ Add Slot").clicked() && !self.new_slot_name.trim().is_empty() {
                let n = self.new_slot_name.trim().to_string();
                let idx = ws.add_material_slot(n, [0.78, 0.68, 0.45, 1.0]);
                self.assign_slot_idx = idx;
            }
        });
        let sel_tris = ws.mesh.selected_tri_count();
        if sel_tris > 0 {
            ui.horizontal(|ui| {
                let max_i = ws.config.material_slots.len().saturating_sub(1);
                self.assign_slot_idx = self.assign_slot_idx.min(max_i);
                let cur_name = ws.config.material_slots.get(self.assign_slot_idx).map(|s| s.name.as_str()).unwrap_or("Slot 0");
                egui::ComboBox::from_id_salt("assign_slot_cb")
                    .selected_text(cur_name)
                    .show_ui(ui, |ui| {
                        for (i, s) in ws.config.material_slots.iter().enumerate() {
                            ui.selectable_value(&mut self.assign_slot_idx, i, format!("[{i}] {}", s.name));
                        }
                    });
                if ui.button(format!("Assign {sel_tris} Faces")).clicked() {
                    ws.assign_selected_to_material(self.assign_slot_idx as u32);
                    ws.mesh.gpu_version += 1;
                }
            });
        }

        let mut dirty_mat = false;
        let mut replace_tex_slot: Option<usize> = None;
        let mut export_tex_slot: Option<usize> = None;
        for (i, slot) in ws.config.material_slots.iter_mut().enumerate() {
            let has_tex = ws.mesh.materials.get(i).and_then(|m| m.texture.as_ref()).is_some();
            let tex_info = ws
                .mesh
                .materials
                .get(i)
                .and_then(|m| m.texture.as_ref())
                .map(|t| format!("{}×{}", t.width, t.height))
                .unwrap_or_else(|| "None".into());
            egui::CollapsingHeader::new(format!("Slot {i}: {} (Ch {})", slot.name, slot.dye_channel))
                .default_open(i == 0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| { ui.label("Material:"); ui.text_edit_singleline(&mut slot.name); });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Texture: {tex_info}")).size(11.0).color(MUTED));
                        if ui.small_button("Replace Texture…").on_hover_text("Load an updated .png/.jpg/.tga texture onto this slot").clicked() {
                            replace_tex_slot = Some(i);
                        }
                        if has_tex && ui.small_button("Save PNG").on_hover_text("Save this slot's texture PNG for editing/modding").clicked() {
                            export_tex_slot = Some(i);
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("JBM Channel:");
                        egui::ComboBox::from_id_salt(format!("ch_{i}"))
                            .selected_text(match slot.dye_channel {
                                0 => "Locked (No Dye)",
                                1 => "1 · Primary",
                                2 => "2 · Secondary",
                                3 => "3 · Trim",
                                _ => "4 · Accent",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut slot.dye_channel, 0, "Locked (No Dye)");
                                ui.selectable_value(&mut slot.dye_channel, 1, "1 · Primary");
                                ui.selectable_value(&mut slot.dye_channel, 2, "2 · Secondary");
                                ui.selectable_value(&mut slot.dye_channel, 3, "3 · Trim");
                                ui.selectable_value(&mut slot.dye_channel, 4, "4 · Accent");
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Color Param:");
                        ui.text_edit_singleline(&mut slot.color_param_name);
                    });
                    egui::ComboBox::from_id_salt(format!("param_preset_{i}"))
                        .selected_text("Pick standard JBM shader param…")
                        .show_ui(ui, |ui| {
                            for &p in COMMON_COLOR_PARAMS {
                                if ui.selectable_label(slot.color_param_name == p, p).clicked() {
                                    slot.color_param_name = p.to_string();
                                }
                            }
                        });
                    ui.horizontal(|ui| { ui.label("BaseColor Tex:"); ui.text_edit_singleline(&mut slot.base_color_tex_param); });
                    ui.horizontal(|ui| { ui.label("Normal Tex:"); ui.text_edit_singleline(&mut slot.normal_tex_param); });
                    ui.horizontal(|ui| { ui.label("ORM Tex:"); ui.text_edit_singleline(&mut slot.orm_tex_param); });
                    ui.horizontal(|ui| { ui.label("TintMask Tex:"); ui.text_edit_singleline(&mut slot.tint_mask_tex_param); });
                    ui.horizontal(|ui| {
                        ui.label("Vanilla Base:");
                        let mut rgb = [slot.base_color[0], slot.base_color[1], slot.base_color[2]];
                        if ui.color_edit_button_rgb(&mut rgb).changed() {
                            slot.base_color[0] = rgb[0]; slot.base_color[1] = rgb[1]; slot.base_color[2] = rgb[2];
                            dirty_mat = true;
                        }
                    });
                    dirty_mat |= ui.add(egui::Slider::new(&mut slot.metallic, 0.0..=1.0).text("Metallic")).changed();
                    dirty_mat |= ui.add(egui::Slider::new(&mut slot.roughness, 0.08..=1.0).text("Roughness")).changed();
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Live JBM Dye Test:").color(AQUA));
                        dirty_mat |= ui.color_edit_button_rgb(&mut slot.preview_dye_rgb).changed();
                    });
                    dirty_mat |= ui.add(egui::Slider::new(&mut slot.preview_dye_strength, 0.0..=1.0).text("Dye Strength")).changed();
                });
        }
        if dirty_mat {
            ws.mesh.gpu_version += 1;
        }
        if let Some(slot_i) = replace_tex_slot {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter("Texture Image", &["png", "jpg", "jpeg", "tga", "bmp", "webp"])
                .pick_file()
            {
                match image::open(&p) {
                    Ok(img) => {
                        let rgba = img.to_rgba8();
                        let (w, h) = (rgba.width(), rgba.height());
                        if let Some(ws) = self.active_ws_mut() {
                            if let Some(mat) = ws.mesh.materials.get_mut(slot_i) {
                                mat.texture = Some(Arc::new(crate::mesh::TextureData {
                                    width: w,
                                    height: h,
                                    rgba: rgba.into_raw(),
                                }));
                                ws.mesh.gpu_version += 1;
                            }
                        }
                        self.set_status(format!("Updated Slot {slot_i} texture ({w}×{h}) from {}.", p.file_name().unwrap_or_default().to_string_lossy()), false);
                    }
                    Err(e) => self.set_status(format!("Failed to load texture: {e}"), true),
                }
            }
        }
        if let Some(slot_i) = export_tex_slot {
            let tex_opt = self.active_ws().and_then(|w| {
                let name = w.config.material_slots.get(slot_i).map(|s| s.name.clone()).unwrap_or_else(|| format!("Slot{slot_i}"));
                let tex = w.mesh.materials.get(slot_i)?.texture.clone()?;
                Some((name, tex))
            });
            if let Some((mname, tex)) = tex_opt {
                let clean: String = mname.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
                if let Some(save_p) = rfd::FileDialog::new()
                    .set_file_name(format!("{clean}_BaseColor.png"))
                    .add_filter("PNG Texture", &["png"])
                    .save_file()
                {
                    if let Some(img) = image::RgbaImage::from_raw(tex.width, tex.height, tex.rgba.clone()) {
                        match img.save(&save_p) {
                            Ok(()) => self.set_status(format!("Saved texture PNG -> {}", save_p.file_name().unwrap_or_default().to_string_lossy()), false),
                            Err(e) => self.set_status(format!("Save PNG failed: {e}"), true),
                        }
                    }
                }
            }
        }
    }

    fn ui_tab_export(&mut self, ui: &mut egui::Ui) {
        if self.armor_set.components.is_empty() {
            egui::Frame::new().fill(CARD).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(12)).show(ui, |ui| {
                ui.label(RichText::new("Nothing Loaded to Export").color(GOLD).strong());
                ui.label(RichText::new("Import a .glb/.fbx mesh or open a mod .zip first, adjust its fit on the character, then export as a standalone asset or a 1:1 mod replacement.").size(11.5).color(MUTED));
            });
            return;
        }

        // MODE A: EXPORT AS STANDALONE ASSET (GLB + TEXTURES + JBM METADATA)
        egui::Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, Color32::from_rgb(38, 76, 86)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.label(RichText::new("A. EXPORT AS STANDALONE ASSET (UE5 / BLENDER / MOD KIT)").color(AQUA).size(11.5).strong());
                ui.label(format!(
                    "Set: {} · {} visible piece(s) · {} tris",
                    self.armor_set.name,
                    self.armor_set.components.iter().filter(|c| c.visible).count(),
                    self.armor_set.total_visible_tris()
                ));
                let mut active_slots = Vec::new();
                for slot in [ArmorSlot::Torso, ArmorSlot::Legs, ArmorSlot::Head] {
                    let pcs: Vec<_> = self
                        .armor_set
                        .components
                        .iter()
                        .filter(|c| c.visible && c.workspace.config.slot == slot && c.workspace.mesh.active_tri_count() > 0)
                        .collect();
                    if !pcs.is_empty() {
                        let tris: usize = pcs.iter().map(|c| c.workspace.mesh.active_tri_count()).sum();
                        ui.label(RichText::new(format!("  • {} slot: {} piece(s), {} tris", slot.as_str(), pcs.len(), tris)).size(11.5).color(GOLD));
                        active_slots.push(slot);
                    }
                }
                ui.checkbox(&mut self.export_sidecar_textures, "Also export updated Texture PNGs alongside .glb");
                ui.add_space(5.0);
                if ui
                    .add_enabled(
                        !active_slots.is_empty(),
                        egui::Button::new(RichText::new("Export Full Armor Set (.GLB + Textures + .jbmset.json)").size(12.2).strong().color(Color32::WHITE)).fill(PRIMARY_FILL),
                    )
                    .clicked()
                {
                    if let Some(dir) = rfd::FileDialog::new().set_title("Choose Armor Set Export Folder").pick_folder() {
                        let sex = self.body_mode.sex();
                        let clean_name: String = self
                            .armor_set
                            .name
                            .chars()
                            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                            .collect();
                        let base_name = if clean_name.is_empty() { "CustomArmorSet" } else { &clean_name };
                        let mut exported = Vec::new();
                        let mut tex_saved = 0usize;
                        let mut err_msg: Option<String> = None;
                        for slot in active_slots {
                            if let Some(merged) = self.armor_set.merge_slot(slot, sex) {
                                let out_glb = dir.join(format!("{base_name}_{}.glb", slot.as_str()));
                                match io_glb::export_glb_and_config(&merged, &out_glb) {
                                    Ok((nv, nt, nm)) => {
                                        exported.push(format!("{} ({nv}v/{nt}t/{nm}m)", slot.as_str()));
                                        if self.export_sidecar_textures {
                                            tex_saved += export_workspace_textures(&merged, &dir.join("Textures"), &format!("{base_name}_{}", slot.as_str()));
                                        }
                                    }
                                    Err(e) => {
                                        err_msg = Some(e);
                                        break;
                                    }
                                }
                            }
                        }
                        if let Some(e) = err_msg {
                            self.set_status(e, true);
                        } else {
                            let _ = self.armor_set.save_project(&dir.join(format!("{base_name}.jbmset.json")));
                            self.set_status(
                                format!("Exported Asset Bundle '{}' ({}, {tex_saved} texture PNGs).", self.armor_set.name, exported.join(", ")),
                                false,
                            );
                        }
                    }
                }
                if let Some(ws) = self.active_ws().cloned() {
                    ui.add_space(4.0);
                    if ui.button(format!("Export Active Piece Only ({}.glb)", ws.config.asset_name)).clicked() {
                        if let Some(save_path) = rfd::FileDialog::new()
                            .set_file_name(format!("{}.glb", ws.config.asset_name))
                            .add_filter("glTF Binary (.glb)", &["glb"])
                            .save_file()
                        {
                            match io_glb::export_glb_and_config(&ws, &save_path) {
                                Ok((nv, nt, nm)) => {
                                    let mut extra = String::new();
                                    if self.export_sidecar_textures {
                                        if let Some(pdir) = save_path.parent() {
                                            let n = export_workspace_textures(&ws, &pdir.join("Textures"), &ws.config.asset_name);
                                            if n > 0 { extra = format!(" + {n} PNGs"); }
                                        }
                                    }
                                    self.set_status(
                                        format!("Exported {} ({nv}v, {nt}t, {nm}m){extra}", save_path.file_name().unwrap_or_default().to_string_lossy()),
                                        false,
                                    );
                                }
                                Err(e) => self.set_status(e, true),
                            }
                        }
                    }
                }
                ui.label(RichText::new("Writes vanilla-safe neutral .glb meshes with embedded textures, split JBM dye slots, M429/M438 morph targets, and .jbm-armor.json.").size(11.0).color(MUTED));
            });

        ui.add_space(8.0);

        // MODE B: REPLACE ORIGINAL MOD MESH & TEXTURING (MOD SUPPORT)
        egui::Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, Color32::from_rgb(56, 72, 92)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.label(RichText::new("B. REPLACE ORIGINAL MOD MESH & TEXTURING").color(GOLD).size(11.5).strong());
                if self.mod_input.is_some() {
                    ui.label(RichText::new("Bakes your 3D Fit / Form Shape / Sculpt / Morph edits directly into a verified 1:1 replacement Dragonwilds mod .ZIP (.utoc/.ucas/.pak + .jbmfit), plus exports any updated texture PNGs.").size(11.5).color(MUTED));
                    ui.add_space(5.0);
                    if ui
                        .add_enabled(
                            !self.busy && !self.chosen_ids.is_empty(),
                            egui::Button::new(RichText::new("Replace Mod Mesh & Export Verified .ZIP").size(12.5).strong().color(Color32::WHITE)).fill(PRIMARY_FILL),
                        )
                        .clicked()
                    {
                        // Also export any updated custom textures beside the job output
                        let tex_dir = self.root.join(".work/UpdatedTextures");
                        for comp in &self.armor_set.components {
                            if comp.visible {
                                let _ = export_workspace_textures(&comp.workspace, &tex_dir, &comp.name);
                            }
                        }
                        self.start_mod_convert();
                        self.tab = WorkspaceTab::ModConverter;
                    }
                } else {
                    ui.label(RichText::new("Want to replace the original armor mesh & texturing inside an existing Dragonwilds mod .ZIP? Open the mod .ZIP to match & bake your updated mesh + JBM morphs 1:1.").size(11.5).color(MUTED));
                    ui.add_space(5.0);
                    if ui.button("Open Target Mod .ZIP to Replace Mesh…").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Dragonwilds Mod ZIP / IoStore", &["zip", "pak", "utoc", "ucas"])
                            .pick_file()
                        {
                            self.handle_dropped_path(p);
                        }
                    }
                }
            });
    }

    fn ui_tab_script_mcp(&mut self, ui: &mut egui::Ui) {
        // A. LIVE MCP SERVER BRIDGE (Connect Antigravity, Claude, Cursor, Codex, or Python live to the 3D Viewport!)
        egui::Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, if self.mcp_bridge.is_some() { AQUA } else { Color32::from_rgb(38, 68, 92) }))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("LIVE MCP BRIDGE (JSON-RPC 2.0)").color(AQUA).size(11.3).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (lbl, col) = if self.mcp_bridge.is_some() {
                            ("LIVE", Color32::from_rgb(92, 232, 148))
                        } else {
                            ("OFF", MUTED)
                        };
                        ui.label(RichText::new(lbl).size(10.8).strong().color(col));
                    });
                });
                ui.add_space(3.0);
                let tool_count = mcp_bridge::mcp_tools_list().as_array().map(|a| a.len()).unwrap_or(32);
                ui.label(
                    RichText::new(format!(
                        "Exposes all {tool_count} Studio & Pak Trio controls (Pak scan/group/open/convert, Auto JBM + Dye, All-Slider Sweep & Auto-Fix, Sculpt/Mask/Cage/Slice, View/Lighting, Animation, Project Save/Load, Setup Sync) over localhost (127.0.0.1:{}/mcp) and stdio (--mcp).",
                        self.mcp_port
                    ))
                    .size(10.8)
                    .color(MUTED),
                );
                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    if self.mcp_bridge.is_none() {
                        if ui
                            .add(egui::Button::new(RichText::new("Start Live MCP Bridge").strong().color(Color32::WHITE)).fill(PRIMARY_FILL))
                            .clicked()
                        {
                            let ctx_wake = ui.ctx().clone();
                            match LiveMcpBridge::start(
                                self.mcp_port,
                                self.mcp_tx.clone(),
                                Box::new(move || ctx_wake.request_repaint()),
                            ) {
                                Ok(b) => {
                                    let p = b.port;
                                    self.mcp_bridge = Some(b);
                                    self.mcp_log.push(format!("Bridge listening on http://127.0.0.1:{p}/mcp"));
                                    self.set_status(format!("Live MCP Bridge active on 127.0.0.1:{p}/mcp (or run with --mcp)."), false);
                                }
                                Err(e) => self.set_status(e, true),
                            }
                        }
                    } else if ui.button("Stop MCP Bridge").clicked() {
                        self.mcp_bridge = None;
                        self.mcp_log.push("Bridge stopped.".into());
                        self.set_status("Stopped Live MCP Bridge.", false);
                    }
                    if ui
                        .button("Copy MCP Config")
                        .on_hover_text("Copy mcpServers JSON config for Antigravity, Claude Desktop, Cursor, or Codex")
                        .clicked()
                    {
                        ui.ctx().copy_text(mcp_bridge::mcp_client_config_snippet());
                        self.set_status("Copied MCP server config JSON to clipboard!", false);
                    }
                });
            });

        ui.add_space(6.0);

        // B. EMBEDDED FITTING SCRIPTS & PRESET RECIPES (.jbmscript.json)
        egui::Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0, Color32::from_rgb(38, 68, 92)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.label(RichText::new("SMART FITTING SCRIPTS (.jbmscript.json)").color(GOLD).size(11.3).strong());
                ui.add_space(4.0);
                let mut picked_preset: Option<usize> = None;
                for (i, sc) in self.builtin_scripts.iter().enumerate() {
                    if ui
                        .selectable_label(self.selected_script_idx == i, RichText::new(&sc.name).size(11.2).strong())
                        .on_hover_text(&sc.description)
                        .clicked()
                    {
                        picked_preset = Some(i);
                    }
                }
                if let Some(i) = picked_preset {
                    self.selected_script_idx = i;
                    if let Ok(txt) = serde_json::to_string_pretty(&self.builtin_scripts[i]) {
                        self.script_editor_text = txt;
                    }
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Button::new(RichText::new("▶ Run Script").strong().color(Color32::WHITE)).fill(PRIMARY_FILL))
                        .clicked()
                    {
                        match scripting::parse_script_json(&self.script_editor_text) {
                            Ok(sc) => {
                                if let Err(e) = self.run_fit_script(&sc) {
                                    self.set_status(e, true);
                                }
                            }
                            Err(e) => self.set_status(e, true),
                        }
                    }
                    if ui.small_button("Load").on_hover_text("Load a .jbmscript.json recipe").clicked() {
                        if let Some(p) = rfd::FileDialog::new().add_filter("JBM Fit Script", &["json"]).pick_file() {
                            match scripting::load_script_file(&p) {
                                Ok(sc) => {
                                    self.script_editor_text = serde_json::to_string_pretty(&sc).unwrap_or_default();
                                    self.set_status(format!("Loaded script '{}'.", sc.name), false);
                                }
                                Err(e) => self.set_status(e, true),
                            }
                        }
                    }
                    if ui.small_button("Save").on_hover_text("Save current script as .jbmscript.json").clicked() {
                        if let Ok(sc) = scripting::parse_script_json(&self.script_editor_text) {
                            if let Some(p) = rfd::FileDialog::new()
                                .set_file_name(format!("{}.jbmscript.json", sc.name.replace(' ', "_")))
                                .add_filter("JBM Fit Script", &["json"])
                                .save_file()
                            {
                                match scripting::save_script_file(&sc, &p) {
                                    Ok(()) => self.set_status("Saved fitting script.", false),
                                    Err(e) => self.set_status(e, true),
                                }
                            }
                        } else {
                            self.set_status("Fix JSON syntax errors before saving.", true);
                        }
                    }
                });
                ui.add_space(4.0);
                egui::ScrollArea::vertical().id_salt("script_ed_scroll").max_height(175.0).show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.script_editor_text)
                            .code_editor()
                            .desired_width(ui.available_width())
                            .desired_rows(9),
                    );
                });
            });

        if !self.mcp_log.is_empty() {
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(Color32::from_rgb(13, 24, 36))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("BRIDGE & SCRIPT LOG").color(MUTED).size(10.5).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Clear").clicked() {
                                self.mcp_log.clear();
                            }
                        });
                    });
                    for line in self.mcp_log.iter().rev().take(8) {
                        ui.label(RichText::new(line).size(10.5).color(AQUA));
                    }
                });
        }
    }

    fn ui_mod_converter(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("mod_settings")
            .resizable(false)
            .exact_size(335.0)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::same(16)))
            .show(ui, |ui| {
                ui.label(RichText::new("Conversion").size(18.0).strong());
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(Color32::from_rgb(20, 56, 62))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.label(RichText::new("1:1 Replacement ZIP").color(AQUA).strong());
                        ui.label(RichText::new("Neutral geometry stays 100% Vanilla compatible. JBM morphs, jiggle, shader fixes and hair rules activate automatically when JBM is installed.").size(11.5));
                    });
                ui.add_space(10.0);
                ui.label(RichText::new("Original mod page (optional)").size(12.5).strong());
                ui.add(egui::TextEdit::singleline(&mut self.source_url).hint_text("https://www.nexusmods.com/..."));
                ui.add_space(8.0);

                let mut edited_paths: HashSet<String> = self
                    .saved_mod_workspaces
                    .iter()
                    .filter(|(_, w)| w.has_any_edits())
                    .map(|(k, _)| k.clone())
                    .collect();
                for comp in &self.armor_set.components {
                    if let Some(mp) = comp.workspace.source_mod_mesh_path.as_ref() {
                        if comp.workspace.has_any_edits() {
                            edited_paths.insert(mp.clone());
                        }
                    }
                }
                let edited_count = edited_paths.len();
                if edited_count > 0 {
                    ui.label(RichText::new(format!("✨ {edited_count} mesh(es) have custom 3D Fit Studio edits queued")).color(GOLD).size(12.0));
                }

                if self.busy {
                    ui.add_space(10.0);
                    ui.add(egui::ProgressBar::new(self.progress_pct as f32 / 100.0).text(&self.progress_label));
                }
                ui.add_space(12.0);
                let supported = self.mod_input.as_ref().is_some_and(|i| i.check("Vanilla", "MeshOnly").is_ok());
                if let Some(ref zip) = self.output_zip.clone() {
                    if ui.add_sized([ui.available_width(), 40.0], egui::Button::new(RichText::new("Open Output Folder").size(14.5).strong())).clicked() {
                        if let Some(dir) = zip.parent() {
                            open_folder_in_os(dir);
                        }
                    }
                    ui.add_space(6.0);
                }
                let can_go = !self.busy && supported && !self.chosen_ids.is_empty();
                if ui.add_enabled_ui(can_go, |ui| {
                    ui.add_sized(
                        [ui.available_width(), 44.0],
                        egui::Button::new(RichText::new(format!("⚡ Auto Convert {} Selected Piece(s)", self.chosen_ids.len())).size(14.0).strong().color(Color32::WHITE))
                            .fill(PRIMARY_FILL),
                    )
                }).inner.clicked() {
                    self.start_mod_convert();
                }
                let total_compat = self.mod_rows.iter().filter(|r| r["convert"] == true).count();
                if total_compat > 0 && total_compat != self.chosen_ids.len() {
                    ui.add_space(5.0);
                    if ui
                        .add_enabled(
                            !self.busy && supported,
                            egui::Button::new(format!("⚡ Auto Convert All {total_compat} Compatible")),
                        )
                        .clicked()
                    {
                        self.chosen_ids = self
                            .mod_rows
                            .iter()
                            .filter(|r| r["convert"] == true)
                            .filter_map(|r| r["id"].as_str().map(String::from))
                            .collect();
                        self.start_mod_convert();
                    }
                }
                if self.mod_input.is_some() {
                    ui.add_space(6.0);
                    if ui.button("Clear Loaded Pak Trio / Mod").clicked() {
                        self.mod_input = None;
                        self.mod_rows.clear();
                        self.chosen_ids.clear();
                        self.output_zip = None;
                        self.comparisons.clear();
                        self.saved_mod_workspaces.clear();
                    }
                }
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(INK).inner_margin(Margin::same(14)))
            .show(ui, |ui| {
                if self.mod_input.is_none() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.24);
                        ui.label(RichText::new("Drop Your Vanilla Armor Pak Trio Here").size(24.0).color(Color32::from_rgb(255, 246, 230)).strong());
                        ui.add_space(6.0);
                        ui.label(RichText::new("Drop any .pak / .utoc / .ucas trio, mod folder, or mod .ZIP — we automatically discover every armor piece, match sets, and let you Auto Convert to JBM or fine-tune in 3D Studio.").color(MUTED));
                        ui.add_space(16.0);
                        ui.horizontal(|ui| {
                            ui.add_space((ui.available_width() - 380.0).max(0.0) * 0.5);
                            if ui
                                .add(egui::Button::new(RichText::new("  📦 Open Pak Trio / Mod ZIP  ").strong().color(Color32::WHITE)).fill(PRIMARY_FILL))
                                .clicked()
                            {
                                if let Some(p) = rfd::FileDialog::new()
                                    .add_filter("Dragonwilds Pak Trio / Mod ZIP", &["utoc", "pak", "ucas", "zip"])
                                    .pick_file()
                                {
                                    self.handle_dropped_path(p);
                                }
                            }
                            if ui.button("  📁 Open Mod Folder  ").clicked() {
                                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                    self.handle_dropped_path(dir);
                                }
                            }
                            if ui.button("  🎨 3D Studio  ").clicked() {
                                self.tab = WorkspaceTab::Studio3D;
                            }
                        });
                    });
                    return;
                }

                ui.horizontal(|ui| {
                    ui.label("Search:");
                    ui.text_edit_singleline(&mut self.mod_search);
                    egui::ComboBox::from_id_salt("slot_filter")
                        .selected_text(&self.mod_filter)
                        .show_ui(ui, |ui| {
                            for f in ["All", "Compatible", "Selected", "Torso", "Legs", "Head", "Unsupported"] {
                                ui.selectable_value(&mut self.mod_filter, f.to_string(), f);
                            }
                        });
                    ui.checkbox(&mut self.mod_group_view, "Group Sets");
                    if ui.button("Select All").clicked() {
                        for r in &self.mod_rows {
                            if r["convert"] == true {
                                if let Some(id) = r["id"].as_str() { self.chosen_ids.insert(id.to_string()); }
                            }
                        }
                    }
                    if ui.button("Clear").clicked() {
                        self.chosen_ids.clear();
                    }
                    if ui.button("Trios").clicked() {
                        self.show_trios = true;
                    }
                });
                ui.separator();

                let q = self.mod_search.trim().to_ascii_lowercase();
                let filter = self.mod_filter.clone();
                let rows_snapshot = self.mod_rows.clone();
                let mut open_3d_row: Option<Value> = None;
                let mut open_3d_set: Option<(String, Vec<Value>)> = None;
                let mut auto_convert_set_ids: Option<Vec<String>> = None;

                // Build matched Armor Set groups (preserving sorted set order!)
                let mut grouped: std::collections::BTreeMap<String, Vec<Value>> = std::collections::BTreeMap::new();
                for row in &rows_snapshot {
                    let id = row["id"].as_str().unwrap_or("");
                    let name = row["name"].as_str().unwrap_or("");
                    let slot = row["slot"].as_str().unwrap_or("Other");
                    let conv = row["convert"] == true;
                    let selected = self.chosen_ids.contains(id);
                    if !q.is_empty() && !name.to_ascii_lowercase().contains(&q) && !slot.to_ascii_lowercase().contains(&q) {
                        continue;
                    }
                    let pass_filter = match filter.as_str() {
                        "Compatible" => conv,
                        "Selected" => selected,
                        "Unsupported" => !conv,
                        "Torso" | "Legs" | "Head" => slot == filter,
                        _ => true,
                    };
                    if !pass_filter { continue; }
                    let set_name = if self.mod_group_view {
                        detect_set_name(name)
                    } else {
                        "All Armour Pieces".to_string()
                    };
                    grouped.entry(set_name).or_default().push(row.clone());
                }

                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (set_name, set_rows) in &grouped {
                        let compat_ids: Vec<String> = set_rows
                            .iter()
                            .filter(|r| r["convert"] == true)
                            .filter_map(|r| r["id"].as_str().map(String::from))
                            .collect();
                        let previewable_rows: Vec<Value> = set_rows
                            .iter()
                            .filter(|r| {
                                !r["female"].as_str().unwrap_or("").is_empty()
                                    || !r["male"].as_str().unwrap_or("").is_empty()
                                    || r["convert"] == true
                            })
                            .cloned()
                            .collect();
                        let has_head = set_rows.iter().any(|r| r["slot"].as_str() == Some("Head"));
                        let has_torso = set_rows.iter().any(|r| r["slot"].as_str() == Some("Torso"));
                        let has_legs = set_rows.iter().any(|r| r["slot"].as_str() == Some("Legs"));
                        let has_f = set_rows.iter().any(|r| !r["female"].as_str().unwrap_or("").is_empty());
                        let has_m = set_rows.iter().any(|r| !r["male"].as_str().unwrap_or("").is_empty());
                        let all_selected = !compat_ids.is_empty() && compat_ids.iter().all(|id| self.chosen_ids.contains(id));

                        egui::Frame::new()
                            .fill(Color32::from_rgb(15, 32, 49))
                            .stroke(Stroke::new(1.0, if all_selected { AQUA } else { Color32::from_rgb(34, 58, 82) }))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                // Armor Set Card Header with 1-click Select / Auto Convert Set / Open Set in 3D Studio!
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(format!("🛡 {set_name}")).size(14.0).strong().color(Color32::WHITE));
                                    let mut badges = Vec::new();
                                    if has_head { badges.push("Head"); }
                                    if has_torso { badges.push("Torso"); }
                                    if has_legs { badges.push("Legs"); }
                                    if !badges.is_empty() {
                                        ui.label(RichText::new(format!("[{}]", badges.join(" · "))).size(11.0).color(GOLD));
                                    }
                                    let sex_tag = match (has_f, has_m) {
                                        (true, true) => "F+M",
                                        (true, false) => "F",
                                        (false, true) => "M",
                                        _ => "",
                                    };
                                    if !sex_tag.is_empty() {
                                        ui.label(RichText::new(sex_tag).size(10.8).color(AQUA).strong());
                                    }
                                    ui.label(RichText::new(format!("{}/{} JBM Ready", compat_ids.len(), set_rows.len())).size(11.0).color(MUTED));

                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if !previewable_rows.is_empty()
                                            && ui
                                                .add(
                                                    egui::Button::new(RichText::new("🎨 Open Set in 3D Studio").size(11.5).strong().color(Color32::WHITE))
                                                        .fill(Color32::from_rgb(38, 92, 128)),
                                                )
                                                .clicked()
                                        {
                                            open_3d_set = Some((set_name.clone(), previewable_rows.clone()));
                                        }
                                        if !compat_ids.is_empty()
                                            && ui
                                                .add_enabled(
                                                    !self.busy,
                                                    egui::Button::new(RichText::new("⚡ Auto Convert Set").size(11.5).strong().color(Color32::WHITE))
                                                        .fill(PRIMARY_FILL),
                                                )
                                                .clicked()
                                        {
                                            auto_convert_set_ids = Some(compat_ids.clone());
                                        }
                                        if !compat_ids.is_empty()
                                            && ui.small_button(if all_selected { "Unselect Set" } else { "✓ Select Set" }).clicked()
                                        {
                                            if all_selected {
                                                for id in &compat_ids { self.chosen_ids.remove(id); }
                                            } else {
                                                for id in &compat_ids { self.chosen_ids.insert(id.clone()); }
                                            }
                                        }
                                    });
                                });
                                ui.add_space(5.0);

                                for row in set_rows {
                                    let id = row["id"].as_str().unwrap_or("").to_string();
                                    let name = row["name"].as_str().unwrap_or("");
                                    let slot = row["slot"].as_str().unwrap_or("Other");
                                    let conv = row["convert"] == true;
                                    let selected = self.chosen_ids.contains(&id);
                                    let has_mesh = !row["female"].as_str().unwrap_or("").is_empty()
                                        || !row["male"].as_str().unwrap_or("").is_empty()
                                        || conv;

                                    egui::Frame::new()
                                        .fill(if selected { Color32::from_rgb(20, 48, 68) } else { Color32::from_rgb(12, 26, 40) })
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(8, 5))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                let mut chk = selected;
                                                if ui.add_enabled(conv && !self.busy, egui::Checkbox::without_text(&mut chk)).changed() {
                                                    if chk { self.chosen_ids.insert(id.clone()); } else { self.chosen_ids.remove(&id); }
                                                }
                                                ui.vertical(|ui| {
                                                    ui.label(RichText::new(name).strong().color(if conv { Color32::WHITE } else { MUTED }));
                                                    let reason = row["reason"].as_str().unwrap_or("");
                                                    let fm = match (!row["female"].as_str().unwrap_or("").is_empty(), !row["male"].as_str().unwrap_or("").is_empty()) {
                                                        (true, true) => "F+M",
                                                        (true, false) => "F only",
                                                        (false, true) => "M only",
                                                        _ => "",
                                                    };
                                                    let sub = if conv {
                                                        format!("{slot} · {fm} · {}", row["slotSource"].as_str().unwrap_or("Verified"))
                                                    } else {
                                                        format!("{slot} · {fm} · {}", if reason.is_empty() { "Unsupported" } else { reason })
                                                    };
                                                    ui.label(RichText::new(sub).size(10.8).color(MUTED));
                                                });
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if ui.small_button("Details").clicked() {
                                                        self.show_details_id = Some(id.clone());
                                                    }
                                                    if has_mesh {
                                                        if ui.small_button(RichText::new("3D Fit").color(AQUA)).clicked() {
                                                            open_3d_row = Some(row.clone());
                                                        }
                                                    }
                                                    if conv {
                                                        let mk = motion_key(row).to_string();
                                                        if slot == "Head" {
                                                            let mut hide = self.hide_hair_keys.contains(&mk);
                                                            if ui.checkbox(&mut hide, "Hide hair").changed() {
                                                                if hide { self.hide_hair_keys.insert(mk); } else { self.hide_hair_keys.remove(&mk); }
                                                            }
                                                        } else if slot == "Torso" || slot == "Legs" {
                                                            let mut jiggle = !self.rigid_keys.contains(&mk);
                                                            if ui.checkbox(&mut jiggle, "Jiggle").changed() {
                                                                if jiggle { self.rigid_keys.remove(&mk); } else { self.rigid_keys.insert(mk); }
                                                            }
                                                        }
                                                    }
                                                });
                                            });
                                        });
                                    ui.add_space(3.0);
                                }
                            });
                        ui.add_space(6.0);
                    }
                });
                if let Some(ids) = auto_convert_set_ids {
                    self.chosen_ids = ids.into_iter().collect();
                    self.start_mod_convert();
                } else if let Some((sname, srows)) = open_3d_set {
                    self.open_mod_set_in_3d(&sname, &srows);
                } else if let Some(r) = open_3d_row {
                    self.open_mod_piece_in_3d(&r);
                }
            });
    }

    fn ui_dialogs(&mut self, ctx: &egui::Context) {
        if self.show_licenses {
            let mut open = self.show_licenses;
            egui::Window::new("Licenses & Attribution").open(&mut open).resizable(true).show(ctx, |ui| {
                if let Some(ref inp) = self.mod_input {
                    let sel = inp.selection();
                    if let Some(files) = sel["files"].as_array() {
                        if files.is_empty() {
                            ui.label("No original notices found in this archive.");
                        }
                        for f in files {
                            ui.label(format!(
                                "{} · {}",
                                if f["custom"] == true { "Your license" } else { "Original" },
                                f["name"].as_str().unwrap_or("")
                            ));
                        }
                    }
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Attach License .txt").clicked() {
                        if let Some(p) = rfd::FileDialog::new().add_filter("Text License", &["txt"]).pick_file() {
                            if let Some(ref mut inp) = self.mod_input {
                                match inp.set_license(&self.root, Some(p)) {
                                    Ok(()) => self.set_status("License attached.", false),
                                    Err(e) => self.set_status(e, true),
                                }
                            }
                        }
                    }
                    if ui.button("Remove Custom License").clicked() {
                        if let Some(ref mut inp) = self.mod_input {
                            let _ = inp.set_license(&self.root, None);
                        }
                    }
                });
            });
            self.show_licenses = open;
        }
        if self.show_trios {
            let mut open = self.show_trios;
            egui::Window::new("PAK / IoStore Companions").open(&mut open).resizable(true).show(ctx, |ui| {
                if let Some(ref inp) = self.mod_input {
                    let sel = inp.selection();
                    if let Some(trios) = sel["batch"]["trios"].as_array() {
                        for t in trios {
                            ui.label(format!("{} — {} {}", t["path"].as_str().unwrap_or(""), t["status"].as_str().unwrap_or(""), t["note"].as_str().unwrap_or("")));
                        }
                    }
                }
            });
            self.show_trios = open;
        }
        if let Some(ref det_id) = self.show_details_id.clone() {
            let mut open = true;
            egui::Window::new("Armour Details").open(&mut open).resizable(true).default_width(520.0).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.detail_sex, "Female", "Female");
                    ui.selectable_value(&mut self.detail_sex, "Male", "Male");
                });
                ui.separator();
                if let (Some(inp), Some(row)) = (&self.mod_input, self.mod_rows.iter().find(|r| r["id"].as_str() == Some(det_id.as_str()))) {
                    let sel = inp.selection();
                    let link = row[self.detail_sex.to_ascii_lowercase()].as_str().unwrap_or("");
                    let d = sel["batch"]["details"].get(link).or_else(|| sel["details"].get(self.detail_sex));
                    if let Some(info) = d {
                        ui.label(format!("Mesh: {}", info["mesh"].as_str().unwrap_or("—")));
                        ui.label(format!("Skeleton: {}", info["skeleton"].as_str().unwrap_or("—")));
                        ui.label(format!("LODs: {} · Verts: {} · Bones: {}", info["lods"], info["vertices"], info["bones"]));
                        if let Some(mats) = info["materials"].as_array() {
                            ui.label(format!("Materials ({}):", mats.len()));
                            for m in mats { ui.label(format!("  • {}", m.as_str().unwrap_or(""))); }
                        }
                    } else {
                        ui.label("No mesh details available for this sex.");
                    }
                }
            });
            if !open { self.show_details_id = None; }
        }
    }
}

impl eframe::App for StudioApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_bg(&ctx);

        // Global Project Save / Open shortcuts (Ctrl+S, Ctrl+Shift+S, Ctrl+O)
        let (want_save, want_save_as, want_open) = ctx.input(|i| {
            let s = i.modifiers.ctrl && i.key_pressed(egui::Key::S);
            let o = i.modifiers.ctrl && i.key_pressed(egui::Key::O);
            (s && !i.modifiers.shift, s && i.modifiers.shift, o)
        });
        if want_save {
            self.save_studio_project_quick();
        } else if want_save_as {
            self.save_studio_project_as_dialog();
        } else if want_open {
            self.open_studio_project_dialog();
        }

        // Handle native OS drag-and-drop (supports dropping multiple Meshy .glb/.fbx files at once!)
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect()
        });
        for p in dropped {
            self.handle_dropped_path(p);
        }

        self.ui_top_bar(ui);
        self.ui_status_bar(ui);
        match self.tab {
            WorkspaceTab::Studio3D => self.ui_studio_3d(ui),
            WorkspaceTab::ModConverter => self.ui_mod_converter(ui),
            WorkspaceTab::SetupUpdates => self.ui_setup_updates(ui),
        }
        self.ui_dialogs(&ctx);
    }
}

impl StudioApp {
    fn ui_setup_updates(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(INK).inner_margin(Margin::same(18)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Setup, RSDW Data Sync & GitHub Updates").size(20.0).color(Color32::from_rgb(255, 247, 233)).strong());
                            ui.label(RichText::new(format!("JBM Armour Studio v{} · OS: {} · AppData: {}", updater::APP_VERSION, std::env::consts::OS, updater::app_data_dir().display())).size(12.0).color(MUTED));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    !self.rsdw_syncing && !self.morphs_syncing && !self.bodies_loading,
                                    egui::Button::new(RichText::new("Sync All (RSDW + Morphs + Bodies)").strong().color(Color32::WHITE)).fill(PRIMARY_FILL),
                                )
                                .clicked()
                            {
                                self.start_sync_rsdw_archive();
                                self.start_pull_jbm_morphs();
                                self.start_load_bodies(false);
                                self.start_check_app_update();
                            }
                        });
                    });
                    ui.add_space(12.0);

                    // 0. RSDWArchive Versioned Game Data Sync (GitHub)
                    egui::Frame::new().fill(PANEL).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(14)).show(ui, |ui| {
                        ui.label(RichText::new("1. RSDWArchive Versioned Game Data (GitHub — Differential SHA Sync)").color(GOLD).size(14.0).strong());
                        ui.label(RichText::new("Pulls the active Dragonwilds dataset version, latest .usmap mapping, and ItemData/RecipeData from RSDWArchive on GitHub into AppData Local — only re-downloading files that changed.").size(12.0).color(MUTED));
                        ui.horizontal(|ui| {
                            ui.label("RSDW Repo:");
                            if ui.text_edit_singleline(&mut self.config.rsdw_repo).changed() {
                                let _ = updater::save_config(&self.config);
                            }
                            ui.label("Branch:");
                            if ui.add(egui::TextEdit::singleline(&mut self.config.rsdw_branch).desired_width(90.0)).changed() {
                                let _ = updater::save_config(&self.config);
                            }
                        });
                        let rsdw_ver = self.config.installed_rsdw_version.as_deref().unwrap_or("Not synced yet");
                        let usmap_lbl = self.config.rsdw_usmap_name.as_deref().unwrap_or("Local fallback");
                        ui.label(RichText::new(format!("Synced RSDW Dataset: {rsdw_ver} · Mapping: {usmap_lbl} · Tracked files: {}", self.config.rsdw_file_shas.len())).color(AQUA).size(12.0));
                        ui.horizontal_wrapped(|ui| {
                            if ui.add_enabled(!self.rsdw_syncing, egui::Button::new("Pull / Update RSDWArchive Data")).clicked() {
                                self.start_sync_rsdw_archive();
                            }
                            if ui.button("Open RSDW Cache").clicked() {
                                let d = updater::rsdw_data_dir();
                                let _ = fs::create_dir_all(&d);
                                open_folder_in_os(&d);
                            }
                            if ui.button("Open Animations Archive").clicked() {
                                let d = updater::animations_dir();
                                let _ = fs::create_dir_all(&d);
                                open_folder_in_os(&d);
                            }
                        });
                    });

                    ui.add_space(10.0);

                    // 2. Initial Setup: Character Models & Textures in AppData Local
                    egui::Frame::new().fill(PANEL).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(14)).show(ui, |ui| {
                        ui.label(RichText::new("2. Character Models & Textures (Stored in AppData Local)").color(GOLD).size(14.0).strong());
                        let bodies_ok = updater::bodies_cache_dir().join("female.jbm3").is_file()
                            && updater::bodies_cache_dir().join("male.jbm3").is_file();
                        ui.label(if bodies_ok {
                            RichText::new("✓ Vanilla Female, JBM Female, and Vanilla Male bodies + heads + textures are cached locally in AppData.").color(AQUA)
                        } else {
                            RichText::new("Character models have not been extracted to AppData yet. Pull them once from your local Dragonwilds installation.").color(ERR_COL)
                        });
                        let detected_toc = std::env::var("JAC_STEAM_TOC")
                            .or_else(|_| std::env::var("JAC_GAMEPASS_TOC"))
                            .unwrap_or_else(|_| "Not auto-detected".into());
                        ui.label(RichText::new(format!("Dragonwilds .utoc: {detected_toc}")).size(11.5).color(MUTED));
                        ui.horizontal_wrapped(|ui| {
                            if ui.add_enabled(!self.bodies_loading, egui::Button::new("Pull / Refresh Character Models & Textures")).clicked() {
                                self.start_load_bodies(true);
                            }
                            if ui.button("Browse Dragonwilds .utoc…").clicked() {
                                if let Some(p) = rfd::FileDialog::new().add_filter("Dragonwilds .utoc", &["utoc"]).pick_file() {
                                    self.config.custom_game_toc = Some(p.to_string_lossy().into_owned());
                                    let _ = updater::save_config(&self.config);
                                    runtime::configure_game();
                                    self.start_load_bodies(true);
                                }
                            }
                            if ui.button("Open AppData Folder").clicked() {
                                let d = updater::app_data_dir();
                                let _ = fs::create_dir_all(&d);
                                open_folder_in_os(&d);
                            }
                        });
                    });

                    ui.add_space(10.0);

                    // 2. Independent GitHub JBM Morph Sync
                    egui::Frame::new().fill(PANEL).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(14)).show(ui, |ui| {
                        ui.label(RichText::new("3. Pull Latest JBM Morphs & Vanilla Armor Pack (GitHub)").color(GOLD).size(14.0).strong());
                        ui.label(RichText::new("JBM morph values & vanilla armor packs can update independently on GitHub. Pulling updates both the 3D Studio and the IoStore cooker immediately.").size(12.0).color(MUTED));
                        ui.horizontal(|ui| {
                            ui.label("Morphs Repo (owner/repo):");
                            if ui.text_edit_singleline(&mut self.config.morphs_repo).changed() {
                                let _ = updater::save_config(&self.config);
                            }
                            ui.label("Tag:");
                            if ui.add(egui::TextEdit::singleline(&mut self.config.morphs_tag).desired_width(130.0)).changed() {
                                let _ = updater::save_config(&self.config);
                            }
                        });
                        let ver = self.config.installed_morphs_version.as_deref().unwrap_or("Local / Bundled M438");
                        ui.label(RichText::new(format!(
                            "Active Morph Pack: {ver} · Female morphs: {} · Male morphs: {} · Indexed Vanilla Armors: {}",
                            self.female_morph_names.len(),
                            self.male_morph_names.len(),
                            self.vanilla_catalog.len()
                        )).color(AQUA).size(12.0));
                        if ui.add_enabled(!self.morphs_syncing, egui::Button::new("Pull Latest JBM Morphs from GitHub")).clicked() {
                            self.start_pull_jbm_morphs();
                        }
                    });

                    ui.add_space(10.0);

                    // 3. Installer & GitHub App Updates (Windows + Linux)
                    egui::Frame::new().fill(PANEL).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(14)).show(ui, |ui| {
                        ui.label(RichText::new("4. App Installer & GitHub Releases Auto-Updater (Windows & Linux)").color(GOLD).size(14.0).strong());
                        ui.horizontal(|ui| {
                            ui.label("App Repo (owner/repo):");
                            if ui.text_edit_singleline(&mut self.config.app_repo).changed() {
                                let _ = updater::save_config(&self.config);
                            }
                            if ui.checkbox(&mut self.config.auto_check_updates, "Auto-check on startup").changed() {
                                let _ = updater::save_config(&self.config);
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            if ui.add_enabled(!self.update_checking, egui::Button::new("Check GitHub for App Update")).clicked() {
                                self.start_check_app_update();
                            }
                            ui.checkbox(&mut self.install_desktop_shortcut, "Desktop shortcut");
                            if ui.button(if cfg!(target_os = "windows") {
                                "Install to LocalAppData + Start Menu"
                            } else {
                                "Install to ~/.local/bin + App Menu"
                            }).clicked() {
                                match updater::install_self(self.install_desktop_shortcut) {
                                    Ok(p) => self.set_status(format!("Installed to {}", p.display()), false),
                                    Err(e) => self.set_status(e, true),
                                }
                            }
                        });
                        if let Some(info) = self.app_update_info.clone() {
                            ui.add_space(6.0);
                            if info.is_newer {
                                ui.label(RichText::new(format!("New version available: {} (current {}) — {}", info.latest_tag, info.current_version, info.release_url)).color(GOLD).strong());
                                if !info.notes.is_empty() {
                                    ui.label(RichText::new(&info.notes).size(11.5).color(MUTED));
                                }
                                if ui.button(format!("Download & Install {} ({})", info.latest_tag, info.asset_name.as_deref().unwrap_or("binary"))).clicked() {
                                    let tx = self.tx.clone();
                                    self.set_status(format!("Downloading {} from GitHub…", info.latest_tag), false);
                                    thread::spawn(move || {
                                        let _ = tx.send(BgMsg::AppUpdateApplied(updater::download_and_apply_app_update(&info)));
                                    });
                                }
                            } else {
                                ui.label(RichText::new(format!("✓ Up to date ({}, latest GitHub tag: {}).", info.current_version, info.latest_tag)).color(AQUA));
                            }
                        }
                    });

                    ui.add_space(10.0);

                    // 4. Packaged Vanilla Dragonwilds Armor JBM Morph Catalog
                    egui::Frame::new().fill(PANEL).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(14)).show(ui, |ui| {
                        ui.label(RichText::new(format!("5. Vanilla Armor JBM Morph Catalog ({} meshes)", self.vanilla_catalog.len())).color(GOLD).size(14.0).strong());
                        ui.horizontal(|ui| {
                            ui.label("Filter vanilla armors:");
                            ui.text_edit_singleline(&mut self.vanilla_search);
                        });
                        let q = self.vanilla_search.trim().to_ascii_lowercase();
                        egui::ScrollArea::vertical().max_height(210.0).show(ui, |ui| {
                            for entry in self.vanilla_catalog.iter().filter(|e| q.is_empty() || e.path.to_ascii_lowercase().contains(&q) || e.slot.to_ascii_lowercase().contains(&q)).take(120) {
                                let name = entry.path.rsplit('/').next().unwrap_or(&entry.path);
                                ui.label(RichText::new(format!(
                                    "[{} · {}]  {}  —  {} morphs · {} bones",
                                    entry.sex, entry.slot, name, entry.morphs, entry.bones
                                )).size(12.0));
                            }
                        });
                    });
                });
            });
    }
}

fn open_folder_in_os(dir: &Path) {
    #[cfg(target_os = "windows")]
    {
        let explorer = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default()).join("explorer.exe");
        let _ = std::process::Command::new(explorer).arg(dir).spawn();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

fn export_workspace_textures(ws: &ArmorWorkspace, dir: &Path, prefix: &str) -> usize {
    let mut count = 0usize;
    let _ = fs::create_dir_all(dir);
    for (i, mat) in ws.mesh.materials.iter().enumerate() {
        let Some(ref tex) = mat.texture else { continue; };
        let Some(img) = image::RgbaImage::from_raw(tex.width, tex.height, tex.rgba.clone()) else { continue; };
        let mclean: String = mat.name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
        let out = dir.join(format!("{prefix}_Slot{i}_{}_BaseColor.png", if mclean.is_empty() { "Mat" } else { &mclean }));
        if img.save(&out).is_ok() {
            count += 1;
        }
    }
    count
}

fn dist_pt_seg_2d(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let l2 = ab.length_sq();
    if l2 < 1e-5 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / l2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn motion_key(row: &Value) -> &str {
    row["shared"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| row["id"].as_str())
        .unwrap_or("")
}

fn apply_dragonwilds_theme(ctx: &egui::Context) {
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.spacing.item_spacing = egui::vec2(7.0, 6.0);
    style.spacing.button_padding = egui::vec2(9.0, 5.0);
    style.visuals = egui::Visuals::dark();
    let v = &mut style.visuals;
    v.panel_fill = PANEL;
    v.window_fill = Color32::from_rgb(17, 34, 52);
    v.extreme_bg_color = Color32::from_rgb(10, 21, 33);
    v.selection.bg_fill = PRIMARY_FILL;
    v.selection.stroke = Stroke::new(1.0, AQUA);
    v.widgets.inactive.bg_fill = Color32::from_rgb(24, 46, 68);
    v.widgets.inactive.corner_radius = CornerRadius::same(5);
    v.widgets.hovered.bg_fill = Color32::from_rgb(34, 65, 92);
    v.widgets.hovered.corner_radius = CornerRadius::same(5);
    v.widgets.active.bg_fill = Color32::from_rgb(38, 92, 102);
    v.widgets.active.corner_radius = CornerRadius::same(5);
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_style_of(egui::Theme::Dark, style);
}
