//! Preferencias de interfaz que se recuerdan entre sesiones.
//!
//! Archivo de texto `clave=valor` en `%APPDATA%\Camzu\settings.ini` (Windows) o
//! `~/.config/camzu/settings.ini` (resto). Si no existe o está dañado se usan los
//! valores por defecto; nunca falla la app por esto.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// 0 Teal · 1 Cherry · 2 Lemon
    pub theme: i32,
    /// 0 Crema · 1 Plata · 2 Café
    pub mascot: i32,
    /// Índices de los selectores de Ajustes (res/fps/lente/bitrate).
    pub res_index: i32,
    pub fps_index: i32,
    pub lens_index: i32,
    pub bitrate_index: i32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: 0,
            mascot: 0,
            res_index: 1, // 1920x1080
            fps_index: 1, // 30
            lens_index: 0,
            bitrate_index: 0, // Auto
        }
    }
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
        // Cada clave tiene su propio rango: los selectores de vídeo no caben en 0..=2.
        let stored = match key.trim() {
            "theme" => (0..=2).contains(&value).then_some(&mut settings.theme),
            "mascot" => (0..=2).contains(&value).then_some(&mut settings.mascot),
            "res_index" => (0..=3).contains(&value).then_some(&mut settings.res_index),
            "fps_index" => (0..=2).contains(&value).then_some(&mut settings.fps_index),
            "lens_index" => (0..=1).contains(&value).then_some(&mut settings.lens_index),
            "bitrate_index" => (0..=4)
                .contains(&value)
                .then_some(&mut settings.bitrate_index),
            _ => None,
        };
        if let Some(slot) = stored {
            *slot = value;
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
    let text = format!(
        "theme={}\nmascot={}\nres_index={}\nfps_index={}\nlens_index={}\nbitrate_index={}\n",
        settings.theme,
        settings.mascot,
        settings.res_index,
        settings.fps_index,
        settings.lens_index,
        settings.bitrate_index
    );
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
            parse("theme=1\nmascot=2\nres_index=3\nbitrate_index=4\n"),
            Settings {
                theme: 1,
                mascot: 2,
                res_index: 3,
                bitrate_index: 4,
                ..Settings::default()
            }
        );
        assert_eq!(
            parse("theme=9\nmascot=x\nres_index=7\nfoo\n"),
            Settings::default()
        );
        assert_eq!(parse(""), Settings::default());
    }
}
