//! Session ownership behind the Flutter/native boundary. Heavy work stays off Dart's UI isolate.
#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "macos",
    target_os = "android"
))]
use crate::controller::{MoveOutcome, Progress};
use crate::{
    controller::{KnownPosition, WorkflowPhase},
    desktop::CaptureBounds,
    engine::{Analysis, EngineService, Score, Timeouts},
    resources,
    vision::{BoardReader, OnnxPredictor},
};
use chesspilot_core::{
    config::{MoveMode, Settings, MAX_DEPTH, MIN_DEPTH},
    state::GameState,
    Color,
};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
};
#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "macos",
    target_os = "android"
))]
static DESKTOP_INPUT_OWNER: Mutex<()> = Mutex::new(());

struct State {
    settings: Settings,
    game: GameState,
    busy: bool,
    operation: Option<&'static str>,
    status: String,
    game_result: Option<&'static str>,
    engine_ready: bool,
    capture_ready: bool,
    analysis: Option<Analysis>,
    error: Option<String>,
    auto_mode: bool,
    /// Find the player's color from the board on the next Play or Auto.
    auto_color: bool,
    history_valid: bool,
    input_in_flight: bool,
    confirmed_source: Option<CaptureBounds>,
    download: Option<Value>,
    human: bool,
    rating: u32,
    human_ready: bool,
    human_missing: bool,
    human_path: Option<PathBuf>,
    workflow_state: WorkflowPhase,
}
/// Computes a Grandmaster-strength adaptive Stockfish depth balanced for this device.
pub fn adaptive_device_depth() -> u32 {
    let info = crate::cpu::detect();
    let dotprod = info.features.contains("dotprod");
    match (info.cores, dotprod) {
        (8.., true) => 14,
        (6.., _) | (4.., true) => 13,
        (4.., false) => 12,
        _ => 10,
    }
}

/// Computes an adaptive post-move screenshot delay (seconds) balanced for this device.
pub fn adaptive_device_delay() -> f64 {
    let info = crate::cpu::detect();
    let dotprod = info.features.contains("dotprod");
    match (info.cores, dotprod) {
        (8.., true) => 0.25,
        (6.., _) | (4.., true) => 0.35,
        (4.., false) => 0.45,
        _ => 0.60,
    }
}

/// Backs off the screenshot delay slightly when animations or slow redraws cause retries,
/// then settles back toward `base_delay` once frames match cleanly.
pub fn adaptive_delay_for_stability(base_delay: f64, retries: u32) -> f64 {
    (base_delay + f64::from(retries) * 0.15).clamp(base_delay.min(0.90), 0.90)
}

/// Adjusts Grandmaster depth dynamically by game phase: strong and responsive in openings,
/// full base depth in middlegames, and even deeper in low-piece endgames.
pub fn adaptive_depth_for_fen(base_depth: u32, fen: Option<&str>) -> u32 {
    let Some(placement) = fen.and_then(|f| f.split_whitespace().next()) else {
        return base_depth;
    };
    let pieces = placement.chars().filter(|c| c.is_ascii_alphabetic()).count();
    if pieces >= 24 {
        base_depth.saturating_sub(1).clamp(9, 13)
    } else if pieces <= 10 {
        base_depth.saturating_add(2).clamp(12, 16)
    } else {
        base_depth
    }
}

