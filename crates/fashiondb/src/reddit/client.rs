//! Minimal Reddit API client: OAuth refresh-token flow (no password grant) + the few endpoints the scraper
//! needs.  Replaces PRAW.  Real Reddit is NOT exercised by the tests; a scripted local server stands in
//! (see NOT_VERIFIED.md).
//!
//! Endpoints used (base = `FASHIONDB_REDDIT_BASE` for both token and API, otherwise the public hosts):
//!   POST /api/v1/access_token (basic auth, form grant_type=refresh_token)
//!   GET  /api/v1/me, /r/{sub}/about, /r/{sub}/search, /comments/{id}

use crate::http;
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;

#[derive(Debug)]
pub enum ApiError {
    Redirect(String),
    Forbidden,
    Status(u16),
    Other(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::Redirect(p) => write!(f, "Redirect to {p}"),
            ApiError::Forbidden => write!(f, "received 403 HTTP response"),
            ApiError::Status(c) => write!(f, "received {c} HTTP response"),
            ApiError::Other(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for ApiError {}

fn b64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for ch in data.chunks(3) {
        let n = (ch[0] as u32) << 16
            | (*ch.get(1).unwrap_or(&0) as u32) << 8
            | *ch.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= ch.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub struct RedditClient {
    token_base: String,
    api_base: String,
    client_id: String,
    client_secret: String,
    refresh_token: String,
    user_agent: String,
    agent: ureq::Agent,
    token: RefCell<Option<String>>,
}

impl RedditClient {
    pub fn new(
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
        user_agent: &str,
    ) -> Self {
        let (token_base, api_base) = match std::env::var("FASHIONDB_REDDIT_BASE") {
            Ok(b) if !b.is_empty() => (
                b.trim_end_matches('/').to_string(),
                b.trim_end_matches('/').to_string(),
            ),
            _ => (
                "https://www.reddit.com".to_string(),
                "https://oauth.reddit.com".to_string(),
            ),
        };
        RedditClient {
            token_base,
            api_base,
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            refresh_token: refresh_token.into(),
            user_agent: user_agent.into(),
            agent: http::agent(30, false),
            token: RefCell::new(None),
        }
    }

    fn fetch_token(&self) -> Result<String, ApiError> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "refresh_token")
            .append_pair("refresh_token", &self.refresh_token)
            .finish();
        let auth = format!(
            "Basic {}",
            b64(format!("{}:{}", self.client_id, self.client_secret).as_bytes())
        );
        let mut resp = self
            .agent
            .post(&format!("{}/api/v1/access_token", self.token_base))
            .header("Authorization", &auth)
            .header("User-Agent", &self.user_agent)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(body.as_bytes())
            .map_err(|e| ApiError::Other(e.to_string()))?;
        let code = resp.status().as_u16();
        if code != 200 {
            return Err(ApiError::Other(format!("received {code} HTTP response")));
        }
        let v: Value = resp
            .body_mut()
            .read_json()
            .map_err(|e| ApiError::Other(e.to_string()))?;
        v["access_token"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| ApiError::Other("response has no access_token".into()))
    }

    /// Authenticated GET returning parsed JSON; maps HTTP statuses like prawcore does.
    pub fn get(&self, path: &str, params: &[(&str, String)]) -> Result<Value, ApiError> {
        let mut retried_auth = false;
        let mut rate_limited = 0;
        loop {
            if self.token.borrow().is_none() {
                let t = self.fetch_token()?;
                *self.token.borrow_mut() = Some(t);
            }
            let mut url = url::Url::parse(&format!("{}{}", self.api_base, path))
                .map_err(|e| ApiError::Other(e.to_string()))?;
            if !params.is_empty() {
                url.query_pairs_mut()
                    .extend_pairs(params.iter().map(|(k, v)| (*k, v.as_str())));
            }
            let tok = self.token.borrow().clone().unwrap_or_default();
            let mut resp = self
                .agent
                .get(url.as_str())
                .header("User-Agent", &self.user_agent)
                .header("Authorization", &format!("bearer {tok}"))
                .call()
                .map_err(|e| ApiError::Other(e.to_string()))?;
            let code = resp.status().as_u16();
            match code {
                200 => {
                    return resp
                        .body_mut()
                        .read_json()
                        .map_err(|e| ApiError::Other(e.to_string()))
                }
                300..=399 => {
                    let loc = resp
                        .headers()
                        .get("Location")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let p = loc.split(['?', '#']).next().unwrap_or("").to_string();
                    return Err(ApiError::Redirect(p));
                }
                401 if !retried_auth => {
                    retried_auth = true;
                    *self.token.borrow_mut() = None;
                }
                403 => return Err(ApiError::Forbidden),
                429 if rate_limited < 3 => {
                    rate_limited += 1;
                    let wait = resp
                        .headers()
                        .get("Retry-After")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(1.0)
                        .clamp(0.0, 60.0);
                    std::thread::sleep(std::time::Duration::from_secs_f64(wait));
                }
                c => return Err(ApiError::Status(c)),
            }
        }
    }

    pub fn me_name(&self) -> Result<String, ApiError> {
        let v = self.get("/api/v1/me", &[])?;
        v["name"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| ApiError::Other("no name in /me response".into()))
    }

    pub fn subreddit_id(&self, name: &str) -> Result<String, ApiError> {
        let v = self.get(&format!("/r/{name}/about"), &[])?;
        Ok(v["data"]["id"].as_str().unwrap_or("").to_string())
    }

    pub fn search<'a>(
        &'a self,
        sub: &str,
        query: &str,
        sort: &str,
        time_filter: &str,
        limit: Option<usize>,
    ) -> SearchIter<'a> {
        SearchIter {
            client: self,
            sub: sub.into(),
            query: query.into(),
            sort: sort.into(),
            time_filter: time_filter.into(),
            after: None,
            remaining: limit,
            buf: VecDeque::new(),
            done: false,
        }
    }

