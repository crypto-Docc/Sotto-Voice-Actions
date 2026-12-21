//! Only a fresh wake invocation may dispatch. A persisted interlock resumes
//! passive Windows audio observation until stable evidence permits a new word.
use crate::music_commands::Music;
use crate::voice_route::{self, Route};
use crate::wake_journal::record;
use crate::{
    config::{self, Config},
    mic_session::Session,
    mutex_recover::lock,
    skydive_watch::{Outcome, Panel, Watch},
    state::AppState,
    whisper::EngineCommand,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

fn event(app: &AppHandle, kind: &'static str) {
    record(app, kind, None);
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Quality {
    pub mode: String,
    pub corrections: bool,
    pub vad: bool,
    pub denoise: bool,
    pub sensitivity: u8,
    pub disabled: Vec<String>,
}
impl Default for Quality {
    fn default() -> Self {
        Self {
            mode: "balanced".into(),
            corrections: true,
            vad: true,
            denoise: true,
            sensitivity: 0,
            disabled: vec![],
        }
    }
}
impl Quality {
    fn check(&mut self, names: &[String]) -> Result<(), String> {
        if !matches!(self.mode.as_str(), "balanced" | "sensitive")
            || self.sensitivity > 100
            || self.disabled.len() > 4096
        {
            return Err("invalid_words".into());
        }
        if !self.disabled.is_empty() {
            let known: std::collections::HashSet<String> = names
                .iter()
                .flat_map(|name| {
                    crate::wake_context::variants(name, "sensitive")
                        .into_iter()
                        .chain(crate::wake_context::variants(name, "balanced"))
                })
                .collect();
            self.disabled.retain(|item| known.contains(item));
            self.disabled.sort();
            self.disabled.dedup();
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Preferences {
    #[serde(default)]
    music: Music,
    #[serde(default)]
    quality: Quality,
    enabled: bool,
    words: Vec<String>,
    blocked: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            quality: Quality::default(),
            music: Music::default(),
            enabled: false,
            words: vec!["Джарвис".into(), "Jarvis".into()],
            blocked: false,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Status {
    #[serde(flatten)]
    prefs: Preferences,
    helper: &'static str,
    #[serde(skip)]
    helper_epoch: u64,
    phase: &'static str,
    audio: &'static str,
    issue: &'static str,
    revision: u64,
    #[serde(skip)]
    generation: u64,
}

impl Status {
    fn initial(prefs: Preferences) -> Self {
        let phase = if prefs.blocked {
            "locked"
        } else if prefs.enabled {
            "starting"
        } else {
            "off"
        };
        Self {
            prefs,
            helper: "off",
            helper_epoch: 0,
            phase,
            audio: "unchecked",
            issue: "none",
            revision: 0,
            generation: 0,
        }
    }
    fn running(&self, gen: u64) -> bool {
        self.generation == gen
            && self.prefs.enabled
            && self.helper == "connected"
            && !self.prefs.blocked
            && matches!(self.phase, "starting" | "listening" | "paused")
    }
    fn in_progress(&self) -> bool {
        matches!(self.phase, "checking" | "monitoring")
    }
    fn owns_attempt(&self, gen: u64) -> bool {
        self.generation == gen
            && self.prefs.enabled
            && self.helper == "connected"
            && self.prefs.blocked
            && self.in_progress()
    }
    // This ticket is independent of listener generations: editing wake words must
    // neither cancel an outstanding consent dialog nor cause another one.
    fn plan_helper(&mut self, retry: bool) -> Option<u64> {
        if !self.prefs.enabled {
            // Keep an approved session idle. Invalidate a pending response even
            // if listening is immediately turned back on.
            if self.helper != "connected" {
                self.helper_epoch += 1;
                self.helper = "off";
            }
        } else if (!retry && self.helper == "off")
            || (retry && self.helper == "unavailable" && !self.in_progress())
        {
            self.helper_epoch += 1;
            self.helper = "connecting";
            return Some(self.helper_epoch);
        }
        None
    }
    fn awaiting(&self, ticket: u64) -> bool {
        self.helper_epoch == ticket && self.helper == "connecting" && self.prefs.enabled
    }
    fn changed(&mut self, phase: &'static str, issue: &'static str) -> Self {
        self.revision += 1;
        self.phase = phase;
        self.issue = issue;
        self.clone()
    }
    fn should_start(&self) -> bool {
        self.running(self.generation)
            || (self.phase == "monitoring" && self.owns_attempt(self.generation))
    }
    fn restart(&mut self) -> Self {
        self.generation += 1;
        if self.issue == "storage" {
            return self.changed(
                if self.prefs.blocked {
                    "locked"
                } else {
                    "error"
                },
                "storage",
            );
        }
        let phase = if self.prefs.blocked && self.prefs.enabled && self.helper == "connected" {
            self.audio = "unknown";
            "monitoring"
        } else if self.prefs.blocked {
            "locked"
        } else if self.prefs.enabled && self.helper == "unavailable" {
            "paused"
        } else if self.prefs.enabled {
            "starting"
        } else {
            "off"
        };
        self.changed(phase, "none")
    }
}

struct Control {
    repeats: Mutex<voice_route::Repeats>,
    status: Mutex<Status>,
    listener: Mutex<()>,
    session: Mutex<Option<Session>>,
    consent: Mutex<()>,
    probe: Mutex<Option<String>>,
}

// Serialize consent dialogs, but never hold the state or session lock during UAC.
fn connect_helper(app: &AppHandle, ticket: u64) {
    let handle = app.clone();
    let spawned = thread::Builder::new()
        .name("sotto-mic-session".into())
        .spawn(move || {
            let ctrl = handle.state::<Control>();
            let _single = lock(&ctrl.consent);
            if !lock(&ctrl.status).awaiting(ticket) {
                return;
            }
            let session = std::panic::catch_unwind(Session::connect)
                .ok()
                .and_then(Result::ok);
            finish_connection(&handle, ticket, session);
        });
    if spawned.is_err() {
        finish_connection(app, ticket, None);
    }
}

fn finish_connection(app: &AppHandle, ticket: u64, session: Option<Session>) {
    let ctrl = app.state::<Control>();
    let session = session.filter(Session::alive);
    let snapshot = {
        let mut s = lock(&ctrl.status);
        if !s.awaiting(ticket) {
            return;
        }
        s.helper = if session.is_some() {
            "connected"
        } else {
            "unavailable"
        };
        *lock(&ctrl.session) = session;
        s.restart()
    };
    event(
        app,
        if snapshot.helper == "connected" {
            "helper_ready"
        } else {
            "helper_unavailable"
        },
    );
    publish(app, &snapshot);
    if snapshot.should_start() {
        start(app.clone(), snapshot.generation);
    }
}

fn normalized(text: &str) -> String {
    text.trim()
        .trim_matches(|c: char| c.is_ascii_punctuation() || "«»„“”…—–".contains(c))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .replace('ё', "е")
}

fn validate(words: Vec<String>) -> Result<Vec<String>, String> {
    if !(1..=16).contains(&words.len()) {
        return Err("invalid_words".into());
    }
    let mut clean = Vec::<String>::new();
    for word in words {
        let word = word.split_whitespace().collect::<Vec<_>>().join(" ");
        if word.chars().count() > 48
            || word.chars().filter(|c| c.is_alphabetic()).count() < 3
            || word
                .chars()
                .any(|c| !(c.is_alphanumeric() || c == ' ' || c == '-'))
            || word.starts_with('-')
            || word.ends_with('-')
            || clean
                .iter()
                .any(|prev| normalized(prev) == normalized(&word))
        {
            return Err("invalid_words".into());
        }
        clean.push(word);
    }
    Ok(clean)
}

// Probe requests never connect the helper or enter the dispatch state machine.
// Require the actual wake switch to be off across the entire capture and decode.
#[tauri::command]
pub(crate) fn cancel_wake_probe(app: AppHandle, token: String) {
    if let Some(ctrl) = app.try_state::<Control>() {
        let mut active = lock(&ctrl.probe);
        if active.as_ref() == Some(&token) {
            *active = None;
        }
    }
}

#[tauri::command]
pub(crate) async fn wake_probe(app: AppHandle, token: String) -> Result<Option<String>, String> {
    if token.is_empty() || token.len() > 80 {
        return Err("busy".into());
    }
    let prefs = {
        let ctrl = app.try_state::<Control>().ok_or("unsupported")?;
        let s = lock(&ctrl.status);
        let mut probe = lock(&ctrl.probe);
        if probe.is_some() || s.prefs.enabled || s.in_progress() || s.issue == "storage" {
            return Err("busy".into());
        }
        *probe = Some(token.clone());
        s.prefs.clone()
    };
    let handle = app.clone();
    let key = token.clone();
    let result =
        tauri::async_runtime::spawn_blocking(move || probe_local(&handle, &key, prefs)).await;
    cancel_wake_probe(app, token);
    result.map_err(|_| "engine")?
}

fn probe_local(app: &AppHandle, token: &str, prefs: Preferences) -> Result<Option<String>, String> {
    let ctrl = app.state::<Control>();
    let _listener = lock(&ctrl.listener);
    let state = app.state::<AppState>();
    let config = local(app, &state)?;
    let session = state.session_generation();
    let valid = || {
        lock(&ctrl.probe).as_deref() == Some(token)
            && session == state.session_generation()
            && !occupied(&state)
    };
    if !valid() {
        return Err("busy".into());
    }
    let until = Instant::now() + Duration::from_secs(7);
    let mut clips = Vec::new();
    let finished = AtomicBool::new(false);
    crate::wake_capture::listen(
        config::microphone_selection(config.get("microphone")).as_deref(),
        &prefs.quality,
        || valid() && Instant::now() < until && !finished.load(Ordering::Acquire),
        |audio, continuous| {
            if clips.len() < 4 {
                clips.push((audio, continuous));
            }
            if !continuous || clips.len() == 4 {
                finished.store(true, Ordering::Release);
            }
        },
        || {},
        || {},
    )
    .map_err(|_| "microphone")?;
    if !valid() {
        return Err("busy".into());
    }
    if clips.is_empty() {
        return Err("empty".into());
    }
    crate::restore_model_for_config(&state, config.as_value()).ok_or("model")?;
    for (audio, continuous) in clips {
        if !valid() {
            return Err("busy".into());
        }
        let (reply, rx) = tokio::sync::oneshot::channel();
        let language = config::explicit_language(config.as_value()).map(str::to_owned);
        state
            .engine_cmd_tx
            .try_send(EngineCommand::WakeWord {
                audio,
                language,
                reply,
            })
            .map_err(|_| "busy")?;
        let response = tauri::async_runtime::block_on(async {
            tokio::time::timeout(Duration::from_secs(8), rx).await
        });
        let Ok(Ok(Ok(text))) = response else {
            return Err("engine".into());
        };
        if !valid() {
            return Err("busy".into());
        }
        match route(&text, continuous, &prefs) {
            Route::Wake(name) => return Ok(Some(name.to_owned())),
            Route::Local(action, _) => return Ok(Some(format!("music:{action}"))),
            Route::Miss => {}
        }
    }
    Ok(None)
}

fn route<'a>(text: &str, continuous: bool, prefs: &'a Preferences) -> Route<'a> {
    voice_route::resolve(text, continuous, &prefs.words, &prefs.quality, &prefs.music)
}

#[tauri::command]
pub(crate) fn music_examples() -> std::collections::BTreeMap<String, Vec<String>> {
    crate::music_commands::examples()
}

#[tauri::command]
pub(crate) fn wake_preview(app: AppHandle, text: String) -> Result<&'static str, String> {
    if text.len() > 2048 {
        return Err("invalid_words".into());
    }
    let ctrl = app.try_state::<Control>().ok_or("unsupported")?;
    let prefs = lock(&ctrl.status).prefs.clone();
    Ok(match route(&text, false, &prefs) {
        Route::Wake(_) => "skydive",
        Route::Local(action, _) => action,
        Route::Miss => "miss",
    })
}

#[tauri::command]
pub(crate) fn wake_variants(words: Vec<String>, mode: String) -> Result<Vec<Vec<String>>, String> {
    Ok(validate(words)?
        .iter()
        .map(|name| crate::wake_context::variants(name, &mode))
        .collect())
}

#[cfg(test)]
fn matched_word<'a>(text: &str, words: &'a [String]) -> Option<&'a str> {
    crate::wake_context::match_call(text, words, false)
}

#[cfg(test)]
pub(crate) fn matches_word(text: &str, words: &[String]) -> bool {
    matched_word(text, words).is_some()
}
fn read(path: &Path) -> Result<Preferences, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Preferences::default()),
        _ => return Err("storage".into()),
    };
    let mut prefs: Preferences = serde_json::from_slice(&bytes).map_err(|_| "storage")?;
    prefs.words = validate(prefs.words)?;
    // Earlier B8 profiles used a separate exact-only mode. Preserve the
    // effective matching policy even when the old corrections flag was true.
    if prefs.quality.mode == "strict" {
        prefs.quality.mode = "balanced".into();
        prefs.quality.corrections = false;
    }
    prefs.quality.check(&prefs.words)?;
    prefs.music.check()?;
    Ok(prefs)
}
fn write(path: &Path, prefs: &Preferences) -> std::io::Result<()> {
    fs::create_dir_all(path.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?;
    let tmp = path.with_extension("json.tmp");
    let mut file = fs::File::create(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(prefs)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(tmp, path)
}
fn save(prefs: &Preferences) -> Result<(), String> {
    let path = crate::portable::data_dir()
        .ok_or("unsupported")?
        .join("wake.json");
    write(&path, prefs).map_err(|_| "storage".to_string())
}

pub(crate) fn install(app: &AppHandle) {
    let Some(dir) = crate::portable::data_dir() else {
        return;
    };
    let mut status = match read(&dir.join("wake.json")) {
        Ok(p) => Status::initial(p),
        Err(_) => Status::initial(Preferences {
            blocked: true,
            ..Default::default()
        })
        .changed("locked", "storage"),
    };
    let ticket = status.plan_helper(false);
    app.manage(Control {
        repeats: Mutex::default(),
        status: Mutex::new(status.clone()),
        listener: Mutex::new(()),
        session: Mutex::new(None),
        consent: Mutex::new(()),
        probe: Mutex::new(None),
    });
    if status.prefs.blocked {
        event(app, "restored");
    }
    publish(app, &status);
    if let Some(ticket) = ticket {
        connect_helper(app, ticket);
    }
}

fn publish(app: &AppHandle, status: &Status) {
    let _ = app.emit_to("main", "wake-state", status);
    let message = match status.phase {
        "listening" => "Ожидание слова включено",
        "paused" => "Ожидание на паузе",
        "starting" => "Подготовка микрофона",
        "checking" | "monitoring" => "Проверка Skydive",
        "locked" if status.issue == "storage" => "Ошибка голосовой активации",
        "locked" if !status.prefs.enabled => "Ожидание слова выключено",
        "locked" => "Ожидание на паузе",
        "error" => "Ошибка голосовой активации",
        _ => "Ожидание слова выключено",
    };
    if let Some(tray) = app.tray_by_id("main-tray") {
        let _ = tray.set_tooltip(Some(format!("Sotto • {}", crate::ui_text::t(message))));
    }
}
#[tauri::command]
pub(crate) fn wake_status(app: AppHandle) -> Result<Status, String> {
    let ctrl = app.try_state::<Control>().ok_or("unsupported")?;
    helper_alive(&app, &ctrl);
    let snapshot = lock(&ctrl.status).clone();
    Ok(snapshot)
}

// A dead session cancels the listener or attempt, preserving the durable lock.
// This path can never prompt for consent.
fn helper_alive(app: &AppHandle, ctrl: &Control) -> bool {
    let snapshot = {
        let mut s = lock(&ctrl.status);
        if s.helper != "connected" {
            return false;
        }
        let mut slot = lock(&ctrl.session);
        if slot.as_ref().is_some_and(Session::alive) {
            return true;
        }
        *slot = None;
        s.helper = if s.prefs.enabled {
            "unavailable"
        } else {
            "off"
        };
        s.restart()
    };
    if snapshot.prefs.enabled {
        event(app, "helper_unavailable");
        if snapshot.prefs.blocked {
            event(app, "mic_uncertain");
        }
    }
    publish(app, &snapshot);
    false
}

fn local(app: &AppHandle, state: &AppState) -> Result<Config, String> {
    let config = Config::load(app).map_err(|_| "model")?;
    if config::cloud_pipeline(config.as_value())
        || (state.loaded_model_id().is_none()
            && !config
                .as_value()
                .get("model")
                .and_then(|s| s.as_str())
                .is_some_and(crate::model::is_downloaded))
    {
        return Err("model".into());
    }
    Ok(config)
}
#[tauri::command]
pub(crate) async fn wake_configure(
    app: AppHandle,
    enabled: bool,
    words: Vec<String>,
    quality: Option<Quality>,
    music: Option<Music>,
) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || configure(&app, enabled, words, quality, music))
        .await
        .map_err(|_| "storage")?
}
fn configure(
    app: &AppHandle,
    enabled: bool,
    words: Vec<String>,
    quality: Option<Quality>,
    music: Option<Music>,
) -> Result<Status, String> {
    let words = validate(words)?;
    if enabled {
        local(app, &app.state::<AppState>()).inspect_err(|_| event(app, "model"))?;
    }
    let ctrl = app.try_state::<Control>().ok_or("unsupported")?;
    if enabled {
        helper_alive(app, &ctrl);
    }
    let (snapshot, ticket) =
        {
            let mut s = lock(&ctrl.status);
            if s.in_progress() && enabled {
                return Err("busy".into());
            }
            // A request already committed holds this lock through its response.
            // Serialize a disable with that request without retiring the session.
            let _idle = (!enabled).then(|| lock(&ctrl.session));
            if lock(&ctrl.probe).is_some() {
                return Err("busy".into());
            }
            let mut quality = quality.unwrap_or_else(|| s.prefs.quality.clone());
            quality.check(&words)?;
            let mut music = music.unwrap_or_else(|| s.prefs.music.clone());
            music.check()?;
            if music.aliases.values().flatten().any(|phrase| {
                crate::wake_context::recognize(phrase, &words, false, &quality).is_some()
            }) {
                return Err("invalid_music".into());
            }
            let prefs = Preferences {
                music,
                quality,
                enabled,
                words,
                blocked: s.prefs.blocked,
            };
            let failed = save(&prefs).is_err();
            if failed && enabled {
                drop(s);
                event(app, "storage");
                return Err("storage".into());
            }
            // Revocation takes effect in memory even if persistence fails.
            s.prefs = prefs;
            let ticket = s.plan_helper(false);
            let snapshot = if failed {
                s.generation += 1;
                s.changed("error", "storage")
            } else {
                s.issue = "none";
                s.restart()
            };
            (snapshot, ticket)
        };
    event(
        app,
        if snapshot.issue == "storage" {
            "storage"
        } else if !snapshot.prefs.enabled {
            "off"
        } else if snapshot.prefs.blocked {
            "restored"
        } else if snapshot.helper == "unavailable" {
            "helper_unavailable"
        } else {
            "starting"
        },
    );
    publish(app, &snapshot);
    if let Some(ticket) = ticket {
        connect_helper(app, ticket);
    } else if snapshot.should_start() {
        start(app.clone(), snapshot.generation);
    }
    Ok(snapshot)
}

