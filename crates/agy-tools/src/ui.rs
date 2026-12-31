use std::io::IsTerminal;

use chrono::{DateTime, Local, Utc};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::accounts::{AccountPublicView, QuotaBucketSnapshot};

#[derive(Clone, Copy, Debug)]
pub struct Rgb(pub u8, pub u8, pub u8);

pub const COLOR_GREEN: Rgb = Rgb(74, 222, 128);
pub const COLOR_AMBER: Rgb = Rgb(251, 191, 36);
pub const COLOR_RED: Rgb = Rgb(248, 113, 113);
pub const COLOR_CYAN: Rgb = Rgb(56, 189, 248);
pub const COLOR_VIOLET: Rgb = Rgb(192, 132, 252);
pub const COLOR_MUTED: Rgb = Rgb(148, 163, 184);

const ANSI_RESET: &str = "\x1b[0m";
const QUOTA_BAR_SLOTS: usize = 8;
const BUCKET_CELL_WIDTH: usize = 26;
const POOLS_PER_ROW: usize = 2;
const POOL_COL_GAP: &str = "    ";

#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub color: bool,
}

impl Style {
    pub fn stdout() -> Self {
        let color = resolve_color_enabled(
            std::io::stdout().is_terminal(),
            std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
            std::env::var("CLICOLOR_FORCE")
                .ok()
                .or_else(|| std::env::var("FORCE_COLOR").ok())
                .as_deref(),
            std::env::var("CLICOLOR").ok().as_deref(),
            std::env::var("TERM").ok().as_deref(),
        );
        Self { color }
    }

    pub fn stderr() -> Self {
        let color = resolve_color_enabled(
            std::io::stderr().is_terminal(),
            std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
            std::env::var("CLICOLOR_FORCE")
                .ok()
                .or_else(|| std::env::var("FORCE_COLOR").ok())
                .as_deref(),
            std::env::var("CLICOLOR").ok().as_deref(),
            std::env::var("TERM").ok().as_deref(),
        );
        Self { color }
    }

    #[cfg(test)]
    pub fn plain() -> Self {
        Self { color: false }
    }

    pub fn bold(&self, text: &str) -> String {
        if !self.color {
            return text.to_string();
        }
        format!("\x1b[1m{text}{ANSI_RESET}")
    }

    pub fn dim(&self, text: &str) -> String {
        if !self.color {
            return text.to_string();
        }
        format!("\x1b[2m{text}{ANSI_RESET}")
    }

    pub fn fg(&self, text: &str, rgb: Rgb) -> String {
        if !self.color {
            return text.to_string();
        }
        format!("\x1b[38;2;{};{};{}m{text}{ANSI_RESET}", rgb.0, rgb.1, rgb.2)
    }

    pub fn fg_bold(&self, text: &str, rgb: Rgb) -> String {
        if !self.color {
            return text.to_string();
        }
        format!(
            "\x1b[1;38;2;{};{};{}m{text}{ANSI_RESET}",
            rgb.0, rgb.1, rgb.2
        )
    }

    pub fn green(&self, text: &str) -> String {
        self.fg(text, COLOR_GREEN)
    }

    pub fn amber(&self, text: &str) -> String {
        self.fg(text, COLOR_AMBER)
    }

    pub fn red(&self, text: &str) -> String {
        self.fg(text, COLOR_RED)
    }

    pub fn cyan(&self, text: &str) -> String {
        self.fg(text, COLOR_CYAN)
    }

    pub fn violet(&self, text: &str) -> String {
        self.fg(text, COLOR_VIOLET)
    }

    pub fn muted(&self, text: &str) -> String {
        self.fg(text, COLOR_MUTED)
    }

    pub fn quota_color(pct: i32) -> Rgb {
        if pct >= 50 {
            COLOR_GREEN
        } else if pct >= 20 {
            COLOR_AMBER
        } else {
            COLOR_RED
        }
    }

    pub fn tier_badge(&self, tier: &str) -> String {
        let upper = tier.trim().to_ascii_uppercase();
        if upper.is_empty() || upper == "-" {
            return self.dim("-");
        }
        if upper.contains("ULTRA") {
            self.fg_bold(&upper, COLOR_VIOLET)
        } else if upper.contains("PRO") {
            self.fg_bold(&upper, COLOR_CYAN)
        } else {
            self.muted(&upper)
        }
    }

