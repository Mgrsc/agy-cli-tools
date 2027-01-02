use crate::accounts::{
    delete_account, find_latest_workspace_conversation, import_current_agy_account,
    list_public_accounts, read_current_agy_identity, switch_account, update_account_settings,
    upsert_oauth_account, AccountPublicView,
};
use crate::db::open_stats_db;
use crate::indexer::sync_all;
use crate::live_quota::{refresh_all_accounts, refresh_single_account};
use crate::oauth::{
    build_http_client, complete_oauth_code, try_open_browser, PendingOAuthListener,
};
use crate::paths::AppPaths;
use crate::pricing::{ModelPrice, PricingEngine};
use crate::query::{
    get_accounts, get_models, get_pricing_overview, get_projects, get_quota_overview, get_requests,
    get_session_detail, get_sessions, get_summary, get_timeseries, get_tools, QueryFilter,
};
use crate::server::run_server;
use crate::service::{
    control_service, install_service, restart_service, service_is_running, service_status,
    show_service_logs, uninstall_service, ServiceInstallOptions, ServiceStatus,
    DEFAULT_SERVICE_HOST, DEFAULT_SERVICE_PORT,
};
use crate::statusline::{install_statusline, statusline_install_status, uninstall_statusline};
use crate::ui::{
    fmt_usd, format_local_minute, format_local_timestamp, format_reset_compact,
    render_vault_accounts, truncate_width, Column, Style, Table, COLOR_AMBER, COLOR_CYAN,
    COLOR_GREEN, COLOR_RED,
};
use crate::update::{apply_update, check_update};
use crate::warmup::config::{load_warmup_config, save_warmup_config, WarmupConfig, WarmupMode};
use crate::warmup::schedule::{AccountWarmupStatus, GlobalWarmupState};
use crate::warmup::{build_warmup_plan, run_auto_warmup_with_options};
use anyhow::Result;
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use std::path::Path;
use std::time::Duration;

pub const PRIMARY_CLI_NAME: &str = "agt";
pub const CANONICAL_BIN_NAME: &str = "agy-tools";

pub fn build_command(bin_name: String) -> clap::Command {
    apply_inline_alias_help(Cli::command().bin_name(bin_name))
}

fn apply_inline_alias_help(cmd: clap::Command) -> clap::Command {
    let cmd = cmd.mut_subcommands(apply_inline_alias_help);
    let mut entries: Vec<(String, String)> = Vec::new();
    for sub in cmd.get_subcommands() {
        if sub.is_hide_set() {
            continue;
        }
        let mut label = sub.get_name().to_string();
        let aliases: Vec<&str> = sub.get_visible_aliases().collect();
        if !aliases.is_empty() {
            label.push('/');
            label.push_str(&aliases.join("/"));
        }
        let about = sub
            .get_about()
            .map(ToString::to_string)
            .unwrap_or_default();
        entries.push((label, about));
    }
    if entries.is_empty() {
        return cmd;
    }
    entries.push((
        "help".to_string(),
        "Print this message or the help of the given subcommand(s)".to_string(),
    ));
    let width = entries.iter().map(|(l, _)| l.len()).max().unwrap_or(0);
    let mut lines = String::new();
    for (label, about) in &entries {
        if about.is_empty() {
            lines.push_str(&format!("  {label}\n"));
        } else {
            lines.push_str(&format!("  {label:<width$}  {about}\n"));
        }
    }
    let template = format!(
        "{{before-help}}{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\nCommands:\n{lines}\nOptions:\n{{options}}{{after-help}}"
    );
    cmd.help_template(template)
}

pub fn invoked_bin_name() -> String {
    let raw = std::env::args_os()
        .next()
        .and_then(|s| {
            Path::new(&s)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let base = raw
        .strip_suffix(".exe")
        .or_else(|| raw.strip_suffix(".EXE"))
        .unwrap_or(&raw);
    match base {
        PRIMARY_CLI_NAME | CANONICAL_BIN_NAME | "agy-stats" => base.to_string(),
        _ => PRIMARY_CLI_NAME.to_string(),
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "agt",
    version,
    about = "Antigravity CLI account switcher, live text & image quota monitor, and cost analytics (short command for agy-tools)"
)]
pub struct Cli {
    #[arg(long, global = true, value_enum, default_value_t = OutputFormat::Table)]
    pub format: OutputFormat,

    #[arg(
        long,
        global = true,
        help = "Skip incremental index sync before querying"
    )]
    pub no_sync: bool,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, ValueEnum)]
pub enum OutputFormat {
    Table,
    Json,
    Md,
}

#[derive(Args, Clone, Debug, Default)]
pub struct FilterArgs {
    #[arg(
        long,
        default_value = "30d",
        help = "Time range: today, yesterday, 24h, 7d, 14d, 30d, 90d, month, all, or YYYY-MM-DD..YYYY-MM-DD"
    )]
    pub range: String,

    #[arg(long, help = "Filter by project name")]
    pub project: Option<String>,

    #[arg(long, help = "Filter by model name or model family")]
    pub model: Option<String>,

    #[arg(long, help = "Filter by account email")]
    pub account: Option<String>,
}

impl From<&FilterArgs> for QueryFilter {
    fn from(a: &FilterArgs) -> Self {
        Self {
            range: Some(a.range.clone()),
            project: a.project.clone(),
            model: a.model.clone(),
            account: a.account.clone(),
            ..Self::default()
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Force an incremental sync of transcripts, sessions and quota telemetry
    Sync,
    /// Show aggregated summary statistics
    #[command(visible_alias = "sum")]
    Summary(FilterArgs),
    /// Show daily usage trend
    Daily(FilterArgs),
    /// Show hourly usage trend
    Hourly(FilterArgs),
    /// Breakdown usage and estimated cost by model
    Models(FilterArgs),
    /// Breakdown usage and estimated cost by workspace project
    Projects(FilterArgs),
    /// Breakdown usage and estimated cost by logged-in account email
    Accounts(FilterArgs),
    /// List top sessions (optionally rolling up subagents into root sessions)
    Sessions {
        #[command(flatten)]
        filter: FilterArgs,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = false)]
        include_subagents: bool,
        #[arg(
            long,
            default_value = "cost",
            help = "Sort by: cost, tokens, recent, requests"
        )]
        sort: String,
    },
    /// Show request-level detail for a session or filtered scope
    Requests {
        #[arg(help = "Optional conversation_id to inspect")]
        conversation_id: Option<String>,
        #[command(flatten)]
        filter: FilterArgs,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long, help = "Search in title, model, tool names, or conversation id")]
        search: Option<String>,
        #[arg(long, help = "Filter by status (e.g. DONE, ERROR)")]
        status: Option<String>,
    },
    /// Show tool invocation frequency and error rate
    Tools {
        #[command(flatten)]
        filter: FilterArgs,
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
    /// Manage saved agy CLI accounts (import, OAuth login, list, alias, warmup, remove)
    Auth {
        #[command(subcommand)]
        action: AuthAction,
    },
    /// Show the currently active agy CLI account
    #[command(visible_alias = "who")]
    Whoami,
    /// Manually switch the active agy CLI account (by index, alias, or email prefix)
    #[command(visible_alias = "sw")]
    Switch {
        #[arg(help = "1-based index, alias, email, or unique email prefix")]
        account: String,
        #[arg(
            short = 'c',
            long = "continue",
            help = "Resume the latest conversation for the current workspace after switching"
        )]
        resume_latest: bool,
    },
    /// Trigger lightweight 5h quota timer warmup or manage adaptive warmup schedule
    Warmup {
        #[arg(
            long,
            help = "Respect active schedule and hold windows instead of forcing immediate warmup"
        )]
        respect_schedule: bool,
        #[command(subcommand)]
        action: Option<WarmupAction>,
    },
    /// Show quota pool balance, live text/image remaining quota, and burn rate
    #[command(visible_alias = "q")]
    Quota {
        #[arg(
            long,
            default_value_t = 168,
            help = "Lookback window in hours (default 168 = 7d)"
        )]
        hours: i64,
        #[arg(long, help = "Filter by account email")]
        account: Option<String>,
        #[arg(
            short = 'l',
            long,
            help = "Fetch real-time 5h/7d and image generation quotas from upstream"
        )]
        live: bool,
        #[arg(long, help = "Optional account selector when used with --live")]
        target: Option<String>,
    },
    /// Manage model pricing table (list, sync online, or set custom prices)
    Pricing {
        #[command(subcommand)]
        action: PricingAction,
    },
    /// Print shell exports for agy parameters set in the dashboard (use: eval "$(agy-tools env)")
    Env {
        #[arg(long, conflicts_with = "uninstall", help = "Add the loader to ~/.zshrc and ~/.bashrc")]
        install: bool,
        #[arg(long, help = "Remove the loader from ~/.zshrc and ~/.bashrc")]
        uninstall: bool,
        #[arg(
            long,
            conflicts_with_all = ["install", "uninstall"],
            help = "Include unset statements for cleared known variables"
        )]
        refresh: bool,
    },
    /// Start local HTTP API and embedded modern web dashboard
    Serve {
        #[arg(long, default_value = DEFAULT_SERVICE_HOST)]
        host: String,
        #[arg(long, default_value_t = DEFAULT_SERVICE_PORT)]
        port: u16,
    },
    /// Manage persistent background service via Linux systemd --user
    #[command(visible_alias = "svc")]
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
    /// Configure agy-statusline integration in Antigravity CLI settings.json
    #[command(visible_alias = "sl")]
    Statusline {
        #[command(subcommand)]
        action: StatuslineAction,
    },
    /// Check for a newer release and replace the installed binaries in place
    #[command(visible_alias = "up")]
    Update {
        #[arg(long, help = "Only report whether a newer release exists")]
        check: bool,
        #[arg(
            long,
            help = "Install a specific release tag (e.g. v0.1.0) instead of the latest"
        )]
        version: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum StatuslineAction {
    /// Detect agy-statusline and enable it in Antigravity CLI settings.json
    Install {
        #[arg(long, help = "Explicit path to the agy-statusline binary")]
        path: Option<std::path::PathBuf>,
    },
    /// Show current statusLine configuration and binary status
    Status,
    /// Disable statusLine in Antigravity CLI settings.json
    Uninstall,
}

