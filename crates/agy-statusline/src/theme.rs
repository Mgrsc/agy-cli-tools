use std::env;
use std::fs;
use std::path::Path;

pub const RESET: &str = "\x1b[0m";

#[derive(Clone, Copy, Debug)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Clone, Copy, Debug)]
pub enum Role {
    Text,
    Subtext,
    Muted,
    BarEmpty,
    Model,
    Project,
    Branch,
    Green,
    Cyan,
    Purple,
    Yellow,
    Orange,
    Red,
    Magenta,
    SurfaceBg,
    WarnBg,
    CritBg,
}

#[derive(Clone, Debug)]
pub struct Palette {
    pub name: &'static str,
    pub text: Rgb,
    pub subtext: Rgb,
    pub muted: Rgb,
    pub bar_empty: Rgb,
    pub model: Rgb,
    pub project: Rgb,
    pub branch: Rgb,
    pub green: Rgb,
    pub cyan: Rgb,
    pub purple: Rgb,
    pub yellow: Rgb,
    pub orange: Rgb,
    pub red: Rgb,
    pub magenta: Rgb,
    pub surface_bg: Rgb,
    pub warn_bg: Rgb,
    pub crit_bg: Rgb,
}

impl Palette {
    pub fn tokyo_night() -> Self {
        Self {
            name: "tokyo-night",
            text: Rgb(192, 202, 245),
            subtext: Rgb(154, 165, 206),
            muted: Rgb(86, 95, 137),
            bar_empty: Rgb(65, 72, 104),
            model: Rgb(187, 154, 247),
            project: Rgb(192, 202, 245),
            branch: Rgb(122, 162, 247),
            green: Rgb(158, 206, 106),
            cyan: Rgb(115, 218, 202),
            purple: Rgb(187, 154, 247),
            yellow: Rgb(224, 175, 104),
            orange: Rgb(255, 158, 100),
            red: Rgb(247, 118, 142),
            magenta: Rgb(187, 154, 247),
            surface_bg: Rgb(41, 46, 66),
            warn_bg: Rgb(62, 50, 38),
            crit_bg: Rgb(68, 38, 49),
        }
    }

    pub fn catppuccin_macchiato() -> Self {
        Self {
            name: "catppuccin-macchiato",
            text: Rgb(202, 211, 245),
            subtext: Rgb(165, 173, 203),
            muted: Rgb(110, 115, 141),
            bar_empty: Rgb(73, 77, 100),
            model: Rgb(198, 160, 246),
            project: Rgb(202, 211, 245),
            branch: Rgb(139, 213, 202),
            green: Rgb(166, 218, 149),
            cyan: Rgb(125, 196, 228),
            purple: Rgb(198, 160, 246),
            yellow: Rgb(238, 212, 159),
            orange: Rgb(245, 169, 127),
            red: Rgb(237, 135, 150),
            magenta: Rgb(245, 189, 230),
            surface_bg: Rgb(54, 58, 79),
            warn_bg: Rgb(70, 56, 44),
            crit_bg: Rgb(74, 42, 54),
        }
    }

    pub fn nord() -> Self {
        Self {
            name: "nord",
            text: Rgb(229, 233, 240),
            subtext: Rgb(216, 222, 233),
            muted: Rgb(108, 122, 147),
            bar_empty: Rgb(76, 86, 106),
            model: Rgb(180, 142, 173),
            project: Rgb(229, 233, 240),
            branch: Rgb(136, 192, 208),
            green: Rgb(163, 190, 140),
            cyan: Rgb(136, 192, 208),
            purple: Rgb(180, 142, 173),
            yellow: Rgb(235, 203, 139),
            orange: Rgb(208, 135, 112),
            red: Rgb(191, 97, 106),
            magenta: Rgb(180, 142, 173),
            surface_bg: Rgb(67, 76, 94),
            warn_bg: Rgb(76, 66, 52),
            crit_bg: Rgb(78, 48, 54),
        }
    }

    pub fn gruvbox_dark() -> Self {
        Self {
            name: "gruvbox-dark",
            text: Rgb(235, 219, 178),
            subtext: Rgb(189, 174, 147),
            muted: Rgb(146, 131, 116),
            bar_empty: Rgb(102, 92, 84),
            model: Rgb(211, 134, 155),
            project: Rgb(235, 219, 178),
            branch: Rgb(142, 192, 124),
            green: Rgb(184, 187, 38),
            cyan: Rgb(131, 165, 152),
            purple: Rgb(211, 134, 155),
            yellow: Rgb(250, 189, 47),
            orange: Rgb(254, 128, 25),
            red: Rgb(251, 73, 52),
            magenta: Rgb(211, 134, 155),
            surface_bg: Rgb(80, 73, 69),
            warn_bg: Rgb(78, 60, 36),
            crit_bg: Rgb(82, 42, 38),
        }
    }

