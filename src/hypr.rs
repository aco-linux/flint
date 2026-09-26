use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::item::{Action, Icon, Item, Kind};

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Workspace {
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Client {
    #[serde(default)]
    pub address: String,
    #[serde(default = "default_true")]
    pub mapped: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub class: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, rename = "focusHistoryID")]
    pub focus_history_id: u32,
    #[serde(default)]
    pub workspace: Option<Workspace>,
    #[serde(default)]
    pub at: [i32; 2],
    #[serde(default)]
    pub size: [i32; 2],
    #[serde(default)]
    pub pid: i32,
    #[serde(default)]
    pub monitor: i64,
    #[serde(default)]
    pub floating: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Monitor {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub width: i32,
    #[serde(default)]
    pub height: i32,
    #[serde(default, rename = "refreshRate")]
    pub refresh_rate: f64,
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default)]
    pub scale: f64,
    #[serde(default)]
    pub focused: bool,
    #[serde(default, rename = "availableModes")]
    pub available_modes: Vec<String>,
}

fn default_true() -> bool {
    true
}

/// Hyprland pushes open / close / focus / title on `.socket2.sock`.
/// We keep `Catalog` current from those events and never poll on a keystroke.
pub fn watch(on_change: impl Fn(Option<String>, Vec<Item>) + Send + 'static) {
    thread::spawn(move || listen(on_change));
}

fn listen(on_change: impl Fn(Option<String>, Vec<Item>)) {
    on_change(None, load_windows());
    let Some(path) = socket2_path() else {
        return;
    };
    let Ok(stream) = UnixStream::connect(&path) else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut last = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(Instant::now);
    while reader.read_line(&mut line).ok().is_some_and(|n| n > 0) {
        if is_window_event(line.trim()) {
            let wait = Duration::from_millis(40).saturating_sub(last.elapsed());
            if !wait.is_zero() {
                thread::sleep(wait);
            }
            on_change(Some(line.trim().to_string()), load_windows());
            last = Instant::now();
        }
        line.clear();
    }
}

/// Ask Hyprland to treat the launcher as a floating window *before* it maps.
/// Post-map float/resize dispatches are what make Flint appear tiled-large and
/// then contract; the static rule has to win on the first frame instead.
pub fn float_launcher() {
    install_float_rule();
}

const BINDS_SNIPPET: &str = include_str!("../share/flint-binds.conf");

/// Copy `share/flint-binds.conf` to `~/.config/hypr/flint-binds.conf` when
/// the Hyprland config dir exists and the file is missing. Never overwrites.
pub fn install_binds_snippet() {
    let Some(config) = dirs::config_dir() else {
        return;
    };
    let _ = write_binds_if_absent(&config.join("hypr"));
}

pub fn write_binds_if_absent(hypr_dir: &Path) -> bool {
    if !hypr_dir.is_dir() {
        return false;
    }
    let dest = hypr_dir.join("flint-binds.conf");
    if dest.exists() {
        return false;
    }
    fs::write(&dest, BINDS_SNIPPET).is_ok()
}

pub fn install_float_rule() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if !running() {
            return;
        }
        // Hyprland has shipped three rule syntaxes. Try the newest first and
        // stop at the first one the running compositor accepts, so the rule is
        // in place before the launcher maps on 0.55+ (Lua), 0.53–0.54 (v3
        // `windowrule`) and older (`windowrulev2`) alike.
        for request in float_rule_requests(crate::APP_ID, crate::WINDOW_WIDTH, crate::WINDOW_HEIGHT)
        {
            if request.iter().all(|command| command_ok(command)) {
                return;
            }
        }
        eprintln!("flint: Hyprland rejected every float-rule syntax; see share/hyprland.conf");
    });
}