    pub fn warmup_badge(&self, auto_warmup: bool) -> String {
        if auto_warmup {
            self.green("auto")
        } else {
            self.dim("off")
        }
    }

    pub fn variant_badge(&self, variant: &str) -> String {
        let trimmed = variant.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        let lower = trimmed.to_ascii_lowercase();
        let label = format!("[{trimmed}]");
        if lower == "control" || lower == "baseline" {
            self.cyan(&label)
        } else if lower.contains("->") || lower.contains("reroute") {
            self.red(&label)
        } else if lower.starts_with("tiered") {
            self.violet(&label)
        } else {
            self.amber(&label)
        }
    }

    pub fn quota_bar(&self, fraction: f64) -> String {
        let clamped = fraction.clamp(0.0, 1.0);
        let pct = (clamped * 100.0).round() as i32;
        let filled = if pct <= 0 {
            0
        } else if pct >= 100 {
            QUOTA_BAR_SLOTS
        } else {
            ((clamped * QUOTA_BAR_SLOTS as f64).round() as usize).clamp(1, QUOTA_BAR_SLOTS - 1)
        };
        let empty = QUOTA_BAR_SLOTS - filled;
        let filled_str = "█".repeat(filled);
        let empty_str = "░".repeat(empty);
        if !self.color {
            return format!("{filled_str}{empty_str}");
        }
        let fill_colored = if filled > 0 {
            self.fg(&filled_str, Self::quota_color(pct))
        } else {
            String::new()
        };
        let empty_colored = if empty > 0 {
            self.dim(&empty_str)
        } else {
            String::new()
        };
        format!("{fill_colored}{empty_colored}")
    }

    pub fn section_header(&self, title: &str, subtitle: Option<&str>) -> String {
        match subtitle {
            Some(sub) if !sub.is_empty() => {
                format!("{}  {}", self.bold(title), self.dim(sub))
            }
            _ => self.bold(title),
        }
    }

    pub fn kv_line(&self, key: &str, key_width: usize, value: &str) -> String {
        let padded_key = pad_right(key, key_width);
        format!("  {}  {}", self.dim(&padded_key), value)
    }

    pub fn hit_rate(&self, pct: f64) -> String {
        let text = format!("{pct:.1}%");
        if pct >= 80.0 {
            self.green(&text)
        } else if pct >= 40.0 {
            self.amber(&text)
        } else {
            self.muted(&text)
        }
    }

    pub fn ok_line(&self, message: &str) -> String {
        format!("{} {message}", self.fg_bold("✓", COLOR_GREEN))
    }

    pub fn warn_line(&self, message: &str) -> String {
        format!("{} {message}", self.fg_bold("!", COLOR_AMBER))
    }

    pub fn err_line(&self, message: &str) -> String {
        format!("{} {message}", self.fg_bold("✗", COLOR_RED))
    }
}

fn resolve_color_enabled(
    is_tty: bool,
    no_color: bool,
    force_color: Option<&str>,
    clicolor: Option<&str>,
    term: Option<&str>,
) -> bool {
    if let Some(force) = force_color {
        if !force.is_empty() && force != "0" {
            return true;
        }
    }
    if no_color || clicolor == Some("0") {
        return false;
    }
    if term.is_some_and(|t| t.eq_ignore_ascii_case("dumb")) {
        return false;
    }
    is_tty
}

pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for seq in chars.by_ref() {
                if ('@'..='~').contains(&seq) {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

pub fn display_width(input: &str) -> usize {
    if input.contains('\x1b') {
        UnicodeWidthStr::width(strip_ansi(input).as_str())
    } else {
        UnicodeWidthStr::width(input)
    }
}

pub fn truncate_width(input: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(input) <= max_width {
        return input.to_string();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let limit = max_width - 1;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in input.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > limit {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

pub fn pad_right(input: &str, target_width: usize) -> String {
    let w = display_width(input);
    if w >= target_width {
        input.to_string()
    } else {
        format!("{input}{}", " ".repeat(target_width - w))
    }
}

pub fn pad_left(input: &str, target_width: usize) -> String {
    let w = display_width(input);
    if w >= target_width {
        input.to_string()
    } else {
        format!("{}{input}", " ".repeat(target_width - w))
    }
}

pub fn fmt_usd(amount: f64) -> String {
    format!("${amount:.4}")
}

pub fn format_local_timestamp(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "-".to_string();
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return dt
            .with_timezone(&Local)
            .format("%m-%d %H:%M:%S")
            .to_string();
    }
    truncate_width(trimmed, 14)
}

pub fn format_local_minute(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "never".to_string();
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return dt
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
            .to_string();
    }
    truncate_width(trimmed, 16)
}

pub fn format_reset_compact(reset_time: &str) -> String {
    if reset_time.trim().is_empty() {
        return "-".to_string();
    }
    let Ok(dt) = DateTime::parse_from_rfc3339(reset_time) else {
        return reset_time.to_string();
    };
    let diff = dt.timestamp() - Utc::now().timestamp();
    if diff <= 0 {
        return "now".to_string();
    }
    let days = diff / 86400;
    let hours = (diff % 86400) / 3600;
    let mins = (diff % 3600) / 60;
    if days > 0 {
        format!("{days}d{hours}h")
    } else if hours > 0 {
        format!("{hours}h{mins}m")
    } else {
        format!("{mins}m")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

pub struct Column {
    pub header: String,
    pub align: Align,
    pub max_width: Option<usize>,
}

impl Column {
    pub fn left(header: &str) -> Self {
        Self {
            header: header.to_string(),
            align: Align::Left,
            max_width: None,
        }
    }

    pub fn left_max(header: &str, max_width: usize) -> Self {
        Self {
            header: header.to_string(),
            align: Align::Left,
            max_width: Some(max_width),
        }
    }

    pub fn right(header: &str) -> Self {
        Self {
            header: header.to_string(),
            align: Align::Right,
            max_width: None,
        }
    }
}

pub struct Table {
    columns: Vec<Column>,
    rows: Vec<Vec<String>>,
    footer: Option<Vec<String>>,
}

impl Table {
    pub fn new(columns: Vec<Column>) -> Self {
        Self {
            columns,
            rows: Vec::new(),
            footer: None,
        }
    }

    pub fn push_row(&mut self, row: Vec<String>) {
        self.rows.push(row);
    }

    pub fn set_footer(&mut self, row: Vec<String>) {
        self.footer = Some(row);
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn render_or_empty(&self, style: &Style, empty_message: &str) -> String {
        if self.is_empty() {
            style.dim(empty_message)
        } else {
            self.render(style)
        }
    }

    pub fn render(&self, style: &Style) -> String {
        let mut widths: Vec<usize> = self
            .columns
            .iter()
            .map(|c| display_width(&c.header))
            .collect();

        let prepare_row = |row: &[String], widths: &mut [usize]| -> Vec<String> {
            self.columns
                .iter()
                .enumerate()
                .map(|(idx, col)| {
                    let raw = row.get(idx).map(String::as_str).unwrap_or("");
                    let cell = match col.max_width {
                        Some(max_w) if !raw.contains('\x1b') => truncate_width(raw, max_w),
                        _ => raw.to_string(),
                    };
                    let w = display_width(&cell);
                    if w > widths[idx] {
                        widths[idx] = w;
                    }
                    cell
                })
                .collect()
        };

        let prepared_rows: Vec<Vec<String>> = self
            .rows
            .iter()
            .map(|row| prepare_row(row, &mut widths))
            .collect();

        let prepared_footer = self
            .footer
            .as_ref()
            .map(|row| prepare_row(row, &mut widths));

        let last_col = self.columns.len().saturating_sub(1);
        let format_cells = |cells: &[String]| -> String {
            cells
                .iter()
                .enumerate()
                .map(|(idx, cell)| match self.columns[idx].align {
                    Align::Left if idx == last_col => cell.clone(),
                    Align::Left => pad_right(cell, widths[idx]),
                    Align::Right => pad_left(cell, widths[idx]),
                })
                .collect::<Vec<_>>()
                .join("  ")
        };

        let mut lines = Vec::with_capacity(prepared_rows.len() + 4);

        let header_cells: Vec<String> = self
            .columns
            .iter()
            .enumerate()
            .map(|(idx, col)| {
                let padded = match col.align {
                    Align::Left if idx == last_col => col.header.clone(),
                    Align::Left => pad_right(&col.header, widths[idx]),
                    Align::Right => pad_left(&col.header, widths[idx]),
                };
                if style.color {
                    format!("\x1b[1;2m{padded}{ANSI_RESET}")
                } else {
                    padded
                }
            })
            .collect();
        lines.push(header_cells.join("  "));

        let total_width = widths.iter().sum::<usize>() + widths.len().saturating_sub(1) * 2;
        let rule = style.dim(&"─".repeat(total_width));
        lines.push(rule.clone());

        for row in prepared_rows {
            lines.push(format_cells(&row));
        }

        if let Some(footer_row) = prepared_footer {
            lines.push(rule);
            let styled_footer: Vec<String> = footer_row
                .into_iter()
                .map(|cell| {
                    if cell.contains('\x1b') {
                        cell
                    } else {
                        style.bold(&cell)
                    }
                })
                .collect();
            lines.push(format_cells(&styled_footer));
        }

        lines.join("\n")
    }
}

pub fn render_vault_accounts(accounts: &[AccountPublicView], style: &Style) -> String {
    let bin = crate::cli::invoked_bin_name();
    if accounts.is_empty() {
        return format!(
            "{} Run {} to import your current agy login.",
            style.muted("No saved accounts."),
            style.cyan(&format!("{bin} auth import"))
        );
    }

    let alias_width = accounts
        .iter()
        .map(|a| display_width(a.alias.as_deref().unwrap_or("-")))
        .max()
        .unwrap_or(1)
        .clamp(4, 14);
    let email_width = accounts
        .iter()
        .map(|a| display_width(&a.email))
        .max()
        .unwrap_or(16)
        .clamp(16, 36);

    let mut out = Vec::new();
    let subtitle = format!("({})", accounts.len());
    out.push(style.section_header("Accounts", Some(&subtitle)));
    out.push(String::new());

    for (idx, account) in accounts.iter().enumerate() {
        if idx > 0 {
            out.push(String::new());
        }

        let marker = if account.is_active {
            style.fg_bold("●", COLOR_GREEN)
        } else {
            " ".to_string()
        };
        let index_str = format!("#{}", idx + 1);
        let index_styled = if account.is_active {
            style.bold(&index_str)
        } else {
            style.dim(&index_str)
        };

        let alias_raw = account.alias.as_deref().unwrap_or("-");
        let alias_trunc = truncate_width(alias_raw, alias_width);
        let alias_styled = if alias_raw == "-" {
            style.dim(&pad_right(&alias_trunc, alias_width))
        } else if account.is_active {
            style.fg_bold(&pad_right(&alias_trunc, alias_width), COLOR_CYAN)
        } else {
            style.cyan(&pad_right(&alias_trunc, alias_width))
        };

        let email_trunc = truncate_width(&account.email, email_width);
        let email_styled = if account.is_active {
            style.bold(&pad_right(&email_trunc, email_width))
        } else {
            pad_right(&email_trunc, email_width)
        };

        let tier_raw = account
            .quota
            .as_ref()
            .map(|q| q.subscription_tier.as_str())
            .unwrap_or("-");
        let tier_styled = pad_right(&style.tier_badge(tier_raw), 5);
        let warmup_styled = style.warmup_badge(account.auto_warmup);

        out.push(format!(
            "{marker} {}  {alias_styled}  {email_styled}  {tier_styled}  {warmup_styled}",
            pad_right(&index_styled, 2),
        ));

        match &account.quota {
            None => {
                out.push(format!(
                    "      {}",
                    style.dim(&format!("not fetched (run `{bin} quota --live`)"))
                ));
            }
            Some(quota) => {
                if quota.groups.is_empty() && quota.image_models.is_empty() {
                    if let Some(err) = quota.last_error.as_deref() {
                        out.push(format!(
                            "      {}  {}",
                            style.red("Error"),
                            truncate_width(err, 72)
                        ));
                    } else {
                        out.push(format!("      {}", style.dim("no quota data")));
                    }
                    continue;
                }

                for chunk in quota.groups.chunks(POOLS_PER_ROW) {
                    let header_cells: Vec<String> = chunk
                        .iter()
                        .enumerate()
                        .map(|(col_idx, group)| {
                            let name = truncate_width(
                                &compact_pool_name(&group.display_name),
                                BUCKET_CELL_WIDTH,
                            );
                            let label = if col_idx + 1 < chunk.len() {
                                pad_right(&name, BUCKET_CELL_WIDTH)
                            } else {
                                name
                            };
                            style.muted(&label)
                        })
                        .collect();
                    out.push(format!("      {}", header_cells.join(POOL_COL_GAP)));

                    let ordered_cols: Vec<Vec<&QuotaBucketSnapshot>> = chunk
                        .iter()
                        .map(|group| ordered_buckets(&group.buckets))
                        .collect();
                    let max_rows = ordered_cols.iter().map(Vec::len).max().unwrap_or(0);

                    for row_idx in 0..max_rows {
                        let cells: Vec<Option<String>> = ordered_cols
                            .iter()
                            .map(|buckets| {
                                buckets
                                    .get(row_idx)
                                    .map(|bucket| render_bucket_cell(bucket, style))
                            })
                            .collect();
                        let Some(last_col) = cells.iter().rposition(Option::is_some) else {
                            continue;
                        };
                        let row_cells: Vec<String> = cells[..=last_col]
                            .iter()
                            .enumerate()
                            .map(|(col_idx, cell)| {
                                let text = cell.as_deref().unwrap_or("");
                                if col_idx < last_col {
                                    pad_right(text, BUCKET_CELL_WIDTH)
                                } else {
                                    text.to_string()
                                }
                            })
                            .collect();
                        out.push(format!("      {}", row_cells.join(POOL_COL_GAP)));
                    }
                }

                if !quota.image_models.is_empty() {
                    let image_label = style.muted("Image");
                    let image_summary = render_image_summary(&quota.image_models, style);
                    out.push(format!("      {image_label}  {image_summary}"));
                }

                if let Some(err) = quota.last_error.as_deref() {
                    let err_label = style.red("Error");
                    out.push(format!("      {err_label}  {}", truncate_width(err, 72)));
                }
            }
        }
    }

    out.join("\n")
}

fn compact_pool_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("Gemini Models") {
        "Gemini".to_string()
    } else if trimmed.eq_ignore_ascii_case("Claude and GPT models")
        || trimmed.eq_ignore_ascii_case("Claude & GPT Models")
    {
        "Claude/GPT".to_string()
    } else {
        trimmed.to_string()
    }
}

fn compact_image_model_name(name: &str) -> String {
    let trimmed = name.trim();
    trimmed
        .strip_prefix("Gemini ")
        .unwrap_or(trimmed)
        .to_string()
}

fn ordered_buckets(buckets: &[QuotaBucketSnapshot]) -> Vec<&QuotaBucketSnapshot> {
    let mut items: Vec<&QuotaBucketSnapshot> = buckets.iter().collect();
    items.sort_by_key(|b| match b.window.as_str() {
        "5h" => 0u8,
        "7d" => 1u8,
        _ => 2u8,
    });
    items
}

fn render_bucket_cell(bucket: &QuotaBucketSnapshot, style: &Style) -> String {
    let pct = (bucket.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as i32;
    let window = style.dim(&pad_right(&bucket.window, 2));
    let bar = style.quota_bar(bucket.remaining_fraction);
    let pct_text = format!("{pct:>3}%");
    let pct_styled = style.fg_bold(&pct_text, Style::quota_color(pct));
    let rst = format_reset_compact(&bucket.reset_time);
    if rst == "-" {
        format!("{window} {bar} {pct_styled}")
    } else {
        format!(
            "{window} {bar} {pct_styled} {}",
            style.dim(&format!("({rst})"))
        )
    }
}

pub fn is_shared_image_pool(
    models: &[crate::accounts::ModelQuotaSnapshot],
) -> Option<(f64, String)> {
    if models.is_empty() {
        return None;
    }
    let mut min_frac = f64::INFINITY;
    let mut max_frac = f64::NEG_INFINITY;
    let mut primary_reset: Option<String> = None;

    for m in models {
        let frac = m.remaining_fraction.clamp(0.0, 1.0);
        if frac < min_frac {
            min_frac = frac;
        }
        if frac > max_frac {
            max_frac = frac;
        }
        let rst = format_reset_compact(&m.reset_time);
        if rst != "-" {
            match &primary_reset {
                Some(first) if first != &rst => return None,
                None => primary_reset = Some(rst),
                _ => {}
            }
        }
    }

    if (max_frac - min_frac) * 100.0 <= 0.5 {
        Some((min_frac, primary_reset.unwrap_or_else(|| "-".to_string())))
    } else {
        None
    }
}

fn render_image_summary(models: &[crate::accounts::ModelQuotaSnapshot], style: &Style) -> String {
    if let Some((min_frac, primary_reset)) = is_shared_image_pool(models) {
        let pct = (min_frac.clamp(0.0, 1.0) * 100.0).round() as i32;
        let bar = style.quota_bar(min_frac);
        let pct_styled = style.fg_bold(&format!("{pct:>3}%"), Style::quota_color(pct));
        return if primary_reset != "-" {
            format!("{bar} {pct_styled} {}", style.dim(&format!("({primary_reset})")))
        } else if pct >= 100 {
            format!("{bar} {pct_styled} {}", style.dim("(full)"))
        } else {
            format!("{bar} {pct_styled}")
        };
    }

    let resets: Vec<String> = models
        .iter()
        .map(|m| format_reset_compact(&m.reset_time))
        .collect();
    let shared_reset = resets
        .first()
        .filter(|first| *first != "-" && resets.iter().all(|r| r == *first))
        .cloned();

    let sep = format!(" {} ", style.dim("·"));
    let parts: Vec<String> = models
        .iter()
        .zip(resets.iter())
        .map(|(m, rst)| {
            let name = compact_image_model_name(&m.display_name);
            let pct = (m.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as i32;
            let pct_styled = style.fg(&format!("{pct}%"), Style::quota_color(pct));
            if shared_reset.is_some() || rst == "-" {
                format!("{name} {pct_styled}")
            } else {
                format!("{name} {pct_styled} {}", style.dim(&format!("({rst})")))
            }
        })
        .collect();

    let joined = parts.join(&sep);
    match shared_reset {
        Some(rst) => format!("{joined} {}", style.dim(&format!("({rst})"))),
        None => joined,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{LiveQuotaSnapshot, ModelQuotaSnapshot, QuotaGroupSnapshot};

    #[test]
    fn resolves_color_respecting_no_color_and_force() {
        assert!(resolve_color_enabled(true, false, None, None, Some("xterm-256color")));
        assert!(!resolve_color_enabled(false, false, None, None, Some("xterm-256color")));
        assert!(!resolve_color_enabled(true, true, None, None, Some("xterm-256color")));
        assert!(!resolve_color_enabled(true, false, None, Some("0"), Some("xterm-256color")));
        assert!(!resolve_color_enabled(true, false, None, None, Some("dumb")));
        assert!(resolve_color_enabled(false, true, Some("1"), Some("0"), Some("dumb")));
        assert!(!resolve_color_enabled(false, false, Some("0"), None, None));
    }

    #[test]
    fn truncates_and_aligns_cjk_display_width() {
        assert_eq!(display_width("中文标题"), 8);
        assert_eq!(truncate_width("中文标题测试", 7), "中文标…");
        assert_eq!(display_width(&truncate_width("中文标题测试", 7)), 7);

        let style = Style { color: true };
        let colored = style.green("测试");
        assert_eq!(display_width(&colored), 4);
        assert_eq!(display_width(&pad_right(&colored, 8)), 8);
    }

    #[test]
    fn renders_plain_table_without_ansi_and_aligned_columns() {
        let mut table = Table::new(vec![Column::left_max("TITLE", 10), Column::right("COST")]);
        table.push_row(vec!["你好世界测试标题".to_string(), fmt_usd(1.25)]);
        table.push_row(vec!["short".to_string(), fmt_usd(0.01)]);
        table.set_footer(vec!["TOTAL".to_string(), fmt_usd(1.26)]);
        let rendered = table.render(&Style::plain());
        assert!(!rendered.contains('\x1b'));
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines.len(), 6);
        assert_eq!(display_width(lines[0]), display_width(lines[2]));
        assert_eq!(display_width(lines[2]), display_width(lines[3]));
        assert_eq!(display_width(lines[3]), display_width(lines[5]));

        let mut trailing = Table::new(vec![Column::left("A"), Column::left("B")]);
        trailing.push_row(vec!["x".to_string(), "short".to_string()]);
        trailing.push_row(vec!["y".to_string(), "much longer".to_string()]);
        let trailing_rendered = trailing.render(&Style::plain());
        for line in trailing_rendered.lines() {
            assert!(!line.ends_with(' '), "unexpected trailing spaces: {line:?}");
        }
    }

    #[test]
    fn formats_rfc3339_timestamps_compactly() {
        let ts = format_local_timestamp("2026-12-28T04:57:18.123Z");
        assert_eq!(ts.len(), 14);
        assert!(!ts.contains('…'));
        let min = format_local_minute("2026-12-18T03:47:09.117333445+00:00");
        assert_eq!(min.len(), 16);
        assert_eq!(format_local_minute(""), "never");
    }

    #[test]
    fn renders_vault_accounts_in_compact_non_wrapping_cards() {
        let accounts = vec![AccountPublicView {
            id: "acc-1".to_string(),
            email: "alice@example.com".to_string(),
            name: None,
            alias: Some("main".to_string()),
            auto_warmup: true,
            is_active: true,
            created_at: 0,
            last_used_at: None,
            token_expiry_ts: 0,
            quota: Some(LiveQuotaSnapshot {
                fetched_at: 0,
                subscription_tier: "PRO".to_string(),
                raw_tier: String::new(),
                project_id: None,
                http_status: Some(200),
                groups: vec![
                    QuotaGroupSnapshot {
                        display_name: "Gemini Models".to_string(),
                        buckets: vec![
                            QuotaBucketSnapshot {
                                bucket_id: "g7d".to_string(),
                                display_name: "7d".to_string(),
                                window: "7d".to_string(),
                                remaining_fraction: 0.14,
                                reset_time: String::new(),
                            },
                            QuotaBucketSnapshot {
                                bucket_id: "g5h".to_string(),
                                display_name: "5h".to_string(),
                                window: "5h".to_string(),
                                remaining_fraction: 0.76,
                                reset_time: String::new(),
                            },
                        ],
                    },
                    QuotaGroupSnapshot {
                        display_name: "Claude and GPT models".to_string(),
                        buckets: vec![
                            QuotaBucketSnapshot {
                                bucket_id: "c5h".to_string(),
                                display_name: "5h".to_string(),
                                window: "5h".to_string(),
                                remaining_fraction: 0.0,
                                reset_time: String::new(),
                            },
                            QuotaBucketSnapshot {
                                bucket_id: "c7d".to_string(),
                                display_name: "7d".to_string(),
                                window: "7d".to_string(),
                                remaining_fraction: 0.5,
                                reset_time: String::new(),
                            },
                        ],
                    },
                ],
                image_models: vec![
                    ModelQuotaSnapshot {
                        name: "img1".to_string(),
                        display_name: "Gemini 3.1 Flash Image".to_string(),
                        category: "image".to_string(),
                        is_image: true,
                        remaining_fraction: 0.14,
                        reset_time: String::new(),
                        supports_images: true,
                    },
                    ModelQuotaSnapshot {
                        name: "img2".to_string(),
                        display_name: "Nano Banana 3".to_string(),
                        category: "image".to_string(),
                        is_image: true,
                        remaining_fraction: 0.14,
                        reset_time: String::new(),
                        supports_images: true,
                    },
                ],
                models: vec![],
                last_error: None,
            }),
        }];

        let rendered = render_vault_accounts(&accounts, &Style::plain());
        let lines: Vec<&str> = rendered.lines().collect();
        assert!(rendered.contains("● #1"));
        let header_idx = lines
            .iter()
            .position(|l| l.contains("Gemini") && l.contains("Claude/GPT"))
            .expect("expected Gemini and Claude/GPT column header line");
        assert!(lines[header_idx + 1].contains("5h ██████░░  76%"));
        assert!(lines[header_idx + 1].contains("5h ░░░░░░░░   0%"));
        assert!(lines[header_idx + 2].contains("7d █░░░░░░░  14%"));
        assert!(lines[header_idx + 2].contains("7d ████░░░░  50%"));
        assert!(rendered.contains("Image  █░░░░░░░  14%"));
        assert!(!rendered.contains("Nano Banana 3"));

        let independent = render_image_summary(
            &[
                ModelQuotaSnapshot {
                    name: "img1".to_string(),
                    display_name: "Gemini 3.1 Flash Image".to_string(),
                    category: "image".to_string(),
                    is_image: true,
                    remaining_fraction: 0.14,
                    reset_time: String::new(),
                    supports_images: true,
                },
                ModelQuotaSnapshot {
                    name: "img2".to_string(),
                    display_name: "Nano Banana 3".to_string(),
                    category: "image".to_string(),
                    is_image: true,
                    remaining_fraction: 0.80,
                    reset_time: String::new(),
                    supports_images: true,
                },
            ],
            &Style::plain(),
        );
        assert!(independent.contains("3.1 Flash Image 14% · Nano Banana 3 80%"));

        for line in lines {
            assert!(display_width(line) <= 88, "line too wide: {line}");
            assert!(!line.ends_with(' '), "unexpected trailing spaces: {line:?}");
        }
    }
}
