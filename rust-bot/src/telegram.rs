use anyhow::{Context, Result, bail};
use drova_telegram_rust::view::View;
use reqwest::{Client, multipart};
use serde_json::{Value, json};
use url::Url;

pub struct Telegram {
    pub base: Url,
    pub http: Client,
    token: String,
}
impl Telegram {
    pub fn new(base: Url, http: Client, token: String) -> Result<Self> {
        let Some((id, secret)) = token.split_once(':') else {
            bail!("invalid TELEGRAM_BOT_TOKEN")
        };
        if id.is_empty()
            || !id.bytes().all(|b| b.is_ascii_digit())
            || secret.is_empty()
            || !secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            bail!("invalid TELEGRAM_BOT_TOKEN")
        }
        Ok(Self { base, http, token })
    }
    fn url(&self, action: &str) -> Result<Url> {
        Ok(self.base.join(&format!("/bot{}/{action}", self.token))?)
    }
    async fn result(response: reqwest::Response) -> Result<Value> {
        if !response.status().is_success() {
            bail!("Telegram returned HTTP {}", response.status());
        }
        let doc: Value = response
            .json()
            .await
            .map_err(|_| anyhow::anyhow!("invalid Telegram response"))?;
        if doc["ok"] != true {
            bail!("Telegram returned an API error");
        }
        Ok(doc
            .get("result")
            .cloned()
            .context("missing Telegram result")?)
    }
    pub async fn call(&self, action: &str, body: &Value) -> Result<Value> {
        let r = self
            .http
            .post(self.url(action)?)
            .json(body)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("Telegram transport unavailable"))?;
        Self::result(r).await
    }
    pub async fn send_html(&self, chat: i64, text: &str) -> Result<()> {
        self.call(
            "sendMessage",
            &json!({
                "chat_id":chat, "text":text, "parse_mode":"HTML",
                "link_preview_options":{"is_disabled":true}
            }),
        )
        .await?;
        Ok(())
    }
    pub async fn show(&self, chat: i64, message: Option<i64>, view: View) -> Result<()> {
        let keyboard = view.keyboard();
        // Telegram limits text length. Long diagnostic/report replies are split as plain text
        // so an HTML element cannot be broken between messages.
        if view.text.encode_utf16().count() > 3900 {
            let plain = plain_text(&view.text);
            let mut chunks = Vec::new();
            let mut line = String::new();
            let mut length = 0;
            for c in plain.chars() {
                if length + c.len_utf16() > 3800 {
                    chunks.push(std::mem::take(&mut line));
                    length = 0;
                }
                line.push(c);
                length += c.len_utf16();
            }
            if !line.is_empty() {
                chunks.push(line);
            }
            let n = chunks.len();
            for (i, text) in chunks.into_iter().enumerate() {
                let mut p =
                    json!({"chat_id":chat,"text":text,"link_preview_options":{"is_disabled":true}});
                if i + 1 == n {
                    p["reply_markup"] = keyboard.clone();
                }
                self.call("sendMessage", &p).await?;
            }
            return Ok(());
        }
        let mut p = json!({"chat_id":chat,"text":view.text,"parse_mode":"HTML","reply_markup":keyboard,
            "link_preview_options":{"is_disabled":true}});
        if let Some(id) = message {
            p["message_id"] = id.into();
            if self.call("editMessageText", &p).await.is_ok() {
                return Ok(());
            }
            p.as_object_mut().unwrap().remove("message_id");
        }
        self.call("sendMessage", &p).await?;
        Ok(())
    }
    pub async fn document(&self, chat: i64, name: &str, bytes: Vec<u8>) -> Result<()> {
        let form = multipart::Form::new()
            .text("chat_id", chat.to_string())
            .part(
                "document",
                multipart::Part::bytes(bytes).file_name(name.to_owned()),
            );
        let r = self
            .http
            .post(self.url("sendDocument")?)
            .multipart(form)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("Telegram document delivery failed"))?;
        Self::result(r).await?;
        Ok(())
    }
}

fn plain_text(source: &str) -> String {
    let mut result = String::new();
    let mut rest = source;
    while let Some((before, after)) = rest.split_once('<') {
        result.push_str(before);
        if let Some((_, tail)) = after.split_once('>') {
            rest = tail;
        } else {
            rest = after;
            break;
        }
    }
    result.push_str(rest);
    result
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}