/// One entry per Hyprland config dialect, newest first. Each entry is the list
/// of socket commands that together float, center, size and un-animate Flint.
/// Class and initial class are both matched: GTK can set app_id after the
/// first commit, and static rules only apply at map time.
pub(crate) fn float_rule_requests(class: &str, width: i32, height: i32) -> Vec<Vec<String>> {
    let regex = format!("^({})$", class.replace('.', "\\."));
    // Lua string literals need the regex backslash escaped once more.
    let lua_regex = regex.replace('\\', "\\\\");
    let lua = [("flint-float", "class"), ("flint-float-initial", "initial_class")]
        .iter()
        .map(|(name, prop)| {
            format!(
                r#"eval hl.window_rule({{ name = "{name}", match = {{ {prop} = "{lua_regex}" }}, float = true, center = true, size = {{{width}, {height}}}, no_anim = true }})"#
            )
        })
        .collect();
    let v3 = ["class", "initial_class"]
        .iter()
        .map(|prop| {
            format!(
                "keyword windowrule match:{prop} {regex}, float on, center on, size {width} {height}, no_anim on"
            )
        })
        .collect();
    let v2 = ["class", "initialClass"]
        .iter()
        .flat_map(|prop| {
            [
                "float",
                "center",
                &format!("size {width} {height}"),
                "noanim",
            ]
            .map(|effect| format!("keyword windowrulev2 {effect}, {prop}:{regex}"))
        })
        .collect();
    vec![lua, v3, v2]
}

/// True when a Hyprland instance socket is reachable. Everything else in this
/// module is a no-op without one, so GNOME / KDE / Sway never fork `hyprctl`.
pub fn running() -> bool {
    command_socket_path().is_some()
}

fn command_ok(command: &str) -> bool {
    command_socket_json(command).is_some_and(|bytes| {
        String::from_utf8_lossy(&bytes)
            .trim()
            .eq_ignore_ascii_case("ok")
    })
}

pub fn load_windows() -> Vec<Item> {
    let mut clients = clients();
    clients.sort_by_key(|c| c.focus_history_id);

    clients
        .into_iter()
        .filter(|c| c.mapped && !c.hidden && !c.address.is_empty())
        .filter(|c| !is_launcher_class(&c.class))
        .map(|c| {
            let workspace = c.workspace.as_ref().map(|w| w.name.as_str()).unwrap_or("?");
            let title = if c.title.is_empty() {
                c.class.clone()
            } else {
                c.title.clone()
            };
            Item {
                id: format!("win:{}", c.address),
                title,
                subtitle: format!("{} · workspace {workspace}", display_class(&c.class)),
                keywords: c.class.clone(),
                kind: Kind::Window,
                icon: Icon::Name(guess_icon(&c.class)),
                action: Action::FocusWindow { address: c.address },
            }
        })
        .collect()
}

pub(crate) fn is_launcher_class(class: &str) -> bool {
    let class = class.trim();
    class.eq_ignore_ascii_case("flint")
        || class.eq_ignore_ascii_case("dev.flint.launcher")
        || class.eq_ignore_ascii_case("rayblast")
        || class.eq_ignore_ascii_case("dev.rayblast.Launcher")
}

pub(crate) fn clients() -> Vec<Client> {
    parse_clients(&json_cmd("j/clients", &["clients", "-j"]))
}

pub(crate) fn monitors() -> Vec<Monitor> {
    parse_monitors(&json_cmd("j/monitors", &["monitors", "-j"]))
}

pub(crate) fn parse_clients(raw: &[u8]) -> Vec<Client> {
    serde_json::from_slice(raw).unwrap_or_default()
}

pub(crate) fn parse_monitors(raw: &[u8]) -> Vec<Monitor> {
    serde_json::from_slice(raw).unwrap_or_default()
}

pub(crate) fn client_by_address<'a>(clients: &'a [Client], address: &str) -> Option<&'a Client> {
    clients.iter().find(|c| c.address == address)
}

pub(crate) fn focused_monitor(monitors: &[Monitor]) -> Option<&Monitor> {
    monitors
        .iter()
        .find(|m| m.focused)
        .or_else(|| monitors.first())
}

pub(crate) fn monitor_for<'a>(client: &Client, monitors: &'a [Monitor]) -> Option<&'a Monitor> {
    monitors
        .iter()
        .find(|m| m.id == client.monitor)
        .or_else(|| {
            monitors.iter().find(|m| {
                let x = client.at[0];
                let y = client.at[1];
                x >= m.x && y >= m.y && x < m.x + m.width && y < m.y + m.height
            })
        })
}

