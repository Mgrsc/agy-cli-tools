use agy_statusline::config::{cli_dir, load_config, Config};
use agy_statusline::git::{collect_git_info, GitInfo};
use agy_statusline::payload::Payload;
use agy_statusline::render::render_hud;
use agy_statusline::telemetry;
use agy_statusline::theme::Theme;
use agy_statusline::transcript::{now_unix_ts, parse_transcript, AgentActivity, TranscriptSummary};
use agy_statusline::variant::{detect_live_variant_with_transcript, ModelVariantInfo};
use std::env;
use std::io::{self, Read};
use std::thread;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--preview") {
        run_preview();
        return;
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("agy-statusline {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    run_stdin();
}

fn run_stdin() {
    let mut raw = String::new();
    if io::stdin().read_to_string(&mut raw).is_err() {
        return;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let Ok(payload) = serde_json::from_str::<Payload>(trimmed) else {
        return;
    };

    let cfg = load_config();
    let cdir = cli_dir();
    let theme = Theme::resolve(&cfg.theme, &cdir);
    let now_ts = now_unix_ts();

    if cfg.telemetry_enabled {
        telemetry::record_if_changed(&payload, &cdir, now_ts);
    }

    let cwd = payload.effective_cwd();
    let fb_branch = payload
        .vcs
        .as_ref()
        .and_then(|v| v.branch.clone())
        .or_else(|| payload.workspace.as_ref().and_then(|w| w.branch.clone()));
    let fb_dirty = payload.vcs.as_ref().and_then(|v| v.dirty);
    let git_timeout = cfg.git_timeout_ms;

    let git_handle =
        thread::spawn(move || collect_git_info(&cwd, fb_branch.as_deref(), fb_dirty, git_timeout));

    let transcript = if cfg.show_activity_line {
        parse_transcript(&payload, now_ts)
    } else {
        TranscriptSummary::default()
    };

    let model_variant = if cfg.show_model_variant {
        let transcript_opt = cfg.show_activity_line.then_some(&transcript);
        detect_live_variant_with_transcript(&payload, &cdir, transcript_opt)
    } else {
        None
    };

    let git_info = git_handle.join().ok().flatten();
    for line in render_hud(
        &payload,
        &cfg,
        &theme,
        git_info.as_ref(),
        &transcript,
        model_variant.as_ref(),
        now_ts,
        true,
    ) {
        println!("{line}");
    }
}

fn run_preview() {
    let cfg = Config::default();
    let theme = Theme::resolve(&cfg.theme, &cli_dir());
    let now = now_unix_ts();
    let git = GitInfo {
        branch: "main".to_string(),
        dirty: true,
        ahead: 1,
        ..GitInfo::default()
    };

    let mut active_summary = TranscriptSummary::default();
    active_summary
        .running_tools
        .push(("cmd".to_string(), "cargo test".to_string()));
    active_summary
        .completed_tools
        .insert("read".to_string(), 12);
    active_summary.completed_tools.insert("edit".to_string(), 5);
    active_summary.completed_tools.insert("cmd".to_string(), 4);
    active_summary.completed_tools.insert("web".to_string(), 2);
    active_summary.agents.push(AgentActivity {
        role: "Researcher".to_string(),
        model: "flash".to_string(),
        running: true,
        start_ts: now - 14.0,
        end_ts: 0.0,
    });

    let cases: [(&str, &str, bool); 4] = [
        (
            "Wide (140 cols, single-line + activity)",
            r#"{"cwd":"/home/user/dev/projects/agy-cli-tools","model":{"id":"Gemini 4 Neon (Medium)","display_name":"Gemini 4 Neon (Medium)","effort":"medium"},"context_window":{"context_window_size":1048576,"used_percentage":24.0,"current_usage":{"input_tokens":20000,"cache_read_input_tokens":180000}},"quota":{"gemini-5h":{"remaining_fraction":0.852,"reset_in_seconds":11400},"gemini-weekly":{"remaining_fraction":0.684,"reset_in_seconds":515336}},"agent_state":"idle","cycle_mode":"auto","sandbox":{"enabled":false},"terminal_width":140}"#,
            true,
        ),
        (
            "Standard (108 cols)",
            r#"{"cwd":"/home/user/dev/projects/agy-cli-tools","model":{"id":"Gemini 4 Neon (XHigh)","display_name":"Gemini 4 Neon (XHigh)","effort":"xhigh"},"context_window":{"context_window_size":1048576,"used_percentage":5.5,"current_usage":{"input_tokens":5189,"cache_read_input_tokens":49095}},"quota":{"gemini-5h":{"remaining_fraction":0.852,"reset_in_seconds":11400},"gemini-weekly":{"remaining_fraction":0.684,"reset_in_seconds":515336}},"agent_state":"working","cycle_mode":"auto","sandbox":{"enabled":false},"terminal_width":108}"#,
            true,
        ),
        (
            "Narrow (74 cols, auto 2-line)",
            r#"{"cwd":"/home/user/dev/projects/agy-cli-tools","model":{"id":"Gemini 4 Neon (Medium)","display_name":"Gemini 4 Neon (Medium)","effort":"medium"},"context_window":{"context_window_size":1048576,"used_percentage":24.0},"quota":{"gemini-5h":{"remaining_fraction":0.852,"reset_in_seconds":11400},"gemini-weekly":{"remaining_fraction":0.684,"reset_in_seconds":515336}},"agent_state":"thinking","cycle_mode":"plan","sandbox":{"enabled":false},"terminal_width":74}"#,
            false,
        ),
        (
            "Alerts + High Context + Low Quota (120 cols)",
            r#"{"cwd":"/home/user/dev/projects/agy-cli-tools","model":{"id":"claude-sonnet-4-6","display_name":"Claude Sonnet 4.6 (High)"},"context_window":{"context_window_size":200000,"used_percentage":86.0,"current_usage":{"input_tokens":20000,"cache_read_input_tokens":152000}},"quota":{"3p-5h":{"remaining_fraction":0.14,"reset_in_seconds":3900},"3p-weekly":{"remaining_fraction":0.42,"reset_in_seconds":259200}},"agent_state":"thinking","cycle_mode":"plan","sandbox":{"enabled":true},"tool_confirmation_pending":true,"pending_input_count":2,"terminal_width":120}"#,
            true,
        ),
    ];

    println!(
        "agy-statusline {} preview — theme={}\n",
        env!("CARGO_PKG_VERSION"),
        theme.palette.name
    );
    for (idx, (title, json, show_act)) in cases.iter().enumerate() {
        println!("--- {title} ---");
        let payload: Payload = serde_json::from_str(json).unwrap();
        let summary = if *show_act {
            active_summary.clone()
        } else {
            TranscriptSummary::default()
        };
        let preview_variant = match idx {
            0 => Some(ModelVariantInfo {
                model_version: "gemini-4-neon-control".to_string(),
                variant: "control".to_string(),
                is_reroute: false,
            }),
            1 => Some(ModelVariantInfo {
                model_version: "gemini-4-neon-t1".to_string(),
                variant: "t1".to_string(),
                is_reroute: false,
            }),
            _ => None,
        };
        for ln in render_hud(
            &payload,
            &cfg,
            &theme,
            Some(&git),
            &summary,
            preview_variant.as_ref(),
            now,
            false,
        ) {
            println!("{ln}");
        }
        println!();
    }
}
