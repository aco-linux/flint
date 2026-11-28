use std::cell::RefCell;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::gio::prelude::{FileExt, FileMonitorExt};
use gtk4::{gio, glib};

use crate::item::{Action, Icon, Item, Kind};

/// Desktop entry directories in XDG precedence order (user overrides win over system).
pub fn app_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    };
    if let Ok(data) = std::env::var("XDG_DATA_HOME")
        && !data.trim().is_empty()
    {
        push_unique(PathBuf::from(data).join("applications"));
    }
    if let Some(home) = dirs::home_dir() {
        push_unique(home.join(".local/share/applications"));
        push_unique(home.join(".local/share/flatpak/exports/share/applications"));
    }
    if let Ok(data_dirs) = std::env::var("XDG_DATA_DIRS") {
        for dir in data_dirs.split(':').filter(|s| !s.trim().is_empty()) {
            push_unique(PathBuf::from(dir).join("applications"));
        }
    }
    push_unique(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    push_unique(PathBuf::from("/usr/local/share/applications"));
    push_unique(PathBuf::from("/usr/share/applications"));
    dirs
}

pub fn load_apps() -> Vec<Item> {
    load_apps_from(&app_dirs())
}

pub fn load_apps_from(dirs: &[PathBuf]) -> Vec<Item> {
    let mut apps = Vec::new();
    let mut seen = HashSet::new();
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let id = format!("app:{file_name}");
            // XDG precedence: the first directory containing this desktop ID owns it,
            // even if that override sets `NoDisplay=true` or `Hidden=true`.
            if !seen.insert(id) {
                continue;
            }
            if let Some(app) = parse_desktop(&path) {
                apps.push(app);
            }
        }
    }
    apps.sort_by_key(|app| app.title.to_lowercase());
    apps
}

/// Watches desktop entry directories so newly installed apps / Omarchy webapps
/// appear live without restarting Flint (zero polling).
pub struct AppWatcher {
    _monitors: Vec<gio::FileMonitor>,
}

impl AppWatcher {
    pub fn start(on_change: Rc<dyn Fn()>) -> Self {
        let pending = Rc::new(RefCell::new(false));
        let mut monitors = Vec::new();
        for dir in app_dirs() {
            if !dir.is_dir() {
                continue;
            }
            let file = gio::File::for_path(&dir);
            let Ok(mon) =
                file.monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
            else {
                continue;
            };
            let pending = pending.clone();
            let on_change = on_change.clone();
            mon.connect_changed(move |_, _, _, event| {
                if !matches!(
                    event,
                    gio::FileMonitorEvent::Changed
                        | gio::FileMonitorEvent::ChangesDoneHint
                        | gio::FileMonitorEvent::Created
                        | gio::FileMonitorEvent::Deleted
                        | gio::FileMonitorEvent::MovedIn
                        | gio::FileMonitorEvent::MovedOut
                        | gio::FileMonitorEvent::Renamed
                ) {
                    return;
                }
                if *pending.borrow() {
                    return;
                }
                *pending.borrow_mut() = true;
                let pending = pending.clone();
                let on_change = on_change.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
                    *pending.borrow_mut() = false;
                    on_change();
                });
            });
            monitors.push(mon);
        }
        Self {
            _monitors: monitors,
        }
    }
}