#[tauri::command]
pub(crate) fn wake_reconnect(app: AppHandle) -> Result<Status, String> {
    let ctrl = app.try_state::<Control>().ok_or("unsupported")?;
    let (snapshot, ticket) = {
        let mut s = lock(&ctrl.status);
        let ticket = s.plan_helper(true).ok_or("busy")?;
        (s.restart(), ticket)
    };
    publish(&app, &snapshot);
    connect_helper(&app, ticket);
    Ok(snapshot)
}
pub(crate) fn stop_from_tray(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(s) = wake_status(app.clone()) {
            let _ = configure(&app, false, s.prefs.words, None, None);
        }
    });
}

pub(crate) fn input_changed(app: &AppHandle) {
    let Some(ctrl) = app.try_state::<Control>() else {
        return;
    };
    let snapshot = {
        let mut s = lock(&ctrl.status);
        if !s.prefs.enabled || s.prefs.blocked || s.helper != "connected" {
            return;
        }
        s.restart()
    };
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        publish(&app, &snapshot);
        start(app, snapshot.generation);
    });
}

pub(crate) fn occupied(state: &AppState) -> bool {
    state.is_engine_busy()
        || state.current_session_id.load(Ordering::Acquire) != 0
        || state.microphone_test.info().map_or(true, |m| m.active)
        || crate::takes::active()
}
fn phase(app: &AppHandle, gen: u64, phase: &'static str, issue: &'static str) {
    let ctrl = app.state::<Control>();
    let snapshot = {
        let mut s = lock(&ctrl.status);
        if !s.running(gen) || (s.phase == phase && s.issue == issue) {
            return;
        }
        s.changed(phase, issue)
    };
    event(app, if issue == "none" { phase } else { issue });
    publish(app, &snapshot);
}
fn start(app: AppHandle, gen: u64) {
    thread::spawn(move || {
        let ctrl = app.state::<Control>();
        // Only one stream, even when the list or selected device changes quickly.
        let _single = lock(&ctrl.listener);
        if lock(&ctrl.status).owns_attempt(gen) {
            run_attempt(&app, gen, None);
            return;
        }
        let state = app.state::<AppState>();
        let in_flight = Arc::new(AtomicBool::new(false));
        while helper_alive(&app, &ctrl) && lock(&ctrl.status).running(gen) {
            if occupied(&state) {
                phase(&app, gen, "paused", "none");
                thread::sleep(Duration::from_millis(200));
                continue;
            }
            let Ok(config) = local(&app, &state) else {
                phase(&app, gen, "error", "model");
                return;
            };
            let selection = config::microphone_selection(config.get("microphone"));
            let epoch = state.session_generation();
            let keep = || {
                helper_alive(&app, &ctrl)
                    && lock(&ctrl.status).running(gen)
                    && epoch == state.session_generation()
                    && !occupied(&state)
            };
            let quality = lock(&ctrl.status).prefs.quality.clone();
            let result = crate::wake_capture::listen(
                selection.as_deref(),
                &quality,
                keep,
                |audio, continuous: bool| {
                    if !keep() {
                        return;
                    }
                    if in_flight.swap(true, Ordering::AcqRel) {
                        event(&app, "busy");
                        return;
                    }
                    let app = app.clone();
                    let pending = in_flight.clone();
                    tauri::async_runtime::spawn(async move {
                        decode(&app, gen, epoch, audio, continuous).await;
                        pending.store(false, Ordering::Release);
                    });
                },
                || {
                    if keep() {
                        event(&app, "long");
                    }
                },
                || phase(&app, gen, "listening", "none"),
            );
            if result.is_err() {
                let snapshot = {
                    let mut s = lock(&ctrl.status);
                    if s.generation != gen || s.issue == "storage" {
                        return;
                    }
                    if s.owns_attempt(gen) {
                        None
                    } else {
                        Some(s.changed("error", "microphone"))
                    }
                };
                event(&app, "microphone");
                if let Some(snapshot) = snapshot {
                    publish(&app, &snapshot);
                } else {
                    run_attempt(&app, gen, None);
                }
                return;
            }
            // Decide under the same lock used to arm a word. Once paused,
            // a late result can no longer set "checking" on a closed stream.
            let paused = {
                let mut s = lock(&ctrl.status);
                if s.generation != gen {
                    return;
                }
                if s.phase == "checking" && s.prefs.blocked && s.prefs.enabled {
                    None
                } else if s.running(gen) {
                    Some(s.changed("paused", "none"))
                } else {
                    return;
                }
            };
            let Some(snapshot) = paused else {
                run_attempt(&app, gen, Some(epoch));
                return;
            };
            event(&app, "paused");
            publish(&app, &snapshot);
            thread::sleep(Duration::from_millis(350));
        }
    });
}
async fn decode(app: &AppHandle, gen: u64, epoch: u64, audio: Vec<f32>, continuous: bool) {
    let state = app.state::<AppState>();
    let ctrl = app.state::<Control>();
    let stamp = lock(&ctrl.status).revision;
    let valid = || {
        let s = lock(&ctrl.status);
        s.running(gen)
            && s.phase == "listening"
            && s.revision == stamp
            && state.session_generation() == epoch
            && !occupied(&state)
    };
    if !valid() {
        return;
    }
    event(app, "clip");
    let Ok(config) = local(app, &state) else {
        phase(app, gen, "error", "model");
        return;
    };
    if crate::restore_model_for_config(&state, config.as_value()).is_none() {
        phase(app, gen, "error", "model");
        return;
    }
    let language = config::explicit_language(config.as_value()).map(str::to_owned);
    let (reply, rx) = tokio::sync::oneshot::channel();
    if let Err(error) = state.engine_cmd_tx.try_send(EngineCommand::WakeWord {
        audio,
        language,
        reply,
    }) {
        if matches!(error, tokio::sync::mpsc::error::TrySendError::Closed(_)) {
            phase(app, gen, "error", "engine");
        } else {
            event(app, "busy");
        }
        return;
    }
    let response = tokio::time::timeout(Duration::from_secs(8), rx).await;
    if !valid() {
        event(app, "interrupted");
        return;
    }
    let text = match response {
        Ok(Ok(Ok(text))) => text,
        Ok(Ok(Err(e))) if e == "WAKE_WORD_BUSY" => {
            event(app, "busy");
            return;
        }
        Err(_) => {
            event(app, "timeout");
            phase(app, gen, "error", "engine");
            return;
        }
        _ => {
            phase(app, gen, "error", "engine");
            return;
        }
    };
    if text.trim().is_empty() {
        event(app, "empty");
        return;
    }
    let local_action = {
        let s = lock(&ctrl.status);
        if !s.running(gen) || s.phase != "listening" || s.revision != stamp {
            return;
        }
        match route(&text, continuous, &s.prefs) {
            Route::Miss => {
                drop(s);
                event(app, "miss");
                return;
            }
            Route::Local(action, level) => {
                drop(s);
                // Never put a local command into the persisted activation path.
                // Keep in_flight set until the worker has consumed this clip.
                Some((action, level))
            }
            Route::Wake(_) => None,
        }
    };
    if let Some((action, level)) = local_action {
        drop(text);
        let handle = app.clone();
        let observed = Instant::now();
        let result = tauri::async_runtime::spawn_blocking(move || {
            crate::wake_worker::run(|| {
                let ctrl = handle.state::<Control>();
                let state = handle.state::<AppState>();
                if !helper_alive(&handle, &ctrl) {
                    return "music_busy";
                }
                let safe = sample(crate::skydive_audio::inspect_with_pid);
                let s = lock(&ctrl.status);
                if !s.running(gen)
                    || s.phase != "listening"
                    || s.revision != stamp
                    || state.session_generation() != epoch
                    || occupied(&state)
                    || observed.elapsed() > Duration::from_secs(1)
                    || !matches!(safe, Ok((name, _)) if clear(name))
                {
                    return "music_busy";
                }
                if !lock(&ctrl.repeats).admit(action, continuous, observed) {
                    return "music_repeat";
                }
                let step = s.prefs.music.step;
                let fallback = s.prefs.music.fallback
                    && !s.prefs.music.disabled.iter().any(|id| id == "pc_louder");
                drop(s);
                let result = crate::music_windows::execute(action, step, fallback, level, || {
                    let safe = crate::skydive_audio::inspect_with_pid();
                    let s = lock(&ctrl.status);
                    s.running(gen)
                        && s.phase == "listening"
                        && s.revision == stamp
                        && state.session_generation() == epoch
                        && !occupied(&state)
                        && observed.elapsed() < Duration::from_secs(2)
                        && matches!(safe, Ok((name,_)) if clear(name))
                });
                voice_route::journal(action, result)
            })
            .unwrap_or("music_failed")
        })
        .await
        .unwrap_or("music_failed");
        event(app, result);
        return;
    }
    let snapshot = {
        let mut s = lock(&ctrl.status);
        if !s.running(gen)
            || s.phase != "listening"
            || s.revision != stamp
            || state.session_generation() != epoch
            || occupied(&state)
        {
            return;
        }
        s.prefs.blocked = true;
        let next = if save(&s.prefs).is_err() {
            s.changed("locked", "storage")
        } else {
            s.changed("checking", "none")
        };
        next
    };
    event(app, "matched");
    if snapshot.issue == "storage" {
        event(app, "storage");
    }
    publish(app, &snapshot);
}