impl Default for State {
    fn default() -> Self {
        let auto_color = cfg!(target_os = "android");
        let mut settings = Settings::default();
        if auto_color {
            settings.depth = adaptive_device_depth();
            settings.screenshot_delay = adaptive_device_delay();
        }
        Self {
            settings,
            game: GameState::default(),
            busy: false,
            operation: None,
            status: if auto_color {
                "Ready — tap START".into()
            } else {
                "Choose your color".into()
            },
            game_result: None,
            engine_ready: false,
            capture_ready: false,
            analysis: None,
            error: None,
            auto_mode: false,
            auto_color,
            history_valid: false,
            input_in_flight: false,
            confirmed_source: None,
            download: None,
            human: false,
            rating: crate::maia::DEFAULT_RATING,
            human_ready: false,
            human_missing: false,
            human_path: None,
            workflow_state: WorkflowPhase::Idle,
        }
    }
}
pub struct Session {
    state: Mutex<State>,
    engine: Mutex<Option<EngineService>>,
    vision: Mutex<Option<BoardReader<OnnxPredictor>>>,
    maia: Mutex<Option<crate::maia::MaiaModel>>,
    cancelled: AtomicBool,
    closed: AtomicBool,
    generation: AtomicU64,
    worker: Mutex<Option<JoinHandle<()>>>,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            state: Mutex::new(State::default()),
            engine: Mutex::new(None),
            vision: Mutex::new(None),
            maia: Mutex::new(None),
            cancelled: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            worker: Mutex::new(None),
        }
    }
}
fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}
fn score(value: Option<Score>) -> Value {
    match value {
        Some(Score::Centipawns(n)) => json!({"kind":"cp","value":n}),
        Some(Score::Mate(n)) => json!({"kind":"mate","value":n}),
        None => Value::Null,
    }
}
fn known_position(state: &State) -> Option<KnownPosition> {
    if !state.history_valid || state.game.last_fen.is_empty() {
        return None;
    }
    Some(KnownPosition {
        fen: state.game.last_fen.clone(),
        geometry: state.game.geometry?,
        source: state.confirmed_source?,
    })
}
fn sync_castling(state: &mut State) {
    if let Some(color) = state.game.color_indicator {
        if !state.game.last_fen.is_empty() {
            let rights = state.game.last_fen.split_whitespace().nth(2).unwrap_or("-");
            let (king, queen) = if color == Color::White {
                ('K', 'Q')
            } else {
                ('k', 'q')
            };
            // Confirmed FEN retains lost rights even if the king or rook returns home.
            state.settings.kingside &= rights.contains(king);
            state.settings.queenside &= rights.contains(queen);
        }
    }
}
#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "macos",
    target_os = "android"
))]
fn confirm(state: &mut State, position: KnownPosition) -> Result<(), String> {
    state.game.update_last_fen_for_color(&position.fen)?;
    state.game.last_fen = position.fen;
    sync_castling(state);
    state.game.geometry = Some(position.geometry);
    state.confirmed_source = Some(position.source);
    state.history_valid = true;
    state.input_in_flight = false;
    Ok(())
}
#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "macos",
    target_os = "android"
))]
fn played(state: &mut State, outcome: MoveOutcome) -> Result<(), String> {
    if let Some(position) = outcome.position() {
        confirm(state, position)?;
        let value = outcome.analysis.best_move.as_deref().unwrap_or("");
        state.status = if state.human {
            format!("Move Played: {value}")
        } else {
            format!("Best Move: {value}\nMove Played: {value}")
        };
        // A verified mate-in-one is checkmate; stop auto-play immediately.
        if outcome.analysis.score == Some(Score::Mate(1)) {
            state.game_result = Some("checkmate");
            state.auto_mode = false;
            state.workflow_state = WorkflowPhase::Idle;
            state.status = format!("Checkmate!\nMove played: {value}");
        }
    } else {
        state.history_valid = false;
        let score = outcome
            .analysis
            .score
            .or_else(|| state.analysis.as_ref().and_then(|analysis| analysis.score));
        finish_game(state, score);
    }
    state.analysis = Some(outcome.analysis);
    Ok(())
}
fn finish_game(state: &mut State, score: Option<Score>) {
    state.game_result = state.game_result.or(Some(match score {
        Some(Score::Mate(0 | 1)) => "checkmate",
        Some(Score::Centipawns(_)) => "stalemate",
        _ => "game_over",
    }));
    state.auto_mode = false;
    state.workflow_state = WorkflowPhase::Idle;
    state.status = match state.game_result {
        Some("checkmate") => "Checkmate!",
        Some("stalemate") => "Draw by stalemate",
        _ => "Game over",
    }
    .into();
}
#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "macos",
    target_os = "android"
))]
fn move_failed(state: &mut State, error: &crate::controller::PlayError) {
    use crate::controller::PlayError;
    // EngineService restarts a failed process on the next request; this is not a setup failure.
    if state.input_in_flight
        || matches!(
            error,
            PlayError::GeometryChanged | PlayError::PositionChanged | PlayError::HistoryMismatch
        )
    {
        state.history_valid = false;
    }
}
impl Session {
    pub fn snapshot(&self) -> Value {
        let s = lock(&self.state);
        json!({"depth":s.settings.depth,"delay":s.settings.screenshot_delay,
            "mode":if s.settings.move_mode==MoveMode::Drag {"drag"} else {"click"},
            "kingside":s.settings.kingside,"queenside":s.settings.queenside,
            "color":s.game.color_indicator.map(Color::fen),"detected_color":s.game.color_indicator.map(Color::fen),"auto_color":s.auto_color,"workflow_state":s.workflow_state.as_str(),"busy":s.busy,"operation":s.operation,"status":s.status,
            "game_result":s.game_result,
            "engine_ready":s.engine_ready,"capture_ready":s.capture_ready,"automation_ready":s.capture_ready && crate::desktop::SUPPORTED,
            "confirmed_fen":if s.game.last_fen.is_empty(){None}else{Some(&s.game.last_fen)},
            "auto_mode":s.auto_mode,"auto_available":s.game_result.is_none() && s.engine_ready && s.capture_ready && (s.game.color_indicator.is_some() || s.auto_color),
            "generation":self.generation.load(Ordering::Acquire),"error":s.error,
            "download":s.download,
            "engine":if s.human {"maia"} else {"stockfish"},"rating":s.rating,
            "human":{"ready":s.human_ready,"missing":s.human_missing,"path":s.human_path.as_ref().map(|p|p.to_string_lossy()),
                "url":crate::maia::MODEL_URL,"sha256":crate::maia::MODEL_SHA256,"size":crate::maia::MODEL_SIZE},
            "analysis":s.analysis.as_ref().map(|a|json!({"best_move":a.best_move,"updated_fen":a.updated_fen,"depth":a.depth,"score":score(a.score),"stopped":a.stopped}))})
    }
    /// Maia's model takes roughly 100-200 MB; free it while Stockfish is selected. Switching
    /// back reloads it from disk in well under a second, with no download.
    fn unload_unused_maia(&self, state: &mut State) {
        if state.human {
            return;
        }
        // try_lock: a running move holds the model; the operation's end retries.
        if let Ok(mut model) = self.maia.try_lock() {
            if model.take().is_some() {
                log::info!(target:"maia", "Freed Maia while Stockfish is selected");
            }
            state.human_ready = false;
        }
    }
    pub fn configure(&self, args: &Value) -> Result<(), String> {
        let mut s = lock(&self.state);
        if self.closed.load(Ordering::Acquire) {
            return Err("Session is closed".into());
        }
        let mut settings = s.settings.clone();
        let mut color = s.game.color_indicator;
        let mut auto_color = s.auto_color;
        let mut human = s.human;
        let mut rating = s.rating;
        if let Some(value) = args.get("engine") {
            if cfg!(target_os = "android") {
                human = match value.as_str() {
                    Some("stockfish") => false,
                    _ => {
                        return Err(
                            "Only Stockfish is supported on Android; secondary engines are disabled"
                                .into(),
                        )
                    }
                };
            } else {
                human = match value.as_str() {
                    Some("maia") => true,
                    Some("stockfish") => false,
                    _ => return Err("Expected stockfish or maia engine".into()),
                };
            }
        }
        if let Some(value) = args.get("rating") {
            rating = value
                .as_u64()
                .filter(|n| {
                    (u64::from(crate::maia::MIN_RATING)..=u64::from(crate::maia::MAX_RATING))
                        .contains(n)
                        && n % 100 == 0
                })
                .ok_or("Rating must be 1000 to 2000 in steps of 100")? as u32;
        }
        if let Some(value) = args.get("depth") {
            if cfg!(target_os = "android") {
                settings.depth = adaptive_device_depth();
            } else {
                settings.depth = value
                    .as_u64()
                    .filter(|n| (u64::from(MIN_DEPTH)..=u64::from(MAX_DEPTH)).contains(n))
                    .ok_or_else(|| format!("Depth must be between {MIN_DEPTH} and {MAX_DEPTH}"))?
                    as u32;
            }
        }
        if let Some(value) = args.get("delay") {
            if cfg!(target_os = "android") {
                settings.screenshot_delay = adaptive_device_delay();
            } else {
                settings.screenshot_delay = value
                    .as_f64()
                    .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
                    .ok_or("Delay must be between 0 and 1")?;
            }
        }
        if let Some(value) = args.get("mode") {
            if cfg!(target_os = "android") {
                settings.move_mode = match value.as_str() {
                    Some("click") => MoveMode::Click,
                    _ => return Err("Drag mode is disabled; Android always uses click mode".into()),
                };
            } else {
                settings.move_mode = match value.as_str() {
                    Some("drag") => MoveMode::Drag,
                    Some("click") => MoveMode::Click,
                    _ => return Err("Expected drag or click mode".into()),
                };
            }
        }
        if let Some(value) = args.get("kingside") {
            settings.kingside = value.as_bool().ok_or("Expected kingside boolean")?;
        }
        if let Some(value) = args.get("queenside") {
            settings.queenside = value.as_bool().ok_or("Expected queenside boolean")?;
        }
        if let Some(value) = args.get("color") {
            if cfg!(target_os = "android") {
                // Android permanently uses AUTO color detection; never allow manual override.
                if value.as_str().is_some_and(|c| c == "w" || c == "b") {
                    return Err("Manual pawn-color selection is disabled; player color is permanently AUTO".into());
                }
                auto_color = true;
                color = None;
            } else {
                // "auto" also starts over, so New game finds the color again.
                auto_color = value.as_str() == Some("auto");
                color = if value.is_null() || auto_color {
                    None
                } else {
                    Some(Color::parse(
                        value.as_str().ok_or("Expected color w, b or auto")?,
                    )?)
                };
            }
        }
        if color != s.game.color_indicator
            || auto_color != s.auto_color
            || settings != s.settings
            || human != s.human
            || rating != s.rating
        {
            s.auto_mode = false;
            if s.input_in_flight {
                s.history_valid = false;
            }
            // Startup services are independent of the selected side/settings.
            if !s
                .operation
                .is_some_and(|name| name.starts_with("initialize"))
            {
                self.generation.fetch_add(1, Ordering::AcqRel);
                self.cancel();
            }
            s.analysis = None;
        }
        if color != s.game.color_indicator {
            s.game_result = None;
            s.game.last_fen.clear();
            s.game.last_fen_by_color = [None, None];
            s.game.geometry = None;
            s.history_valid = false;
            s.confirmed_source = None;
        }
        s.settings = settings;
        s.human = human;
        s.rating = rating;
        self.unload_unused_maia(&mut s);
        s.error = None;
        s.game.color_indicator = color;
        s.auto_color = auto_color;
        sync_castling(&mut s);
        s.game.move_mode = s.settings.move_mode;
        if !s.busy {
            s.status = match color {
                Some(Color::White) => "Playing as White",
                Some(Color::Black) => "Playing as Black",
                None if auto_color => "Your color is found from the board when you press Play",
                None => "Choose your color",
            }
            .into();
        }
        Ok(())
    }
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        #[cfg(target_os = "android")]
        crate::android::bridge().cancel_pending();
    }
    pub fn stop(&self) {
        crate::guide_overlay::hide();
        let mut s = lock(&self.state);
        self.cancel();
        self.generation.fetch_add(1, Ordering::AcqRel);
        s.auto_mode = false;
        s.workflow_state = WorkflowPhase::Idle;
        if s.input_in_flight {
            s.history_valid = false;
        }
        s.status = if s.busy { "Stopping..." } else { "Stopped" }.into();
    }
    pub fn capture_lost(&self, reason: &str) {
        log::warn!(target:"capture","Capture lost: {reason}");
        self.stop();
        let mut s = lock(&self.state);
        s.capture_ready = false;
        s.history_valid = false;
        s.status = "Capture stopped; reconnect to continue".into();
        s.error = Some(reason.chars().take(512).collect());
    }
    fn launch(
        self: &Arc<Self>,
        operation: &'static str,
        task: impl FnOnce(&Arc<Self>, u64) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        let mut slot = lock(&self.worker);
        let id;
        {
            let mut state = lock(&self.state);
            if self.closed.load(Ordering::Acquire) {
                return Err("Session is closed".into());
            }
            if state.busy {
                return Err("A native operation is already running".into());
            }
            state.busy = true;
            state.auto_mode = operation == "auto";
            state.workflow_state = match operation {
                "initialize" | "initialize_engine" | "initialize_capture" | "initialize_human" => {
                    WorkflowPhase::Initializing
                }
                "auto" | "play" => WorkflowPhase::DetectingBoard,
                "analyze" => WorkflowPhase::Analyzing,
                _ => WorkflowPhase::Idle,
            };
            state.input_in_flight = false;
            state.operation = Some(operation);
            state.error = None;
            state.download = None;
            self.cancelled.store(false, Ordering::Release);
            id = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        }
        if let Some(old) = slot.take() {
            let _ = old.join();
        }
        let session = self.clone();
        log::info!(target:"session","Starting {operation} generation {id}");
        match thread::Builder::new()
            .name("chesspilot-session".into())
            .spawn(move || {
                let started=std::time::Instant::now();
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| task(&session, id)))
                        .unwrap_or_else(|_| Err("Native operation panicked".into()));
                let mut state = lock(&session.state);
                // A switch to Stockfish during this operation could not free Maia while
                // the operation held it; free it now.
                session.unload_unused_maia(&mut state);
                if session.generation.load(Ordering::Acquire) == id {
                    if let Err(error) = result {
                        log::error!(target:"session","{operation} generation {id} failed: {error}");
                        state.status = error.clone();
                        state.error = Some(error);
                        state.workflow_state = WorkflowPhase::Idle;
                    } else if operation.starts_with("initialize")
                        && state.engine_ready
                        && state.capture_ready
                    {
                        state.workflow_state = WorkflowPhase::Ready;
                    } else {
                        state.workflow_state = WorkflowPhase::Idle;
                    }
                } else {
                    state.status = "Stopped".into();
                    state.workflow_state = WorkflowPhase::Idle;
                }
                state.busy = false;
                log::info!(target:"session","{operation} generation {id} ended after {:?}: {}",started.elapsed(),state.status);
                state.auto_mode = false;
                if state.input_in_flight {
                    state.history_valid = false;
                    state.input_in_flight = false;
                }
                state.operation = None;
            }) {
            Ok(worker) => {
                *slot = Some(worker);
                Ok(())
            }
            Err(error) => {
                let mut state = lock(&self.state);
                state.busy = false;
                state.auto_mode = false;
                state.operation = None;
                Err(error.to_string())
            }
        }
    }
    pub fn initialize_engine(self: &Arc<Self>, args: &Value) -> Result<(), String> {
        self.initialize(args, false)
    }
    pub fn initialize(self: &Arc<Self>, args: &Value, with_capture: bool) -> Result<(), String> {
        let path = args
            .get("engine_path")
            .map(|v| v.as_str().map(PathBuf::from).ok_or("Expected engine path"))
            .transpose()?;
        let config = args
            .get("config_path")
            .map(|v| v.as_str().map(PathBuf::from).ok_or("Expected config path"))
            .transpose()?;
        let fallback = args
            .get("fallback_engine_path")
            .map(|v| {
                v.as_str()
                    .map(PathBuf::from)
                    .ok_or("Expected fallback engine path")
            })
            .transpose()?;
        let working_directory = args
            .get("engine_working_directory")
            .map(|v| {
                v.as_str()
                    .map(PathBuf::from)
                    .ok_or("Expected engine working directory")
            })
            .transpose()?;
        if working_directory.as_ref().is_some_and(|p| !p.is_absolute()) {
            return Err("Engine working directory must be absolute".into());
        }
        let args = args.clone();
        self.launch(
            if with_capture {
                "initialize"
            } else {
                "initialize_engine"
            },
            move |session, id| {
                let config = config
                    .map(Ok)
                    .unwrap_or_else(resources::default_config_path)
                    .map_err(|e| e.to_string())?;
                let options = resources::load_options(&config).map_err(|e| e.to_string())?;
                let path = match path {
                    Some(path) => path,
                    None => crate::installer::ensure_stockfish(&session.cancelled, |progress| {
                        let mut state = lock(&session.state);
                        if session.generation.load(Ordering::Acquire) == id {
                            state.status = progress["stage"]
                                .as_str()
                                .unwrap_or("Preparing engine")
                                .into();
                            state.download = Some(progress);
                        }
                    })?,
                };
                if session.cancelled.load(Ordering::Acquire) {
                    return Err("Engine setup cancelled".into());
                }
                {
                    let mut state = lock(&session.state);
                    if session.generation.load(Ordering::Acquire) != id {
                        return Ok(());
                    }
                    state.status = "Initializing Stockfish...".into();
                    state.engine_ready = false;
                }
                let old = lock(&session.engine).take();
                drop(old);
                let start = |path: &std::path::Path| -> Result<EngineService, String> {
                    let mut command=Command::new(path);
                    if let Some(directory)=&working_directory { command.current_dir(directory); }
                    let mut engine=EngineService::new(command,options.clone(),Timeouts::default()).map_err(|e|e.to_string())?;
                    engine.initialize(&session.cancelled).map_err(|e|e.to_string())?;
                    Ok(engine)
                };
                let engine=match start(&path) {
                    Ok(engine)=>engine,
                    Err(error)=> {
                        if session.cancelled.load(Ordering::Acquire) { return Err("Engine setup cancelled".into()); }
                        match fallback.filter(|p|p!=&path) {
                            Some(fallback)=> {
                                log::warn!(target:"setup","Optimized engine startup failed: {error}; trying {}",fallback.display());
                                start(&fallback).map_err(|e|format!("Engine startup failed: {error}; baseline fallback: {e}"))?
                            },
                            None=>return Err(error),
                        }
                    }
                };
                {
                    let mut state = lock(&session.state);
                    if session.generation.load(Ordering::Acquire) != id {
                        return Ok(());
                    }
                    *lock(&session.engine) = Some(engine);
                    state.engine_ready = true;
                    state.status = "Stockfish ready".into();
                    state.download = None;
                }
                if with_capture {
                    session.load_capture(id, &args)?;
                }
                Ok(())
            },
        )
    }
    fn load_capture(&self, id: u64, args: &Value) -> Result<(), String> {
        {
            let mut state = lock(&self.state);
            if self.generation.load(Ordering::Acquire) != id {
                return Ok(());
            }
            state.capture_ready = false;
            state.status = "Initializing board detection...".into();
        }
        *lock(&self.vision) = None;
        let path = |key| -> Result<Option<&str>, String> {
            args.get(key)
                .map(|v| v.as_str().ok_or_else(|| format!("Expected {key} string")))
                .transpose()
        };
        let (model, runtime) = resources::vision_paths(path("model_path")?, path("runtime_path")?)
            .map_err(|e| e.to_string())?;
        let reader = BoardReader::new(OnnxPredictor::load(&model, &runtime)?);
        #[cfg(any(
            windows,
            target_os = "linux",
            target_os = "macos",
            target_os = "android"
        ))]
        {
            use crate::desktop::Capture;
            let (mut capture, _input) = crate::desktop::open()?;
            capture.capture()?;
        }
        if !crate::desktop::SUPPORTED {
            return Err("Native capture/input for this platform is not connected yet".into());
        }
        let mut state = lock(&self.state);
        if self.generation.load(Ordering::Acquire) != id {
            return Ok(());
        }
        *lock(&self.vision) = Some(reader);
        state.capture_ready = true;
        state.status = "Ready to play".into();
        Ok(())
    }
    pub fn initialize_capture(self: &Arc<Self>, args: &Value) -> Result<(), String> {
        let args = args.clone();
        self.launch("initialize_capture", move |session, id| {
            session.load_capture(id, &args)
        })
    }
    /// Load the Maia-2 model if it is present and verified; otherwise report that the app
    /// must download it to `human.path` (as `.part`) and call this again.
    pub fn initialize_human(self: &Arc<Self>, args: &Value) -> Result<(), String> {
        let text = |key: &str| -> Result<Option<String>, String> {
            args.get(key)
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| format!("Expected {key} string"))
                })
                .transpose()
        };
        let model_path = text("model_path")?;
        let runtime_path = text("runtime_path")?;
        let folder = if cfg!(target_os = "android") {
            Some(
                PathBuf::from(
                    model_path
                        .as_deref()
                        .ok_or("Android needs its model folder")?,
                )
                .parent()
                .ok_or("Android model folder is missing")?
                .to_path_buf(),
            )
        } else {
            None
        };
        let path = crate::maia::model_path(folder.as_deref())?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
        }
        lock(&self.state).human_path = Some(path.clone());
        self.launch("initialize_human", move |session, id| {
            {
                let mut state = lock(&session.state);
                state.status = "Checking Maia model...".into();
                state.human_missing = false;
            }
            let present = crate::maia::install_downloaded(&path)?;
            if !present {
                let mut state = lock(&session.state);
                if session.generation.load(Ordering::Acquire) == id {
                    state.human_missing = true;
                    state.human_ready = false;
                    state.status = "Maia needs a one-time download".into();
                }
                return Ok(());
            }
            // Maia needs only ONNX Runtime, not the board-detection model; reuse the one
            // board detection already loaded.
            let runtime = match runtime_path
                .map(PathBuf::from)
                .or_else(crate::vision::onnx_runtime_in_use)
            {
                Some(path) => path,
                None => resources::onnx_runtime_path(None)
                    .map_err(|e| format!("ONNX Runtime for Maia: {e}"))?,
            };
            let model = crate::maia::MaiaModel::load(&path, &runtime)?;
            let mut state = lock(&session.state);
            if session.generation.load(Ordering::Acquire) != id {
                return Ok(());
            }
            *lock(&session.maia) = Some(model);
            state.human_ready = true;
            state.human_missing = false;
            state.status = "Maia ready".into();
            Ok(())
        })
    }
    pub fn play(self: &Arc<Self>, args: &Value) -> Result<(), String> {
        let target = args
            .get("return_target")
            .map(crate::desktop::return_target::ReturnTarget::parse)
            .transpose()?;
        if cfg!(target_os = "android") && target.is_some() {
            return Err("Android has no desktop pointer".into());
        }
        self.run_moves(false, target)
    }
    pub fn start_auto(self: &Arc<Self>) -> Result<(), String> {
        self.run_moves(true, None)
    }
    #[cfg(any(
        windows,
        target_os = "linux",
        target_os = "macos",
        target_os = "android"
    ))]
    fn progress(&self, id: u64, target_depth: u32, progress: Progress) -> Result<(), String> {
        let mut state = lock(&self.state);
        if self.generation.load(Ordering::Acquire) != id {
            return Ok(());
        }
        match progress {
            Progress::Phase(phase) => {
                state.workflow_state = phase;
            }
            Progress::Status(status) => {
                log::debug!(target:"session", "Generation {id}: {status}");
                state.status = status.into();
            }
            Progress::Dispatching => {
                state.workflow_state = WorkflowPhase::ExecutingMove;
                state.input_in_flight = true;
                state.status = "Playing move...".into();
            }
            Progress::Analysis(depth, score) => {
                state.workflow_state = WorkflowPhase::Analyzing;
                // In Maia mode the depth belongs to Stockfish's quick check, not the choice.
                state.status = if state.human {
                    "Maia is choosing a move...".into()
                } else {
                    format!("Processing... Depth {depth}/{target_depth}")
                };
                state.analysis = Some(Analysis {
                    best_move: None,
                    updated_fen: None,
                    depth,
                    score,
                    stopped: false,
                });
            }
            Progress::Candidate(analysis) => state.analysis = Some(analysis),
            Progress::Observed(position) => confirm(&mut state, position)?,
            Progress::Played(outcome) => played(&mut state, outcome)?,
            Progress::Terminal => {
                state.history_valid = false;
                let score = state.analysis.as_ref().and_then(|analysis| analysis.score);
                finish_game(&mut state, score);
            }
        }
        Ok(())
    }
    fn run_moves(
        self: &Arc<Self>,
        automatic: bool,
        return_target: Option<crate::desktop::return_target::ReturnTarget>,
    ) -> Result<(), String> {
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "macos",
            target_os = "android"
        )))]
        {
            let _ = (automatic, return_target);
            Err("Native capture/input for this platform is not connected yet".into())
        }
        #[cfg(any(
            windows,
            target_os = "linux",
            target_os = "macos",
            target_os = "android"
        ))]
        {
            {
                let state = lock(&self.state);
                if !state.engine_ready || !state.capture_ready {
                    return Err("Initialize the engine and board capture first".into());
                }
                if state.game_result.is_some() && !(automatic && state.auto_color) {
                    return Err("This game is over. Choose New game to play again".into());
                }
                if state.game.color_indicator.is_none() && !state.auto_color {
                    return Err("Choose your color first".into());
                }
                if state.human && !state.human_ready {
                    return Err(
                        "Maia isn't set up yet. Switch to Maia again to finish setup".into(),
                    );
                }
            }
            self.launch(
                if automatic { "auto" } else { "play" },
                move |session, id| {
                    let _owner =
                        match DESKTOP_INPUT_OWNER.try_lock() {
                            Ok(owner) => owner,
                            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
                            Err(std::sync::TryLockError::WouldBlock) => return Err(
                                "Another session is controlling the desktop; wait for it to finish"
                                    .into(),
                            ),
                        };
                    use crate::controller::{self, Automation, Perception};
                    let (mut settings, color, auto_color, position, human, rating) = {
                        let state = lock(&session.state);
                        if session.generation.load(Ordering::Acquire) != id {
                            return Ok(());
                        }
                        (
                            state.settings.clone(),
                            state.game.color_indicator,
                            state.auto_color,
                            known_position(&state),
                            state.human,
                            state.rating,
                        )
                    };
                    if cfg!(target_os = "android") {
                        settings.move_mode = MoveMode::Click;
                    }
                    let mut vision = lock(&session.vision);
                    let (capture, mut input) = crate::desktop::open()?;
                    let mut source = Perception {
                        capture,
                        reader: vision.as_mut().ok_or("Board detector is unavailable")?,
                    };
                    // On Android and Windows, keep trying to detect the board/color if a transient
                    // frame glitch occurs or no board is visible yet; only stop on STOP, rotated
                    // board, or genuine capture loss.
                    let (color, position) = match (color, auto_color) {
                        (Some(color), false) => (color, position),
                        (None, false) => return Err("Choose your color first".into()),
                        (current, true) => {
                            if (cfg!(target_os = "android") || cfg!(target_os = "windows"))
                                && automatic
                            {
                                loop {
                                    if session.cancelled.load(Ordering::Acquire)
                                        || session.generation.load(Ordering::Acquire) != id
                                    {
                                        return Ok(());
                                    }
                                    match session.find_color(id, &mut source, current) {
                                        Ok(Some(found)) if Some(found) == current => {
                                            break (found, position);
                                        }
                                        Ok(Some(found)) => break (found, None),
                                        Ok(None) => return Ok(()),
                                        Err(err) if err.contains("rotated") || err.contains("game is over") => {
                                            return Err(err);
                                        }
                                        Err(err) => {
                                            log::warn!(
                                                target: "game",
                                                "Initial color/board detection retrying: {err}"
                                            );
                                            let _ = session.progress(
                                                id,
                                                settings.depth,
                                                Progress::Phase(
                                                    crate::controller::WorkflowPhase::DetectingBoard,
                                                ),
                                            );
                                            let _ = session.progress(
                                                id,
                                                settings.depth,
                                                Progress::Status(if cfg!(target_os = "windows") {
                                                    "Waiting for visible chessboard..."
                                                } else {
                                                    "Re-syncing board..."
                                                }),
                                            );
                                            if input
                                                .wait(
                                                    std::time::Duration::from_millis(500),
                                                    &session.cancelled,
                                                )
                                                .is_err()
                                            {
                                                return Ok(());
                                            }
                                        }
                                    }
                                }
                            } else {
                                match session.find_color(id, &mut source, current)? {
                                    Some(found) if Some(found) == current => (found, position),
                                    Some(found) => (found, None),
                                    None => return Ok(()),
                                }
                            }
                        }
                    };
                    let mut engine = lock(&session.engine);
                    let mut progress_error = None;
                    let check_depth = if cfg!(target_os = "android") { 10 } else { 12 };
                    let candidate_expected = std::cell::RefCell::new(None::<String>);
                    let dispatched_expected = std::cell::RefCell::new(None::<String>);
                    let mut progress = |event| {
                        match &event {
                            Progress::Candidate(analysis) => {
                                *candidate_expected.borrow_mut() = analysis.updated_fen.clone();
                            }
                            Progress::Dispatching => {
                                *dispatched_expected.borrow_mut() =
                                    candidate_expected.borrow_mut().take();
                            }
                            Progress::Played(_) => {
                                *candidate_expected.borrow_mut() = None;
                                *dispatched_expected.borrow_mut() = None;
                            }
                            _ => {}
                        }
                        let target = if human { check_depth } else { settings.depth };
                        if let Err(error) = session.progress(id, target, event) {
                            progress_error = Some(error);
                            session.cancel();
                        }
                    };
                    let engine = engine.as_mut().ok_or("Engine is unavailable")?;
                    let mut maia = lock(&session.maia);
                    // Maia's top choices go to the log for troubleshooting; the UI shows
                    // only the move that was played.
                    let mut report = |note: String| log::info!(target:"maia", "{note}");
                    let mut human_player;
                    let mut engine = if human {
                        human_player = crate::human::HumanPlayer {
                            engine,
                            model: maia.as_mut().ok_or("Maia model is unavailable")?,
                            rating,
                            check_depth,
                            random: crate::maia::Random::from_clock(),
                            report: &mut report,
                        };
                        crate::human::Player::Human(&mut human_player)
                    } else {
                        crate::human::Player::Stockfish(engine)
                    };
                    let engine = &mut engine;
                    let result = if cfg!(target_os = "windows") {
                        // Windows desktop is graphical-guide-only: never move the mouse or send
                        // touch/click input. Draw an anti-aliased arrow + highlights directly
                        // over the detected chessboard using the Win32 layered overlay.
                        let base_depth = adaptive_device_depth().max(settings.depth);
                        run_windows_guide(
                            session,
                            id,
                            &mut source,
                            &mut input,
                            engine,
                            color,
                            base_depth,
                            automatic,
                            &mut progress,
                        )
                    } else if automatic && cfg!(target_os = "android") {
                        // On Android:
                        // 1. Keep running until checkmate/stalemate, STOP, or capture loss.
                        // 2. Prevent premoves by tracking the dispatched expected FEN (opponent
                        //    to move!) and verifying two identical settled frames before ever
                        //    re-syncing an unknown board.
                        // 3. Prevent infinite ANALYZING <-> VALIDATING loops by reconciling
                        //    stale baselines after 2 consecutive mismatches and surfacing
                        //    overlay-blocking errors directly.
                        let base_depth = adaptive_device_depth();
                        let base_delay = adaptive_device_delay();
                        let mut active_settings = settings.clone();
                        active_settings.screenshot_delay = base_delay;
                        let mut current_pos = position;
                        let mut last_our_move_fen: Option<String> = None;
                        let mut consecutive_mismatch: u32 = 0;
                        let mut consecutive_no_board: u32 = 0;
                        let mut delay_backoff: u32 = 0;

                        // Wait for two identical frames before the very first move on START
                        // so we don't fire while an opponent piece is mid-animation.
                        if current_pos.is_none() {
                            if let Ok(first) =
                                controller::BoardSource::observe(&mut source, color, &session.cancelled)
                            {
                                let _ = input.wait(
                                    std::time::Duration::from_millis(450),
                                    &session.cancelled,
                                );
                                if let Ok(second) = controller::BoardSource::observe(
                                    &mut source,
                                    color,
                                    &session.cancelled,
                                ) {
                                    let p1 = first.board.fen.split_whitespace().next();
                                    let p2 = second.board.fen.split_whitespace().next();
                                    if p1 != p2 {
                                        let _ = input.wait(
                                            std::time::Duration::from_millis(650),
                                            &session.cancelled,
                                        );
                                    }
                                }
                            }
                        }

                        loop {
                            if session.cancelled.load(Ordering::Acquire)
                                || session.generation.load(Ordering::Acquire) != id
                            {
                                break Err(crate::controller::PlayError::Stopped);
                            }
                            if lock(&session.state).game_result.is_some() {
                                log::info!(target: "game", "Game result recorded; stopping auto-play automatically");
                                break Ok(None);
                            }
                            active_settings.depth = adaptive_depth_for_fen(
                                base_depth,
                                current_pos.as_ref().map(|p| p.fen.as_str()),
                            );
                            active_settings.screenshot_delay =
                                adaptive_delay_for_stability(base_delay, delay_backoff);
                            {
                                let mut state = lock(&session.state);
                                state.settings.depth = active_settings.depth;
                                state.settings.screenshot_delay = active_settings.screenshot_delay;
                            }
                            let attempt = controller::auto_play(
                                &mut source,
                                &mut input,
                                engine,
                                controller::AutoRequest {
                                    settings: &active_settings,
                                    color,
                                    position: current_pos.clone(),
                                },
                                &session.cancelled,
                                &mut progress,
                            );
                            let latest_known = known_position(&lock(&session.state));
                            match attempt {
                                Ok(()) => break Ok(None),
                                Err(crate::controller::PlayError::Stopped) => {
                                    break Err(crate::controller::PlayError::Stopped);
                                }
                                Err(crate::controller::PlayError::OpponentToMove) => {
                                    consecutive_mismatch = 0;
                                    consecutive_no_board = 0;
                                    delay_backoff = delay_backoff.saturating_sub(1);
                                    current_pos = latest_known.or(current_pos);
                                    progress(Progress::Phase(
                                        crate::controller::WorkflowPhase::WaitingForOpponent,
                                    ));
                                    progress(Progress::Status("Waiting for opponent..."));
                                    if input
                                        .wait(
                                            std::time::Duration::from_millis(500),
                                            &session.cancelled,
                                        )
                                        .is_err()
                                    {
                                        break Err(crate::controller::PlayError::Stopped);
                                    }
                                }
                                Err(error) => {
                                    if session.cancelled.load(Ordering::Acquire)
                                        || session.generation.load(Ordering::Acquire) != id
                                    {
                                        break Err(crate::controller::PlayError::Stopped);
                                    }
                                    if !lock(&session.state).capture_ready {
                                        break Err(error);
                                    }
                                    if lock(&session.state).game_result.is_some() {
                                        break Ok(None);
                                    }
                                    // Stop automatically if no valid board is visible for a
                                    // sustained period (e.g., resignation/timeout/game-over popup
                                    // covering the board or user exited the match).
                                    if matches!(error, crate::controller::PlayError::Detection(_)) {
                                        consecutive_no_board += 1;
                                        if consecutive_no_board >= 8 {
                                            log::info!(
                                                target: "game",
                                                "No board detected across 8 consecutive checks; stopping automatically (game over or board closed)"
                                            );
                                            let mut state = lock(&session.state);
                                            state.history_valid = false;
                                            finish_game(&mut state, None);
                                            state.status = "Game over — stopped automatically".into();
                                            break Ok(None);
                                        }
                                    } else {
                                        consecutive_no_board = 0;
                                    }
                                    let msg = error.to_string();
                                    // Surface overlay-covering errors immediately instead of
                                    // looping silently forever.
                                    if msg.contains("Move floating controls") {
                                        break Err(error);
                                    }
                                    let retryable = match &error {
                                        crate::controller::PlayError::Detection(_)
                                        | crate::controller::PlayError::GeometryChanged
                                        | crate::controller::PlayError::PositionChanged
                                        | crate::controller::PlayError::StaleCapture
                                        | crate::controller::PlayError::VerificationFailed
                                        | crate::controller::PlayError::HistoryMismatch
                                        | crate::controller::PlayError::Input(_) => true,
                                        crate::controller::PlayError::Engine(e) => {
                                            e.contains("Unsupported position")
                                                || e.contains("King can be captured")
                                                || e.contains("Invalid FEN")
                                                || e.contains("Expected one king")
                                                || e.contains("Best move and updated position disagree")
                                        }
                                        _ => false,
                                    };
                                    if !retryable {
                                        break Err(error);
                                    }

                                    // If a move was dispatched and verification failed/timed out,
                                    // check whether our move (or move + opponent reply) actually
                                    // landed BEFORE ever retrying — prevents BOTH premoves AND
                                    // stuck loops!
                                    let pending = dispatched_expected.borrow_mut().take();
                                    if let Some(expected_fen) = pending {
                                        last_our_move_fen = Some(expected_fen.clone());
                                        let _ = input.wait(
                                            std::time::Duration::from_millis(1000),
                                            &session.cancelled,
                                        );
                                        if let Ok(live) = controller::BoardSource::observe(
                                            &mut source,
                                            color,
                                            &session.cancelled,
                                        ) {
                                            let exp_p = expected_fen.split_whitespace().next();
                                            let live_p = live.board.fen.split_whitespace().next();
                                            if exp_p == live_p {
                                                // Our move landed! Switch straight to waiting for opponent.
                                                log::info!(
                                                    target: "session",
                                                    "Post-dispatch check confirmed our move landed; waiting for opponent"
                                                );
                                                let confirmed = KnownPosition {
                                                    fen: expected_fen,
                                                    geometry: live.board.geometry,
                                                    source: live.source,
                                                };
                                                let _ = confirm(&mut lock(&session.state), confirmed.clone());
                                                current_pos = Some(confirmed);
                                                consecutive_mismatch = 0;
                                                continue;
                                            }
                                            if let Ok(Some(after_reply)) =
                                                controller::Analyzer::reconcile_reply(
                                                    engine,
                                                    &expected_fen,
                                                    &live.board.fen,
                                                    &session.cancelled,
                                                )
                                            {
                                                log::info!(
                                                    target: "session",
                                                    "Post-dispatch check saw our move + legal opponent reply; continuing"
                                                );
                                                last_our_move_fen = None;
                                                let confirmed = KnownPosition {
                                                    fen: after_reply,
                                                    geometry: live.board.geometry,
                                                    source: live.source,
                                                };
                                                let _ = confirm(&mut lock(&session.state), confirmed.clone());
                                                current_pos = Some(confirmed);
                                                consecutive_mismatch = 0;
                                                continue;
                                            }
                                        }
                                    }

                                    let is_mismatch = matches!(
                                        error,
                                        crate::controller::PlayError::PositionChanged
                                            | crate::controller::PlayError::HistoryMismatch
                                    );
                                    if is_mismatch {
                                        consecutive_mismatch += 1;
                                        delay_backoff = delay_backoff.saturating_add(1).min(4);
                                    } else if matches!(
                                        error,
                                        crate::controller::PlayError::VerificationFailed
                                            | crate::controller::PlayError::StaleCapture
                                    ) {
                                        consecutive_mismatch = 0;
                                        delay_backoff = delay_backoff.saturating_add(1).min(4);
                                    } else {
                                        consecutive_mismatch = 0;
                                    }

                                    // Break stale-position ANALYZING <-> VALIDATING loops:
                                    // after 2 consecutive mismatches, reconcile with the settled
                                    // live board instead of spinning forever on an outdated FEN.
                                    if consecutive_mismatch >= 2 {
                                        consecutive_mismatch = 0;
                                        progress(Progress::Phase(
                                            crate::controller::WorkflowPhase::DetectingBoard,
                                        ));
                                        progress(Progress::Status("Re-syncing board..."));
                                        if input
                                            .wait(
                                                std::time::Duration::from_millis(800),
                                                &session.cancelled,
                                            )
                                            .is_err()
                                        {
                                            break Err(crate::controller::PlayError::Stopped);
                                        }
                                        if let (Ok(live1), Ok(())) = (
                                            controller::BoardSource::observe(
                                                &mut source,
                                                color,
                                                &session.cancelled,
                                            ),
                                            input
                                                .wait(
                                                    std::time::Duration::from_millis(700),
                                                    &session.cancelled,
                                                )
                                                .map_err(|_| ()),
                                        ) {
                                            if let Ok(live2) = controller::BoardSource::observe(
                                                &mut source,
                                                color,
                                                &session.cancelled,
                                            ) {
                                                let p1 = live1.board.fen.split_whitespace().next();
                                                let p2 = live2.board.fen.split_whitespace().next();
                                                if p1 == p2 {
                                                    // Guard against premoving if live board still
                                                    // matches our own last-dispatched move!
                                                    if let Some(ref ours) = last_our_move_fen {
                                                        if ours.split_whitespace().next() == p2 {
                                                            let confirmed = KnownPosition {
                                                                fen: ours.clone(),
                                                                geometry: live2.board.geometry,
                                                                source: live2.source,
                                                            };
                                                            let _ = confirm(
                                                                &mut lock(&session.state),
                                                                confirmed.clone(),
                                                            );
                                                            current_pos = Some(confirmed);
                                                            continue;
                                                        }
                                                    }
                                                    // Try reconciling as 1 legal opponent reply first.
                                                    if let Some(ref prev) = current_pos {
                                                        if let Ok(Some(replied)) =
                                                            controller::Analyzer::reconcile_reply(
                                                                engine,
                                                                &prev.fen,
                                                                &live2.board.fen,
                                                                &session.cancelled,
                                                            )
                                                        {
                                                            last_our_move_fen = None;
                                                            let confirmed = KnownPosition {
                                                                fen: replied,
                                                                geometry: live2.board.geometry,
                                                                source: live2.source,
                                                            };
                                                            let _ = confirm(
                                                                &mut lock(&session.state),
                                                                confirmed.clone(),
                                                            );
                                                            current_pos = Some(confirmed);
                                                            continue;
                                                        }
                                                    }
                                                    log::info!(
                                                        target: "session",
                                                        "Settled live board differs from stale baseline; re-syncing fresh"
                                                    );
                                                    current_pos = None;
                                                    continue;
                                                }
                                            }
                                        }
                                        continue;
                                    }

                                    let settle_ms = match error {
                                        crate::controller::PlayError::VerificationFailed
                                        | crate::controller::PlayError::Input(
                                            crate::desktop::input::InputError::Uncertain(_),
                                        ) => 1200,
                                        crate::controller::PlayError::GeometryChanged => 600,
                                        _ => 400,
                                    };
                                    current_pos = if matches!(
                                        error,
                                        crate::controller::PlayError::GeometryChanged
                                    ) {
                                        None
                                    } else {
                                        latest_known.or(current_pos)
                                    };
                                    log::warn!(
                                        target: "session",
                                        "Transient mid-match issue ({msg}); re-syncing in {settle_ms}ms"
                                    );
                                    progress(Progress::Phase(
                                        crate::controller::WorkflowPhase::DetectingBoard,
                                    ));
                                    progress(Progress::Status("Re-syncing board..."));
                                    if input
                                        .wait(
                                            std::time::Duration::from_millis(settle_ms),
                                            &session.cancelled,
                                        )
                                        .is_err()
                                    {
                                        break Err(crate::controller::PlayError::Stopped);
                                    }
                                }
                            }
                        }
                    } else if automatic {
                        controller::auto_play(
                            &mut source,
                            &mut input,
                            engine,
                            controller::AutoRequest {
                                settings: &settings,
                                color,
                                position,
                            },
                            &session.cancelled,
                            &mut progress,
                        )
                        .map(|_| None)
                    } else {
                        controller::play_position(
                            &mut source,
                            &mut input,
                            engine,
                            controller::PlayRequest {
                                settings: &settings,
                                color,
                                known_position: position.as_ref(),
                            },
                            &session.cancelled,
                            &mut progress,
                        )
                        .map(Some)
                    };
                    if !cfg!(target_os = "windows") {
                        if let (Ok(Some(outcome)),Some(target))=(&result,return_target) {
                            if outcome.confirmed_fen.is_some() && !session.cancelled.load(Ordering::Acquire) {
                                if let Err(error)=input.return_pointer(target,&session.cancelled) {
                                    log::warn!(target:"input","Move verified; pointer return skipped: {error}");
                                }
                            }
                        }
                    }
                    let mut state = lock(&session.state);
                    if session.generation.load(Ordering::Acquire) != id {
                        return Ok(());
                    }
                    if let Some(error) = progress_error {
                        return Err(error);
                    }
                    match result {
                        Ok(Some(outcome)) => played(&mut state, outcome),
                        Ok(None) => Ok(()),
                        // Not a failure: tell the user and keep the game history.
                        Err(error @ crate::controller::PlayError::OpponentToMove) => {
                            state.status = error.to_string();
                            Ok(())
                        }
                        Err(error) => {
                            move_failed(&mut state, &error);
                            Err(error.to_string())
                        }
                    }
                },
            )
        }
    }
    #[cfg(any(
        windows,
        target_os = "linux",
        target_os = "macos",
        target_os = "android"
    ))]
    /// Reads the board once and takes the side at the bottom as the player's color.
    /// `None` when this run was replaced meanwhile.
    /// An unclear board keeps a color already found; with none yet, it asks.
    fn find_color(
        &self,
        id: u64,
        source: &mut impl crate::controller::BoardSource,
        current: Option<Color>,
    ) -> Result<Option<Color>, String> {
        {
            let mut state = lock(&self.state);
            if self.generation.load(Ordering::Acquire) != id {
                return Ok(None);
            }
            state.workflow_state = WorkflowPhase::DetectingColor;
        }
        let raw = source.raw(&self.cancelled)?;
        if let Some((board_conf, avg_piece_conf)) =
            chesspilot_core::detection::board_confidence(&raw.boxes)
        {
            if board_conf < f64::from(chesspilot_core::config::BOARD_DETECTION_CONFIDENCE)
                || avg_piece_conf < chesspilot_core::detection::MIN_AVERAGE_PIECE_CONFIDENCE
            {
                log::warn!(
                    target: "vision",
                    "Low detection confidence (board={board_conf:.2}, avg_piece={avg_piece_conf:.2})"
                );
                if current.is_none() {
                    return Err(
                        "Board detection confidence is too low. Ensure the entire board is clearly visible."
                            .into(),
                    );
                }
            }
        }
        let orientation = chesspilot_core::detection::detect_board_orientation(&raw.boxes)?;
        let color = match (orientation, current) {
            (chesspilot_core::detection::BoardOrientation::WhiteBottom, _) => Color::White,
            (chesspilot_core::detection::BoardOrientation::BlackBottom, _) => Color::Black,
            (chesspilot_core::detection::BoardOrientation::Rotated, _) => {
                return Err(
                    "Board appears rotated sideways (90°/270°). Rotate the board upright and tap START again."
                        .into(),
                )
            }
            (chesspilot_core::detection::BoardOrientation::Unknown, Some(current)) => current,
            (chesspilot_core::detection::BoardOrientation::Unknown, None) => {
                return Err(
                    "Couldn't detect your color from the board. Make sure pieces are visible and tap START again."
                        .into(),
                )
            }
        };
        let mut state = lock(&self.state);
        if self.generation.load(Ordering::Acquire) != id {
            return Ok(None);
        }
        let detected_board = chesspilot_core::detection::get_fen_from_position(color, &raw.boxes)
            .ok()
            .flatten();
        let detected_start = detected_board
            .as_ref()
            .is_some_and(|b| chesspilot_core::detection::is_starting_position(&b.fen));
        let detected_placement = detected_board
            .as_ref()
            .and_then(|b| b.fen.split_whitespace().next());
        let last_placement = state.game.last_fen.split_whitespace().next();
        let board_changed = detected_placement.is_some()
            && last_placement.is_some()
            && detected_placement != last_placement;
        let previous_progressed = !state.game.last_fen.is_empty()
            && !chesspilot_core::detection::is_starting_position(&state.game.last_fen);
        let flipped = current.is_some() && Some(color) != current;
        if state.game_result.is_some() && !detected_start && !flipped && !board_changed {
            return Err(
                "This game is over. Start a new game on your board, then tap START.".into(),
            );
        }
        let new_game = flipped
            || (detected_start && previous_progressed)
            || (state.game_result.is_some() && (detected_start || board_changed));
        if new_game {
            log::info!(target:"game", "New game detected (color={}); resetting game state", color.fen());
            state.game_result = None;
            state.game.last_fen.clear();
            state.game.last_fen_by_color = [None, None];
            state.game.geometry = None;
            state.history_valid = false;
            state.confirmed_source = None;
            state.analysis = None;
            state.settings.kingside = true;
            state.settings.queenside = true;
        } else if Some(color) == current {
            return Ok(Some(color));
        }
        state.game.color_indicator = Some(color);
        sync_castling(&mut state);
        state.status = format!(
            "Playing as {} (AUTO)",
            if color == Color::White {
                "White"
            } else {
                "Black"
            }
        );
        log::info!(target:"game", "Detected color {} from the board", color.fen());
        Ok(Some(color))
    }
    pub fn analyze(self: &Arc<Self>, fen: String) -> Result<(), String> {
        if !lock(&self.state).engine_ready {
            return Err("Initialize Stockfish first".into());
        }
        self.launch("analyze", move |session, id| {
            let depth = lock(&session.state).settings.depth;
            let result = lock(&session.engine)
                .as_mut()
                .ok_or("Engine is unavailable")?
                .get_best_move(depth, &fen, &session.cancelled, |depth, score_value| {
                    let mut state = lock(&session.state);
                    if session.generation.load(Ordering::Acquire) == id {
                        state.status = format!("Processing... Depth {depth}");
                        state.analysis = Some(Analysis {
                            best_move: None,
                            updated_fen: None,
                            score: score_value,
                            depth,
                            stopped: false,
                        });
                    }
                });
            match result {
                Ok(analysis) => {
                    let mut state = lock(&session.state);
                    if session.generation.load(Ordering::Acquire) != id {
                        return Ok(());
                    }
                    if let Some(mv) = &analysis.best_move {
                        state.status = format!("Best move found: {mv}");
                    } else {
                        finish_game(&mut state, analysis.score);
                    }
                    state.analysis = Some(analysis);
                    Ok(())
                }
                Err(error) => Err(error.to_string()),
            }
        })
    }
    pub fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.stop();
        crate::guide_overlay::shutdown();
        if let Some(worker) = lock(&self.worker).take() {
            let _ = worker.join();
        }
        *lock(&self.engine) = None;
        *lock(&self.vision) = None;
        *lock(&self.maia) = None;
        let mut state = lock(&self.state);
        state.engine_ready = false;
        state.capture_ready = false;
        state.workflow_state = WorkflowPhase::Idle;
    }
}

