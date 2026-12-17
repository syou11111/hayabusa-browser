use reqwest::blocking::Client;
use serde_json::Value;
use std::thread;
use std::time::Duration;

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub fn detect_target_lang(text: &str) -> &'static str {
    let mut non_ws = 0usize;
    let mut jp_chars = 0usize;
    for ch in text.chars() {
        if ch.is_whitespace() {
            continue;
        }
        non_ws += 1;
        let code = ch as u32;
        let is_jp = (0x3040..=0x309F).contains(&code) // Hiragana
            || (0x30A0..=0x30FF).contains(&code) // Katakana
            || (0x4E00..=0x9FFF).contains(&code); // CJK Unified Ideographs
        if is_jp {
            jp_chars += 1;
        }
    }
    if non_ws > 0 && jp_chars * 5 >= non_ws {
        "en"
    } else {
        "ja"
    }
}

pub fn parse_translate_response(raw_json: &str) -> Option<String> {
    let val: Value = serde_json::from_str(raw_json).ok()?;
    let sentences = val.as_array()?.first()?.as_array()?;
    let mut out = String::new();
    for seg in sentences {
        if let Some(piece) = seg.as_array().and_then(|a| a.first()).and_then(|v| v.as_str()) {
            out.push_str(piece);
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Parses `clients5.google.com/translate_a/t?client=dict-chrome-ex` responses.
/// Supports both `[["translated", "en"], ...]` and `["translated", ...]`.
pub fn parse_dict_chrome_ex_response(raw_json: &str) -> Option<Vec<String>> {
    let val: Value = serde_json::from_str(raw_json).ok()?;
    let arr = val.as_array()?;
    if arr.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        if let Some(s) = entry.as_str() {
            out.push(s.to_string());
        } else if let Some(pair) = entry.as_array() {
            if let Some(s) = pair.first().and_then(|v| v.as_str()) {
                out.push(s.to_string());
            } else {
                return None;
            }
        } else {
            return None;
        }
    }
    Some(out)
}

/// Parses MyMemory fallback API response (`{"responseData":{"translatedText":"..."}}`).
pub fn parse_mymemory_response(raw_json: &str) -> Option<String> {
    let val: Value = serde_json::from_str(raw_json).ok()?;
    let text = val
        .get("responseData")?
        .get("translatedText")?
        .as_str()?
        .trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn build_client(timeout_secs: u64) -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(BROWSER_UA)
        .build()
        .map_err(|e| e.to_string())
}

pub fn translate_text(text: &str, target_lang: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let client = build_client(12)?;
    let single = [trimmed.to_string()];

    // 1. Primary: clients5.google.com dict-chrome-ex (POST)
    if let Ok(mut items) = translate_chunk_clients5(&client, &single, target_lang) {
        if let Some(first) = items.pop() {
            return Ok(first);
        }
    }

    // 2. Fallback 1: translate.googleapis.com single (POST)
    if let Ok(res) = translate_single_gtx_post(&client, trimmed, target_lang) {
        return Ok(res);
    }

    // 3. Fallback 2: MyMemory (independent provider if Google 429s)
    translate_single_mymemory(&client, trimmed, target_lang)
}

pub fn translate_batch(items: &[String], target_lang: &str) -> Result<Vec<String>, String> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let client = build_client(15)?;
    let mut out = Vec::with_capacity(items.len());
    let mut chunk_start = 0usize;
    let mut chunk_idx = 0usize;

    while chunk_start < items.len() {
        if chunk_idx > 0 {
            thread::sleep(Duration::from_millis(150));
        }
        let mut chunk_end = chunk_start;
        let mut cur_len = 0usize;
        while chunk_end < items.len() {
            let next_len = items[chunk_end].len() + 4;
            if chunk_end > chunk_start && (cur_len + next_len > 1600 || chunk_end - chunk_start >= 15) {
                break;
            }
            cur_len += next_len;
            chunk_end += 1;
        }

        let slice = &items[chunk_start..chunk_end];
        let translated_chunk = translate_chunk_with_fallback(&client, slice, target_lang)?;
        out.extend(translated_chunk);

        chunk_start = chunk_end;
        chunk_idx += 1;
    }

    Ok(out)
}

fn translate_chunk_with_fallback(
    client: &Client,
    slice: &[String],
    target_lang: &str,
) -> Result<Vec<String>, String> {
    // 1. Primary: clients5.google.com multi-q POST (native array response, no fragile delimiter)
    match translate_chunk_clients5(client, slice, target_lang) {
        Ok(res) if res.len() == slice.len() => return Ok(res),
        _ => {}
    }

    // 2. Fallback 1: translate.googleapis.com POST with newline separation
    let sanitized: Vec<String> = slice
        .iter()
        .map(|s| s.replace('\r', " ").replace('\n', " "))
        .collect();
    let joined = sanitized.join("\n");
    if let Ok(translated) = translate_single_gtx_post(client, &joined, target_lang) {
        let lines: Vec<String> = translated.lines().map(|l| l.trim().to_string()).collect();
        if lines.len() == slice.len() {
            return Ok(lines);
        }
        // Align gracefully without firing a 429-inducing per-item storm
        let mut aligned = Vec::with_capacity(slice.len());
        for (i, orig) in slice.iter().enumerate() {
            aligned.push(lines.get(i).cloned().unwrap_or_else(|| orig.clone()));
        }
        return Ok(aligned);
    }

    // 3. Fallback 2: MyMemory (independent provider, small newline batch <= 450 chars)
    let mut mm_out = Vec::with_capacity(slice.len());
    let mut sub_start = 0usize;
    while sub_start < sanitized.len() {
        let mut sub_end = sub_start;
        let mut len = 0usize;
        while sub_end < sanitized.len() {
            let add = sanitized[sub_end].len() + 1;
            if sub_end > sub_start && len + add > 450 {
                break;
            }
            len += add;
            sub_end += 1;
        }
        let sub_joined = sanitized[sub_start..sub_end].join("\n");
        let tr = translate_single_mymemory(client, &sub_joined, target_lang)?;
        let lines: Vec<String> = tr.lines().map(|l| l.trim().to_string()).collect();
        for (idx, orig) in slice[sub_start..sub_end].iter().enumerate() {
            mm_out.push(lines.get(idx).cloned().unwrap_or_else(|| orig.clone()));
        }
        sub_start = sub_end;
        if sub_start < sanitized.len() {
            thread::sleep(Duration::from_millis(120));
        }
    }
    Ok(mm_out)
}

fn translate_chunk_clients5(
    client: &Client,
    items: &[String],
    target_lang: &str,
) -> Result<Vec<String>, String> {
    let url = format!(
        "https://clients5.google.com/translate_a/t?client=dict-chrome-ex&sl=auto&tl={target_lang}"
    );
    let mut form_body = String::new();
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            form_body.push('&');
        }
        form_body.push_str("q=");
        for chunk in url::form_urlencoded::byte_serialize(item.as_bytes()) {
            form_body.push_str(&chunk);
        }
    }
    let resp = client
        .post(&url)
        .header("Content-Type", "application/x-www-form-urlencoded; charset=utf-8")
        .body(form_body)
        .send()
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let body = resp.text().map_err(|e| e.to_string())?;
    parse_dict_chrome_ex_response(&body).ok_or_else(|| "Invalid dict-chrome-ex response".to_string())
}

