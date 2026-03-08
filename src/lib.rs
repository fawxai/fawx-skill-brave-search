//! Brave Search skill - Web search via the Brave Search API.
//!
//! Accepts a query and optional count, calls the Brave Web Search API,
//! and returns structured results with title, url, and description.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Data types
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct SearchInput {
    query: String,
    count: Option<u8>,
    api_key: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct SearchResult {
    title: String,
    url: String,
    description: String,
}

#[derive(Serialize)]
struct SearchOutput {
    results: Vec<SearchResult>,
}

#[derive(Serialize)]
struct ErrorOutput {
    error: String,
}

/// Brave API response structures (only the fields we need).
#[derive(Deserialize)]
struct BraveResponse {
    web: Option<BraveWebResults>,
}

#[derive(Deserialize)]
struct BraveWebResults {
    results: Vec<BraveWebResult>,
}

#[derive(Deserialize)]
struct BraveWebResult {
    title: String,
    url: String,
    description: Option<String>,
}

// ---------------------------------------------------------------------------
// Host API imports — linked to the "host_api_v1" WASM import module.
// ---------------------------------------------------------------------------

#[cfg(not(test))]
#[link(wasm_import_module = "host_api_v1")]
extern "C" {
    #[link_name = "log"]
    fn host_log(level: u32, msg_ptr: *const u8, msg_len: u32);
    #[link_name = "get_input"]
    fn host_get_input() -> u32;
    #[link_name = "set_output"]
    fn host_set_output(text_ptr: *const u8, text_len: u32);
    #[link_name = "kv_get"]
    fn host_kv_get(key_ptr: *const u8, key_len: u32) -> u32;
    #[link_name = "http_request"]
    fn host_http_request(
        method_ptr: *const u8,
        method_len: u32,
        url_ptr: *const u8,
        url_len: u32,
        headers_ptr: *const u8,
        headers_len: u32,
        body_ptr: *const u8,
        body_len: u32,
    ) -> u32;
}

/// Maximum string length to read from host memory.
#[cfg(not(test))]
const MAX_HOST_STRING_LEN: usize = 64 * 1024; // 64 KB for search responses

/// Read a null-terminated string from a pointer in WASM linear memory.
///
/// # Safety
/// The caller must ensure `ptr` points to valid WASM linear memory.
#[cfg(not(test))]
unsafe fn read_host_string(ptr: u32) -> String {
    if ptr == 0 {
        return String::new();
    }
    let slice = core::slice::from_raw_parts(ptr as *const u8, MAX_HOST_STRING_LEN);
    let len = slice.iter().position(|&b| b == 0).unwrap_or(MAX_HOST_STRING_LEN);
    String::from_utf8_lossy(&slice[..len]).to_string()
}

// ---------------------------------------------------------------------------
// Host API wrappers (only compiled for WASM target)
// ---------------------------------------------------------------------------

#[cfg(not(test))]
fn log(level: u32, message: &str) {
    unsafe {
        host_log(level, message.as_ptr(), message.len() as u32);
    }
}

#[cfg(not(test))]
fn get_input() -> String {
    unsafe {
        let ptr = host_get_input();
        read_host_string(ptr)
    }
}

#[cfg(not(test))]
fn set_output(text: &str) {
    unsafe {
        host_set_output(text.as_ptr(), text.len() as u32);
    }
}

#[cfg(not(test))]
fn kv_get(key: &str) -> Option<String> {
    unsafe {
        let ptr = host_kv_get(key.as_ptr(), key.len() as u32);
        if ptr == 0 {
            None
        } else {
            Some(read_host_string(ptr))
        }
    }
}

#[cfg(not(test))]
fn http_request(method: &str, url: &str, headers: &str, body: &str) -> String {
    unsafe {
        let ptr = host_http_request(
            method.as_ptr(),
            method.len() as u32,
            url.as_ptr(),
            url.len() as u32,
            headers.as_ptr(),
            headers.len() as u32,
            body.as_ptr(),
            body.len() as u32,
        );
        read_host_string(ptr)
    }
}

// ---------------------------------------------------------------------------
// Pure logic (testable without WASM runtime)
// ---------------------------------------------------------------------------

const DEFAULT_COUNT: u8 = 5;
const MAX_COUNT: u8 = 10;

fn clamp_count(count: Option<u8>) -> u8 {
    match count {
        Some(c) if c > MAX_COUNT => MAX_COUNT,
        Some(0) => DEFAULT_COUNT,
        Some(c) => c,
        None => DEFAULT_COUNT,
    }
}

fn build_search_url(query: &str, count: u8) -> String {
    let encoded_query = url_encode(query);
    format!(
        "https://api.search.brave.com/res/v1/web/search?q={}&count={}",
        encoded_query, count
    )
}

/// Minimal URL-encoding for query parameters.
fn url_encode(s: &str) -> String {
    let mut result = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                result.push(b as char);
            }
            b' ' => result.push('+'),
            _ => {
                result.push('%');
                result.push(HEX_CHARS[(b >> 4) as usize] as char);
                result.push(HEX_CHARS[(b & 0x0F) as usize] as char);
            }
        }
    }
    result
}