#[derive(Subcommand, Debug)]
pub enum ServiceAction {
    /// Install and enable the systemd --user service for `agy-tools serve`
    Install {
        #[arg(long, default_value = DEFAULT_SERVICE_HOST)]
        host: String,
        #[arg(long, default_value_t = DEFAULT_SERVICE_PORT)]
        port: u16,
        #[arg(
            long,
            help = "Install and enable the unit without starting it immediately"
        )]
        no_start: bool,
        #[arg(
            long,
            help = "Enable user linger via loginctl so the service survives logout and reboot"
        )]
        linger: bool,
        #[arg(
            long = "env",
            value_name = "KEY=VALUE",
            help = "Extra environment variables written to agy-tools.env (repeatable)"
        )]
        extra_env: Vec<String>,
    },
    /// Stop, disable, and remove the systemd --user service
    Uninstall {
        #[arg(long, help = "Also delete the generated agy-tools.env file")]
        purge_env: bool,
    },
    /// Start the systemd --user service
    Start,
    /// Stop the systemd --user service
    Stop,
    /// Restart the systemd --user service
    Restart,
    /// Inspect service state, endpoint, and health check status
    Status,
    /// Stream or inspect service logs from journalctl --user
    Logs {
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: usize,
        #[arg(short = 'f', long)]
        follow: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum PricingAction {
    /// List observed models and their resolved unit prices
    List,
    /// Sync latest public model pricing from LiteLLM / OpenRouter
    Sync,
    /// Set custom unit price ($ per 1M tokens) for a model or family
    Set {
        model: String,
        #[arg(long)]
        input: f64,
        #[arg(long)]
        cache_read: f64,
        #[arg(long)]
        output: f64,
        #[arg(long, default_value_t = 0.0)]
        cache_write: f64,
        #[arg(long)]
        note: Option<String>,
    },
    /// Remove custom price override for a model
    Reset { model: String },
}

#[derive(Subcommand, Debug)]
pub enum AuthAction {
    /// Import the currently logged-in agy CLI account into the local vault
    Import {
        #[arg(long, help = "Optional short alias for this account (e.g. pro1, work)")]
        alias: Option<String>,
    },
    /// Add an account via Google OAuth browser login
    Login {
        #[arg(long, help = "Optional short alias for this account")]
        alias: Option<String>,
        #[arg(long, help = "Print the authorization URL without opening a browser")]
        no_browser: bool,
    },
    /// List all accounts in the local vault with live quota summary
    #[command(visible_alias = "ls")]
    List,
    /// Set or clear an account alias
    Alias {
        account: String,
        alias: Option<String>,
    },
    /// Enable or disable lightweight auto-warmup for an account
    Warmup {
        account: String,
        #[arg(long, conflicts_with = "disable")]
        enable: bool,
        #[arg(long, conflicts_with = "enable")]
        disable: bool,
    },
    /// Remove an account from the local vault
    #[command(visible_alias = "rm")]
    Remove { account: String },
}

#[derive(clap::Args, Debug)]
pub struct WarmupConfigArgs {
    #[arg(long, help = "Strategy mode: immediate | adaptive | scheduled")]
    mode: Option<String>,
    #[arg(long, help = "Default work start time in HH:MM")]
    work_start: Option<String>,
    #[arg(long, help = "Default work end time in HH:MM")]
    work_end: Option<String>,
    #[arg(long, help = "Lead time in minutes before work start (30-270)")]
    lead_minutes: Option<u16>,
    #[arg(long, help = "Adaptive lookback window in days (7-90)")]
    lookback_days: Option<u32>,
    #[arg(long, help = "Logical day boundary hour (0-8)")]
    day_boundary_hour: Option<u8>,
    #[arg(long, help = "Use measured 5h burn duration in adaptive mode: on | off")]
    measured_burn: Option<String>,
    #[arg(long, help = "Separate weekday and weekend profiles: on | off")]
    split_weekend: Option<String>,
    #[arg(long, help = "Stagger multi-account warmups across 5h window: on | off")]
    stagger: Option<String>,
    #[arg(long, help = "Stagger step in minutes (15-180) or 'auto'")]
    stagger_step: Option<String>,
    #[arg(long, help = "Pause adaptive warmup after N idle days (0 disables, max 30)")]
    idle_pause_days: Option<u16>,
    #[arg(long, help = "Timezone offset: 'local', '+08:00', '-05:00', or minutes")]
    tz_offset: Option<String>,
    #[arg(long, help = "Reset warmup configuration to defaults")]
    reset: bool,
}

#[derive(Subcommand, Debug)]
pub enum WarmupAction {
    /// Inspect inferred work-hours profile, hold windows, and per-account warmup schedule
    Plan,
    /// View or update adaptive warmup strategy configuration
    Config(Box<WarmupConfigArgs>),
}

pub fn run(cli: Cli) -> Result<()> {
    let paths = AppPaths::resolve();

    match cli.command {
        Commands::Env {
            install,
            uninstall,
            refresh,
        } => {
            let cfg = crate::agyconfig::ConfigPaths::from_app(&paths);
            if install || uninstall {
                crate::agyconfig::set_shell_hook(&cfg, install)?;
                for s in crate::agyconfig::shell_hook_status(&cfg) {
                    let status = if !s.exists {
                        "missing"
                    } else if s.installed && s.has_wrapper {
                        "installed (with agy wrapper)"
                    } else if s.installed {
                        "installed"
                    } else {
                        "not installed"
                    };
                    println!("{}: {}", s.file, status);
                }
                return Ok(());
            }
            if refresh {
                print!("{}", crate::agyconfig::render_env_refresh(&cfg)?);
            } else {
                print!("{}", crate::agyconfig::render_env_exports(&cfg)?);
            }
            return Ok(());
        }
        Commands::Serve { host, port } => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            return rt.block_on(run_server(paths, host, port));
        }
        Commands::Service { action } => {
            return run_service_command(&paths, action, cli.format);
        }
        Commands::Statusline { action } => {
            return run_statusline_command(&paths, action, cli.format);
        }
        Commands::Auth { action } => {
            return run_auth_command(&paths, action, cli.format);
        }
        Commands::Whoami => {
            return run_whoami_command(&paths, cli.format);
        }
        Commands::Update { check, version } => {
            return run_update_command(&paths, check, version, cli.format);
        }
        Commands::Switch {
            account,
            resume_latest,
        } => {
            return run_switch_command(&paths, &account, resume_latest, cli.format);
        }
        Commands::Warmup {
            respect_schedule,
            action,
        } => {
            return run_warmup_command(&paths, respect_schedule, action, cli.format);
        }
        Commands::Quota {
            live: true, target, ..
        } => {
            return run_live_quota_command(&paths, target.as_deref(), cli.format);
        }
        _ => {}
    }

    let mut conn = open_stats_db(&paths.stats_db)?;

    if matches!(cli.command, Commands::Sync) {
        let report = sync_all(&mut conn, &paths)?;
        match cli.format {
            OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&report)?),
            OutputFormat::Md | OutputFormat::Table => {
                let style = Style::stdout();
                println!(
                    "{}",
                    style.ok_line(&format!(
                        "Synced {} files  {}  {}",
                        style.bold(&report.scanned_files.to_string()),
                        style.dim(&format!(
                            "({} updated · {} requests · {} sessions · {} quota pts)",
                            report.updated_files,
                            report.new_requests,
                            report.sessions_synced,
                            report.quota_rows_added
                        )),
                        style.dim(&format!("{}ms", report.duration_ms))
                    ))
                );
            }
        }
        return Ok(());
    }

    if !cli.no_sync {
        let _ = sync_all(&mut conn, &paths);
    }

    let mut pricing = PricingEngine::load(&paths);

    match cli.command {
        Commands::Summary(f) => {
            let filter = QueryFilter::from(&f);
            let s = get_summary(&conn, &filter, &pricing)?;
            match cli.format {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&s)?),
                OutputFormat::Md => {
                    println!("### AGY Usage Summary (`{}`)\n", f.range);
                    println!("| Metric | Value |");
                    println!("|---|---|");
                    println!(
                        "| Requests | {} (token-tracked: {}, errors: {}) |",
                        s.total_requests, s.token_tracked_requests, s.error_requests
                    );
                    println!(
                        "| Sessions / Projects | {} / {} |",
                        s.session_count, s.project_count
                    );
                    println!("| Input Tokens | {} |", fmt_tokens(s.input_tokens));
                    println!(
                        "| Cache Read Tokens | {} ({:.1}% hit) |",
                        fmt_tokens(s.cache_read_tokens),
                        s.cache_hit_rate_pct
                    );
                    println!("| Output Tokens | {} |", fmt_tokens(s.output_tokens));
                    println!("| Total Tokens | {} |", fmt_tokens(s.total_tokens));
                    println!(
                        "| Estimated Cost (USD) | ${:.4} (coverage {:.1}%) |",
                        s.estimated_cost_usd, s.priced_coverage_pct
                    );
                    println!("| Tool Calls | {} |", s.tool_calls_total);
                }
                OutputFormat::Table => {
                    let style = Style::stdout();
                    println!(
                        "{}",
                        style.section_header(
                            "AGY Usage Summary",
                            Some(&format!("range={}", f.range))
                        )
                    );
                    let err_part = if s.error_requests > 0 {
                        style.red(&format!("{} errors", s.error_requests))
                    } else {
                        style.dim("0 errors")
                    };
                    println!(
                        "{}",
                        style.kv_line(
                            "Requests",
                            13,
                            &format!(
                                "{}  {}",
                                style.bold(&s.total_requests.to_string()),
                                style.dim(&format!("(tracked: {}, ", s.token_tracked_requests))
                                    + &err_part
                                    + &style.dim(")")
                            )
                        )
                    );
                    println!(
                        "{}",
                        style.kv_line(
                            "Sessions/Proj",
                            13,
                            &format!(
                                "{} sessions across {} projects",
                                style.bold(&s.session_count.to_string()),
                                style.bold(&s.project_count.to_string())
                            )
                        )
                    );
                    println!(
                        "{}",
                        style.kv_line(
                            "Tokens",
                            13,
                            &format!(
                                "{} total  {}",
                                style.bold(&fmt_tokens(s.total_tokens)),
                                style.dim(&format!(
                                    "(in {} · cache {} [{}] · out {})",
                                    fmt_tokens(s.input_tokens),
                                    fmt_tokens(s.cache_read_tokens),
                                    style.hit_rate(s.cache_hit_rate_pct),
                                    fmt_tokens(s.output_tokens)
                                ))
                            )
                        )
                    );
                    println!(
                        "{}",
                        style.kv_line(
                            "Est. Cost",
                            13,
                            &format!(
                                "{}  {}",
                                style.fg_bold(&fmt_usd(s.estimated_cost_usd), COLOR_GREEN),
                                style.dim(&format!(
                                    "(in {} · cache {} · out {} · priced {:.1}%)",
                                    fmt_usd(s.input_cost_usd),
                                    fmt_usd(s.cache_read_cost_usd),
                                    fmt_usd(s.output_cost_usd),
                                    s.priced_coverage_pct
                                ))
                            )
                        )
                    );
                    println!(
                        "{}",
                        style.kv_line(
                            "Tool Calls",
                            13,
                            &style.bold(&s.tool_calls_total.to_string())
                        )
                    );
                    if !s.top_models.is_empty() {
                        println!("\n{}", style.section_header("Top Models", None));
                        let mut table = Table::new(vec![
                            Column::left("MODEL"),
                            Column::right("REQS"),
                            Column::right("TOKENS"),
                            Column::right("COST"),
                            Column::left("SOURCE"),
                        ]);
                        for m in &s.top_models {
                            let label =
                                format_model_with_variants(&m.model, &m.variants, 34, &style);
                            table.push_row(vec![
                                label,
                                m.requests.to_string(),
                                fmt_tokens(m.total_tokens),
                                fmt_usd(m.estimated_cost_usd),
                                style.dim(&m.pricing_source),
                            ]);
                        }
                        println!("{}", table.render(&style));
                    }
                    if !s.top_projects.is_empty() {
                        println!("\n{}", style.section_header("Top Projects", None));
                        let mut table = Table::new(vec![
                            Column::left_max("PROJECT", 32),
                            Column::right("REQS"),
                            Column::right("TOKENS"),
                            Column::right("COST"),
                        ]);
                        for p in &s.top_projects {
                            table.push_row(vec![
                                p.project_name.clone(),
                                p.requests.to_string(),
                                fmt_tokens(p.total_tokens),
                                fmt_usd(p.estimated_cost_usd),
                            ]);
                        }
                        println!("{}", table.render(&style));
                    }
                }
            }
        }
        Commands::Daily(f) => {
            let filter = QueryFilter::from(&f);
            let pts = get_timeseries(&conn, &filter, &pricing, "day")?;
            print_timeseries(&pts, cli.format, "Day")?;
        }
        Commands::Hourly(f) => {
            let filter = QueryFilter::from(&f);
            let pts = get_timeseries(&conn, &filter, &pricing, "hour")?;
            print_timeseries(&pts, cli.format, "Hour")?;
        }
        Commands::Models(f) => {
            let filter = QueryFilter::from(&f);
            let rows = get_models(&conn, &filter, &pricing)?;
            match cli.format {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&rows)?),
                OutputFormat::Md => {
                    println!("| Model | Reqs | Input | Cache Read | Hit% | Output | Est. Cost | Source |");
                    println!("|---|---:|---:|---:|---:|---:|---:|---|");
                    for r in rows {
                        println!(
                            "| {} | {} | {} | {} | {:.1}% | {} | ${:.4} | {} |",
                            r.model,
                            r.requests,
                            fmt_tokens(r.input_tokens),
                            fmt_tokens(r.cache_read_tokens),
                            r.cache_hit_rate_pct,
                            fmt_tokens(r.output_tokens),
                            r.estimated_cost_usd,
                            r.pricing_source
                        );
                    }
                }
                OutputFormat::Table => {
                    let style = Style::stdout();
                    let mut table = Table::new(vec![
                        Column::left("MODEL"),
                        Column::right("REQS"),
                        Column::right("INPUT"),
                        Column::right("CACHE"),
                        Column::right("HIT%"),
                        Column::right("OUTPUT"),
                        Column::right("COST"),
                        Column::left("SOURCE"),
                    ]);
                    let mut tot_reqs = 0u64;
                    let mut tot_in = 0u64;
                    let mut tot_cache = 0u64;
                    let mut tot_out = 0u64;
                    let mut tot_cost = 0.0f64;
                    let row_count = rows.len();
                    for r in rows {
                        tot_reqs += r.requests;
                        tot_in += r.input_tokens;
                        tot_cache += r.cache_read_tokens;
                        tot_out += r.output_tokens;
                        tot_cost += r.estimated_cost_usd;
                        let source_styled = if r.pricing_source == "unpriced" {
                            style.amber(&r.pricing_source)
                        } else {
                            style.dim(&r.pricing_source)
                        };
                        table.push_row(vec![
                            format_model_with_variants(&r.model, &r.variants, 34, &style),
                            r.requests.to_string(),
                            fmt_tokens(r.input_tokens),
                            fmt_tokens(r.cache_read_tokens),
                            style.hit_rate(r.cache_hit_rate_pct),
                            fmt_tokens(r.output_tokens),
                            fmt_usd(r.estimated_cost_usd),
                            source_styled,
                        ]);
                    }
                    if row_count > 1 {
                        table.set_footer(vec![
                            "TOTAL".to_string(),
                            tot_reqs.to_string(),
                            fmt_tokens(tot_in),
                            fmt_tokens(tot_cache),
                            style.hit_rate(weighted_hit_rate(tot_in, tot_cache)),
                            fmt_tokens(tot_out),
                            fmt_usd(tot_cost),
                            String::new(),
                        ]);
                    }
                    println!(
                        "{}",
                        table.render_or_empty(&style, "No model usage recorded in this range.")
                    );
                }
            }
        }
        Commands::Projects(f) => {
            let filter = QueryFilter::from(&f);
            let rows = get_projects(&conn, &filter, &pricing)?;
            match cli.format {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&rows)?),
                OutputFormat::Md => {
                    println!("| Project | Sessions | Reqs | Total Tokens | Hit% | Est. Cost |");
                    println!("|---|---:|---:|---:|---:|---:|");
                    for r in rows {
                        println!(
                            "| {} | {} | {} | {} | {:.1}% | ${:.4} |",
                            r.project_name,
                            r.sessions,
                            r.requests,
                            fmt_tokens(r.total_tokens),
                            r.cache_hit_rate_pct,
                            r.estimated_cost_usd
                        );
                    }
                }
                OutputFormat::Table => {
                    let style = Style::stdout();
                    let mut table = Table::new(vec![
                        Column::left_max("PROJECT", 32),
                        Column::right("SESSIONS"),
                        Column::right("REQS"),
                        Column::right("TOTAL TOK"),
                        Column::right("HIT%"),
                        Column::right("COST"),
                    ]);
                    let mut tot_sessions = 0u64;
                    let mut tot_reqs = 0u64;
                    let mut tot_in = 0u64;
                    let mut tot_cache = 0u64;
                    let mut tot_tokens = 0u64;
                    let mut tot_cost = 0.0f64;
                    let row_count = rows.len();
                    for r in rows {
                        tot_sessions += r.sessions;
                        tot_reqs += r.requests;
                        tot_in += r.input_tokens;
                        tot_cache += r.cache_read_tokens;
                        tot_tokens += r.total_tokens;
                        tot_cost += r.estimated_cost_usd;
                        table.push_row(vec![
                            r.project_name,
                            r.sessions.to_string(),
                            r.requests.to_string(),
                            fmt_tokens(r.total_tokens),
                            style.hit_rate(r.cache_hit_rate_pct),
                            fmt_usd(r.estimated_cost_usd),
                        ]);
                    }
                    if row_count > 1 {
                        table.set_footer(vec![
                            "TOTAL".to_string(),
                            tot_sessions.to_string(),
                            tot_reqs.to_string(),
                            fmt_tokens(tot_tokens),
                            style.hit_rate(weighted_hit_rate(tot_in, tot_cache)),
                            fmt_usd(tot_cost),
                        ]);
                    }
                    println!(
                        "{}",
                        table.render_or_empty(&style, "No project usage recorded in this range.")
                    );
                }
            }
        }
        Commands::Accounts(f) => {
            let filter = QueryFilter::from(&f);
            let rows = get_accounts(&conn, &filter, &pricing)?;
            match cli.format {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&rows)?),
                OutputFormat::Md => {
                    println!(
                        "| Account | Plan | Sessions | Reqs | Total Tokens | Hit% | Est. Cost |"
                    );
                    println!("|---|---|---:|---:|---:|---:|---:|");
                    for r in rows {
                        println!(
                            "| {} | {} | {} | {} | {} | {:.1}% | ${:.4} |",
                            r.account_email,
                            r.plan_tier,
                            r.sessions,
                            r.requests,
                            fmt_tokens(r.total_tokens),
                            r.cache_hit_rate_pct,
                            r.estimated_cost_usd
                        );
                    }
                }
                OutputFormat::Table => {
                    let style = Style::stdout();
                    let mut table = Table::new(vec![
                        Column::left_max("ACCOUNT", 32),
                        Column::left("PLAN"),
                        Column::right("SESS"),
                        Column::right("REQS"),
                        Column::right("TOTAL TOK"),
                        Column::right("HIT%"),
                        Column::right("COST"),
                    ]);
                    let mut tot_sessions = 0u64;
                    let mut tot_reqs = 0u64;
                    let mut tot_in = 0u64;
                    let mut tot_cache = 0u64;
                    let mut tot_tokens = 0u64;
                    let mut tot_cost = 0.0f64;
                    let row_count = rows.len();
                    for r in rows {
                        tot_sessions += r.sessions;
                        tot_reqs += r.requests;
                        tot_in += r.input_tokens;
                        tot_cache += r.cache_read_tokens;
                        tot_tokens += r.total_tokens;
                        tot_cost += r.estimated_cost_usd;
                        table.push_row(vec![
                            r.account_email,
                            style.tier_badge(&truncate_width(&r.plan_tier, 16)),
                            r.sessions.to_string(),
                            r.requests.to_string(),
                            fmt_tokens(r.total_tokens),
                            style.hit_rate(r.cache_hit_rate_pct),
                            fmt_usd(r.estimated_cost_usd),
                        ]);
                    }
                    if row_count > 1 {
                        table.set_footer(vec![
                            "TOTAL".to_string(),
                            String::new(),
                            tot_sessions.to_string(),
                            tot_reqs.to_string(),
                            fmt_tokens(tot_tokens),
                            style.hit_rate(weighted_hit_rate(tot_in, tot_cache)),
                            fmt_usd(tot_cost),
                        ]);
                    }
                    println!(
                        "{}",
                        table.render_or_empty(&style, "No account usage recorded in this range.")
                    );
                }
            }
        }
        Commands::Sessions {
            filter,
            limit,
            include_subagents,
            sort,
        } => {
            let qf = QueryFilter::from(&filter);
            let rows = get_sessions(&conn, &qf, &pricing, limit, include_subagents, &sort)?;
            match cli.format {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&rows)?),
                OutputFormat::Md => {
                    println!("| Session ID | Title | Project | Subagents | Reqs | Total Tokens | Est. Cost |");
                    println!("|---|---|---|---:|---:|---:|---:|");
                    for r in rows {
                        println!(
                            "| `{}` | {} | {} | {} | {} | {} | ${:.4} |",
                            r.conversation_id.chars().take(8).collect::<String>(),
                            truncate(&r.title, 36),
                            r.project_name,
                            r.subagent_count,
                            r.requests,
                            fmt_tokens(r.total_tokens),
                            r.estimated_cost_usd
                        );
                    }
                }
                OutputFormat::Table => {
                    let style = Style::stdout();
                    let mut table = Table::new(vec![
                        Column::left("ID"),
                        Column::left("TITLE"),
                        Column::left_max("PROJECT", 18),
                        Column::right("SUB"),
                        Column::right("REQS"),
                        Column::right("TOKENS"),
                        Column::right("COST"),
                    ]);
                    for r in rows {
                        let short_id: String = r.conversation_id.chars().take(8).collect();
                        let title_base = truncate_width(&r.title, 34);
                        let title_cell = if r.primary_model_variant.is_empty() {
                            title_base
                        } else {
                            format!(
                                "{title_base} {}",
                                style.variant_badge(&r.primary_model_variant)
                            )
                        };
                        table.push_row(vec![
                            style.dim(&short_id),
                            title_cell,
                            r.project_name,
                            r.subagent_count.to_string(),
                            r.requests.to_string(),
                            fmt_tokens(r.total_tokens),
                            fmt_usd(r.estimated_cost_usd),
                        ]);
                    }
                    println!(
                        "{}",
                        table.render_or_empty(&style, "No matching sessions found.")
                    );
                }
            }
        }
        Commands::Requests {
            conversation_id,
            filter,
            limit,
            search,
            status,
        } => {
            if let Some(cid) = conversation_id.as_deref() {
                if let Some(detail) = get_session_detail(&conn, cid, &pricing)? {
                    match cli.format {
                        OutputFormat::Json => {
                            println!("{}", serde_json::to_string_pretty(&detail)?)
                        }
                        _ => {
                            let items: Vec<_> = detail.requests.into_iter().take(limit).collect();
                            print_requests(&items, cli.format);
                        }
                    }
                    return Ok(());
                }
            }
            let mut qf = QueryFilter::from(&filter);
            qf.conversation_id = conversation_id;
            let page = get_requests(
                &conn,
                &qf,
                &pricing,
                1,
                limit,
                search.as_deref(),
                status.as_deref(),
                "recent",
            )?;
            match cli.format {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&page)?),
                _ => print_requests(&page.items, cli.format),
            }
        }
        Commands::Tools { filter, limit } => {
            let qf = QueryFilter::from(&filter);
            let rows = get_tools(&conn, &qf, limit)?;
            match cli.format {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&rows)?),
                OutputFormat::Md => {
                    println!("| Tool | Calls | Errors | Error Rate |");
                    println!("|---|---:|---:|---:|");
                    for r in rows {
                        println!(
                            "| {} | {} | {} | {:.1}% |",
                            r.tool_name, r.calls, r.errors, r.error_rate_pct
                        );
                    }
                }
                OutputFormat::Table => {
                    let style = Style::stdout();
                    let mut table = Table::new(vec![
                        Column::left_max("TOOL", 34),
                        Column::right("CALLS"),
                        Column::right("ERRORS"),
                        Column::right("ERR%"),
                    ]);
                    for r in rows {
                        let err_str = if r.errors > 0 {
                            style.red(&r.errors.to_string())
                        } else {
                            style.dim("0")
                        };
                        let err_pct = format!("{:.1}%", r.error_rate_pct);
                        let err_pct_styled = if r.error_rate_pct >= 10.0 {
                            style.red(&err_pct)
                        } else if r.error_rate_pct > 0.0 {
                            style.amber(&err_pct)
                        } else {
                            style.dim(&err_pct)
                        };
                        table.push_row(vec![
                            r.tool_name,
                            r.calls.to_string(),
                            err_str,
                            err_pct_styled,
                        ]);
                    }
                    println!(
                        "{}",
                        table.render_or_empty(&style, "No tool calls recorded in this range.")
                    );
                }
            }
        }
        Commands::Quota { hours, account, .. } => {
            let q = get_quota_overview(&conn, hours, account.as_deref())?;
            match cli.format {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&q)?),
                OutputFormat::Md => {
                    println!("| Account | Pool | Remaining | Burn/h | ETA Empty | Reset Time |");
                    println!("|---|---|---:|---:|---:|---|");
                    for p in q.latest {
                        println!(
                            "| {} | {} | {:.1}% | {} | {} | {} |",
                            p.account_email,
                            p.pool,
                            p.remaining_fraction * 100.0,
                            p.burn_rate_per_hour_pct
                                .map(|v| format!("{v:.2}%"))
                                .unwrap_or_else(|| "-".to_string()),
                            p.eta_empty_hours
                                .map(|v| format!("{v:.1}h"))
                                .unwrap_or_else(|| "-".to_string()),
                            p.reset_time
                        );
                    }
                }
                OutputFormat::Table => {
                    let style = Style::stdout();
                    if q.latest.is_empty() {
                        println!(
                            "{}",
                            style.muted("No quota snapshots recorded yet. Run agy-statusline with telemetry_enabled=true.")
                        );
                    } else {
                        let mut table = Table::new(vec![
                            Column::left_max("ACCOUNT", 26),
                            Column::left_max("POOL", 16),
                            Column::left("REMAINING"),
                            Column::right("BURN/H"),
                            Column::right("ETA"),
                            Column::left("RESET"),
                        ]);
                        for p in q.latest {
                            let pct = (p.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as i32;
                            let rem = format!(
                                "{} {}",
                                style.quota_bar(p.remaining_fraction),
                                style.fg_bold(&format!("{pct:>3}%"), Style::quota_color(pct))
                            );
                            let burn = p
                                .burn_rate_per_hour_pct
                                .map(|v| format!("{v:.2}%"))
                                .unwrap_or_else(|| style.dim("-"));
                            let eta = p
                                .eta_empty_hours
                                .map(|v| format!("{v:.1}h"))
                                .unwrap_or_else(|| style.dim("-"));
                            let rst = format_reset_compact(&p.reset_time);
                            table.push_row(vec![
                                p.account_email,
                                p.pool,
                                rem,
                                burn,
                                eta,
                                style.dim(&rst),
                            ]);
                        }
                        println!("{}", table.render(&style));
                    }
                }
            }
        }
        Commands::Pricing { action } => match action {
            PricingAction::List => {
                let ov = get_pricing_overview(&conn, &pricing)?;
                match cli.format {
                    OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&ov)?),
                    OutputFormat::Md => {
                        println!(
                            "| Model | Source | Input $/1M | Cache $/1M | Output $/1M | Reqs |"
                        );
                        println!("|---|---|---:|---:|---:|---:|");
                        for m in ov.observed_models {
                            let (i, c, o) = m
                                .price
                                .as_ref()
                                .map(|p| {
                                    (
                                        p.input_per_million,
                                        p.cache_read_per_million,
                                        p.output_per_million,
                                    )
                                })
                                .unwrap_or((0.0, 0.0, 0.0));
                            println!(
                                "| {} | {} | {:.3} | {:.3} | {:.3} | {} |",
                                m.model, m.resolved_source, i, c, o, m.requests
                            );
                        }
                    }
                    OutputFormat::Table => {
                        let style = Style::stdout();
                        let sync_sub = format!(
                            "{} synced models · {}",
                            ov.synced_model_count,
                            format_local_minute(&ov.synced_at)
                        );
                        println!(
                            "{}\n",
                            style.section_header("Model Pricing", Some(&sync_sub))
                        );
                        let mut table = Table::new(vec![
                            Column::left_max("MODEL", 32),
                            Column::left("SOURCE"),
                            Column::right("IN$/1M"),
                            Column::right("CR$/1M"),
                            Column::right("OUT$/1M"),
                            Column::right("REQS"),
                        ]);
                        for m in ov.observed_models {
                            let is_unpriced = m.price.is_none() || m.resolved_source == "unpriced";
                            let source_styled = if is_unpriced {
                                style.amber(&truncate_width(&m.resolved_source, 18))
                            } else {
                                style.dim(&truncate_width(&m.resolved_source, 18))
                            };
                            let (i_str, c_str, o_str) = match m.price.as_ref() {
                                Some(p) if !is_unpriced => (
                                    format!("{:.3}", p.input_per_million),
                                    format!("{:.3}", p.cache_read_per_million),
                                    format!("{:.3}", p.output_per_million),
                                ),
                                _ => (style.dim("-"), style.dim("-"), style.dim("-")),
                            };
                            table.push_row(vec![
                                m.model,
                                source_styled,
                                i_str,
                                c_str,
                                o_str,
                                m.requests.to_string(),
                            ]);
                        }
                        println!(
                            "{}",
                            table.render_or_empty(&style, "No observed models yet.")
                        );
                    }
                }
            }
            PricingAction::Sync => {
                let cached = PricingEngine::sync_from_online(&paths)?;
                match cli.format {
                    OutputFormat::Json => println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "synced_at": cached.synced_at,
                            "source_url": cached.source_url,
                            "model_count": cached.models.len()
                        }))?
                    ),
                    _ => {
                        let style = Style::stdout();
                        println!(
                            "{}",
                            style.ok_line(&format!(
                                "Synced {} model prices  {}",
                                style.bold(&cached.models.len().to_string()),
                                style.dim(&format!(
                                    "({} · {})",
                                    cached.source_url,
                                    format_local_minute(&cached.synced_at)
                                ))
                            ))
                        );
                    }
                }
            }
            PricingAction::Set {
                model,
                input,
                cache_read,
                output,
                cache_write,
                note,
            } => {
                pricing.set_custom_price(
                    &paths,
                    &model,
                    ModelPrice {
                        input_per_million: input,
                        cache_read_per_million: cache_read,
                        cache_write_per_million: cache_write,
                        output_per_million: output,
                        long_context_threshold: None,
                        long_input_per_million: None,
                        long_cache_read_per_million: None,
                        long_output_per_million: None,
                        note,
                    },
                )?;
                let style = Style::stdout();
                println!(
                    "{}",
                    style.ok_line(&format!("Saved custom price for {}", style.bold(&model)))
                );
            }
            PricingAction::Reset { model } => {
                let removed = pricing.remove_custom_price(&paths, &model)?;
                let style = Style::stdout();
                if removed {
                    println!(
                        "{}",
                        style.ok_line(&format!(
                            "Removed custom price override for {}",
                            style.bold(&model)
                        ))
                    );
                } else {
                    println!(
                        "{}",
                        style.warn_line(&format!("No custom price override found for {model}"))
                    );
                }
            }
        },
        Commands::Sync
        | Commands::Serve { .. }
        | Commands::Env { .. }
        | Commands::Service { .. }
        | Commands::Statusline { .. }
        | Commands::Auth { .. }
        | Commands::Whoami
        | Commands::Update { .. }
        | Commands::Switch { .. }
        | Commands::Warmup { .. } => {}
    }

    Ok(())
}

