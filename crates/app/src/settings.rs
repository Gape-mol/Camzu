//! Preferencias de interfaz que se recuerdan entre sesiones (tema y color de la mascota).
//!
//! Archivo de texto `clave=valor` en `%APPDATA%\Camzu\settings.ini` (Windows) o
//! `~/.config/camzu/settings.ini` (resto). Si no existe o está dañado se usan los
//! valores por defecto; nunca falla la app por esto.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// 0 Teal · 1 Cherry · 2 Lemon
    pub theme: i32,
    /// 0 Crema · 1 Plata · 2 Café
    pub mascot: i32,
}

fn path() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        PathBuf::from(xdg)
    } else {
        PathBuf::from(std::env::var_os("HOME")?).join(".config")
    };
    let dir = if cfg!(windows) { "Camzu" } else { "camzu" };
    Some(base.join(dir).join("settings.ini"))
}

fn parse(text: &str) -> Settings {
    let mut settings = Settings::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let Ok(value) = value.trim().parse::<i32>() else {
            continue;
        };
        if !(0..=2).contains(&value) {
            continue;
        }
        match key.trim() {
            "theme" => settings.theme = value,
            "mascot" => settings.mascot = value,
            _ => {}
        }
    }
    settings
}

pub fn load() -> Settings {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|text| parse(&text))
        .unwrap_or_default()
}

pub fn save(settings: Settings) {
    let Some(path) = path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = format!("theme={}\nmascot={}\n", settings.theme, settings.mascot);
    if let Err(err) = std::fs::write(&path, text) {
        tracing::warn!("no se pudieron guardar los ajustes: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_ignores_garbage() {
        assert_eq!(
            parse("theme=1\nmascot=2\n"),
            Settings {
                theme: 1,
                mascot: 2
            }
        );
        assert_eq!(parse("theme=9\nmascot=x\nfoo\n"), Settings::default());
        assert_eq!(parse(""), Settings::default());
    }
}