pub(crate) fn neighbor_monitor<'a>(
    monitors: &'a [Monitor],
    current: &Monitor,
    dir: i32,
) -> Option<&'a Monitor> {
    if monitors.is_empty() {
        return None;
    }
    let mut order: Vec<&Monitor> = monitors.iter().collect();
    order.sort_by_key(|m| (m.x, m.y, m.id));
    let idx = order.iter().position(|m| m.id == current.id)?;
    let len = order.len() as i32;
    let next = (idx as i32 + dir).rem_euclid(len) as usize;
    Some(order[next])
}

pub(crate) fn target_client<'a>(
    clients: &'a [Client],
    address: Option<&str>,
) -> Option<&'a Client> {
    if let Some(address) = address
        && let Some(client) = client_by_address(clients, address)
        && client.mapped
        && !client.hidden
        && !is_launcher_class(&client.class)
    {
        return Some(client);
    }
    let mut ranked: Vec<&Client> = clients
        .iter()
        .filter(|c| c.mapped && !c.hidden && !c.address.is_empty() && !is_launcher_class(&c.class))
        .collect();
    ranked.sort_by_key(|c| c.focus_history_id);
    ranked.into_iter().next()
}

/// Class and title of the window that had focus before Flint (skip the launcher).
pub fn focused_window() -> Option<(String, String)> {
    let clients = clients();
    target_client(&clients, None).map(|c| (c.class.clone(), c.title.clone()))
}

/// Size the launcher on the compositor side. Runs on a worker thread and keeps
/// only the latest request, so typing never waits on a Hyprland round-trip and
/// a burst of keystrokes costs one resize, not one per key.
pub fn resize_launcher(width: i32, height: i32) {
    static WORKER: std::sync::OnceLock<Option<std::sync::mpsc::Sender<(i32, i32)>>> =
        std::sync::OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        if !running() {
            return None;
        }
        let (tx, rx) = std::sync::mpsc::channel::<(i32, i32)>();
        thread::spawn(move || {
            let mut last = None;
            while let Ok(mut size) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    size = newer;
                }
                // Forget the size when the launcher is not mapped: Hyprland's
                // map-time rule resets it, so the next request must go through.
                if last != Some(size) {
                    last = resize_now(size.0, size.1).then_some(size);
                }
            }
        });
        Some(tx)
    });
    if let Some(tx) = worker {
        let _ = tx.send((width.max(320), height.max(240)));
    }
}

fn resize_now(width: i32, height: i32) -> bool {
    // Match by address, never by class: Settings shares the launcher's app id,
    // and a class selector would resize whichever of the two Hyprland finds first.
    let clients = clients();
    let Some(client) = launcher_client(&clients) else {
        return false;
    };
    dispatch(&format!(
        "resizewindowpixel exact {width} {height},address:{}",
        client.address
    ))
}

pub(crate) fn launcher_client(clients: &[Client]) -> Option<&Client> {
    clients.iter().find(|c| {
        c.mapped
            && !c.hidden
            && is_launcher_class(&c.class)
            && c.title == "Flint"
            && !c.address.is_empty()
    })
}

/// Which dispatch syntax the running Hyprland accepted last:
/// 0 = unknown, 1 = classic `dispatch name args`, 2 = Lua (`hl.dsp.*`, 0.55+).
static DIALECT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Run a classic dispatcher spec (`focuswindow address:0x…`). On Hyprland 0.55+
/// with a Lua config the classic syntax is rejected, so the spec is translated
/// to the matching `hl.dsp.*` call. The dialect that worked is remembered so
/// later calls take one round-trip.
pub(crate) fn dispatch(spec: &str) -> bool {
    use std::sync::atomic::Ordering;
    if !running() {
        return false;
    }
    let classic = format!("dispatch {spec}");
    let lua = lua_dispatch(spec).map(|call| format!("eval hl.dispatch({call})"));
    let order: [Option<&String>; 2] = if DIALECT.load(Ordering::Relaxed) == 2 {
        [lua.as_ref(), Some(&classic)]
    } else {
        [Some(&classic), lua.as_ref()]
    };
    for command in order.into_iter().flatten() {
        if command_ok(command) {
            let dialect = if command == &classic { 1 } else { 2 };
            DIALECT.store(dialect, Ordering::Relaxed);
            return true;
        }
    }
    false
}