fn is_safe_resume_cid(cid: &str) -> bool {
    !cid.is_empty()
        && cid.len() <= 128
        && !cid.starts_with('-')
        && cid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn build_runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

fn run_update_command(
    paths: &AppPaths,
    check_only: bool,
    version: Option<String>,
    fmt: OutputFormat,
) -> Result<()> {
    let (info, release) = check_update(paths, version.as_deref())?;
    let json = matches!(fmt, OutputFormat::Json);

    let style = Style::stdout();
    if check_only {
        if json {
            println!("{}", serde_json::to_string_pretty(&info)?);
        } else if info.update_available {
            println!(
                "{}",
                style.warn_line(&format!(
                    "Update available: {} → {}",
                    style.dim(&info.current_version),
                    style.fg_bold(&info.latest_version, COLOR_GREEN)
                ))
            );
            let bin = invoked_bin_name();
            println!(
                "  Run {} to install it.",
                style.cyan(&format!("{bin} update"))
            );
        } else {
            println!(
                "{}",
                style.ok_line(&format!(
                    "Already up to date ({})",
                    style.bold(&info.current_version)
                ))
            );
        }
        return Ok(());
    }

    if !info.update_available && version.is_none() {
        if json {
            println!("{}", serde_json::to_string_pretty(&info)?);
        } else {
            println!(
                "{}",
                style.ok_line(&format!(
                    "Already up to date ({})",
                    style.bold(&info.current_version)
                ))
            );
        }
        return Ok(());
    }

    let report = apply_update(paths, &release)?;
    let (restarted, restart_error) = if service_is_running() {
        match restart_service() {
            Ok(()) => (true, None),
            Err(err) => (false, Some(err.to_string())),
        }
    } else {
        (false, None)
    };
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "tag": report.tag,
                "updated": report.updated,
                "service_restarted": restarted,
                "restart_error": restart_error,
            }))?
        );
    } else {
        println!(
            "{}",
            style.ok_line(&format!(
                "Updated {} to {}",
                style.bold(&report.updated.join(", ")),
                style.fg_bold(&report.tag, COLOR_GREEN)
            ))
        );
        if restarted {
            println!(
                "  {}",
                style.dim("Restarted the agy-tools background service.")
            );
        } else if let Some(err) = restart_error {
            let bin = invoked_bin_name();
            println!(
                "  {}",
                style.warn_line(&format!(
                    "Binary updated, but automatic service restart failed: {err} (run `{bin} svc restart`)"
                ))
            );
        } else {
            let bin = invoked_bin_name();
            println!(
                "  {}",
                style.dim(&format!(
                    "Restart any running `{bin} serve` process to use the new version."
                ))
            );
        }
    }
    Ok(())
}

