//! A bounded pixel-art canvas. ChatGPT supplies every pixel and palette colour.
use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Icon {
    pub name: String,
    palette: Vec<String>,
    rows: Vec<String>,
}

impl Icon {
    pub fn png(&self) -> Result<Vec<u8>, String> {
        if !self.name.starts_with("ai_icon_")
            || self.name.len() > 60
            || !self.name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err("Use a short lowercase ai_icon_ name, without extension.".into());
        }
        let size = self.rows.len();
        if !(16..=64).contains(&size) || !(2..=16).contains(&self.palette.len()) {
            return Err("A square icon needs 16–64 rows and 2–16 colours.".into());
        }
        let colors: Vec<_> = self
            .palette
            .iter()
            .map(|s| {
                let hex = s.strip_prefix('#').unwrap_or(s);
                if hex.len() != 6 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return Err("Each palette entry must be RRGGBB.");
                }
                let n = u32::from_str_radix(hex, 16).map_err(|_| "Invalid RGB colour.")?;
                Ok(Rgb([(n >> 16) as u8, (n >> 8) as u8, n as u8]))
            })
            .collect::<Result<_, _>>()?;
        let mut pixels = RgbImage::new(size as u32, size as u32);
        for (y, row) in self.rows.iter().enumerate() {
            if row.len() != size {
                return Err(format!("Icon row {} must have exactly {size} pixels.", y + 1));
            }
            for (x, index) in row.chars().enumerate() {
                let color = index.to_digit(16).and_then(|i| colors.get(i as usize)).ok_or("Pixel outside palette.")?;
                pixels.put_pixel(x as u32, y as u32, *color);
            }
        }
        let pixels = image::imageops::resize(&pixels, 64, 64, image::imageops::FilterType::Nearest);
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(pixels).write_to(&mut out, ImageFormat::Png).map_err(|e| e.to_string())?;
        Ok(out.into_inner())
    }

    pub fn save(&self, root: &Path) -> Result<PathBuf, String> {
        let bytes = self.png()?;
        if !root.is_dir() {
            return Err("Choose a client dump folder in Settings before staging an icon.".into());
        }
        let path = root.join(format!("{}.png", self.name));
        if path.is_file() && std::fs::read(&path).is_ok_and(|existing| existing == bytes) {
            return Ok(path);
        }
        let mut tmp = tempfile::NamedTempFile::new_in(root).map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut tmp, &bytes).map_err(|e| e.to_string())?;
        tmp.persist_noclobber(&path).map_err(|e| format!("Could not create {}: {}", path.display(), e.error))?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_pixels_are_preserved_and_existing_art_cannot_be_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let mut art = Icon {
            name: "ai_icon_test".into(),
            palette: vec!["FF0000".into(), "111111".into()],
            rows: vec!["0".repeat(16); 16],
        };
        let path = art.save(dir.path()).unwrap();
        assert_eq!(image::open(path).unwrap().to_rgb8().get_pixel(0, 0), &Rgb([255, 0, 0]));
        art.rows[0] = "1".repeat(16);
        assert!(art.save(dir.path()).is_err());
        art.name = "../escape".into();
        assert!(art.png().is_err());
    }
}