    /// Flattened (breadth-first, `replace_more(limit=0)`) comments of a submission: `(id, body, score)`.
    pub fn comments(&self, id: &str, sort: &str) -> Result<Vec<Comment>> {
        let v = self
            .get(
                &format!("/comments/{id}"),
                &[("sort", sort.to_string()), ("raw_json", "1".into())],
            )
            .map_err(|e| anyhow!("{e}"))?;
        let kids = v
            .get(1)
            .and_then(|l| l["data"]["children"].as_array())
            .cloned()
            .unwrap_or_default();
        let mut queue: VecDeque<Value> = kids.into_iter().filter(|k| k["kind"] == "t1").collect();
        let mut out = Vec::new();
        while let Some(c) = queue.pop_front() {
            let d = &c["data"];
            out.push(Comment {
                id: d["id"].clone(),
                body: d["body"].clone(),
                score: d["score"].clone(),
            });
            if let Some(reps) = d["replies"]["data"]["children"].as_array() {
                queue.extend(reps.iter().filter(|k| k["kind"] == "t1").cloned());
            }
        }
        Ok(out)
    }
}

#[derive(Debug, Clone)]
pub struct Comment {
    pub id: Value,
    pub body: Value,
    pub score: Value,
}

#[derive(Debug, Clone)]
pub struct Submission {
    pub data: Value,
}

impl Submission {
    pub fn id(&self) -> &str {
        self.data["id"].as_str().unwrap_or("")
    }
    pub fn fullname(&self) -> String {
        self.data["name"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("t3_{}", self.id()))
    }
    pub fn score(&self) -> f64 {
        self.data["score"].as_f64().unwrap_or(0.0)
    }
}

/// Lazy paginated search (mirrors PRAW's ListingGenerator): errors surface while iterating.
pub struct SearchIter<'a> {
    client: &'a RedditClient,
    sub: String,
    query: String,
    sort: String,
    time_filter: String,
    after: Option<String>,
    remaining: Option<usize>,
    buf: VecDeque<Value>,
    done: bool,
}

impl Iterator for SearchIter<'_> {
    type Item = Result<Submission, ApiError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.remaining == Some(0) {
                return None;
            }
            if let Some(d) = self.buf.pop_front() {
                if let Some(r) = self.remaining.as_mut() {
                    *r -= 1;
                }
                return Some(Ok(Submission { data: d }));
            }
            if self.done {
                return None;
            }
            let page = self.remaining.map_or(100, |r| r.min(100));
            let mut params = vec![
                ("q", self.query.clone()),
                ("restrict_sr", "1".to_string()),
                ("sort", self.sort.clone()),
                ("t", self.time_filter.clone()),
                ("limit", page.to_string()),
                ("raw_json", "1".to_string()),
            ];
            if let Some(a) = &self.after {
                params.push(("after", a.clone()));
            }
            match self.client.get(&format!("/r/{}/search", self.sub), &params) {
                Ok(v) => {
                    let data = &v["data"];
                    self.buf.extend(
                        data["children"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default()
                            .into_iter()
                            .map(|c| c["data"].clone()),
                    );
                    self.after = data["after"].as_str().map(str::to_string);
                    if self.after.is_none() {
                        self.done = true;
                    }
                }
                Err(e) => {
                    self.done = true;
                    return Some(Err(e));
                }
            }
        }
    }
}
