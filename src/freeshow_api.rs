use serde_json::{json, Value};
use std::time::Duration;

/// Lightweight client for FreeShow's official documented REST API (default http://127.0.0.1:5506).
/// Verified endpoints: https://freeshow.app/api
#[derive(Clone)]
pub struct FreeShowClient {
    base_url: String,
    auth_key: String,
    agent: ureq::Agent,
}

impl FreeShowClient {
    pub fn new(base_url: String, auth_key: String) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_millis(800))
            .timeout_read(Duration::from_millis(1500))
            .timeout_write(Duration::from_millis(1000))
            .build();
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            auth_key: auth_key.trim().to_string(),
            agent,
        }
    }

    pub fn post_action(&self, mut payload: Value) -> Result<Option<Value>, String> {
        let mut req = self
            .agent
            .post(&self.base_url)
            .set("Content-Type", "application/json");
        if !self.auth_key.is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", self.auth_key));
            if let Some(obj) = payload.as_object_mut() {
                obj.entry("auth".to_string())
                    .or_insert_with(|| Value::String(self.auth_key.clone()));
            }
        }
        let resp = req
            .send_json(payload)
            .map_err(|e| format!("FreeShow REST error: {e}"))?;
        if resp.status() == 204 {
            return Ok(None);
        }
        let text = resp.into_string().unwrap_or_default();
        if text.trim().is_empty() {
            return Ok(None);
        }
        Ok(serde_json::from_str(&text).ok())
    }

    pub fn start_scripture(&self, reference: &str, bible_id: Option<&str>) -> Result<(), String> {
        let mut body = json!({
            "action": "start_scripture",
            "reference": reference
        });
        if let Some(id) = bible_id.map(str::trim).filter(|s| !s.is_empty()) {
            body["id"] = Value::String(id.to_string());
        }
        self.post_action(body).map(|_| ())
    }

    pub fn scripture_next(&self) -> Result<(), String> {
        self.post_action(json!({ "action": "scripture_next" }))
            .map(|_| ())
    }

    pub fn scripture_previous(&self) -> Result<(), String> {
        self.post_action(json!({ "action": "scripture_previous" }))
            .map(|_| ())
    }

    pub fn clear_slide(&self) -> Result<(), String> {
        self.post_action(json!({ "action": "clear_slide" }))
            .map(|_| ())
    }

    pub fn name_select_show(&self, name: &str) -> Result<(), String> {
        self.post_action(json!({
            "action": "name_select_show",
            "value": name
        }))
        .map(|_| ())
    }

    pub fn get_output_slide_text(&self) -> Result<String, String> {
        match self.post_action(json!({ "action": "get_output_slide_text" }))? {
            Some(v) => Ok(v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())),
            None => Ok(String::new()),
        }
    }

    pub fn ping(&self) -> bool {
        self.post_action(json!({ "action": "get_output_slide_text" }))
            .is_ok()
    }
}