/// Translate the classic dispatchers Flint uses into Hyprland 0.55 Lua calls.
/// Unknown dispatchers return `None` and are only tried in classic form.
pub(crate) fn lua_dispatch(spec: &str) -> Option<String> {
    let spec = spec.trim();
    let (name, args) = spec.split_once(char::is_whitespace).unwrap_or((spec, ""));
    let args = args.trim();
    // `a b c,address:0x1` → (["a","b","c"], Some("address:0x1"))
    let (params, window) = match args.rsplit_once(',') {
        Some((params, window)) => (params.trim(), Some(window.trim())),
        None if args.starts_with("address:") || args.starts_with("class:") => ("", Some(args)),
        None => (args, None),
    };
    let words: Vec<&str> = params.split_whitespace().collect();
    let win = |extra: &str| -> String {
        let mut fields = Vec::new();
        if let Some(window) = window {
            fields.push(format!("window = {}", lua_str(window)));
        }
        if !extra.is_empty() {
            fields.push(extra.to_string());
        }
        format!("{{ {} }}", fields.join(", "))
    };
    let int = |s: &str| s.parse::<i64>().ok();
    Some(match (name, words.as_slice()) {
        ("focuswindow", []) => format!("hl.dsp.focus({})", win("")),
        ("closewindow", []) => format!("hl.dsp.window.close({})", win("")),
        ("setfloating", []) => format!("hl.dsp.window.float({})", win("action = \"enable\"")),
        ("togglefloating", []) => format!("hl.dsp.window.float({})", win("action = \"toggle\"")),
        ("resizewindowpixel", ["exact", w, h]) => format!(
            "hl.dsp.window.resize({})",
            win(&format!("x = {}, y = {}", int(w)?, int(h)?))
        ),
        ("movewindowpixel", ["exact", x, y]) => format!(
            "hl.dsp.window.move({})",
            win(&format!("x = {}, y = {}", int(x)?, int(y)?))
        ),
        ("movewindow", [monitor]) => {
            let monitor = monitor.strip_prefix("mon:")?;
            format!(
                "hl.dsp.window.move({})",
                win(&format!("monitor = {}", lua_str(monitor)))
            )
        }
        ("fullscreenstate", [internal, client]) => format!(
            "hl.dsp.window.fullscreen_state({})",
            win(&format!(
                "internal = {}, client = {}",
                int(internal)?,
                int(client)?
            ))
        ),
        ("fullscreen", ["1"]) => {
            format!("hl.dsp.window.fullscreen({})", win("mode = \"maximized\""))
        }
        ("fullscreen", [] | ["0"]) => format!("hl.dsp.window.fullscreen({})", win("")),
        _ => return None,
    })
}

fn lua_str(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

pub(crate) fn keyword(spec: &str) -> bool {
    if !running() {
        return false;
    }
    if command_ok(&format!("keyword {spec}")) {
        return true;
    }
    Command::new("hyprctl")
        .args(["keyword", spec])
        .status()
        .ok()
        .is_some_and(|s| s.success())
}

pub(crate) fn parse_mode(raw: &str) -> Option<(u32, u32, f64)> {
    let raw = raw.trim().trim_end_matches("Hz").trim();
    if raw.is_empty() {
        return None;
    }
    let (wh, rate) = match raw.split_once('@') {
        Some((wh, rate)) => (wh.trim(), rate.trim().parse().ok()?),
        None => (raw, 60.0),
    };
    let (w, h) = wh.split_once('x')?;
    let w: u32 = w.trim().parse().ok()?;
    let h: u32 = h.trim().parse().ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h, rate))
}

pub(crate) fn format_monitor_keyword(mon: &Monitor, width: u32, height: u32, rate: f64) -> String {
    let rate = if (rate.fract() - 0.0).abs() < 0.05 {
        format!("{rate:.0}")
    } else {
        format!("{rate:.2}")
    };
    let scale = if (mon.scale - 0.0).abs() < f64::EPSILON || (mon.scale - 1.0).abs() < 0.001 {
        "1".into()
    } else {
        format!("{}", mon.scale)
    };
    format!(
        "{},{width}x{height}@{rate},{}x{},{scale}",
        mon.name, mon.x, mon.y
    )
}