#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "macos",
    target_os = "android"
))]
#[cfg_attr(not(windows), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn run_windows_guide(
    session: &Arc<Session>,
    id: u64,
    source: &mut impl crate::controller::BoardSource,
    input: &mut impl crate::controller::Automation,
    engine: &mut impl crate::controller::History,
    color: Color,
    base_depth: u32,
    automatic: bool,
    progress: &mut impl FnMut(Progress),
) -> Result<Option<crate::controller::MoveOutcome>, crate::controller::PlayError> {
    use crate::controller::{Analyzer, Automation, BoardSource, History, PlayError, WorkflowPhase};
    const START_PLACEMENT: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR";
    let mut color = color;
    let mut saw_non_start = false;
    let mut last_guided_placement: Option<String> = None;
    let mut last_geometry = None;

    loop {
        if session.cancelled.load(Ordering::Acquire)
            || session.generation.load(Ordering::Acquire) != id
        {
            crate::guide_overlay::hide();
            return Err(PlayError::Stopped);
        }

        progress(Progress::Phase(WorkflowPhase::DetectingBoard));
        progress(Progress::Status(if automatic {
            "Scanning board for guide..."
        } else {
            "Analyzing board..."
        }));

        let observed = match source.observe(color, &session.cancelled) {
            Ok(obs) => obs,
            Err(err) => {
                crate::guide_overlay::hide();
                if !automatic {
                    return Err(PlayError::Detection(err));
                }
                progress(Progress::Status("Waiting for visible chessboard..."));
                if input
                    .wait(std::time::Duration::from_millis(600), &session.cancelled)
                    .is_err()
                {
                    return Err(PlayError::Stopped);
                }
                continue;
            }
        };

        let placement = observed
            .board
            .fen
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string();

        // Automatically re-detect board orientation when a new game starts after play progressed.
        if placement == START_PLACEMENT {
            if automatic && saw_non_start {
                if let Ok(Some(detected)) = session.find_color(id, source, Some(color)) {
                    if detected != color {
                        log::info!(
                            target: "game",
                            "New game detected with flipped side; switching guide to {}",
                            detected.fen()
                        );
                        color = detected;
                        last_guided_placement = None;
                        last_geometry = None;
                        saw_non_start = false;
                        continue;
                    }
                }
                saw_non_start = false;
            }
        } else {
            saw_non_start = true;
        }

        // If the board hasn't changed since we last drew the arrow (or moved slightly),
        // keep the overlay anchored without hammering Stockfish in a tight loop.
        if automatic && last_guided_placement.as_deref() == Some(placement.as_str()) {
            if last_geometry != Some(observed.board.geometry) {
                let maybe_best = lock(&session.state)
                    .analysis
                    .as_ref()
                    .and_then(|a| a.best_move.clone());
                if let Some(best) = maybe_best {
                    crate::guide_overlay::show(observed.board.geometry, color, &best);
                }
                last_geometry = Some(observed.board.geometry);
            }
            if input
                .wait(std::time::Duration::from_millis(500), &session.cancelled)
                .is_err()
            {
                crate::guide_overlay::hide();
                return Err(PlayError::Stopped);
            }
            continue;
        }

        let fen = observed.board.fen.clone();
        // Check whether the side to move has any legal moves (checkmate / stalemate).
        if !engine
            .has_legal_moves(&fen, &session.cancelled)
            .map_err(PlayError::Engine)?
        {
            crate::guide_overlay::hide();
            let mut state = lock(&session.state);
            finish_game(&mut state, None);
            return Ok(None);
        }

        let turn = fen.split_whitespace().nth(1);
        if turn != Some(color.fen()) {
            crate::guide_overlay::hide();
            last_guided_placement = None;
            last_geometry = None;
            if !automatic {
                return Err(PlayError::OpponentToMove);
            }
            progress(Progress::Phase(WorkflowPhase::WaitingForOpponent));
            progress(Progress::Status("Waiting for opponent..."));
            if input
                .wait(std::time::Duration::from_millis(500), &session.cancelled)
                .is_err()
            {
                crate::guide_overlay::hide();
                return Err(PlayError::Stopped);
            }
            continue;
        }

        let target_depth = adaptive_depth_for_fen(base_depth, Some(&fen));
        lock(&session.state).settings.depth = target_depth;
        progress(Progress::Phase(WorkflowPhase::Analyzing));
        progress(Progress::Status("Calculating best move..."));

        let analysis = {
            let mut on_depth = |d: u32, sc: Option<Score>| {
                progress(Progress::Analysis(d, sc));
            };
            engine
                .analyze(target_depth, &fen, &session.cancelled, &mut on_depth)
                .map_err(PlayError::Engine)?
        };

        if session.cancelled.load(Ordering::Acquire)
            || session.generation.load(Ordering::Acquire) != id
        {
            crate::guide_overlay::hide();
            return Err(PlayError::Stopped);
        }

        let Some(best_move) = analysis.best_move.clone() else {
            crate::guide_overlay::hide();
            let mut state = lock(&session.state);
            finish_game(&mut state, None);
            return Ok(None);
        };

        // Render the click-through arrow & square highlights over the chessboard.
        crate::guide_overlay::show(observed.board.geometry, color, &best_move);
        last_guided_placement = Some(placement);
        last_geometry = Some(observed.board.geometry);
        progress(Progress::Candidate(analysis.clone()));
        progress(Progress::Observed(crate::controller::KnownPosition {
            fen: fen.clone(),
            geometry: observed.board.geometry,
            source: observed.source,
        }));
        {
            let mut state = lock(&session.state);
            state.analysis = Some(analysis.clone());
            state.status = format!("Guide: {best_move} — play it on the board");
            state.workflow_state = WorkflowPhase::Ready;
        }

        if !automatic {
            return Ok(None);
        }

        if input
            .wait(std::time::Duration::from_millis(550), &session.cancelled)
            .is_err()
        {
            crate::guide_overlay::hide();
            return Err(PlayError::Stopped);
        }
    }
}