fn run_statusline_command(
    paths: &AppPaths,
    action: StatuslineAction,
    fmt: OutputFormat,
) -> Result<()> {
    match action {
        StatuslineAction::Install { path } => {
            let report = install_statusline(paths, path.as_deref())?;
            if fmt == OutputFormat::Json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                let style = Style::stdout();
                println!(
                    "{}",
                    style.ok_line(&format!(
                        "Enabled agy-statusline in {}",
                        style.dim(&report.settings_path)
                    ))
                );
                if let Some(cmd) = &report.command {
                    println!("{}", style.kv_line("Command", 9, &style.cyan(cmd)));
                }
            }
        }
        StatuslineAction::Status => {
            let report = statusline_install_status(paths);
            if fmt == OutputFormat::Json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                let style = Style::stdout();
                let enabled_val = if report.enabled {
                    style.green("enabled")
                } else {
                    style.amber("disabled")
                };
                let bin_val = if report.binary_executable {
                    style.green("ok (executable)")
                } else if report.binary_exists {
                    style.amber("not executable")
                } else {
                    style.red("missing")
                };
                println!("{}", style.section_header("agy-statusline", None));
                println!("{}", style.kv_line("Status", 9, &enabled_val));
                println!(
                    "{}",
                    style.kv_line(
                        "Command",
                        9,
                        report.command.as_deref().unwrap_or("-")
                    )
                );
                println!("{}", style.kv_line("Binary", 9, &bin_val));
                println!(
                    "{}",
                    style.kv_line("Settings", 9, &style.dim(&report.settings_path))
                );
            }
        }
        StatuslineAction::Uninstall => {
            let report = uninstall_statusline(paths)?;
            if fmt == OutputFormat::Json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                let style = Style::stdout();
                println!(
                    "{}",
                    style.ok_line(&format!(
                        "Disabled statusLine in {}",
                        style.dim(&report.settings_path)
                    ))
                );
            }
        }
    }
    Ok(())
}