pub(crate) fn resolution_items_from(monitors: &[Monitor]) -> Vec<Item> {
    let mut items = Vec::new();
    for mon in monitors {
        if mon.name.is_empty() || mon.width <= 0 || mon.height <= 0 {
            continue;
        }
        let mut seen = HashSet::new();
        let mut modes = Vec::new();
        for raw in &mon.available_modes {
            if let Some((w, h, hz)) = parse_mode(raw)
                && seen.insert((w, h))
            {
                modes.push((w, h, hz));
            }
        }
        let fallback_rate = if mon.refresh_rate > 1.0 {
            mon.refresh_rate
        } else {
            60.0
        };
        for (w, h) in [(1920u32, 1080u32), (2560, 1440), (3840, 2160), (1280, 720)] {
            if seen.insert((w, h)) {
                modes.push((w, h, fallback_rate));
            }
        }
        for (w, h, hz) in modes {
            let spec = format_monitor_keyword(mon, w, h, hz);
            items.push(Item {
                id: format!("cmd:res-{}-{w}x{h}", mon.name),
                title: format!("{} · {w}×{h}", mon.name),
                subtitle: format!("Set display resolution @ {:.0} Hz", hz),
                keywords: format!("resolution display monitor {w}x{h} {}", mon.name),
                kind: Kind::Command,
                icon: Icon::Name("video-display".into()),
                action: Action::SetResolution { spec },
            });
        }
    }
    items
}

pub fn resolution_items() -> Vec<Item> {
    resolution_items_from(&monitors())
}

fn json_cmd(socket: &str, hyprctl_args: &[&str]) -> Vec<u8> {
    if !running() {
        return Vec::new();
    }
    if let Some(bytes) = command_socket_json(socket) {
        return bytes;
    }
    let output = Command::new("hyprctl").args(hyprctl_args).output().ok();
    match output {
        Some(output) if output.status.success() => output.stdout,
        _ => Vec::new(),
    }
}

fn command_socket_json(command: &str) -> Option<Vec<u8>> {
    let path = command_socket_path()?;
    let mut stream = UnixStream::connect(path).ok()?;
    stream.write_all(command.as_bytes()).ok()?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).ok()?;
    if buf.is_empty() {
        return None;
    }
    Some(buf)
}

pub fn is_window_event(line: &str) -> bool {
    matches!(
        event_name(line),
        "openwindow"
            | "closewindow"
            | "activewindow"
            | "activewindowv2"
            | "movewindow"
            | "movewindowv2"
            | "windowtitle"
            | "windowtitlev2"
            | "changefloatingmode"
            | "fullscreen"
            | "minimize"
            | "urgent"
            | "moveintogroup"
            | "moveoutofgroup"
    )
}

pub fn event_name(line: &str) -> &str {
    line.split(">>").next().unwrap_or("").trim()
}

/// closewindow always; activewindow only when the focused class is Flint.
pub fn should_restore_media(line: &str) -> bool {
    match event_name(line) {
        "closewindow" => true,
        "activewindow" => active_class(line).is_some_and(is_launcher_class),
        _ => false,
    }
}

fn active_class(line: &str) -> Option<&str> {
    let rest = line.split_once(">>")?.1;
    let class = rest.split(',').next()?.trim();
    (!class.is_empty()).then_some(class)
}

fn instance_dir() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_RUNTIME_DIR")?;
    let hypr = Path::new(&xdg).join("hypr");
    if let Ok(his) = std::env::var("HYPRLAND_INSTANCE_SIGNATURE") {
        let dir = hypr.join(his);
        if dir.exists() {
            return Some(dir);
        }
    }
    let mut found = None;
    for entry in std::fs::read_dir(hypr).ok()? {
        let path = entry.ok()?.path();
        if path.join(".socket2.sock").exists() {
            if found.is_some() {
                return None;
            }
            found = Some(path);
        }
    }
    found
}

fn socket2_path() -> Option<PathBuf> {
    instance_dir().map(|dir| dir.join(".socket2.sock"))
}

fn command_socket_path() -> Option<PathBuf> {
    instance_dir().map(|dir| dir.join(".socket.sock"))
}

fn display_class(class: &str) -> String {
    class.rsplit(['.', ' ']).next().unwrap_or(class).to_string()
}