    pub fn color(&self, role: Role) -> Rgb {
        match role {
            Role::Text => self.text,
            Role::Subtext => self.subtext,
            Role::Muted => self.muted,
            Role::BarEmpty => self.bar_empty,
            Role::Model => self.model,
            Role::Project => self.project,
            Role::Branch => self.branch,
            Role::Green => self.green,
            Role::Cyan => self.cyan,
            Role::Purple => self.purple,
            Role::Yellow => self.yellow,
            Role::Orange => self.orange,
            Role::Red => self.red,
            Role::Magenta => self.magenta,
            Role::SurfaceBg => self.surface_bg,
            Role::WarnBg => self.warn_bg,
            Role::CritBg => self.crit_bg,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub palette: Palette,
    pub no_color: bool,
}

impl Theme {
    pub fn resolve(requested: &str, cli_dir: &Path) -> Self {
        let no_color = env::var_os("NO_COLOR").is_some();
        let req = env::var("AGY_STATUSLINE_THEME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| requested.to_string())
            .trim()
            .to_lowercase();

        let resolved = if req.is_empty() || req == "auto" {
            detect_cli_theme(cli_dir).unwrap_or("tokyo-night")
        } else {
            match req.as_str() {
                "tokyo-night" | "tokyo night" => "tokyo-night",
                "catppuccin-macchiato" | "catppuccin" => "catppuccin-macchiato",
                "nord" => "nord",
                "gruvbox-dark" | "gruvbox" => "gruvbox-dark",
                _ => "tokyo-night",
            }
        };

        let palette = match resolved {
            "catppuccin-macchiato" => Palette::catppuccin_macchiato(),
            "nord" => Palette::nord(),
            "gruvbox-dark" => Palette::gruvbox_dark(),
            _ => Palette::tokyo_night(),
        };

        Self { palette, no_color }
    }

    pub fn fg(&self, text: &str, role: Role, bold: bool) -> String {
        if text.is_empty() || self.no_color {
            return text.to_string();
        }
        let Rgb(r, g, b) = self.palette.color(role);
        if bold {
            format!("\x1b[1;38;2;{r};{g};{b}m{text}{RESET}")
        } else {
            format!("\x1b[38;2;{r};{g};{b}m{text}{RESET}")
        }
    }

    pub fn pill_parts(&self, parts: &[(&str, Role, bool)], bg_role: Role) -> String {
        if parts.iter().all(|(t, _, _)| t.is_empty()) {
            return String::new();
        }
        if self.no_color {
            let mut out = String::from(" ");
            for (t, _, _) in parts {
                out.push_str(t);
            }
            out.push(' ');
            return out;
        }
        let Rgb(br, bg, bb) = self.palette.color(bg_role);
        let mut out = format!("\x1b[48;2;{br};{bg};{bb}m ");
        for (txt, role, bold) in parts {
            if txt.is_empty() {
                continue;
            }
            let Rgb(r, g, b) = self.palette.color(*role);
            let weight = if *bold { "1" } else { "22" };
            out.push_str(&format!(
                "\x1b[{weight};48;2;{br};{bg};{bb};38;2;{r};{g};{b}m{txt}"
            ));
        }
        out.push_str(&format!("\x1b[22;48;2;{br};{bg};{bb}m {RESET}"));
        out
    }

    pub fn pill(&self, text: &str, fg_role: Role, bg_role: Role, bold: bool) -> String {
        if text.is_empty() {
            return String::new();
        }
        self.pill_parts(&[(text, fg_role, bold)], bg_role)
    }
}

fn detect_cli_theme(cli_dir: &Path) -> Option<&'static str> {
    let raw = fs::read_to_string(cli_dir.join("settings.json")).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let scheme = val.get("colorScheme")?.as_str()?.trim().to_lowercase();
    let norm = scheme.replace(['_', '-'], " ");
    if norm.contains("tokyo") {
        Some("tokyo-night")
    } else if norm.contains("nord") {
        Some("nord")
    } else if norm.contains("gruvbox") {
        Some("gruvbox-dark")
    } else if norm.contains("catppuccin") || norm.contains("macchiato") {
        Some("catppuccin-macchiato")
    } else {
        None
    }
}