#[cfg(all(
    test,
    any(
        windows,
        target_os = "linux",
        target_os = "macos",
        target_os = "android"
    )
))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    #[test]
    fn castling_checkboxes_follow_confirmed_rights_for_both_colors() {
        for (color, rights, king, queen) in [
            ("w", "Qkq", false, true),
            ("w", "Kkq", true, false),
            ("w", "kq", false, false),
            ("w", "KQq", true, true),
            ("b", "KQq", false, true),
            ("b", "KQk", true, false),
            ("b", "KQ", false, false),
            ("b", "Qkq", true, true),
        ] {
            let session = Session::default();
            session
                .configure(&json!({"color":color,"kingside":true,"queenside":true}))
                .unwrap();
            let position = KnownPosition {
                // Returning to the original squares must not restore lost rights.
                fen: format!("r3k2r/8/8/8/8/8/8/R3K2R w {rights} - 0 1"),
                geometry: chesspilot_core::board::BoardGeometry::new(0., 0., 80.).unwrap(),
                source: CaptureBounds {
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 800,
                },
            };
            confirm(&mut lock(&session.state), position.clone()).unwrap();
            assert_eq!(session.snapshot()["kingside"], king, "{color} {rights}");
            assert_eq!(session.snapshot()["queenside"], queen, "{color} {rights}");
            session
                .configure(&json!({"kingside":true,"queenside":true}))
                .unwrap();
            assert_eq!(session.snapshot()["kingside"], king);
            assert_eq!(session.snapshot()["queenside"], queen);
            session
                .configure(&json!({"kingside":false,"queenside":false}))
                .unwrap();
            confirm(&mut lock(&session.state), position).unwrap();
            assert_eq!(session.snapshot()["kingside"], false);
            assert_eq!(session.snapshot()["queenside"], false);
            session.configure(&json!({"color":null})).unwrap();
            session
                .configure(&json!({"color":color,"kingside":true,"queenside":true}))
                .unwrap();
            assert_eq!(session.snapshot()["kingside"], true);
            assert_eq!(session.snapshot()["queenside"], true);
        }
    }
    #[test]
    fn game_results_preserve_readiness_and_only_reset_for_a_new_game() {
        for (score, confirmed, expected) in [
            (Some(Score::Mate(1)), true, Some("checkmate")),
            (Some(Score::Mate(-1)), true, None),
            (Some(Score::Mate(3)), true, None),
            (Some(Score::Mate(0)), false, Some("checkmate")),
            (Some(Score::Centipawns(0)), false, Some("stalemate")),
            (None, false, Some("game_over")),
            (None, false, Some("stalemate")),
        ] {
            let session = Arc::new(Session::default());
            session.configure(&json!({"color":"w"})).unwrap();
            {
                let mut state = lock(&session.state);
                state.engine_ready = true;
                state.capture_ready = true;
                if score.is_none() && expected == Some("stalemate") {
                    state.analysis = Some(Analysis {
                        best_move: Some("b6a6".into()),
                        updated_fen: None,
                        score: Some(Score::Centipawns(0)),
                        depth: 10,
                        stopped: false,
                    });
                }
                played(
                    &mut state,
                    MoveOutcome {
                        analysis: Analysis {
                            best_move: confirmed.then(|| "b6b7".into()),
                            updated_fen: None,
                            score,
                            depth: 10,
                            stopped: false,
                        },
                        confirmed_fen: confirmed.then(|| "k7/1Q6/2K5/8/8/8/8/8 b - - 1 1".into()),
                        geometry: chesspilot_core::board::BoardGeometry::new(0., 0., 80.).unwrap(),
                        source: CaptureBounds {
                            x: 0,
                            y: 0,
                            width: 800,
                            height: 800,
                        },
                    },
                )
                .unwrap();
            }
            assert_eq!(session.snapshot()["game_result"], json!(expected));
            assert_eq!(session.snapshot()["error"], Value::Null);
            if expected.is_some() {
                assert!(session.play(&json!({})).unwrap_err().contains("New game"));
                assert_eq!(session.snapshot()["busy"], false);
                assert_eq!(session.snapshot()["auto_available"], false);
                session
                    .progress(
                        session.generation.load(Ordering::Acquire),
                        10,
                        Progress::Terminal,
                    )
                    .unwrap();
                assert_eq!(session.snapshot()["game_result"], json!(expected));
                session.configure(&json!({"depth":16})).unwrap();
                assert_eq!(session.snapshot()["game_result"], json!(expected));
            }
            session.configure(&json!({"color":null})).unwrap();
            assert_eq!(session.snapshot()["game_result"], Value::Null);
            assert_eq!(session.snapshot()["confirmed_fen"], Value::Null);
            assert_eq!(session.snapshot()["engine_ready"], true);
            assert_eq!(session.snapshot()["capture_ready"], true);
        }
    }
    #[test]
    fn a_position_error_does_not_turn_a_ready_engine_into_a_setup_failure() {
        let mut state = State {
            engine_ready: true,
            capture_ready: true,
            ..State::default()
        };
        move_failed(
            &mut state,
            &crate::controller::PlayError::Engine(
                "Unsupported position. King can be captured".into(),
            ),
        );
        assert!(state.engine_ready);
        assert!(state.capture_ready);
        assert!(state.game_result.is_none());
    }
    #[test]
    fn a_rejected_baseline_is_discarded_so_the_next_play_can_resynchronize() {
        use crate::controller::PlayError;
        for error in [
            PlayError::PositionChanged,
            PlayError::HistoryMismatch,
            PlayError::GeometryChanged,
        ] {
            let mut state = State::default();
            let position = KnownPosition {
                fen: "4k3/8/8/8/4P3/8/8/4K3 b - e3 0 1".into(),
                geometry: chesspilot_core::board::BoardGeometry::new(0., 0., 80.).unwrap(),
                source: CaptureBounds {
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 800,
                },
            };
            confirm(&mut state, position.clone()).unwrap();
            assert!(known_position(&state).is_some());
            move_failed(&mut state, &error);
            assert!(known_position(&state).is_none(), "{error}");
            assert_eq!(state.game.last_fen, position.fen);
            confirm(&mut state, position).unwrap();
            assert!(known_position(&state).is_some());
        }
    }
    #[test]
    fn auto_is_available_before_the_first_manual_move_when_services_and_color_are_ready() {
        let session = Session::default();
        assert_eq!(session.snapshot()["auto_available"], false);
        {
            let mut state = lock(&session.state);
            state.engine_ready = true;
            state.capture_ready = true;
        }
        assert_eq!(session.snapshot()["auto_available"], false);
        session.configure(&json!({"color":"w"})).unwrap();
        assert_eq!(session.snapshot()["auto_available"], true);
        assert_eq!(session.snapshot()["confirmed_fen"], Value::Null);
        session.configure(&json!({"color":null})).unwrap();
        assert_eq!(session.snapshot()["auto_available"], false);
    }
    #[test]
    fn auto_color_waits_for_the_board_and_starts_over_on_new_game() {
        let session = Session::default();
        {
            let mut state = lock(&session.state);
            state.engine_ready = true;
            state.capture_ready = true;
        }
        session.configure(&json!({"color":"auto"})).unwrap();
        let snapshot = session.snapshot();
        assert_eq!(snapshot["auto_color"], true);
        assert_eq!(snapshot["color"], Value::Null);
        assert_eq!(snapshot["auto_available"], true);
        // A detected color is kept until New game, which asks the board again.
        lock(&session.state).game.color_indicator = Some(Color::Black);
        lock(&session.state).game.last_fen = "8/8/8/8/8/8/8/k6K b - - 0 1".into();
        session.configure(&json!({"color":"auto"})).unwrap();
        let snapshot = session.snapshot();
        assert_eq!(snapshot["color"], Value::Null);
        assert_eq!(snapshot["confirmed_fen"], Value::Null);
        assert_eq!(snapshot["auto_color"], true);
        session.configure(&json!({"color":"w"})).unwrap();
        assert_eq!(session.snapshot()["auto_color"], false);
        session.configure(&json!({"color":null})).unwrap();
        assert_eq!(session.snapshot()["auto_available"], false);
        assert!(session.configure(&json!({"color":"x"})).is_err());
    }
    #[test]
    fn capture_loss_stops_work_and_invalidates_auto_history() {
        let session = Session::default();
        {
            let mut s = lock(&session.state);
            s.engine_ready = true;
            s.capture_ready = true;
            s.auto_mode = true;
            s.history_valid = true;
            s.busy = true;
            s.input_in_flight = true;
        }
        session.capture_lost("Display rotated");
        let snapshot = session.snapshot();
        assert_eq!(snapshot["engine_ready"], true);
        assert_eq!(snapshot["capture_ready"], false);
        assert_eq!(snapshot["auto_mode"], false);
        assert_eq!(snapshot["auto_available"], false);
        assert_eq!(snapshot["error"], "Display rotated");
        assert!(!lock(&session.state).history_valid);
        assert!(session.cancelled.load(Ordering::Acquire));
    }
    #[test]
    fn stop_preserves_waiting_history_but_invalidates_uncertain_input_and_ignores_late_events() {
        for dispatched in [false, true] {
            let session = Session::default();
            let position = KnownPosition {
                fen: "4k3/8/8/8/4P3/8/8/4K3 b - e3 0 1".into(),
                geometry: chesspilot_core::board::BoardGeometry::new(0., 0., 80.).unwrap(),
                source: CaptureBounds {
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 800,
                },
            };
            {
                let mut state = lock(&session.state);
                state.engine_ready = true;
                state.capture_ready = true;
                state.game.color_indicator = Some(Color::White);
                confirm(&mut state, position.clone()).unwrap();
                state.auto_mode = true;
            }
            assert_eq!(session.snapshot()["auto_available"], true);
            if dispatched {
                session.progress(0, 15, Progress::Dispatching).unwrap();
            }
            session.stop();
            assert_eq!(session.snapshot()["auto_mode"], false);
            assert_eq!(session.snapshot()["auto_available"], true);
            assert_eq!(lock(&session.state).history_valid, !dispatched);
            session
                .progress(
                    0,
                    15,
                    Progress::Observed(KnownPosition {
                        fen: "4k3/8/8/8/4P3/8/8/4K3 w - - 0 2".into(),
                        ..position.clone()
                    }),
                )
                .unwrap();
            assert_eq!(session.snapshot()["confirmed_fen"], position.fen);
        }
    }
    #[test]
    fn workflow_state_tracks_phases_and_stop_resets_every_active_state_to_idle() {
        let session = Session::default();
        assert_eq!(session.snapshot()["workflow_state"], "IDLE");
        for phase in [
            WorkflowPhase::Initializing,
            WorkflowPhase::DetectingBoard,
            WorkflowPhase::DetectingColor,
            WorkflowPhase::Ready,
            WorkflowPhase::Analyzing,
            WorkflowPhase::ValidatingMove,
            WorkflowPhase::ExecutingMove,
            WorkflowPhase::WaitingForOpponent,
        ] {
            let id = session.generation.load(Ordering::Acquire);
            session.progress(id, 10, Progress::Phase(phase)).unwrap();
            assert_eq!(session.snapshot()["workflow_state"], phase.as_str());
            session.stop();
            assert_eq!(session.snapshot()["workflow_state"], "IDLE");
            assert_eq!(session.snapshot()["auto_mode"], false);
            // A late event from the stopped generation must not override IDLE.
            session.progress(id, 10, Progress::Phase(phase)).unwrap();
            assert_eq!(session.snapshot()["workflow_state"], "IDLE");
        }
    }
    #[test]
    fn find_color_detects_new_game_and_rejects_rotated_board() {
        struct FixedSource(Vec<chesspilot_core::detection::Detection>);
        impl crate::controller::BoardSource for FixedSource {
            fn observe(
                &mut self,
                color: Color,
                _cancelled: &AtomicBool,
            ) -> Result<crate::desktop::Observation, String> {
                let board =
                    chesspilot_core::detection::get_fen_from_position(color, &self.0)?.unwrap();
                Ok(crate::desktop::Observation {
                    board,
                    source: CaptureBounds {
                        x: 0,
                        y: 0,
                        width: 800,
                        height: 800,
                    },
                    captured_at: Instant::now(),
                    inference_count: 1,
                })
            }
            fn raw(
                &mut self,
                _cancelled: &AtomicBool,
            ) -> Result<crate::desktop::RawObservation, String> {
                Ok(crate::desktop::RawObservation {
                    boxes: self.0.clone(),
                    source: CaptureBounds {
                        x: 0,
                        y: 0,
                        width: 800,
                        height: 800,
                    },
                    captured_at: Instant::now(),
                    inference_count: 1,
                })
            }
        }
        fn make_boxes(rows: [&str; 8]) -> Vec<chesspilot_core::detection::Detection> {
            let mut out = vec![chesspilot_core::detection::Detection {
                x: 0.,
                y: 0.,
                width: 800.,
                height: 800.,
                confidence: 0.9,
                class_id: chesspilot_core::detection::CHESSBOARD_CLASS_ID,
            }];
            for (r, row) in rows.iter().enumerate() {
                for (c, ch) in row.chars().enumerate() {
                    if let Some(id) = chesspilot_core::detection::CLASS_TO_FEN
                        .iter()
                        .position(|&p| p == ch)
                    {
                        out.push(chesspilot_core::detection::Detection {
                            x: c as f64 * 100. + 10.,
                            y: r as f64 * 100. + 10.,
                            width: 80.,
                            height: 80.,
                            confidence: 0.9,
                            class_id: id as u8,
                        });
                    }
                }
            }
            out
        }
        let session = Session::default();
        let mut rotated = FixedSource(make_boxes([
            "RP....pr", "NP....pn", "BP....pb", "QP....pq", "KP....pk", "BP....pb", "NP....pn",
            "RP....pr",
        ]));
        assert!(session
            .find_color(0, &mut rotated, None)
            .unwrap_err()
            .contains("rotated"));
        // Same-color new game after a progressed position resets history and castling.
        {
            let mut s = lock(&session.state);
            s.game.color_indicator = Some(Color::White);
            s.game.last_fen = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1".into();
            s.history_valid = true;
            s.settings.kingside = false;
            s.settings.queenside = false;
        }
        let mut start_white = FixedSource(make_boxes([
            "rnbqkbnr", "pppppppp", "........", "........", "........", "........", "PPPPPPPP",
            "RNBQKBNR",
        ]));
        assert_eq!(
            session
                .find_color(0, &mut start_white, Some(Color::White))
                .unwrap(),
            Some(Color::White)
        );
        assert!(!lock(&session.state).history_valid);
        assert!(lock(&session.state).settings.kingside);
        assert!(lock(&session.state).settings.queenside);
    }
    #[test]
    fn adaptive_device_delay_stays_within_safe_bounds() {
        let delay = adaptive_device_delay();
        assert!((0.25..=0.60).contains(&delay), "unexpected delay: {delay}");
        assert_eq!(adaptive_delay_for_stability(0.35, 0), 0.35);
        assert!((adaptive_delay_for_stability(0.35, 2) - 0.65).abs() < 1e-9);
        assert_eq!(adaptive_delay_for_stability(0.60, 5), 0.90);
    }
    #[test]
    fn adaptive_depth_balances_opening_middlegame_and_endgame() {
        assert_eq!(adaptive_depth_for_fen(14, None), 14);
        // Opening (32 pieces): slightly faster while still GM-strength.
        assert_eq!(
            adaptive_depth_for_fen(
                14,
                Some("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1")
            ),
            13
        );
        // Middlegame (18 pieces): full Grandmaster base depth.
        assert_eq!(
            adaptive_depth_for_fen(
                14,
                Some("r2q1rk1/pp3p2/2n5/3p4/3P4/2N5/PP3P2/R2Q1RK1 w - - 0 1")
            ),
            14
        );
        // Endgame (4 pieces): deeper and still fast.
        assert_eq!(
            adaptive_depth_for_fen(14, Some("4k3/8/8/4R3/8/8/4P3/4K3 w - - 0 1")),
            16
        );
        // Bounds respected on low-end and high-end base depths.
        assert_eq!(
            adaptive_depth_for_fen(
                10,
                Some("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1")
            ),
            9
        );
        assert_eq!(
            adaptive_depth_for_fen(15, Some("4k3/8/8/8/8/8/4P3/4K3 w - - 0 1")),
            16
        );
    }
    #[test]
    fn another_session_cannot_start_desktop_work_while_a_move_owns_input() {
        let owner = lock(&DESKTOP_INPUT_OWNER);
        let session = Arc::new(Session::default());
        {
            let mut state = lock(&session.state);
            state.engine_ready = true;
            state.capture_ready = true;
            state.game.color_indicator = Some(Color::White);
        }
        session.play(&json!({})).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while session.snapshot()["busy"] == true {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(session.snapshot()["error"]
            .as_str()
            .unwrap()
            .contains("Another session"));
        drop(owner);
        session.close();
    }
}