fn run_service_command(paths: &AppPaths, action: ServiceAction, fmt: OutputFormat) -> Result<()> {
    match action {
        ServiceAction::Install {
            host,
            port,
            no_start,
            linger,
            extra_env,
        } => {
            let result = install_service(
                paths,
                ServiceInstallOptions {
                    host,
                    port,
                    no_start,
                    linger,
                    extra_env,
                },
            )?;
            if fmt == OutputFormat::Json {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                println!("Installed {}", result.service);
                println!("  Unit:    {}", result.unit_path);
                println!("  Env:     {}", result.env_path);
                println!("  Binary:  {}", result.binary_path);
                println!("  Listen:  http://{}:{}", result.host, result.port);
                println!("  Started: {}", if result.started { "yes" } else { "no" });
                if !result.captured_env_keys.is_empty() {
                    println!("  EnvKeys: {}", result.captured_env_keys.join(", "));
                }
                if let Some(hint) = result.linger_hint {
                    println!("  Hint:    {hint}");
                }
            }
        }
        ServiceAction::Uninstall { purge_env } => {
            let result = uninstall_service(paths, purge_env)?;
            if fmt == OutputFormat::Json {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                println!("Uninstalled {}", result.service);
                println!(
                    "  Unit removed: {} ({})",
                    if result.removed_unit {
                        "yes"
                    } else {
                        "not found"
                    },
                    result.unit_path
                );
                if purge_env {
                    println!(
                        "  Env removed:  {} ({})",
                        if result.removed_env {
                            "yes"
                        } else {
                            "not found"
                        },
                        result.env_path
                    );
                }
            }
        }
        ServiceAction::Start => {
            let result = control_service(paths, "start")?;
            print_service_action(&result.action, &result.status, fmt)?;
        }
        ServiceAction::Stop => {
            let result = control_service(paths, "stop")?;
            print_service_action(&result.action, &result.status, fmt)?;
        }
        ServiceAction::Restart => {
            let result = control_service(paths, "restart")?;
            print_service_action(&result.action, &result.status, fmt)?;
        }
        ServiceAction::Status => {
            let status = service_status(paths)?;
            if fmt == OutputFormat::Json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                print_service_status(&status);
            }
        }
        ServiceAction::Logs { lines, follow } => {
            show_service_logs(lines, follow)?;
        }
    }
    Ok(())
}

fn print_service_action(action: &str, status: &ServiceStatus, fmt: OutputFormat) -> Result<()> {
    if fmt == OutputFormat::Json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "service": status.service,
                "action": action,
                "status": status,
            }))?
        );
    } else {
        let style = Style::stdout();
        println!(
            "{}",
            style.ok_line(&format!(
                "Service {} completed {}",
                style.bold(action),
                style.dim(&format!("({}/{})", status.active_state, status.sub_state))
            ))
        );
        print_service_status(status);
    }
    Ok(())
}

fn print_service_status(status: &ServiceStatus) {
    let style = Style::stdout();
    let is_active = status.active_state == "active";
    let dot = if is_active {
        style.fg_bold("●", COLOR_GREEN)
    } else {
        style.fg_bold("●", COLOR_RED)
    };
    let state_text = format!("{} ({})", status.active_state, status.sub_state);
    let state_styled = if is_active {
        style.green(&state_text)
    } else {
        style.red(&state_text)
    };
    let health_styled = if status.health_ok {
        format!(
            "{} {}",
            style.green("ok"),
            style.dim(&format!("({})", status.health_url))
        )
    } else {
        format!(
            "{} {}",
            style.red("unreachable"),
            style.dim(&format!("({})", status.health_url))
        )
    };

    println!("{}", style.section_header(&status.service, None));
    println!(
        "{}",
        style.kv_line("State", 9, &format!("{dot} {state_styled}"))
    );
    let installed_val = if status.installed {
        style.green("yes")
    } else {
        style.amber("no")
    };
    println!("{}", style.kv_line("Installed", 9, &installed_val));
    println!("{}", style.kv_line("Enabled", 9, &status.enabled_state));
    if let Some(pid) = status.main_pid {
        println!("{}", style.kv_line("PID", 9, &pid.to_string()));
    }
    println!(
        "{}",
        style.kv_line(
            "Listen",
            9,
            &style.cyan(&format!("http://{}:{}", status.host, status.port))
        )
    );
    println!("{}", style.kv_line("Health", 9, &health_styled));
    if let Some(linger) = status.linger_enabled {
        let linger_val = if linger {
            style.green("enabled")
        } else {
            style.amber("disabled")
        };
        println!("{}", style.kv_line("Linger", 9, &linger_val));
    }
    println!(
        "{}",
        style.kv_line("Unit", 9, &style.dim(&status.unit_path))
    );
    println!("{}", style.kv_line("Env", 9, &style.dim(&status.env_path)));
}