fn translate_single_gtx_post(
    client: &Client,
    text: &str,
    target_lang: &str,
) -> Result<String, String> {
    let url = format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={target_lang}&dt=t"
    );
    let encoded: String = url::form_urlencoded::byte_serialize(text.as_bytes()).collect();
    let form_body = format!("q={encoded}");
    let resp = client
        .post(&url)
        .header("Content-Type", "application/x-www-form-urlencoded; charset=utf-8")
        .body(form_body)
        .send()
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let body = resp.text().map_err(|e| e.to_string())?;
    parse_translate_response(&body).ok_or_else(|| "Invalid translation response".to_string())
}

fn translate_single_mymemory(
    client: &Client,
    text: &str,
    target_lang: &str,
) -> Result<String, String> {
    let src_lang = if target_lang == "en" { "ja" } else { "en" };
    let encoded: String = url::form_urlencoded::byte_serialize(text.as_bytes()).collect();
    let url = format!(
        "https://api.mymemory.translated.net/get?q={encoded}&langpair={src_lang}|{target_lang}"
    );
    let resp = client.get(&url).send().map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let body = resp.text().map_err(|e| e.to_string())?;
    parse_mymemory_response(&body).ok_or_else(|| "Invalid MyMemory response".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_target_language() {
        assert_eq!(detect_target_lang("Hello world, this is a browser."), "ja");
        assert_eq!(detect_target_lang("超軽量なブラウザを作っています"), "en");
    }

    #[test]
    fn parses_google_translate_json() {
        let sample = r#"[[["こんにちは世界","Hello world",null,null,1],["！","!",null,null,0]],null,"en"]"#;
        assert_eq!(
            parse_translate_response(sample),
            Some("こんにちは世界！".to_string())
        );
        assert_eq!(parse_translate_response("invalid"), None);
    }

    #[test]
    fn parses_dict_chrome_ex_json() {
        let batch = r#"[["こんにちは","en"],["世界","en"]]"#;
        assert_eq!(
            parse_dict_chrome_ex_response(batch),
            Some(vec!["こんにちは".to_string(), "世界".to_string()])
        );
        let flat = r#"["Hello","World"]"#;
        assert_eq!(
            parse_dict_chrome_ex_response(flat),
            Some(vec!["Hello".to_string(), "World".to_string()])
        );
    }

    #[test]
    fn parses_mymemory_json() {
        let sample = r#"{"responseData":{"translatedText":"こんにちは世界"},"responseStatus":200}"#;
        assert_eq!(
            parse_mymemory_response(sample),
            Some("こんにちは世界".to_string())
        );
        assert_eq!(parse_mymemory_response(r#"{"responseData":{"translatedText":""}}"#), None);
    }
}
