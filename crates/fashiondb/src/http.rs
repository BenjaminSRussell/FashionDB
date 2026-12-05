//! Thin blocking HTTP helpers on top of `ureq` (rustls).  All network code in the crate goes through here
//! so it can be pointed at local fake servers in tests.

use anyhow::{anyhow, Result};
use std::time::Duration;

pub fn agent(timeout_secs: u64, follow_redirects: bool) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .http_status_as_error(false)
        .max_redirects(if follow_redirects { 10 } else { 0 })
        .max_redirects_will_error(false)
        .build()
        .into()
}

/// POST a JSON body and parse a JSON response (errors on non-2xx).
pub fn post_json<T: serde::de::DeserializeOwned>(url: &str, body: &serde_json::Value) -> Result<T> {
    let mut resp = agent(600, true)
        .post(url)
        .header("Content-Type", "application/json")
        .send(serde_json::to_vec(body)?)?;
    if !resp.status().is_success() {
        return Err(anyhow!("received {} HTTP response", resp.status().as_u16()));
    }
    Ok(resp.body_mut().read_json()?)
}

/// GET a URL (redirects followed, fragment stripped like `requests`) and return `(status, body text)`.
pub fn get_text(agent: &ureq::Agent, url: &str, headers: &[(&str, &str)]) -> Result<(u16, String)> {
    let url = url.split('#').next().unwrap_or(url);
    let mut req = agent.get(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut resp = req.call()?;
    let status = resp.status().as_u16();
    let body = resp
        .body_mut()
        .with_config()
        .limit(32 * 1024 * 1024)
        .read_to_string()
        .unwrap_or_default();
    Ok((status, body))
}