fn run_auth_command(paths: &AppPaths, action: AuthAction, fmt: OutputFormat) -> Result<()> {
    match action {
        AuthAction::Import { alias } => {
            let acc = import_current_agy_account(paths, alias)?;
            let rt = build_runtime()?;
            let client = build_http_client()?;
            let refresh = rt.block_on(refresh_single_account(&client, paths, &acc.id))?;
            match fmt {
                OutputFormat::Json => println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "imported": true,
                        "id": acc.id,
                        "email": acc.email,
                        "alias": acc.alias,
                        "quota": refresh.quota,
                        "refresh_error": refresh.error
                    }))?
                ),
                _ => {
                    let style = Style::stdout();
                    let alias_suffix = acc
                        .alias
                        .as_deref()
                        .map(|a| format!(" {}", style.fg_bold(&format!("@{a}"), COLOR_CYAN)))
                        .unwrap_or_default();
                    println!(
                        "{}",
                        style.ok_line(&format!(
                            "Imported account: {}{alias_suffix}",
                            style.bold(&acc.email)
                        ))
                    );
                    if let Some(err) = refresh.error {
                        println!(
                            "  {}",
                            style.warn_line(&format!("Live quota warning: {err}"))
                        );
                    } else if let Some(q) = refresh.quota {
                        let img_summary =
                            if let Some((min_frac, rst)) = crate::ui::is_shared_image_pool(&q.image_models) {
                                let pct = (min_frac * 100.0).round() as i32;
                                if rst == "-" {
                                    format!("{pct}%")
                                } else {
                                    format!("{pct}% ({rst})")
                                }
                            } else if q.image_models.is_empty() {
                                "-".to_string()
                            } else {
                                format!("{} pools", q.image_models.len())
                            };
                        println!(
                            "  {}  {}",
                            style.tier_badge(&q.subscription_tier),
                            style.dim(&format!(
                                "Pools: {} · Image: {img_summary}",
                                q.groups.len(),
                            ))
                        );
                    }
                }
            }
        }
        AuthAction::Login { alias, no_browser } => {
            let rt = build_runtime()?;
            let client = build_http_client()?;
            let acc = rt.block_on(async {
                let listener = PendingOAuthListener::bind().await?;
                println!(
                    "Open this URL to sign in with Google:\n  {}\n",
                    listener.auth_url
                );
                if !no_browser {
                    try_open_browser(&listener.auth_url);
                }
                println!(
                    "Waiting for OAuth callback on {} ...",
                    listener.redirect_uri
                );
                let (code, redirect_uri) = listener.wait_for_code(Duration::from_secs(300)).await?;
                let login = complete_oauth_code(&client, &code, &redirect_uri).await?;
                let saved = upsert_oauth_account(paths, login, alias)?;
                let _ = refresh_single_account(&client, paths, &saved.id).await;
                Ok::<_, anyhow::Error>(saved)
            })?;
            match fmt {
                OutputFormat::Json => println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "logged_in": true,
                        "id": acc.id,
                        "email": acc.email,
                        "alias": acc.alias
                    }))?
                ),
                _ => {
                    let style = Style::stdout();
                    println!(
                        "{}",
                        style.ok_line(&format!(
                            "Added account via OAuth: {}",
                            style.bold(&acc.email)
                        ))
                    );
                }
            }
        }
        AuthAction::List => {
            let accounts = list_public_accounts(paths)?;
            print_vault_accounts(&accounts, fmt)?;
        }
        AuthAction::Alias { account, alias } => {
            let updated = update_account_settings(paths, &account, Some(alias), None)?;
            match fmt {
                OutputFormat::Json => println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "id": updated.id,
                        "email": updated.email,
                        "alias": updated.alias,
                    }))?
                ),
                _ => {
                    let style = Style::stdout();
                    let alias_text = updated
                        .alias
                        .as_deref()
                        .map(|a| style.fg_bold(&format!("@{a}"), COLOR_CYAN))
                        .unwrap_or_else(|| style.dim("(cleared)"));
                    println!(
                        "{}",
                        style.ok_line(&format!(
                            "Updated alias for {} → {alias_text}",
                            style.bold(&updated.email)
                        ))
                    );
                }
            }
        }
        AuthAction::Warmup {
            account,
            enable,
            disable,
        } => {
            let next_state = enable || !disable;
            let updated = update_account_settings(paths, &account, None, Some(next_state))?;
            match fmt {
                OutputFormat::Json => println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "id": updated.id,
                        "email": updated.email,
                        "auto_warmup": updated.auto_warmup,
                    }))?
                ),
                _ => {
                    let style = Style::stdout();
                    let state_text = if updated.auto_warmup {
                        style.green("ENABLED")
                    } else {
                        style.dim("DISABLED")
                    };
                    println!(
                        "{}",
                        style.ok_line(&format!(
                            "Auto-warmup for {} is now {state_text}",
                            style.bold(&updated.email)
                        ))
                    );
                }
            }
        }
        AuthAction::Remove { account } => {
            let removed = delete_account(paths, &account)?;
            match fmt {
                OutputFormat::Json => println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "removed": true,
                        "id": removed.id,
                        "email": removed.email,
                    }))?
                ),
                _ => {
                    let style = Style::stdout();
                    println!(
                        "{}",
                        style.ok_line(&format!(
                            "Removed account {} from local vault.",
                            style.bold(&removed.email)
                        ))
                    );
                }
            }
        }
    }
    Ok(())
}

fn run_whoami_command(paths: &AppPaths, fmt: OutputFormat) -> Result<()> {
    let identity = read_current_agy_identity(paths);
    let accounts = list_public_accounts(paths).unwrap_or_default();
    let matched = identity.as_ref().and_then(|id| {
        accounts
            .iter()
            .find(|a| a.email.eq_ignore_ascii_case(&id.email))
    });

    match fmt {
        OutputFormat::Json => println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "current": identity,
                "vault_account": matched
            }))?
        ),
        _ => {
            let style = Style::stdout();
            match identity {
                Some(id) => {
                    let alias = matched
                        .and_then(|a| a.alias.as_deref())
                        .map(|a| format!(" {}", style.fg_bold(&format!("@{a}"), COLOR_CYAN)))
                        .unwrap_or_default();
                    let tier = matched
                        .and_then(|a| a.quota.as_ref())
                        .map(|q| q.subscription_tier.as_str())
                        .unwrap_or("UNKNOWN");
                    println!(
                        "{} {}{alias}",
                        style.fg_bold("●", COLOR_GREEN),
                        style.bold(&id.email)
                    );
                    println!("{}", style.kv_line("Tier", 6, &style.tier_badge(tier)));
                    println!("{}", style.kv_line("Source", 6, &style.dim(&id.source)));
                }
                None => {
                    println!(
                        "{} {}",
                        style.fg_bold("●", COLOR_AMBER),
                        style.muted(&format!(
                            "No active agy CLI token found at {}",
                            paths.agy_token_unified.display()
                        ))
                    );
                }
            }
        }
    }
    Ok(())
}

fn run_switch_command(
    paths: &AppPaths,
    query: &str,
    resume_latest: bool,
    fmt: OutputFormat,
) -> Result<()> {
    let rt = build_runtime()?;
    let client = build_http_client()?;
    let switched = rt.block_on(switch_account(&client, paths, query))?;

    match fmt {
        OutputFormat::Json if !resume_latest => println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "switched": true,
                "id": switched.id,
                "email": switched.email,
                "alias": switched.alias
            }))?
        ),
        _ => {
            let style = Style::stdout();
            let alias = switched
                .alias
                .as_deref()
                .map(|a| format!(" {}", style.fg_bold(&format!("@{a}"), COLOR_CYAN)))
                .unwrap_or_default();
            println!(
                "{}",
                style.ok_line(&format!(
                    "Switched active agy CLI account to {}{alias}",
                    style.bold(&switched.email)
                ))
            );
        }
    }

    if resume_latest {
        let cwd = std::env::current_dir()?;
        let mut cmd = std::process::Command::new("agy");
        if let Some((cid, title)) = find_latest_workspace_conversation(paths, &cwd)
            .filter(|(cid, _)| is_safe_resume_cid(cid))
        {
            let label = if title.is_empty() {
                cid.chars().take(8).collect::<String>()
            } else {
                title
            };
            println!("Resuming latest workspace conversation: {label} ({cid})");
            cmd.args(["--resume", &cid]);
        } else {
            println!("No workspace conversation found; launching `agy --continue`");
            cmd.arg("--continue");
        }

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let err = cmd.exec();
            return Err(anyhow::anyhow!("failed to exec agy: {err}"));
        }
        #[cfg(not(unix))]
        {
            let status = cmd.status()?;
            if !status.success() {
                return Err(anyhow::anyhow!("agy exited with status {status}"));
            }
        }
    }

    Ok(())
}

fn run_live_quota_command(paths: &AppPaths, target: Option<&str>, fmt: OutputFormat) -> Result<()> {
    let rt = build_runtime()?;
    let client = build_http_client()?;
    let outcomes = rt.block_on(async {
        match target {
            Some(q) => Ok(vec![refresh_single_account(&client, paths, q).await?]),
            None => refresh_all_accounts(&client, paths).await,
        }
    })?;

    if outcomes.is_empty() {
        if fmt == OutputFormat::Json {
            println!("[]");
        } else {
            let bin = invoked_bin_name();
            println!("No accounts in vault yet. Run `{bin} auth import` or `{bin} auth login`.");
        }
        return Ok(());
    }

    let accounts = list_public_accounts(paths)?;
    let filtered: Vec<AccountPublicView> = match target {
        Some(_) => {
            let ids: std::collections::HashSet<&str> =
                outcomes.iter().map(|o| o.account_id.as_str()).collect();
            accounts
                .into_iter()
                .filter(|a| ids.contains(a.id.as_str()))
                .collect()
        }
        None => accounts,
    };

    print_vault_accounts(&filtered, fmt)
}

fn parse_hhmm(raw: &str) -> Result<u16> {
    let trimmed = raw.trim();
    let (h_str, m_str) = trimmed
        .split_once(':')
        .ok_or_else(|| anyhow::anyhow!("expected HH:MM format, got '{raw}'"))?;
    let h: u16 = h_str
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid hour in '{raw}'"))?;
    let m: u16 = m_str
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid minute in '{raw}'"))?;
    if h >= 24 || m >= 60 {
        anyhow::bail!("time out of range in '{raw}'");
    }
    Ok(h * 60 + m)
}

fn parse_on_off(raw: &str, flag: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Ok(true),
        "off" | "false" | "0" | "no" => Ok(false),
        _ => anyhow::bail!("invalid value '{raw}' for {flag}; expected on|off"),
    }
}

fn parse_tz_offset(raw: &str) -> Result<Option<i32>> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("local") || trimmed.eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    if let Ok(mins) = trimmed.parse::<i32>() {
        return Ok(Some(mins));
    }
    let (sign, rest) = if let Some(r) = trimmed.strip_prefix('+') {
        (1, r)
    } else if let Some(r) = trimmed.strip_prefix('-') {
        (-1, r)
    } else {
        anyhow::bail!("invalid timezone offset '{raw}'; expected local, +HH:MM, -HH:MM, or minutes");
    };
    let (h_str, m_str) = rest
        .split_once(':')
        .unwrap_or((rest, "0"));
    let h: i32 = h_str
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid timezone offset '{raw}'"))?;
    let m: i32 = m_str
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid timezone offset '{raw}'"))?;
    if !(0..=14).contains(&h) || !(0..60).contains(&m) {
        anyhow::bail!("timezone offset out of range: '{raw}'");
    }
    Ok(Some(sign * (h * 60 + m)))
}

