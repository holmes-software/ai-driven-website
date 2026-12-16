use anyhow::{anyhow, Context, Result};

use crate::theme::{extract_json, Theme, SCHEMA_PROMPT};

fn build_messages_prompt(theme: &str) -> String {
    format!(
        "Design a visual theme for a software engineer's personal resume website. \
         The theme is: \"{theme}\". Interpret it boldly and creatively, but keep \
         text readable.\n\n{SCHEMA_PROMPT}"
    )
}

const SYSTEM_PROMPT: &str = "You are a senior visual designer. \
    You output ONLY a single minified JSON object. \
    No markdown fences, no commentary, no explanations.";

/// A non-reasoning model: the output is a small JSON object, so a reasoning pass
/// only adds latency. Override with AZURE_FOUNDRY_MODEL.
const DEFAULT_MODEL: &str = "grok-4-1-fast-non-reasoning";

/// Upper bound on a theme request. The expected reply is ~250 tokens (about a second);
/// anything slower than this is treated as a failure rather than leaving the user waiting.
const REQUEST_TIMEOUT_SECS: u64 = 10;

fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .build()
        .context("building HTTP client")
}

/// Generate a CSS stylesheet for `theme`: the model picks design tokens via Microsoft
/// Foundry's chat-completions endpoint, and `Theme::to_css` renders them.
pub async fn generate_css(theme: &str) -> Result<String> {
    let url =
        std::env::var("AZURE_FOUNDRY_URL").map_err(|_| anyhow!("AZURE_FOUNDRY_URL not set"))?;
    let api_key = std::env::var("AZURE_FOUNDRY_API_KEY")
        .map_err(|_| anyhow!("AZURE_FOUNDRY_API_KEY not set"))?;
    let auth = format!("Bearer {}", api_key);
    let model = std::env::var("AZURE_FOUNDRY_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_string());

    let body = serde_json::json!({
        "messages": [
            { "role": "system", "content": SYSTEM_PROMPT },
            { "role": "user", "content": build_messages_prompt(theme) }
        ],
        "max_completion_tokens": 600,
        "temperature": 1,
        "top_p": 1,
        "model": model,
    });

    let resp = http_client()?
        .post(&url)
        .header("authorization", &auth)
        .header("content-type", "application/json")
        .json(&body)
        .send()
        .await
        .context("sending request to Azure Foundry")?;

    let status = resp.status();
    let text = resp.text().await.context("reading Azure Foundry body")?;
    if !status.is_success() {
        return Err(anyhow!("Azure Foundry returned {status}: {text}"));
    }

    let v: serde_json::Value =
        serde_json::from_str(&text).context("parsing Azure Foundry response as JSON")?;
    let content = v
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|t| t.as_str())
        .ok_or_else(|| anyhow!("unexpected Azure Foundry response shape: {text}"))?;

    let tokens = extract_json(content)
        .ok_or_else(|| anyhow!("model reply was not a JSON object: {content}"))?;
    Ok(Theme::from_json(&tokens).to_css())
}