const HEX_CHARS: &[u8; 16] = b"0123456789ABCDEF";

fn parse_brave_response(body: &str) -> Result<Vec<SearchResult>, String> {
    let resp: BraveResponse =
        serde_json::from_str(body).map_err(|e| format!("Failed to parse Brave API response: {}", e))?;

    let web = resp.web.ok_or_else(|| "No web results in response".to_string())?;

    Ok(web
        .results
        .into_iter()
        .map(|r| SearchResult {
            title: r.title,
            url: r.url,
            description: r.description.unwrap_or_default(),
        })
        .collect())
}

fn make_error_json(msg: &str) -> String {
    match serde_json::to_string(&ErrorOutput {
        error: msg.to_string(),
    }) {
        Ok(json) => json,
        Err(_) => format!("{{\"error\":\"{}\"}}", msg.replace('"', "\\\""))
    }
}

fn make_output_json(results: Vec<SearchResult>) -> String {
    match serde_json::to_string(&SearchOutput { results }) {
        Ok(json) => json,
        Err(e) => make_error_json(&format!("Failed to serialize output: {}", e)),
    }
}

// ---------------------------------------------------------------------------
// Entry point (WASM only)
// ---------------------------------------------------------------------------

#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn run() {
    log(2, "Brave Search skill starting");

    let input = get_input();
    log(2, &format!("Received input: {}", input));

    // Parse input
    let search_input: SearchInput = match serde_json::from_str(&input) {
        Ok(q) => q,
        Err(e) => {
            let msg = format!("Invalid input: {}. Expected JSON with 'query' field.", e);
            log(4, &msg);
            set_output(&make_error_json(&msg));
            return;
        }
    };

    if search_input.query.trim().is_empty() {
        set_output(&make_error_json("Query must not be empty"));
        return;
    }

    // Resolve API key: input > kv store (credential)
    let api_key = search_input
        .api_key
        .filter(|k| !k.is_empty())
        .or_else(|| kv_get("BRAVE_API_KEY"));

    let api_key = match api_key {
        Some(k) => k,
        None => {
            let msg = "Missing BRAVE_API_KEY: provide api_key in input or set it as a host credential";
            log(4, msg);
            set_output(&make_error_json(msg));
            return;
        }
    };

    let count = clamp_count(search_input.count);
    let url = build_search_url(&search_input.query, count);
    let headers = format!("X-Subscription-Token:{}\nAccept:application/json", api_key);

    log(2, &format!("Requesting: {} (count={})", url, count));

    let response_body = http_request("GET", &url, &headers, "");

    if response_body.is_empty() {
        set_output(&make_error_json("Empty response from Brave API"));
        return;
    }

    match parse_brave_response(&response_body) {
        Ok(results) => {
            log(2, &format!("Got {} results", results.len()));
            set_output(&make_output_json(results));
        }
        Err(e) => {
            log(4, &e);
            set_output(&make_error_json(&e));
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_input_full() {
        let json = r#"{"query": "rust programming", "count": 3, "api_key": "test-key"}"#;
        let input: SearchInput = serde_json::from_str(json).unwrap();
        assert_eq!(input.query, "rust programming");
        assert_eq!(input.count, Some(3));
        assert_eq!(input.api_key.as_deref(), Some("test-key"));
    }

    #[test]
    fn test_parse_input_minimal() {
        let json = r#"{"query": "hello world"}"#;
        let input: SearchInput = serde_json::from_str(json).unwrap();
        assert_eq!(input.query, "hello world");
        assert_eq!(input.count, None);
        assert_eq!(input.api_key, None);
    }

    #[test]
    fn test_clamp_count_default() {
        assert_eq!(clamp_count(None), 5);
    }

    #[test]
    fn test_clamp_count_zero_gets_default() {
        assert_eq!(clamp_count(Some(0)), 5);
    }

    #[test]
    fn test_clamp_count_within_range() {
        assert_eq!(clamp_count(Some(3)), 3);
        assert_eq!(clamp_count(Some(10)), 10);
    }

    #[test]
    fn test_clamp_count_over_max() {
        assert_eq!(clamp_count(Some(15)), 10);
        assert_eq!(clamp_count(Some(255)), 10);
    }

    #[test]
    fn test_build_search_url() {
        let url = build_search_url("rust lang", 5);
        assert_eq!(
            url,
            "https://api.search.brave.com/res/v1/web/search?q=rust+lang&count=5"
        );
    }

    #[test]
    fn test_build_search_url_special_chars() {
        let url = build_search_url("what is 2+2?", 3);
        assert!(url.contains("q=what+is+2%2B2%3F"));
        assert!(url.contains("count=3"));
    }

    #[test]
    fn test_url_encode() {
        assert_eq!(url_encode("hello world"), "hello+world");
        assert_eq!(url_encode("a&b=c"), "a%26b%3Dc");
        assert_eq!(url_encode("safe-chars_ok.here~"), "safe-chars_ok.here~");
    }

    #[test]
    fn test_parse_brave_response_success() {
        let body = r#"{
            "web": {
                "results": [
                    {
                        "title": "Rust Language",
                        "url": "https://www.rust-lang.org",
                        "description": "A language empowering everyone."
                    },
                    {
                        "title": "Rust Wiki",
                        "url": "https://en.wikipedia.org/wiki/Rust",
                        "description": null
                    }
                ]
            }
        }"#;

        let results = parse_brave_response(body).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].title, "Rust Language");
        assert_eq!(results[0].url, "https://www.rust-lang.org");
        assert_eq!(results[0].description, "A language empowering everyone.");
        assert_eq!(results[1].description, ""); // null → empty string
    }

    #[test]
    fn test_parse_brave_response_no_web() {
        let body = r#"{"query": {"original": "test"}}"#;
        let err = parse_brave_response(body).unwrap_err();
        assert!(err.contains("No web results"));
    }

    #[test]
    fn test_parse_brave_response_invalid_json() {
        let err = parse_brave_response("not json").unwrap_err();
        assert!(err.contains("Failed to parse"));
    }

    #[test]
    fn test_parse_brave_response_empty_results() {
        let body = r#"{"web": {"results": []}}"#;
        let results = parse_brave_response(body).unwrap();
        assert!(results.is_empty());
    }

    #[test]
    fn test_make_error_json() {
        let json = make_error_json("something went wrong");
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["error"], "something went wrong");
    }

    #[test]
    fn test_make_output_json() {
        let results = vec![SearchResult {
            title: "Test".to_string(),
            url: "https://example.com".to_string(),
            description: "A test result".to_string(),
        }];
        let json = make_output_json(results);
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["results"][0]["title"], "Test");
        assert_eq!(parsed["results"][0]["url"], "https://example.com");
    }

    #[test]
    fn test_error_json_with_quotes() {
        let json = make_error_json("failed: \"bad input\"");
        // Must still be valid JSON
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(parsed["error"].as_str().unwrap().contains("bad input"));
    }
}
