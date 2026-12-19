//! Chat Completions ala OpenAI, juga untuk server yang kompatibel.

use crate::cancel::Cancel;
use crate::http::{self, Fail, Req};
use crate::provider::{Delta, Mode, Provider, Reply, sse};
use serde_json::{Value, json};

/// `max_tokens` untuk Cloudflare (diterima semua model Text Generation di W09).
const CLOUDFLARE_MAX: u64 = 8192;

pub const BASE: &str = "https://api.openai.com/v1";

/// Riwayat netral -> format OpenAI. Hasil tool dipasangkan menurut urutan.
fn convert(msgs: &[Value], echo: bool) -> Vec<Value> {
    let mut out = vec![];
    let mut wait: std::collections::VecDeque<String> = Default::default();
    // Gambar dari hasil tool (pesan `tool` hanya boleh teks): satu pesan `user` sesudah blok hasil tool.
    let mut pics: Vec<Value> = vec![];
    let flush = |out: &mut Vec<Value>, pics: &mut Vec<Value>| {
        if !pics.is_empty() {
            let mut c = vec![json!({"type":"text","text":"[llmy: images attached by the tool results above]"})];
            c.append(pics);
            out.push(json!({"role":"user","content":c}));
        }
    };
    for (i, m) in msgs.iter().enumerate() {
        if m["role"] != "tool" {
            flush(&mut out, &mut pics);
        }
        match m["role"].as_str() {
            Some("assistant") => {
                let mut o = json!({"role":"assistant","content":m["content"]});
                let calls: Vec<Value> = m["tool_calls"].as_array().into_iter().flatten().enumerate().map(|(j, c)| {
                    let id = format!("call_{i}_{j}");
                    wait.push_back(id.clone());
                    let f = &c["function"];
                    let args = match &f["arguments"] {
                        Value::String(s) => s.clone(),
                        Value::Null => "{}".into(),
                        v => v.to_string(),
                    };
                    json!({"id":id,"type":"function","function":{"name":f["name"],"arguments":args}})
                }).collect();
                if !calls.is_empty() {
                    o["tool_calls"] = json!(calls);
                } else if m["content"].as_str().is_none_or(str::is_empty) {
                    continue;
                }
                if echo {
                    // Wajib ada di setiap jawaban, juga yang tanpa thinking.
                    o["reasoning_content"] = json!(m["reasoning"].as_str().unwrap_or(""));
                }
                out.push(o);
            }
            Some("tool") => {
                if let Some(id) = wait.pop_front() {
                    out.push(json!({"role":"tool","tool_call_id":id,"content":m["content"]}));
                    for b in m["images"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                        pics.push(json!({"type":"image_url","image_url":{"url":format!("data:{};base64,{b}", crate::provider::image_mime(b))}}));
                    }
                }
            }
            _ => match m["images"].as_array().filter(|v| !v.is_empty()) {
                // Gambar di pesan pengguna (model vision pembantu): bagian teks + image_url.
                Some(imgs) => {
                    let mut c = vec![json!({"type":"text","text":m["content"]})];
                    c.extend(imgs.iter().filter_map(Value::as_str).map(|b| {
                        json!({"type":"image_url","image_url":{"url":format!("data:{};base64,{b}", crate::provider::image_mime(b))}})
                    }));
                    out.push(json!({"role":m["role"],"content":c}));
                }
                None => out.push(json!({"role":m["role"],"content":m["content"]})),
            },
        }
    }
    flush(&mut out, &mut pics);
    out
}

/// `usage` OpenAI-kompatibel: `prompt_tokens` (termasuk cache), `completion_tokens`, cache dari `prompt_tokens_details.cached_tokens`
/// (OpenAI, vLLM) atau `prompt_cache_hit_tokens` (DeepSeek).
pub fn usage(u: &Value) -> crate::provider::Usage {
    crate::provider::Usage {
        input: u["prompt_tokens"].as_u64().unwrap_or(0),
        output: u["completion_tokens"].as_u64().unwrap_or(0),
        cache: u["prompt_tokens_details"]["cached_tokens"].as_u64().or_else(|| u["prompt_cache_hit_tokens"].as_u64()).unwrap_or(0),
    }
}

