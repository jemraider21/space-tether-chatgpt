use crate::{Settings, atomic_write};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::fs;
#[derive(Deserialize)]
struct Color {
    red: f32,
    green: f32,
    blue: f32,
}
#[derive(Deserialize)]
struct Accent {
    base: Color,
}
pub fn sync(s: &Settings) -> Result<()> {
    let cosmic = s
        .directory
        .ancestors()
        .nth(2)
        .context("Missing COSMIC path")?;
    // OpenCode V2 requires a complete base token tree and mode palettes.
    let mut theme: serde_json::Value =
        serde_json::from_str(include_str!("../assets/opencode-v2.json"))?;
    for (key, name, fallback) in [("dark", "Dark", "#88bbff"), ("light", "Light", "#225599")] {
        let path = cosmic.join(format!("com.system76.CosmicTheme.{name}/v1/accent"));
        let hex = match fs::read_to_string(path) {
            Ok(data) => {
                let c: Accent = ron::from_str(&data)?;
                let rgb = [c.base.red, c.base.green, c.base.blue]
                    .map(|x| (x.clamp(0., 1.) * 255.).round() as u8);
                format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => fallback.into(),
            Err(e) => return Err(e.into()),
        };
        let hue = &mut theme[key]["hue"];
        hue["accent"] = "$hue.blue".into();
        hue["interactive"] = "$hue.blue".into();
        hue["blue"]["400"] = hex.clone().into();
        theme[key]["text"]["action"]["primary"]["base"] = hex.into();
    }
    let config = cosmic.parent().context("Missing config root")?;
    atomic_write(
        &config.join("opencode/themes/space-tether.json"),
        &serde_json::to_vec_pretty(&theme)?,
    )
}
