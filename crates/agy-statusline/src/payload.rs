use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Payload {
    pub cwd: Option<String>,
    pub session_id: Option<String>,
    pub conversation_id: Option<String>,
    pub transcript_path: Option<String>,
    pub model: Option<Value>,
    pub workspace: Option<Workspace>,
    pub vcs: Option<VcsPayload>,
    pub context_window: Option<ContextWindow>,
    pub quota: Option<HashMap<String, QuotaItem>>,
    pub agent_state: Option<String>,
    pub cycle_mode: Option<String>,
    #[serde(rename = "cycleMode")]
    pub cycle_mode_camel: Option<String>,
    pub permission_mode: Option<String>,
    #[serde(rename = "permissionMode")]
    pub permission_mode_camel: Option<String>,
    pub execution_mode: Option<String>,
    #[serde(rename = "executionMode")]
    pub execution_mode_camel: Option<String>,
    pub mode: Option<String>,
    pub sandbox: Option<Sandbox>,
    pub vim: Option<Vim>,
    pub orchestrator: Option<OrchestratorPayload>,
    pub artifact_count: Option<u64>,
    pub subagents: Option<Value>,
    pub task_count: Option<u64>,
    pub pending_input_count: Option<u64>,
    pub tool_confirmation_pending: Option<bool>,
    pub plan_tier: Option<String>,
    pub email: Option<String>,
    pub terminal_width: Option<usize>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Workspace {
    pub current_dir: Option<String>,
    pub project_dir: Option<String>,
    pub branch: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct VcsPayload {
    pub branch: Option<String>,
    pub dirty: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ContextWindow {
    pub total_input_tokens: Option<u64>,
    pub total_output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub context_window_size: Option<u64>,
    pub used_percentage: Option<f64>,
    pub current_usage: Option<CurrentUsage>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CurrentUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub cache_read_input_tokens: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct QuotaItem {
    pub remaining_fraction: Option<f64>,
    pub reset_time: Option<String>,
    pub reset_in_seconds: Option<u64>,
    pub disabled: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Sandbox {
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Vim {
    pub mode: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct OrchestratorPayload {
    pub planner: Option<String>,
    pub executor: Option<String>,
}

impl Payload {
    pub fn effective_cwd(&self) -> String {
        self.workspace
            .as_ref()
            .and_then(|w| w.current_dir.as_deref())
            .filter(|s| !s.is_empty())
            .or_else(|| self.cwd.as_deref().filter(|s| !s.is_empty()))
            .or_else(|| {
                self.workspace
                    .as_ref()
                    .and_then(|w| w.project_dir.as_deref())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("")
            .to_string()
    }

    pub fn effective_mode(&self) -> &str {
        for candidate in [
            self.cycle_mode.as_deref(),
            self.cycle_mode_camel.as_deref(),
            self.permission_mode.as_deref(),
            self.permission_mode_camel.as_deref(),
            self.execution_mode.as_deref(),
            self.execution_mode_camel.as_deref(),
            self.mode.as_deref(),
        ] {
            if let Some(val) = candidate {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return trimmed;
                }
            }
        }
        "default"
    }

    pub fn subagent_count_hint(&self) -> u64 {
        match &self.subagents {
            Some(Value::Array(arr)) => arr.len() as u64,
            Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
            _ => 0,
        }
    }
}