fn parse_desktop(path: &Path) -> Option<Item> {
    let text = fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut name: Option<String> = None;
    let mut comment = String::new();
    let mut generic = String::new();
    let mut keywords = String::new();
    let mut wm_class = String::new();
    let mut exec = String::new();
    let mut icon = Icon::None;
    let mut no_display = false;
    let mut hidden = false;
    let mut is_app = true;
    let mut try_exec: Option<String> = None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "Type" => is_app = value == "Application",
            "Name" => name = Some(value.to_string()),
            "Comment" => comment = value.to_string(),
            "GenericName" => generic = value.to_string(),
            "Keywords" => keywords = value.replace(';', " "),
            "StartupWMClass" => wm_class = value.to_string(),
            "Exec" => exec = value.to_string(),
            "Icon" => {
                icon = if value.starts_with('/') {
                    Icon::Path(PathBuf::from(value))
                } else {
                    Icon::Name(value.to_string())
                };
            }
            "NoDisplay" => no_display = value.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = value.eq_ignore_ascii_case("true"),
            "TryExec" => try_exec = Some(value.to_string()),
            _ => {}
        }
    }

    if !is_app || no_display || hidden {
        return None;
    }
    let name = name.filter(|n| !n.is_empty())?;
    if let Some(bin) = try_exec {
        let bin = bin.split_whitespace().next().unwrap_or(&bin);
        if !bin.is_empty() && !command_exists(bin) {
            return None;
        }
    }

    let subtitle = if !comment.is_empty() {
        comment
    } else if !generic.is_empty() {
        generic.clone()
    } else {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Application")
            .to_string()
    };

    let id = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("app")
        .to_string();

    // Enrich searchable keywords with Exec binary stem, GenericName, StartupWMClass,
    // and desktop file stem so `code` finds Visual Studio Code, `foot` finds Terminal, etc.
    let mut extra_kw: Vec<String> = Vec::new();
    if !keywords.is_empty() {
        extra_kw.push(keywords);
    }
    if !generic.is_empty() {
        extra_kw.push(generic);
    }
    if !wm_class.is_empty() {
        extra_kw.push(wm_class);
    }
    if let Some(bin) = extract_exec_binary(&exec) {
        extra_kw.push(bin);
    }
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
        extra_kw.push(stem.to_string());
    }

    Some(Item {
        id: format!("app:{id}"),
        title: name,
        subtitle,
        keywords: extra_kw.join(" "),
        kind: Kind::App,
        icon,
        action: Action::LaunchDesktop {
            path: path.to_path_buf(),
        },
    })
}

/// Extract the primary executable name from a `.desktop` `Exec=` line,
/// skipping common wrappers (`env`, `uwsm`, `uwsm-app`, `flatpak run`).
fn extract_exec_binary(exec: &str) -> Option<String> {
    let mut tokens = exec.split_whitespace().peekable();
    while let Some(raw) = tokens.next() {
        let tok = raw.trim_matches(['"', '\'']);
        if tok.is_empty() || tok.starts_with('%') || tok == "--" {
            continue;
        }
        // Skip env VAR=VAL assignments
        if tok.contains('=') && !tok.starts_with('/') {
            continue;
        }
        let base = Path::new(tok)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(tok);
        if matches!(
            base,
            "env" | "uwsm" | "uwsm-app" | "omarchy-launch-or-focus" | "setsid"
        ) {
            continue;
        }
        if base == "flatpak" {
            if tokens.peek().is_some_and(|next| *next == "run") {
                let _ = tokens.next();
            }
            continue;
        }
        if base.starts_with('-') {
            continue;
        }
        return Some(base.to_string());
    }
    None
}

fn command_exists(bin: &str) -> bool {
    crate::paths::which(bin)
}

#[cfg(test)]
mod tests {
    use super::{command_exists, extract_exec_binary, load_apps_from};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn sh_exists() {
        assert!(command_exists("sh"));
    }

    #[test]
    fn extracts_binary_through_wrappers() {
        assert_eq!(
            extract_exec_binary("/usr/bin/code --unity-launch %F").as_deref(),
            Some("code")
        );
        assert_eq!(
            extract_exec_binary("env GDK_BACKEND=wayland uwsm-app -- foot").as_deref(),
            Some("foot")
        );
        assert_eq!(
            extract_exec_binary("flatpak run com.spotify.Client %U").as_deref(),
            Some("com.spotify.Client")
        );
    }

    #[test]
    fn user_desktop_overrides_system_including_nodisplay() {
        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("flint-desktop-{uniq}"));
        let user_dir = root.join("user");
        let sys_dir = root.join("sys");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&sys_dir).unwrap();

        fs::write(
            sys_dir.join("code.desktop"),
            "[Desktop Entry]\nType=Application\nName=System Code\nExec=/usr/bin/code %F\n",
        )
        .unwrap();
        fs::write(
            user_dir.join("code.desktop"),
            "[Desktop Entry]\nType=Application\nName=User Code\nExec=/usr/bin/code %F\nGenericName=Editor\n",
        )
        .unwrap();
        fs::write(
            sys_dir.join("hidden.desktop"),
            "[Desktop Entry]\nType=Application\nName=Hidden App\nExec=sh\n",
        )
        .unwrap();
        fs::write(
            user_dir.join("hidden.desktop"),
            "[Desktop Entry]\nType=Application\nName=Hidden App\nNoDisplay=true\n",
        )
        .unwrap();

        let apps = load_apps_from(&[user_dir, sys_dir]);
        let _ = fs::remove_dir_all(&root);

        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].title, "User Code");
        assert!(apps[0].keywords.contains("code"));
        assert!(apps[0].keywords.contains("Editor"));
    }
}