fn clear(audio: &str) -> bool {
    matches!(audio, "inactive" | "idle")
}
type Audio = Result<(&'static str, Option<u32>), &'static str>;

fn sample(mut inspect: impl FnMut() -> Audio) -> Audio {
    let mut last = Ok(("idle", None));
    let mut owner = None;
    for _ in 0..3 {
        last = inspect();
        match last {
            Ok(("idle", None)) => {}
            Ok(("inactive", Some(pid))) if pid != 0 => {
                if owner.replace(pid).is_some_and(|old| old != pid) {
                    return Err("audio_changed");
                }
            }
            Ok(("active", Some(pid))) if pid != 0 => return last,
            Err(reason) => return Err(reason),
            _ => return Err("audio_read"),
        }
    }
    last
}

// CPAL can leave the listener thread in STA. A failed worker may already have
// dispatched, so only the very first worker can receive the invocation epoch.
fn run_attempt(app: &AppHandle, gen: u64, mut epoch: Option<u64>) {
    let ctrl = app.state::<Control>();
    let mut backoff = 1;
    while helper_alive(app, &ctrl) && lock(&ctrl.status).owns_attempt(gen) {
        if epoch.is_none() && backoff == 1 {
            event(app, "mic_wait");
        }
        let dispatch = epoch.take();
        if crate::wake_worker::run(|| match dispatch {
            Some(epoch) => activate(app, gen, epoch),
            None => monitor(app, gen, None, None, None),
        })
        .is_ok()
        {
            return;
        }
        if backoff == 1 {
            let snapshot = {
                let mut s = lock(&ctrl.status);
                if !s.owns_attempt(gen) {
                    return;
                }
                s.audio = "unknown";
                s.changed("monitoring", "audio")
            };
            event(app, "audio_worker");
            publish(app, &snapshot);
        }
        for _ in 0..backoff {
            thread::sleep(POLL);
            if !lock(&ctrl.status).owns_attempt(gen) {
                return;
            }
        }
        backoff = (backoff * 2).min(100);
    }
}

fn activate(app: &AppHandle, gen: u64, epoch: u64) {
    let ctrl = app.state::<Control>();
    let state = app.state::<AppState>();
    event(app, "before");
    // Let the closed WASAPI listener settle before the first scan.
    thread::sleep(Duration::from_millis(350));
    let first = sample(|| {
        thread::sleep(Duration::from_millis(160));
        crate::skydive_audio::inspect_with_pid()
    });
    if !lock(&ctrl.status).owns_attempt(gen) {
        return;
    }
    event(
        app,
        match first {
            Ok((name, _)) => name,
            Err(code) => code,
        },
    );
    event(app, "mic_wait");
    if !matches!(first, Ok((name, _)) if clear(name)) {
        event(app, "blocked");
        return monitor(app, gen, None, None, Some(first));
    }
    let existing = match crate::skydive_panel::observe() {
        Panel::Off(pid) if pid != 0 && crate::skydive_panel::focused(pid) => Some(pid),
        _ => None,
    };
    if !helper_alive(app, &ctrl) || !lock(&ctrl.status).owns_attempt(gen) {
        return;
    }
    if occupied(&state) || epoch != state.session_generation() {
        event(app, "skipped");
        return monitor(app, gen, None, None, None);
    }
    if let Err(code) = open_if_needed(existing, crate::skydive_launch::open_once) {
        event(
            app,
            match code.as_str() {
                "skydive_com_unavailable" => "skydive_com_unavailable",
                "skydive_registration_unverified" => "skydive_registration_unverified",
                "skydive_not_registered" => "skydive_not_registered",
                "skydive_access_denied" => "skydive_access_denied",
                _ => "skydive_activation_failed",
            },
        );
        return monitor(app, gen, None, None, None);
    }
    if existing.is_none() {
        event(app, "accepted");
    }
    monitor(app, gen, Some(epoch), existing, None);
}

fn open_if_needed(
    existing: Option<u32>,
    open: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if existing.is_none() {
        open()?;
    }
    Ok(())
}

const POLL: Duration = Duration::from_millis(300);

// This gate can only close. A successful audio observation or even a failed
// trigger consumes the opportunity; restarting the grace clock never restores it.
#[derive(Default)]
struct MicGate {
    last_off: Option<u32>,
    closed: bool,
}

impl MicGate {
    fn candidate(&mut self, ms: u64, panel: Panel, focused: bool, quiet: bool) -> Option<u32> {
        if self.closed || !quiet || ms > 4_000 {
            self.closed = true;
            return None;
        }
        let current = match panel {
            Panel::Off(pid) if pid != 0 && focused => Some(pid),
            _ => None,
        };
        let previous = std::mem::replace(&mut self.last_off, current);
        if current.is_some() && current == previous && ms >= 700 {
            self.closed = true;
            return current;
        }
        None
    }
}

fn monitor(
    app: &AppHandle,
    gen: u64,
    epoch: Option<u64>,
    expected: Option<u32>,
    mut first: Option<Audio>,
) {
    let ctrl = app.state::<Control>();
    let state = app.state::<AppState>();
    let mut origin = Instant::now();
    let mut watch = expected.map(Watch::for_panel).unwrap_or_default();
    let initial = {
        let mut s = lock(&ctrl.status);
        if !s.owns_attempt(gen) {
            return;
        }
        s.audio = "unknown";
        s.changed("monitoring", "none")
    };
    let mut gate = MicGate {
        closed: epoch.is_none(),
        ..Default::default()
    };
    let mut reported_uncertain = false;
    let cancelled = || epoch != Some(state.session_generation()) || occupied(&state);
    publish(app, &initial);

    loop {
        let tick = Instant::now();
        if !helper_alive(app, &ctrl) || !lock(&ctrl.status).owns_attempt(gen) {
            return;
        }
        if !gate.closed && cancelled() {
            gate.closed = true;
            event(app, "skipped");
        }
        if !gate.closed && origin.elapsed() > Duration::from_secs(4) {
            gate.closed = true;
            event(app, "mic_not_found");
        }
        let panel = if gate.closed {
            Panel::Missing
        } else {
            crate::skydive_panel::observe()
        };
        let focused = matches!(panel, Panel::Off(pid) if crate::skydive_panel::focused(pid));
        let sample = first
            .take()
            .unwrap_or_else(crate::skydive_audio::inspect_with_pid);
        let ms = origin.elapsed().as_millis() as u64;
        let outcome = watch.observe(ms, panel, sample);
        let audio = match (outcome, sample) {
            (Outcome::Uncertain, _) | (_, Err(_)) => "unknown",
            (_, Ok((name, _))) => name,
        };
        if outcome == Outcome::Rearm && !helper_alive(app, &ctrl) {
            return;
        }
        let update = {
            let mut s = lock(&ctrl.status);
            if !s.owns_attempt(gen) {
                return;
            }
            if outcome == Outcome::Rearm {
                s.audio = audio;
                let next = release(&mut s, save);
                drop(s);
                if next.running(next.generation) {
                    event(app, "mic_off");
                    event(app, "retry_ready");
                    publish(app, &next);
                    start(app.clone(), next.generation);
                } else {
                    event(app, "storage");
                    publish(app, &next);
                }
                return;
            }
            if s.audio != audio {
                s.audio = audio;
                Some(s.changed("monitoring", "none"))
            } else {
                None
            }
        };
        if let Some(snapshot) = update {
            publish(app, &snapshot);
        }
        if outcome == Outcome::Uncertain && !reported_uncertain {
            event(app, "mic_uncertain");
            reported_uncertain = true;
        }
        if outcome == Outcome::Ready {
            event(app, "mic_on");
        }
        if !gate.closed && cancelled() {
            gate.closed = true;
            event(app, "skipped");
        }
        if let Some(pid) = gate.candidate(ms, panel, focused, clear(audio)) {
            let s = lock(&ctrl.status);
            if !s.owns_attempt(gen) {
                return;
            }
            let session = lock(&ctrl.session);
            let Some(helper) = session.as_ref().filter(|helper| helper.alive()) else {
                drop(session);
                drop(s);
                helper_alive(app, &ctrl);
                return;
            };
            // The candidate is consumed even when the final check fails.
            if !crate::skydive_panel::focused(pid)
                || origin.elapsed() > Duration::from_secs(4)
                || cancelled()
            {
                drop(session);
                drop(s);
                event(app, "skipped");
            } else {
                drop(s);
                let sent = helper.trigger();
                drop(session);
                if !helper_alive(app, &ctrl) || !lock(&ctrl.status).owns_attempt(gen) {
                    return;
                }
                // Even a refusal needs a full fresh grace period. The gate stays closed.
                origin = Instant::now();
                watch = Watch::for_panel(pid);
                event(app, if sent { "mic_clicked" } else { "mic_not_found" });
                continue;
            }
        }
        thread::sleep(POLL.saturating_sub(tick.elapsed()));
    }
}

fn release(s: &mut Status, persist: impl FnOnce(&Preferences) -> Result<(), String>) -> Status {
    let mut prefs = s.prefs.clone();
    prefs.blocked = false;
    if persist(&prefs).is_err() {
        return s.changed("locked", "storage");
    }
    s.prefs = prefs;
    s.restart()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_profile_waits_for_consent_before_listening() {
        let prefs: Preferences =
            serde_json::from_str(r#"{"enabled":true,"words":["Jarvis"],"blocked":false}"#).unwrap();
        let mut s = Status::initial(prefs);
        assert!(!s.running(0));
        assert!(s.plan_helper(false).is_some());
        assert_eq!(s.helper, "connecting");
        assert!(!s.running(0));
        assert_eq!(s.plan_helper(false), None);
    }

    #[test]
    fn consent_is_requested_only_on_transition_or_explicit_retry() {
        let mut s = Status::initial(Preferences::default());
        assert_eq!(s.plan_helper(true), None);
        s.prefs.enabled = true;
        let first = s.plan_helper(false).unwrap();
        assert!(!s.running(0));
        s.restart();
        assert!(s.awaiting(first));
        assert_eq!(s.plan_helper(true), None);
        s.helper = "unavailable";
        s.restart();
        assert_eq!(s.phase, "paused");
        s.prefs.words.push("Док".into());
        assert_eq!(s.plan_helper(false), None);
        assert!(!s.running(s.generation));
        let second = s.plan_helper(true).unwrap();
        assert_ne!(first, second);
        s.prefs.enabled = false;
        assert_eq!(s.plan_helper(false), None);
        assert!(!s.awaiting(second));
        s.prefs.enabled = true;
        let third = s.plan_helper(false).unwrap();
        assert!(!s.awaiting(second));
        assert!(s.awaiting(third));
        s.prefs.enabled = false;
        assert_eq!(s.plan_helper(false), None);
        assert!(!s.awaiting(third));
    }

    #[test]
    fn approved_session_survives_disable_without_authorizing_an_action() {
        let mut s = Status::initial(Preferences {
            enabled: true,
            ..Default::default()
        });
        s.helper = "connected";
        assert!(s.running(0));
        s.prefs.enabled = false;
        assert_eq!(s.plan_helper(false), None);
        s.restart();
        assert_eq!(s.helper, "connected");
        assert_eq!(s.phase, "off");
        assert!(!s.running(s.generation));
        assert!(!s.owns_attempt(s.generation));
        assert_eq!(s.plan_helper(true), None);
        s.prefs.enabled = true;
        assert_eq!(s.plan_helper(false), None);
        s.restart();
        assert!(s.running(s.generation));
        assert!(!s.running(0));
    }

    #[test]
    fn dead_helper_invalidates_the_attempt_without_unlocking() {
        let mut s = Status::initial(Preferences {
            enabled: true,
            blocked: true,
            ..Default::default()
        });
        s.helper = "connected";
        s.changed("monitoring", "none");
        assert!(s.owns_attempt(0));
        s.helper = "unavailable";
        assert!(!s.owns_attempt(0));
        s.restart();
        assert_eq!(s.phase, "locked");
        assert!(s.prefs.blocked);
        assert!(s.plan_helper(true).is_some());
        assert!(!s.running(s.generation));
    }

    #[test]
    fn refused_request_waits_for_new_evidence_without_retry() {
        let mut gate = MicGate::default();
        assert_eq!(gate.candidate(600, Panel::Off(42), true, true), None);
        assert_eq!(gate.candidate(900, Panel::Off(42), true, true), Some(42));
        let mut watch = Watch::default();
        for ms in (0..=6900).step_by(300) {
            assert_eq!(gate.candidate(ms, Panel::Off(42), true, true), None);
            assert_eq!(
                watch.observe(ms, Panel::Off(42), Ok(("idle", None))),
                Outcome::Wait
            );
        }
        assert_eq!(
            watch.observe(7000, Panel::Off(42), Ok(("idle", None))),
            Outcome::Rearm
        );
    }

    #[test]
    fn no_reopen_when_focused_and_no_retry_when_launch_fails() {
        open_if_needed(Some(42), || panic!("unexpected launch")).unwrap();
        let mut calls = 0;
        let result = open_if_needed(None, || {
            calls += 1;
            Err("denied".into())
        });
        assert_eq!(result.unwrap_err(), "denied");
        assert_eq!(calls, 1);
    }

    #[test]
    fn trigger_requires_consecutive_focused_off_samples_and_is_consumed_once() {
        let mut gate = MicGate::default();
        for ms in [0, 300, 600] {
            assert_eq!(gate.candidate(ms, Panel::Off(42), true, true), None);
        }
        assert_eq!(gate.candidate(900, Panel::Off(42), false, true), None);
        assert_eq!(gate.candidate(1200, Panel::Off(42), true, true), None);
        assert_eq!(gate.candidate(1500, Panel::Other(42), true, true), None);
        assert_eq!(gate.candidate(1800, Panel::Off(42), true, true), None);
        assert_eq!(gate.candidate(2100, Panel::Off(42), true, true), Some(42));
        for ms in [0, 900, 1200] {
            assert_eq!(gate.candidate(ms, Panel::Off(42), true, true), None);
        }
    }

    #[test]
    fn active_capture_and_expired_deadline_permanently_veto_trigger() {
        for (ms, quiet) in [(900, false), (4001, true)] {
            let mut gate = MicGate::default();
            assert_eq!(gate.candidate(ms - 300, Panel::Off(42), true, true), None);
            assert_eq!(gate.candidate(ms, Panel::Off(42), true, quiet), None);
            assert!(gate.closed);
            assert_eq!(gate.candidate(1200, Panel::Off(42), true, true), None);
        }
    }

    #[test]
    fn stale_monitor_cannot_rearm_and_failed_save_stays_locked() {
        let mut s = Status::initial(Preferences {
            enabled: true,
            blocked: true,
            ..Default::default()
        });
        s.helper = "connected";
        s.changed("monitoring", "none");
        assert!(s.owns_attempt(0));
        assert!(!s.running(0));
        let stale = s.clone();
        s.restart();
        assert!(!s.owns_attempt(0));
        assert!(s.prefs.blocked);
        let mut current = stale;
        assert!(
            release(&mut current, |_| Err("storage".into()))
                .prefs
                .blocked
        );
        assert_eq!(current.issue, "storage");
        assert!(!current.running(0));
        current.restart();
        assert_eq!(current.issue, "storage");
        assert!(!current.should_start());
    }
    #[test]
    fn no_capture_by_default_and_no_incidental_mentions() {
        let p = Preferences::default();
        assert!(!p.enabled);
        for word in ["ДЖАРВИС!", " «Джарвис» ", "jarvis."] {
            assert!(matches_word(word, &p.words));
        }
        for text in [
            "",
            "Джарвиса",
            "Скажи эй джарвис",
            "не открывайся, Джарвис",
            "Джарвис, не запустись",
            "Джарвис, открой браузер",
            "Я говорю про Jarvis",
            "Эй Джарвис остановись",
            "откройся, Джарвис, нет",
            "Джарвис и Jarvis",
            "а Jarvis?",
            "Джар-вис",
        ] {
            assert!(!matches_word(text, &p.words));
        }
    }
    #[test]
    fn explicit_calls_accept_either_order_and_preserve_the_configured_word() {
        let words = ["Джарвис", "Jarvis", "Док", "Крипто Док", "Докс", "Доки"].map(String::from);
        for (phrase, expected) in [
            ("Откройся, Джарвис!", "Джарвис"),
            ("Джарвис, запустись.", "Джарвис"),
            ("Эй, Крипто Док!", "Крипто Док"),
            ("Эй, криптодок", "Крипто Док"),
            ("Запусти Джарвис.", "Джарвис"),
            ("Эй, Крипто Док, включись", "Крипто Док"),
            ("Привет, Джарвиз", "Джарвис"),
            ("Откройся, пожалуйста, Jarvis!", "Jarvis"),
            ("Слушай, Док, пожалуйста, проснись", "Док"),
            ("Доки — отзовись!", "Доки"),
            ("Докс, запустись, пожалуйста!", "Докс"),
        ] {
            assert_eq!(matched_word(phrase, &words), Some(expected), "{phrase}");
        }
        assert_eq!(matched_word("криптодок", &["Док".into()]), None);
        for phrase in [
            "доктор",
            "Эй, крипто",
            "Вот Крипто Док",
            "Док не включись",
            "Крипто Доктор",
            "Джарвисом",
            "не надо, Док, откройся",
        ] {
            assert_eq!(matched_word(phrase, &words), None, "{phrase}");
        }
    }
    #[test]
    fn observed_final_consonant_is_scoped_to_the_configured_russian_word() {
        let defaults = Preferences::default();
        assert!(matches_word("Джарвиз.", &defaults.words));
        assert!(!matches_word("Джарвиз", &["Jarvis".into()]));
        assert!(!matches_word("Джарвиз открой", &defaults.words));
        assert!(!matches_word("Джарвин", &defaults.words));
    }

    #[test]
    fn invalid_and_duplicate_entries_are_rejected() {
        for words in [
            vec![],
            vec!["!!"],
            vec!["раз", "РаЗ"],
            vec!["Алёша", "алеша"],
            vec!["Слово"; 17],
            vec!["123"],
            vec!["на"],
        ] {
            assert!(validate(words.into_iter().map(String::from).collect()).is_err());
        }
        assert_eq!(
            validate(vec!["  мой   друг  ".into()]).unwrap(),
            ["мой друг"]
        );
    }
    #[test]
    fn journal_exposes_only_the_matched_configuration_not_a_transcript() {
        let words = vec!["Джарвис".to_string(), "Ключевое слово".to_string()];
        assert_eq!(matched_word("  ДЖАРВИЗ! ", &words), Some("Джарвис"));
        assert_eq!(
            matched_word("ключевое  слово.", &words),
            Some("Ключевое слово")
        );
        assert_eq!(matched_word("личная фраза Джарвис", &words), None);
    }

    #[test]
    fn busy_or_unknown_sample_vetoes_launch() {
        for bad in [Ok(("active", Some(42))), Err("audio_read")] {
            for n in 0..3 {
                let mut count = 0;
                assert_eq!(
                    sample(|| {
                        count += 1;
                        if count == n + 1 {
                            bad
                        } else {
                            Ok(("idle", None))
                        }
                    }),
                    bad
                );
                assert_eq!(count, n + 1);
            }
        }
        for invalid in [("unknown", None), ("inactive", None), ("idle", Some(0))] {
            assert!(sample(|| Ok(invalid)).is_err());
        }
        let mut pid = 1;
        assert_eq!(
            sample(|| {
                pid += 1;
                Ok(("inactive", Some(pid)))
            }),
            Err("audio_changed")
        );
    }
    #[test]
    fn previous_strict_profiles_keep_exact_matching_across_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wake.json");
        let mut p = Preferences::default();
        p.enabled = true;
        p.blocked = true;
        p.quality.mode = "strict".into();
        p.quality.sensitivity = 62;
        assert!(p.quality.check(&p.words).is_err());
        write(&path, &p).unwrap();
        let migrated = read(&path).unwrap();
        assert_eq!(migrated.quality.mode, "balanced");
        assert!(!migrated.quality.corrections);
        assert_eq!(migrated.quality.sensitivity, 62);
        assert!(migrated.enabled && migrated.blocked);
        assert_eq!(migrated.words, p.words);
        write(&path, &migrated).unwrap();
        let saved = read(&path).unwrap();
        assert!(!saved.quality.corrections);
        assert!(
            crate::wake_context::recognize("Эй Джарвиз", &saved.words, true, &saved.quality)
                .is_none()
        );
        assert!(
            crate::wake_context::recognize("Эй Джарвис", &saved.words, true, &saved.quality)
                .is_some()
        );
        p.quality.mode = "sensitive".into();
        write(&path, &p).unwrap();
        let expanded = read(&path).unwrap();
        assert_eq!(expanded.quality.mode, "sensitive");
        assert!(expanded.quality.corrections);
    }

    #[test]
    fn blocked_survives_restart_and_disable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wake.json");
        let p = Preferences {
            enabled: true,
            blocked: true,
            ..Preferences::default()
        };
        write(&path, &p).unwrap();
        let mut s = Status::initial(read(&path).unwrap());
        assert!(!s.running(0));
        s.prefs.enabled = false;
        s.restart();
        s.prefs.enabled = true;
        s.restart();
        assert!(s.prefs.blocked);
        assert!(!s.running(s.generation));
        fs::write(path.clone(), b"{").unwrap();
        assert!(read(&path).is_err());
    }
    #[test]
    fn restored_lock_observes_only_after_connection_and_resumes_after_disable() {
        let mut s = Status::initial(Preferences {
            enabled: true,
            blocked: true,
            ..Default::default()
        });
        assert!(!s.should_start());
        assert!(s.plan_helper(false).is_some());
        s.helper = "connected";
        s.restart();
        assert_eq!((s.phase, s.audio), ("monitoring", "unknown"));
        assert!(s.should_start());
        assert!(!s.running(s.generation));
        let stale = s.generation;
        s.prefs.enabled = false;
        s.restart();
        assert!(!s.should_start());
        s.prefs.enabled = true;
        s.restart();
        assert!(!s.owns_attempt(stale));
        assert!(s.owns_attempt(s.generation));
        s.helper = "unavailable";
        s.restart();
        assert!(!s.should_start());
        assert!(s.plan_helper(true).is_some());
        s.helper = "connected";
        s.restart();
        assert!(s.should_start());
        assert_eq!(s.phase, "monitoring");
        assert!(s.prefs.blocked);
        let next = release(&mut s, |p| {
            assert!(!p.blocked);
            Ok(())
        });
        assert!(next.running(next.generation));
        assert!(!next.owns_attempt(next.generation));
    }

    #[test]
    fn uncertain_scan_closes_gate_but_allows_background_recovery_without_panel() {
        let mut gate = MicGate::default();
        let mut watch = Watch::default();
        let off = Panel::Off(42);
        assert_eq!(gate.candidate(600, off, true, true), None);
        assert_eq!(
            watch.observe(900, off, Err("audio_read")),
            Outcome::Uncertain
        );
        assert_eq!(gate.candidate(900, off, true, false), None);
        assert!(gate.closed);
        for ms in (1200..=9000).step_by(300) {
            assert_eq!(
                watch.observe(ms, Panel::Missing, Err("audio_read")),
                Outcome::Uncertain
            );
            assert_eq!(gate.candidate(ms, off, true, true), None);
        }
        for ms in (9300..12300).step_by(300) {
            assert_eq!(
                watch.observe(ms, Panel::Missing, Ok(("idle", None))),
                Outcome::Wait
            );
        }
        assert_eq!(
            watch.observe(12300, Panel::Missing, Ok(("idle", None))),
            Outcome::Rearm
        );
    }
}