fn fmt_wall_min(min: u16) -> String {
    format!("{:02}:{:02}", (min / 60) % 24, min % 60)
}

fn fmt_tz_offset(mins: i32) -> String {
    let sign = if mins >= 0 { '+' } else { '-' };
    let abs = mins.abs();
    format!("UTC{sign}{:02}:{:02}", abs / 60, abs % 60)
}

fn fmt_ts_with_offset(ts: Option<i64>, offset_mins: i32) -> String {
    let Some(t) = ts else {
        return "-".to_string();
    };
    let Some(tz) = chrono::FixedOffset::east_opt(offset_mins * 60) else {
        return t.to_string();
    };
    chrono::DateTime::from_timestamp(t, 0)
        .map(|dt| dt.with_timezone(&tz).format("%m-%d %H:%M").to_string())
        .unwrap_or_else(|| t.to_string())
}

fn warmup_status_label(status: AccountWarmupStatus) -> &'static str {
    match status {
        AccountWarmupStatus::Disabled => "disabled",
        AccountWarmupStatus::IdlePaused => "idle_paused",
        AccountWarmupStatus::Holding => "holding",
        AccountWarmupStatus::Ready => "ready",
        AccountWarmupStatus::AlreadyRunning => "running",
        AccountWarmupStatus::WeeklyExhausted => "7d_exhausted",
        AccountWarmupStatus::Error => "error",
    }
}

fn run_warmup_command(
    paths: &AppPaths,
    respect_schedule: bool,
    action: Option<WarmupAction>,
    fmt: OutputFormat,
) -> Result<()> {
    match action {
        Some(WarmupAction::Plan) => {
            let (config, plan) = build_warmup_plan(paths)?;
            match fmt {
                OutputFormat::Json => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "config": config,
                            "plan": plan
                        }))?
                    );
                }
                OutputFormat::Md => {
                    println!(
                        "Mode: `{}` | State: `{:?}` | TZ: `{}` | Lead: `{}m`\n",
                        config.mode.as_str(),
                        plan.global_state,
                        fmt_tz_offset(plan.timezone_offset_minutes),
                        plan.profile.effective_lead_minutes
                    );
                    println!("| Account | Active | Slot | Stagger | Status | Next Warmup | Expected Reset | Reason |");
                    println!("| --- | :---: | :---: | :---: | --- | --- | --- | --- |");
                    for a in &plan.accounts {
                        println!(
                            "| {} | {} | {} | +{}m | {} | {} | {} | {} |",
                            a.email,
                            if a.is_active { "*" } else { "" },
                            a.slot.map(|s| s.to_string()).unwrap_or_else(|| "-".into()),
                            a.stagger_offset_minutes,
                            warmup_status_label(a.status),
                            fmt_ts_with_offset(a.next_warmup_ts, plan.timezone_offset_minutes),
                            fmt_ts_with_offset(a.expected_reset_ts, plan.timezone_offset_minutes),
                            a.reason
                        );
                    }
                }
                OutputFormat::Table => {
                    let style = Style::stdout();
                    let state_str = match plan.global_state {
                        GlobalWarmupState::Immediate => "immediate",
                        GlobalWarmupState::Active => "active",
                        GlobalWarmupState::IdlePaused => "idle_paused",
                    };
                    println!(
                        "{}  mode={}  state={}  tz={}  lead={}m",
                        style.bold("Warmup Plan"),
                        style.cyan(config.mode.as_str()),
                        state_str,
                        fmt_tz_offset(plan.timezone_offset_minutes),
                        plan.profile.effective_lead_minutes
                    );
                    let wd_str = plan
                        .profile
                        .weekday
                        .as_ref()
                        .map(|b| {
                            format!(
                                "{}-{} ({}d, {:?})",
                                fmt_wall_min(b.work_start_min),
                                fmt_wall_min(b.work_end_min),
                                b.sample_days,
                                plan.profile.weekday_confidence
                            )
                        })
                        .unwrap_or_else(|| "fallback".to_string());
                    let we_str = plan
                        .profile
                        .weekend
                        .as_ref()
                        .map(|b| {
                            format!(
                                "{}-{} ({}d, {:?})",
                                fmt_wall_min(b.work_start_min),
                                fmt_wall_min(b.work_end_min),
                                b.sample_days,
                                plan.profile.weekend_confidence
                            )
                        })
                        .unwrap_or_else(|| "fallback".to_string());
                    let burn_str = match (
                        plan.profile.measured_burn_minutes,
                        plan.profile.clamped_burn_minutes,
                    ) {
                        (Some(raw), Some(clamped)) => format!(
                            "{raw}m -> clamped {clamped}m ({} episodes)",
                            plan.profile.burn_episodes
                        ),
                        _ => format!("default ({} episodes)", plan.profile.burn_episodes),
                    };
                    println!(
                        "  profile: active_days={}  weekday={}  weekend={}  burn={}",
                        plan.profile.total_active_days, wd_str, we_str, burn_str
                    );
                    let mut tbl = Table::new(vec![
                        Column::left("ACCOUNT"),
                        Column::left("ACTIVE"),
                        Column::right("SLOT"),
                        Column::right("STAGGER"),
                        Column::left("STATUS"),
                        Column::left("NEXT WARMUP"),
                        Column::left("EXPECTED RESET"),
                        Column::left("REASON"),
                    ]);
                    for a in &plan.accounts {
                        tbl.push_row(vec![
                            a.alias
                                .as_deref()
                                .map(|al| format!("{al} ({})", a.email))
                                .unwrap_or_else(|| a.email.clone()),
                            if a.is_active { "yes".into() } else { String::new() },
                            a.slot.map(|s| format!("#{s}")).unwrap_or_else(|| "-".into()),
                            format!("+{}m", a.stagger_offset_minutes),
                            warmup_status_label(a.status).to_string(),
                            fmt_ts_with_offset(a.next_warmup_ts, plan.timezone_offset_minutes),
                            fmt_ts_with_offset(a.expected_reset_ts, plan.timezone_offset_minutes),
                            a.reason.clone(),
                        ]);
                    }
                    println!("{}", tbl.render(&style));
                }
            }
            Ok(())
        }
        Some(WarmupAction::Config(args)) => {
            let WarmupConfigArgs {
                mode,
                work_start,
                work_end,
                lead_minutes,
                lookback_days,
                day_boundary_hour,
                measured_burn,
                split_weekend,
                stagger,
                stagger_step,
                idle_pause_days,
                tz_offset,
                reset,
            } = *args;
            let mut cfg = if reset {
                WarmupConfig::default()
            } else {
                load_warmup_config(paths)
            };
            let mut modified = reset;
            if let Some(m) = mode {
                cfg.mode = WarmupMode::parse(&m).ok_or_else(|| {
                    anyhow::anyhow!("invalid mode '{m}'; expected immediate|adaptive|scheduled")
                })?;
                modified = true;
            }
            if let Some(ws) = work_start {
                cfg.default_work_start_min = parse_hhmm(&ws)?;
                modified = true;
            }
            if let Some(we) = work_end {
                cfg.default_work_end_min = parse_hhmm(&we)?;
                modified = true;
            }
            if let Some(lm) = lead_minutes {
                cfg.lead_minutes = lm;
                modified = true;
            }
            if let Some(ld) = lookback_days {
                cfg.lookback_days = ld;
                modified = true;
            }
            if let Some(dbh) = day_boundary_hour {
                cfg.day_boundary_hour = dbh;
                modified = true;
            }
            if let Some(mb) = measured_burn {
                cfg.adaptive_use_measured_burn = parse_on_off(&mb, "--measured-burn")?;
                modified = true;
            }
            if let Some(sw) = split_weekend {
                cfg.split_weekday_weekend = parse_on_off(&sw, "--split-weekend")?;
                modified = true;
            }
            if let Some(st) = stagger {
                cfg.stagger_accounts = parse_on_off(&st, "--stagger")?;
                modified = true;
            }
            if let Some(ss) = stagger_step {
                let trimmed = ss.trim();
                cfg.stagger_step_minutes = if trimmed.eq_ignore_ascii_case("auto") {
                    None
                } else {
                    Some(
                        trimmed
                            .parse::<u16>()
                            .map_err(|_| anyhow::anyhow!("invalid --stagger-step '{ss}'"))?,
                    )
                };
                modified = true;
            }
            if let Some(ipd) = idle_pause_days {
                cfg.idle_pause_days = ipd;
                modified = true;
            }
            if let Some(tz) = tz_offset {
                cfg.timezone_offset_minutes = parse_tz_offset(&tz)?;
                modified = true;
            }

            if modified {
                save_warmup_config(paths, &cfg)?;
            }

            match fmt {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&cfg)?),
                _ => {
                    let style = Style::stdout();
                    let header = if modified {
                        "Warmup Config (saved)"
                    } else {
                        "Warmup Config"
                    };
                    println!("{}", style.bold(header));
                    println!("  mode:               {}", cfg.mode.as_str());
                    println!(
                        "  work_window:        {} - {}",
                        fmt_wall_min(cfg.default_work_start_min),
                        fmt_wall_min(cfg.default_work_end_min)
                    );
                    println!("  lead_minutes:       {}m", cfg.lead_minutes);
                    println!("  lookback_days:      {}d", cfg.lookback_days);
                    println!("  day_boundary_hour:  {:02}:00", cfg.day_boundary_hour);
                    println!("  measured_burn:      {}", cfg.adaptive_use_measured_burn);
                    println!("  split_weekend:      {}", cfg.split_weekday_weekend);
                    println!(
                        "  stagger:            {} (step: {})",
                        cfg.stagger_accounts,
                        cfg.stagger_step_minutes
                            .map(|s| format!("{s}m"))
                            .unwrap_or_else(|| "auto".into())
                    );
                    println!("  idle_pause_days:    {}d", cfg.idle_pause_days);
                    println!(
                        "  timezone_offset:    {}",
                        cfg.timezone_offset_minutes
                            .map(fmt_tz_offset)
                            .unwrap_or_else(|| "local".into())
                    );
                }
            }
            Ok(())
        }
        None => {
            let rt = build_runtime()?;
            let client = build_http_client()?;
            let events =
                rt.block_on(run_auto_warmup_with_options(&client, paths, respect_schedule))?;
            match fmt {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&events)?),
                _ => {
                    let style = Style::stdout();
                    if events.is_empty() {
                        println!("{}", style.dim("No auto-warmup triggers needed."));
                    } else {
                        for ev in events {
                            let line = format!(
                                "{}  {}  {}",
                                style.bold(&ev.email),
                                style.cyan(&ev.model),
                                style.dim(&ev.message)
                            );
                            if ev.triggered {
                                println!("{}", style.ok_line(&line));
                            } else {
                                println!("{}", style.err_line(&line));
                            }
                        }
                    }
                }
            }
            Ok(())
        }
    }
}

