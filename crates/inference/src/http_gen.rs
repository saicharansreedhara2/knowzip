use std::{
    io::{BufRead, BufReader},
    time::Duration,
};

use knowzip_knowledge::{GenerateError, GenerateRequest, Generator};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// Ollama `/api/chat`, newline-delimited JSON stream.
    Ollama,
    /// OpenAI-compatible `/v1/chat/completions`, server-sent events
    /// (llama.cpp server, LM Studio, vLLM, Ollama's compat endpoint).
    OpenAi,
}

/// Generation through a local HTTP inference server.
///
/// Privacy: document text is sent to this endpoint, so by default only
/// loopback addresses are accepted. Pointing at a remote host requires an
/// explicit `allow_remote(true)`, which callers must gate on user consent.
pub struct HttpGenerator {
    protocol: Protocol,
    base_url: String,
    model: String,
    allow_remote: bool,
    timeout: Duration,
}

fn is_loopback(url: &str) -> bool {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

impl HttpGenerator {
    pub fn ollama(model: &str) -> Self {
        Self::new(Protocol::Ollama, "http://127.0.0.1:11434", model)
    }

    pub fn openai_compatible(base_url: &str, model: &str) -> Self {
        Self::new(Protocol::OpenAi, base_url, model)
    }

    pub fn new(protocol: Protocol, base_url: &str, model: &str) -> Self {
        Self {
            protocol,
            base_url: base_url.trim_end_matches('/').to_string(),
            model: model.to_string(),
            allow_remote: false,
            timeout: Duration::from_secs(300),
        }
    }

    pub fn with_base_url(mut self, url: &str) -> Self {
        self.base_url = url.trim_end_matches('/').to_string();
        self
    }

    pub fn allow_remote(mut self, yes: bool) -> Self {
        self.allow_remote = yes;
        self
    }

    pub fn with_timeout(mut self, t: Duration) -> Self {
        self.timeout = t;
        self
    }

    /// True if the server answers. Never errors; used for friendly messages.
    pub fn is_available(&self) -> bool {
        if !self.allow_remote && !is_loopback(&self.base_url) {
            return false;
        }
        let path = match self.protocol {
            Protocol::Ollama => "/api/tags",
            Protocol::OpenAi => "/v1/models",
        };
        ureq::get(format!("{}{path}", self.base_url))
            .config()
            .timeout_global(Some(Duration::from_secs(3)))
            .build()
            .call()
            .is_ok()
    }
}

/// Remove `<think>…</think>` blocks that reasoning models may emit.
pub fn strip_think(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find("<think>") {
        out.push_str(&rest[..start]);
        match rest[start..].find("</think>") {
            Some(end) => rest = &rest[start + end + "</think>".len()..],
            None => return out.trim_start().to_string(),
        }
    }
    out.push_str(rest);
    out.trim_start().to_string()
}

impl Generator for HttpGenerator {
    fn model_id(&self) -> String {
        let p = match self.protocol {
            Protocol::Ollama => "ollama",
            Protocol::OpenAi => "openai-compat",
        };
        format!("{p}:{}", self.model)
    }

    fn generate(
        &self,
        req: &GenerateRequest,
        on_token: &mut dyn FnMut(&str) -> bool,
    ) -> Result<String, GenerateError> {
        let err = |m: String| GenerateError(m);
        if !self.allow_remote && !is_loopback(&self.base_url) {
            return Err(err(format!(
                "refusing to send document text to non-local server {}; remote inference needs explicit consent",
                self.base_url
            )));
        }
        let messages = json!([
            {"role": "system", "content": req.system},
            {"role": "user", "content": req.user},
        ]);
        let (path, body) = match self.protocol {
            Protocol::Ollama => (
                "/api/chat",
                json!({
                    "model": self.model, "messages": messages, "stream": true, "think": false,
                    "options": {"temperature": req.temperature, "num_predict": req.max_tokens, "seed": req.seed},
                }),
            ),
            Protocol::OpenAi => (
                "/v1/chat/completions",
                json!({
                    "model": self.model, "messages": messages, "stream": true,
                    "temperature": req.temperature, "max_tokens": req.max_tokens, "seed": req.seed,
                }),
            ),
        };
        let resp = ureq::post(format!("{}{path}", self.base_url))
            .config()
            .timeout_global(Some(self.timeout))
            .http_status_as_error(false)
            .build()
            .send_json(body)
            .map_err(|e| err(format!("cannot reach {}: {e}", self.base_url)))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.into_body().read_to_string().unwrap_or_default();
            return Err(err(format!("server returned {status}: {}", text.chars().take(300).collect::<String>())));
        }

        let reader = BufReader::new(resp.into_body().into_reader());
        let mut full = String::new();
        // Text inside <think> blocks is withheld from the callback.
        let mut in_think = false;
        let mut pending = String::new();
        for line in reader.lines() {
            let line = line.map_err(|e| err(format!("stream error: {e}")))?;
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let payload = match self.protocol {
                Protocol::Ollama => line,
                Protocol::OpenAi => match line.strip_prefix("data:") {
                    Some(d) if d.trim() == "[DONE]" => break,
                    Some(d) => d.trim(),
                    None => continue,
                },
            };
            let v: Value = serde_json::from_str(payload).map_err(|e| err(format!("bad stream data: {e}")))?;
            if let Some(m) = v.get("error").and_then(|e| e.as_str()) {
                return Err(err(m.to_string()));
            }
            let piece = match self.protocol {
                Protocol::Ollama => v["message"]["content"].as_str(),
                Protocol::OpenAi => v["choices"][0]["delta"]["content"].as_str(),
            }
            .unwrap_or("");
            if !piece.is_empty() {
                pending.push_str(piece);
                // Emit everything that is certainly outside a think block.
                loop {
                    if in_think {
                        match pending.find("</think>") {
                            Some(i) => {
                                pending.drain(..i + "</think>".len());
                                in_think = false;
                            }
                            None => break,
                        }
                    } else if let Some(i) = pending.find("<think>") {
                        let before: String = pending.drain(..i).collect();
                        pending.drain(.."<think>".len());
                        in_think = true;
                        if !before.is_empty() {
                            full.push_str(&before);
                            if !on_token(&before) {
                                return Ok(strip_think(&full));
                            }
                        }
                    } else {
                        // Keep a possible partial "<think>" prefix buffered.
                        let keep = (1.."<think>".len()).rev().find(|&n| pending.ends_with(&"<think>"[..n])).unwrap_or(0);
                        let emit: String = pending.drain(..pending.len() - keep).collect();
                        if !emit.is_empty() {
                            full.push_str(&emit);
                            if !on_token(&emit) {
                                return Ok(strip_think(&full));
                            }
                        }
                        break;
                    }
                }
            }
            if self.protocol == Protocol::Ollama && v["done"].as_bool() == Some(true) {
                break;
            }
        }
        if !in_think && !pending.is_empty() {
            full.push_str(&pending);
            on_token(&pending);
        }
        Ok(strip_think(&full))
    }
}