fn guess_icon(class: &str) -> String {
    let last = class.rsplit(['.', ' ']).next().unwrap_or(class);
    last.to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{
        float_rule_requests, format_monitor_keyword, is_launcher_class, is_window_event,
        launcher_client, lua_dispatch, neighbor_monitor, parse_clients, parse_mode, parse_monitors,
        resolution_items_from, should_restore_media, target_client,
    };

    #[test]
    fn float_rule_covers_lua_v3_and_v2_dialects() {
        let requests = float_rule_requests("dev.flint.launcher", 980, 400);
        assert_eq!(requests.len(), 3, "Lua, windowrule v3, windowrulev2");
        let lua = &requests[0];
        assert!(lua.iter().all(|c| c.starts_with("eval hl.window_rule(")));
        assert!(lua[0].contains(r#"class = "^(dev\\.flint\\.launcher)$""#));
        assert!(lua[1].contains("initial_class ="));
        assert!(lua[0].contains("size = {980, 400}") && lua[0].contains("no_anim = true"));
        assert_eq!(
            requests[1][0],
            r"keyword windowrule match:class ^(dev\.flint\.launcher)$, float on, center on, size 980 400, no_anim on"
        );
        assert!(requests[1][1].contains("match:initial_class "));
        assert!(
            requests[2].contains(
                &r"keyword windowrulev2 float, class:^(dev\.flint\.launcher)$".to_string()
            )
        );
        assert!(
            requests[2].contains(
                &r"keyword windowrulev2 size 980 400, initialClass:^(dev\.flint\.launcher)$"
                    .to_string()
            )
        );
        assert!(
            requests[2]
                .iter()
                .any(|c| c.starts_with("keyword windowrulev2 noanim,"))
        );
    }

    #[test]
    fn classic_dispatchers_translate_to_lua() {
        assert_eq!(
            lua_dispatch("focuswindow address:0xabc").as_deref(),
            Some(r#"hl.dsp.focus({ window = "address:0xabc" })"#)
        );
        assert_eq!(
            lua_dispatch("closewindow address:0x1").as_deref(),
            Some(r#"hl.dsp.window.close({ window = "address:0x1" })"#)
        );
        assert_eq!(
            lua_dispatch("resizewindowpixel exact 980 612,address:0x1").as_deref(),
            Some(r#"hl.dsp.window.resize({ window = "address:0x1", x = 980, y = 612 })"#)
        );
        assert_eq!(
            lua_dispatch("movewindowpixel exact 10 -20,address:0x1").as_deref(),
            Some(r#"hl.dsp.window.move({ window = "address:0x1", x = 10, y = -20 })"#)
        );
        assert_eq!(
            lua_dispatch("setfloating address:0x1").as_deref(),
            Some(r#"hl.dsp.window.float({ window = "address:0x1", action = "enable" })"#)
        );
        assert_eq!(
            lua_dispatch("movewindow mon:DP-1,address:0x1").as_deref(),
            Some(r#"hl.dsp.window.move({ window = "address:0x1", monitor = "DP-1" })"#)
        );
        assert_eq!(
            lua_dispatch("movewindow mon:+1").as_deref(),
            Some(r#"hl.dsp.window.move({ monitor = "+1" })"#)
        );
        assert_eq!(
            lua_dispatch("fullscreenstate 1 0").as_deref(),
            Some(r#"hl.dsp.window.fullscreen_state({ internal = 1, client = 0 })"#)
        );
        assert_eq!(
            lua_dispatch("fullscreen 1").as_deref(),
            Some(r#"hl.dsp.window.fullscreen({ mode = "maximized" })"#)
        );
        assert!(lua_dispatch("resizewindowpixel exact wide 1,address:0x1").is_none());
        assert!(
            lua_dispatch("exec rm -rf ~").is_none(),
            "unknown dispatchers stay classic-only"
        );
    }

    #[test]
    fn launcher_client_skips_settings_window() {
        let clients = parse_clients(
            br#"[
                {"address":"0x1","class":"dev.flint.launcher","title":"Flint Settings","mapped":true},
                {"address":"0x2","class":"dev.flint.launcher","title":"Flint","mapped":true}
            ]"#,
        );
        assert_eq!(
            launcher_client(&clients).map(|c| c.address.as_str()),
            Some("0x2")
        );
    }

    #[test]
    fn hyprland_snippet_floats_a_resizable_launcher() {
        let conf = include_str!("../share/hyprland.conf");
        assert!(
            conf.contains("dev.flint.launcher"),
            "window rules must match APP_ID"
        );
        assert!(
            conf.contains("float = true") || conf.contains("float"),
            "launcher must float, not tile"
        );
        assert!(conf.contains("center"));
        assert!(
            conf.contains(&crate::WINDOW_WIDTH.to_string())
                && conf.contains(&crate::WINDOW_HEIGHT.to_string()),
            "finite size, not a maximized tile"
        );
        assert!(
            conf.contains("no_anim") || conf.contains("noanim"),
            "float must apply on the first frame, not animate tile→float"
        );
        assert!(conf.contains("initial_class") || conf.contains("initialClass"));
        assert!(conf.contains(crate::APP_ID));
    }

    #[test]
    fn flint_binds_snippet_is_sourced_not_installed() {
        let conf = include_str!("../share/flint-binds.conf");
        assert!(conf.contains("source = ~/.config/hypr/flint-binds.conf"));
        assert!(conf.contains("flint --files"));
        assert!(conf.contains("flint --windows"));
        assert!(conf.contains("flint --clipboard"));
        assert!(conf.contains("Start focus 25m") || conf.contains("start focus"));
        assert!(conf.contains("Dictate to focused app") || conf.contains("dictate"));
        assert!(
            conf.lines()
                .filter(|l| l.trim_start().starts_with("bind"))
                .all(|l| l.trim_start().starts_with('#')),
            "binds must stay commented so sourcing is a no-op"
        );
        let hypr = include_str!("../share/hyprland.conf");
        assert!(hypr.contains("source = ~/.config/hypr/flint-binds.conf"));
    }

    #[test]
    fn write_binds_if_absent_does_not_overwrite() {
        let dir = std::env::temp_dir().join(format!("flint-hypr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(super::write_binds_if_absent(&dir));
        let path = dir.join("flint-binds.conf");
        std::fs::write(&path, "keep-me").unwrap();
        assert!(!super::write_binds_if_absent(&dir));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "keep-me");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!super::write_binds_if_absent(&dir));
    }

    #[test]
    fn hyper_key_is_documented_not_shipped() {
        let keyd = include_str!("../share/keyd-hyper.conf");
        assert!(keyd.contains("keyd"));
        assert!(keyd.contains("kanata"));
        assert!(keyd.contains("overload(hyper, capslock)"));
        assert!(
            !keyd.lines().any(|l| l.trim_start().starts_with("bind")),
            "do not ship compositor binds from the remapper snippet"
        );
    }

    #[test]
    fn window_events_are_the_ones_that_change_the_list() {
        assert!(is_window_event("openwindow>>0x1,1,kitty,term"));
        assert!(is_window_event("closewindow>>0x1"));
        assert!(is_window_event("activewindow>>firefox,GitHub"));
        assert!(is_window_event("windowtitlev2>>0x1,new title"));
        assert!(!is_window_event("workspace>>2"));
        assert!(!is_window_event("ready>>"));
        assert!(!is_window_event(""));
    }

    #[test]
    fn media_restore_on_closewindow_or_flint_focus() {
        assert!(should_restore_media("closewindow>>0x1"));
        assert!(should_restore_media(
            "activewindow>>dev.flint.launcher,Flint"
        ));
        assert!(!should_restore_media("activewindow>>mpv,clip.mp4"));
        assert!(!should_restore_media("openwindow>>0x2,1,mpv,clip"));
        assert!(!should_restore_media("activewindowv2>>0x1"));
    }

    const MONITORS: &str = r#"[
      {
        "id": 0,
        "name": "DP-1",
        "width": 1920,
        "height": 1080,
        "refreshRate": 60.0,
        "x": 0,
        "y": 0,
        "scale": 1.0,
        "focused": true,
        "availableModes": ["1920x1080@60.00Hz", "1280x720@60.00Hz"]
      },
      {
        "id": 1,
        "name": "HDMI-A-1",
        "width": 2560,
        "height": 1440,
        "refreshRate": 144.0,
        "x": 1920,
        "y": 0,
        "scale": 1.0,
        "focused": false,
        "availableModes": ["2560x1440@144.00Hz"]
      }
    ]"#;

    const CLIENTS: &str = r#"[
      {
        "address": "0xaaa",
        "mapped": true,
        "hidden": false,
        "at": [100, 100],
        "size": [800, 600],
        "workspace": {"id": 1, "name": "1"},
        "floating": true,
        "monitor": 0,
        "class": "firefox",
        "title": "Mozilla Firefox",
        "pid": 4242,
        "focusHistoryID": 1
      },
      {
        "address": "0xflint",
        "mapped": true,
        "at": [200, 200],
        "size": [980, 720],
        "monitor": 0,
        "class": "dev.flint.launcher",
        "title": "Flint",
        "pid": 99,
        "focusHistoryID": 0
      }
    ]"#;

    #[test]
    fn parses_monitors_and_clients_from_hyprctl_json() {
        let monitors = parse_monitors(MONITORS.as_bytes());
        assert_eq!(monitors.len(), 2);
        assert_eq!(monitors[0].name, "DP-1");
        assert_eq!(monitors[0].available_modes.len(), 2);
        let clients = parse_clients(CLIENTS.as_bytes());
        assert_eq!(clients.len(), 2);
        assert_eq!(clients[0].pid, 4242);
        assert_eq!(clients[0].at, [100, 100]);
        assert_eq!(clients[0].size, [800, 600]);
        assert!(is_launcher_class(&clients[1].class));
    }

    #[test]
    fn target_skips_flint_and_uses_focus_history() {
        let clients = parse_clients(CLIENTS.as_bytes());
        let target = target_client(&clients, None).expect("firefox");
        assert_eq!(target.address, "0xaaa");
        assert_eq!(
            target_client(&clients, Some("0xflint")).map(|c| c.address.as_str()),
            Some("0xaaa"),
            "flint is never the layout target — fall back to the focused client"
        );
        assert_eq!(
            target_client(&clients, Some("0xaaa")).map(|c| c.class.as_str()),
            Some("firefox")
        );
    }

    #[test]
    fn next_and_prev_monitor_wrap() {
        let monitors = parse_monitors(MONITORS.as_bytes());
        let next = neighbor_monitor(&monitors, &monitors[0], 1).expect("hdmi");
        assert_eq!(next.name, "HDMI-A-1");
        let prev = neighbor_monitor(&monitors, &monitors[0], -1).expect("wrap");
        assert_eq!(prev.name, "HDMI-A-1");
        let back = neighbor_monitor(&monitors, &monitors[1], 1).expect("wrap dp");
        assert_eq!(back.name, "DP-1");
    }

    #[test]
    fn mode_parser_table() {
        let cases = [
            ("1920x1080@60.00Hz", Some((1920, 1080, 60.0))),
            ("2560x1440@144Hz", Some((2560, 1440, 144.0))),
            ("1280x720", Some((1280, 720, 60.0))),
            ("", None),
            ("not-a-mode", None),
        ];
        for (raw, want) in cases {
            let got = parse_mode(raw);
            match want {
                Some((w, h, hz)) => {
                    let (gw, gh, ghz) = got.expect(raw);
                    assert_eq!((gw, gh), (w, h), "{raw}");
                    assert!((ghz - hz).abs() < 0.01, "{raw}");
                }
                None => assert!(got.is_none(), "{raw}"),
            }
        }
    }

    #[test]
    fn resolution_items_include_available_and_common_modes() {
        let monitors = parse_monitors(MONITORS.as_bytes());
        let items = resolution_items_from(&monitors);
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert!(ids.contains(&"cmd:res-DP-1-1920x1080"));
        assert!(ids.contains(&"cmd:res-DP-1-1280x720"));
        assert!(ids.contains(&"cmd:res-DP-1-2560x1440"));
        assert!(ids.contains(&"cmd:res-DP-1-3840x2160"));
        assert!(ids.contains(&"cmd:res-HDMI-A-1-2560x1440"));
        assert!(
            ids.iter()
                .filter(|id| **id == "cmd:res-DP-1-1920x1080")
                .count()
                == 1
        );
        let spec = format_monitor_keyword(&monitors[0], 1920, 1080, 60.0);
        assert_eq!(spec, "DP-1,1920x1080@60,0x0,1");
        assert!(items.iter().any(|i| matches!(
            &i.action,
            crate::item::Action::SetResolution { spec } if spec == "DP-1,1920x1080@60,0x0,1"
        )));
    }
}