pub fn chat(p: &Provider, msgs: &[Value], tools: &Value, mode: Mode, cancel: &Cancel, on: &mut dyn FnMut(Delta)) -> Result<Reply, Fail> {
    let with_tools = mode == Mode::Turn && tools.is_array();
    let mut body = json!({
        "model": p.model, "messages": convert(msgs, p.echo && with_tools), "stream": true,
        "stream_options": {"include_usage": true},
    });
    if with_tools {
        body["tools"] = tools.clone();
    }
    if let Some(t) = p.temperature {
        body["temperature"] = json!(t);
    }
    // Cloudflare Workers AI memotong keluaran di 256 token bila `max_tokens` tidak dikirim (W09, 2026-12-06): `write` file panjang
    // berakhir "Jawaban terpotong" di setiap percobaan. Dikenali dari alamatnya (`/accounts/<id>/ai/v1`).
    let cloudflare = p.base.contains("/accounts/") && p.base.ends_with("/ai/v1");
    if let Some(n) = p.out_cap.filter(|_| !with_tools).or(cloudflare.then_some(CLOUDFLARE_MAX)) {
        body["max_tokens"] = json!(n);
    }
    if let Some(e) = p.effort_sent() {
        body["reasoning_effort"] = json!(e);
    }
    if p.no_think {
        body["thinking"] = json!({"type":"disabled"});
    }
    // NVIDIA (W09b): `/think` atau effort otomatis menyalakan thinking lewat `enable_thinking`; tidak pernah `false`, karena model
    // penalaran NVIDIA berpikir secara bawaan dan mematikannya menurunkan jawaban benar (8/8 -> 3/8). Nemotron Bolt bawaannya mati.
    if p.think && !p.no_think && p.nvidia() {
        body["chat_template_kwargs"] = json!({"enable_thinking": true});
    }
    let mut out = Reply::default();
    let mut calls: Vec<(String, String)> = vec![];
    let mut finish = String::new();
    let mut plain = String::new();
    let headers = p.headers()?;
    let req = Req { base: &p.base, method: "POST", path: "/chat/completions", headers: &headers, body: &body.to_string() };
    http::request(&req, cancel, &mut |l| {
        let Some(d) = sse(l) else {
            // Server yang mengabaikan `stream` membalas JSON biasa; simpan untuk pesan error.
            if plain.len() < 500 {
                plain.push_str(l);
            }
            return Ok(());
        };
        let v: Value = serde_json::from_str(d).map_err(|e| format!("JSON model: {e}"))?;
        if !v["error"].is_null() {
            return Err(v["error"]["message"].as_str().unwrap_or("kesalahan server").to_string());
        }
        if let Some(n) = v["usage"]["total_tokens"].as_u64() {
            out.tokens = n;
            out.usage = usage(&v["usage"]);
        }
        let c = &v["choices"][0];
        let m = &c["delta"];
        for k in ["reasoning_content", "reasoning"] {
            if let Some(s) = m[k].as_str().filter(|s| !s.is_empty()) {
                out.reasoning.push_str(s);
                on(Delta::Think);
            }
        }
        // Cloudflare Workers AI mengirim token angka sebagai angka JSON (`"content":735`), bukan string (2026-12-05).
        let num = m["content"].is_number().then(|| m["content"].to_string());
        if let Some(s) = m["content"].as_str().or(num.as_deref()).filter(|s| !s.is_empty()) {
            out.content.push_str(s);
            on(Delta::Text(s));
        }
        for (pos, t) in m["tool_calls"].as_array().into_iter().flatten().enumerate() {
            // Sebagian server tidak mengirim index.
            let i = t["index"].as_u64().map_or_else(|| calls.len().saturating_sub(1).max(pos), |i| i as usize);
            if i > 128 {
                return Err("terlalu banyak tool call".into());
            }
            if calls.len() <= i {
                calls.resize(i + 1, Default::default());
            }
            calls[i].0.push_str(t["function"]["name"].as_str().unwrap_or(""));
            calls[i].1.push_str(t["function"]["arguments"].as_str().unwrap_or(""));
        }
        if let Some(f) = c["finish_reason"].as_str() {
            finish = f.into();
        }
        Ok(())
    })?;
    if finish.is_empty() {
        let why = if plain.is_empty() { "koneksi terputus sebelum jawaban selesai".into() } else { format!("balasan tidak dikenal: {plain}") };
        return Err(Fail::from(why));
    }
    out.done_reason = match finish.as_str() {
        "length" => "length",
        "content_filter" => "refusal",
        _ => "stop",
    }.into();
    out.calls = calls.into_iter().filter(|c| !c.0.is_empty()).map(|(name, args)| {
        // JSON tak sah dibiarkan sebagai teks; pemanggil menolaknya sebagai argumen salah.
        let a = if args.trim().is_empty() { json!({}) } else { serde_json::from_str(&args).unwrap_or(Value::String(args)) };
        json!({"function":{"name":name,"arguments":a}})
    }).collect();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gambar_di_pesan_user_dengan_jenisnya() {
        let o = convert(&[json!({"role":"user","content":"salin","images":["iVBORw0KGgo"]})], false);
        assert_eq!(o[0]["content"][0]["text"], "salin");
        assert_eq!(o[0]["content"][1]["image_url"]["url"], "data:image/png;base64,iVBORw0KGgo");
    }

    #[test]
    fn gambar_hasil_tool_jadi_pesan_user_sesudah_blok_tool() {
        let m = vec![
            json!({"role":"user","content":"baca"}),
            json!({"role":"assistant","content":"","tool_calls":[{"function":{"name":"pdf","arguments":{"path":"a.pdf"}}},{"function":{"name":"pdf","arguments":{"path":"b.pdf"}}}]}),
            json!({"role":"tool","content":"satu","images":["QUJD"]}),
            json!({"role":"tool","content":"dua"}),
            json!({"role":"assistant","content":"ok"}),
        ];
        let o = convert(&m, false);
        assert_eq!(o[2]["role"], "tool");
        assert_eq!(o[3]["role"], "tool");
        assert!(o[2]["content"].is_string() && o[2].get("images").is_none());
        assert_eq!(o[4]["role"], "user");
        assert_eq!(o[4]["content"][1]["image_url"]["url"], "data:image/jpeg;base64,QUJD");
        assert_eq!(o[5]["role"], "assistant");
    }

    #[test]
    fn konversi_memasangkan_tool() {
        let m = [
            json!({"role":"system","content":"s"}),
            json!({"role":"user","content":"u"}),
            json!({"role":"assistant","content":"","blocks":[1],"tool_calls":[
                {"id":"x","function":{"name":"read","arguments":{"path":"a"}}},{"function":{"name":"bash","arguments":"{}"}}]}),
            json!({"role":"tool","content":"satu"}),
            json!({"role":"tool","content":"dua"}),
            json!({"role":"assistant","content":""}),
        ];
        let o = convert(&m, false);
        assert_eq!(o.len(), 5);
        assert_eq!(o[2]["tool_calls"][0]["function"]["arguments"], "{\"path\":\"a\"}");
        assert_eq!(o[2]["tool_calls"][1]["id"], o[4]["tool_call_id"]);
        assert_eq!(o[3]["content"], "satu");
        assert!(o[2]["blocks"].is_null());
        assert!(!json!(o).to_string().contains("reasoning"));
    }

    #[test]
    fn reasoning_hanya_bila_diminta() {
        let m = [
            json!({"role":"user","content":"u"}),
            json!({"role":"assistant","content":"a","reasoning":"R"}),
            json!({"role":"assistant","content":"b","thinking":"T"}),
        ];
        let o = convert(&m, true);
        assert_eq!((&o[1]["reasoning_content"], &o[2]["reasoning_content"]), (&json!("R"), &json!("")));
        assert!(o[0]["reasoning_content"].is_null());
        let o = json!(convert(&m, false)).to_string();
        assert!(!o.contains("reasoning") && !o.contains('T'));
    }
}

#[cfg(test)]
mod uji_usage {
    use serde_json::json;

    #[test]
    fn usage_openai_dan_deepseek() {
        let u = super::usage(&json!({"prompt_tokens": 120, "completion_tokens": 30, "total_tokens": 150, "prompt_tokens_details": {"cached_tokens": 64}}));
        assert_eq!(u, crate::provider::Usage { input: 120, output: 30, cache: 64 });
        let d = super::usage(&json!({"prompt_tokens": 50, "completion_tokens": 5, "prompt_cache_hit_tokens": 40}));
        assert_eq!(d, crate::provider::Usage { input: 50, output: 5, cache: 40 });
        assert_eq!(super::usage(&json!({"total_tokens": 9})), crate::provider::Usage::default());
    }
}