fn print_vault_accounts(accounts: &[AccountPublicView], fmt: OutputFormat) -> Result<()> {
    match fmt {
        OutputFormat::Json => {
            println!("{}", serde_json::to_string_pretty(accounts)?);
            return Ok(());
        }
        OutputFormat::Md => {
            println!(
                "| # | Active | Alias | Email | Tier | Pools (5h / 7d) | Image Quota | Warmup |"
            );
            println!("|---:|:---:|---|---|---|---|---|:---:|");
            for (i, a) in accounts.iter().enumerate() {
                let active = if a.is_active { "★" } else { "" };
                let tier = a
                    .quota
                    .as_ref()
                    .map(|q| q.subscription_tier.as_str())
                    .unwrap_or("-");
                let pools = summarize_pools(a);
                let imgs = summarize_images(a);
                println!(
                    "| {} | {} | {} | {} | {} | {} | {} | {} |",
                    i + 1,
                    active,
                    a.alias.as_deref().unwrap_or("-"),
                    a.email,
                    tier,
                    pools,
                    imgs,
                    if a.auto_warmup { "on" } else { "off" }
                );
            }
            return Ok(());
        }
        OutputFormat::Table => {
            let style = Style::stdout();
            println!("{}", render_vault_accounts(accounts, &style));
        }
    }
    Ok(())
}

fn format_model_with_variants(
    model: &str,
    variants: &[crate::query::VariantBreakdown],
    max_model_width: usize,
    style: &Style,
) -> String {
    let base = truncate_width(model, max_model_width);
    let badges: Vec<String> = variants
        .iter()
        .filter(|v| !v.variant.trim().is_empty())
        .take(2)
        .map(|v| style.variant_badge(&v.variant))
        .collect();
    if badges.is_empty() {
        base
    } else {
        format!("{base} {}", badges.join(" "))
    }
}

fn summarize_pools(a: &AccountPublicView) -> String {
    let Some(ref q) = a.quota else {
        let bin = invoked_bin_name();
        return format!("not fetched (run `{bin} quota --live`)");
    };
    if q.groups.is_empty() {
        return q
            .last_error
            .as_deref()
            .map(|e| format!("err: {}", truncate(e, 42)))
            .unwrap_or_else(|| "-".to_string());
    }
    q.groups
        .iter()
        .map(|g| {
            let buckets = g
                .buckets
                .iter()
                .map(|b| {
                    let pct = (b.remaining_fraction * 100.0).round() as i32;
                    let rst = format_reset_compact(&b.reset_time);
                    if rst == "-" {
                        format!("{} {}%", b.window, pct)
                    } else {
                        format!("{} {}% ({rst})", b.window, pct)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{}: [{}]", g.display_name, buckets)
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn summarize_images(a: &AccountPublicView) -> String {
    let Some(ref q) = a.quota else {
        return "-".to_string();
    };
    if q.image_models.is_empty() {
        return "-".to_string();
    }
    if let Some((min_frac, rst)) = crate::ui::is_shared_image_pool(&q.image_models) {
        let pct = (min_frac * 100.0).round() as i32;
        return if rst == "-" {
            format!("{pct}%")
        } else {
            format!("{pct}% ({rst})")
        };
    }
    q.image_models
        .iter()
        .map(|m| {
            let pct = (m.remaining_fraction * 100.0).round() as i32;
            let rst = format_reset_compact(&m.reset_time);
            if rst == "-" {
                format!("{} {}%", m.display_name, pct)
            } else {
                format!("{} {}% ({rst})", m.display_name, pct)
            }
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn print_timeseries(
    pts: &[crate::query::TimeSeriesPoint],
    fmt: OutputFormat,
    col_name: &str,
) -> Result<()> {
    match fmt {
        OutputFormat::Json => println!("{}", serde_json::to_string_pretty(pts)?),
        OutputFormat::Md => {
            println!("| {col_name} | Reqs | Input | Cache Read | Hit% | Output | Est. Cost |");
            println!("|---|---:|---:|---:|---:|---:|---:|");
            for p in pts {
                println!(
                    "| {} | {} | {} | {} | {:.1}% | {} | ${:.4} |",
                    p.bucket,
                    p.requests,
                    fmt_tokens(p.input_tokens),
                    fmt_tokens(p.cache_read_tokens),
                    p.cache_hit_rate_pct,
                    fmt_tokens(p.output_tokens),
                    p.estimated_cost_usd
                );
            }
        }
        OutputFormat::Table => {
            let style = Style::stdout();
            let mut table = Table::new(vec![
                Column::left(&col_name.to_uppercase()),
                Column::right("REQS"),
                Column::right("INPUT"),
                Column::right("CACHE"),
                Column::right("HIT%"),
                Column::right("OUTPUT"),
                Column::right("COST"),
            ]);
            let mut tot_reqs = 0u64;
            let mut tot_in = 0u64;
            let mut tot_cache = 0u64;
            let mut tot_out = 0u64;
            let mut tot_cost = 0.0f64;
            for p in pts {
                tot_reqs += p.requests;
                tot_in += p.input_tokens;
                tot_cache += p.cache_read_tokens;
                tot_out += p.output_tokens;
                tot_cost += p.estimated_cost_usd;
                table.push_row(vec![
                    p.bucket.clone(),
                    p.requests.to_string(),
                    fmt_tokens(p.input_tokens),
                    fmt_tokens(p.cache_read_tokens),
                    style.hit_rate(p.cache_hit_rate_pct),
                    fmt_tokens(p.output_tokens),
                    fmt_usd(p.estimated_cost_usd),
                ]);
            }
            if pts.len() > 1 {
                table.set_footer(vec![
                    "TOTAL".to_string(),
                    tot_reqs.to_string(),
                    fmt_tokens(tot_in),
                    fmt_tokens(tot_cache),
                    style.hit_rate(weighted_hit_rate(tot_in, tot_cache)),
                    fmt_tokens(tot_out),
                    fmt_usd(tot_cost),
                ]);
            }
            println!(
                "{}",
                table.render_or_empty(&style, "No usage data in this range.")
            );
        }
    }
    Ok(())
}

fn print_requests(items: &[crate::query::RequestItem], fmt: OutputFormat) {
    match fmt {
        OutputFormat::Md => {
            println!("| Time | Step | Model | Input | Cache | Hit% | Output | Cost | Tools |");
            println!("|---|---:|---|---:|---:|---:|---:|---:|---|");
            for r in items {
                println!(
                    "| {} | {} | {} | {} | {} | {:.0}% | {} | ${:.4} | {} |",
                    r.created_at,
                    r.step_index,
                    r.model,
                    fmt_tokens(r.input_tokens),
                    fmt_tokens(r.cache_read_tokens),
                    r.cache_hit_rate_pct,
                    fmt_tokens(r.output_tokens),
                    r.estimated_cost_usd,
                    r.tools.join(", ")
                );
            }
        }
        _ => {
            let style = Style::stdout();
            let mut table = Table::new(vec![
                Column::left("TIME"),
                Column::right("STEP"),
                Column::left("MODEL"),
                Column::right("INPUT"),
                Column::right("CACHE"),
                Column::right("HIT%"),
                Column::right("OUTPUT"),
                Column::right("COST"),
                Column::left_max("TOOLS", 28),
            ]);
            for r in items {
                let model_base = truncate_width(&r.model, 24);
                let model_cell = if r.model_variant.is_empty() {
                    model_base
                } else {
                    format!("{model_base} {}", style.variant_badge(&r.model_variant))
                };
                let tools_cell = if r.tools.is_empty() {
                    style.dim("-")
                } else {
                    truncate_width(&r.tools.join(","), 28)
                };
                table.push_row(vec![
                    style.dim(&format_local_timestamp(&r.created_at)),
                    r.step_index.to_string(),
                    model_cell,
                    fmt_tokens(r.input_tokens),
                    fmt_tokens(r.cache_read_tokens),
                    style.hit_rate(r.cache_hit_rate_pct),
                    fmt_tokens(r.output_tokens),
                    fmt_usd(r.estimated_cost_usd),
                    tools_cell,
                ]);
            }
            println!(
                "{}",
                table.render_or_empty(&style, "No matching requests found.")
            );
        }
    }
}

fn weighted_hit_rate(input_tokens: u64, cache_read_tokens: u64) -> f64 {
    let denom = input_tokens.saturating_add(cache_read_tokens);
    if denom == 0 {
        0.0
    } else {
        (cache_read_tokens as f64 / denom as f64) * 100.0
    }
}

fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2}B", n as f64 / 1_000_000_000.0)
    } else if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else if max_chars <= 1 {
        s.chars().take(max_chars).collect()
    } else {
        let mut out: String = s.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_short_subcommand_aliases() {
        let sw = Cli::try_parse_from(["agt", "sw", "2", "-c"]).unwrap();
        assert!(matches!(
            sw.command,
            Commands::Switch {
                ref account,
                resume_latest: true
            } if account == "2"
        ));

        let quota = Cli::try_parse_from(["agt", "q", "-l"]).unwrap();
        assert!(matches!(quota.command, Commands::Quota { live: true, .. }));

        let auth_ls = Cli::try_parse_from(["agt", "auth", "ls"]).unwrap();
        assert!(matches!(
            auth_ls.command,
            Commands::Auth {
                action: AuthAction::List
            }
        ));

        let auth_rm = Cli::try_parse_from(["agt", "auth", "rm", "work"]).unwrap();
        assert!(matches!(
            auth_rm.command,
            Commands::Auth {
                action: AuthAction::Remove { ref account }
            } if account == "work"
        ));

        let svc = Cli::try_parse_from(["agt", "svc", "status"]).unwrap();
        assert!(matches!(
            svc.command,
            Commands::Service {
                action: ServiceAction::Status
            }
        ));

        let sum = Cli::try_parse_from(["agt", "sum", "--range", "7d"]).unwrap();
        assert!(matches!(sum.command, Commands::Summary(_)));

        let who = Cli::try_parse_from(["agt", "who"]).unwrap();
        assert!(matches!(who.command, Commands::Whoami));

        let up = Cli::try_parse_from(["agt", "up", "--check"]).unwrap();
        assert!(matches!(
            up.command,
            Commands::Update {
                check: true,
                version: None
            }
        ));
    }
}
